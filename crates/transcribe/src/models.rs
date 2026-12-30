//! The model files and their first-run download: progress, resume after a
//! cut, SHA-256 check, cancel. Nothing is sent but the file request.

use meetingai_core::lang::tr;
use meetingai_core::t;
use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use crate::Cancelled;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    pub name: Cow<'static, str>,
    pub url: Cow<'static, str>,
    pub size: u64,
    pub sha256: Cow<'static, str>,
}

/// The recommended transcription model: Whisper large-v3-turbo,
/// 8-bit, 874 MB. The `model_size` setting is the Python app's
/// (faster-whisper) and is not used here.
pub const WHISPER: ModelFile = ModelFile {
    name: Cow::Borrowed("ggml-large-v3-turbo-q8_0.bin"),
    url: Cow::Borrowed("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin"),
    size: 874_188_075,
    sha256: Cow::Borrowed("317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1"),
};

/// Silero voice detection, 0.9 MB.
pub const VAD: ModelFile = ModelFile {
    name: Cow::Borrowed("ggml-silero-v5.1.2.bin"),
    url: Cow::Borrowed("https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin"),
    size: 885_098,
    sha256: Cow::Borrowed("29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf"),
};

/// `%LOCALAPPDATA%\MeetingAI\models\whisper`.
pub fn dir() -> PathBuf {
    meetingai_core::paths::models_dir().join("whisper")
}

/// The file is there with its full size (the checksum is checked once, at
/// download; a 874 MB hash at every start would cost seconds).
pub fn present(m: &ModelFile, dir: &Path) -> bool {
    fs::metadata(dir.join(&*m.name)).is_ok_and(|md| md.len() == m.size)
}

/// Downloads `m` into `dir` unless it is there. `on_progress(done, total)`
/// in bytes. A cut or a cancel keeps `<name>.part`, and the next call goes
/// on from there.
pub fn ensure(
    m: &ModelFile,
    dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf> {
    let dest = dir.join(&*m.name);
    if present(m, dir) {
        return Ok(dest);
    }
    download(&agent(None), &m.url, m.size, &m.sha256, &dest, cancel, on_progress)?;
    Ok(dest)
}

/// The HTTP client: proxy from the environment unless `proxy` overrides it
/// (`Some(None)` = no proxy), system certificates.
pub fn agent(proxy: Option<Option<ureq::Proxy>>) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    let mut cfg = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .http_status_as_error(false);
    if let Some(p) = proxy {
        cfg = cfg.proxy(p);
    }
    cfg.build().into()
}

const CHUNK: usize = 1 << 20;

/// Downloads `url` to `dest` through `<dest>.part`, checks size and SHA-256,
/// then renames. A wrong file is deleted (the next try starts over).
pub fn download(
    agent: &ureq::Agent,
    url: &str,
    size: u64,
    sha256: &str,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let dir = dest.parent().context("dossier de destination")?;
    fs::create_dir_all(dir).with_context(|| t!("Création de {}", "Creating {}", dir.display()))?;
    let part = dest.with_file_name(format!("{}.part", dest.file_name().unwrap_or_default().to_string_lossy()));
    let mut have = fs::metadata(&part).map_or(0, |m| m.len());
    if have > size {
        fs::remove_file(&part)?;
        have = 0;
    }
    let need = size - have;
    if meetingai_core::disk::free_bytes(dir).is_some_and(|f| f < need + meetingai_core::disk::REFUSE) {
        bail!(t!(
            "Pas assez de place sur le disque pour le modèle ({} à télécharger).",
            "Not enough room on the disk for the model ({} to download).",
            meetingai_core::text::human_size(Some(need))
        ));
    }
    if have < size {
        let mut req = agent.get(url);
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let resp = req.call().map_err(|e| {
            anyhow::anyhow!(t!(
                "Téléchargement impossible ({e}). Vérifiez la connexion.",
                "Download failed ({e}). Check the connection."
            ))
        })?;
        let status = resp.status().as_u16();
        let append = match status {
            206 => true,
            200 => false, // the server ignores Range: start over
            _ => bail!(t!(
                "Téléchargement refusé par le serveur (HTTP {status}).",
                "Download refused by the server (HTTP {status})."
            )),
        };
        if !append {
            have = 0;
        }
        let mut f = OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&part)?;
        let mut body = resp.into_body().into_reader();
        let mut buf = vec![0u8; CHUNK];
        on_progress(have, size);
        loop {
            if cancel.load(Ordering::SeqCst) {
                f.flush()?;
                bail!(Cancelled);
            }
            let n = body.read(&mut buf).context(tr(
                "Téléchargement interrompu, il reprendra au prochain essai",
                "Download interrupted; it will resume at the next try",
            ))?;
            if n == 0 {
                break;
            }
            if have + n as u64 > size {
                drop(f);
                fs::remove_file(&part)?;
                bail!(tr(
                    "Le fichier téléchargé est plus gros que prévu : supprimé, réessayez.",
                    "The downloaded file is larger than expected: deleted, try again."
                ));
            }
            f.write_all(&buf[..n])?;
            have += n as u64;
            on_progress(have, size);
        }
        f.sync_all()?;
        if have < size {
            bail!(t!(
                "Téléchargement interrompu ({have} sur {size} octets), il reprendra au prochain essai.",
                "Download interrupted ({have} of {size} bytes); it will resume at the next try."
            ));
        }
    }
    if hash(&part)? != sha256 {
        fs::remove_file(&part)?;
        bail!(tr(
            "Le modèle téléchargé est abîmé (empreinte différente) : supprimé, réessayez.",
            "The downloaded model is damaged (wrong fingerprint): deleted, try again."
        ));
    }
    fs::rename(&part, dest).with_context(|| t!("Enregistrement de {}", "Saving {}", dest.display()))?;
    Ok(())
}

fn hash(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
