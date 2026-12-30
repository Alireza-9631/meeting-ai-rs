//! Finding, checking and preparing signed versions (not in the launcher).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::list::{LIST, MAX_LIST};
use crate::{
    archive_name, hex, key, parse, read_text, unhex, write_text, APP_EXE, EVERY, LAUNCHER_EXE, MANIFEST, MAX_FILES,
    MAX_SIZE,
};

const MAX_MANIFEST: u64 = 65_536;

/// What a source publishes: one file, signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
    /// Ed25519 over [`Manifest::payload`], hexadecimal.
    pub signature: String,
}

impl Manifest {
    /// The exact bytes that are signed.
    pub fn payload(version: &str, file: &str, sha256: &str, size: u64) -> String {
        format!("meetingai-update 1\n{version}\n{file}\n{sha256}\n{size}\n")
    }

    pub fn signed(version: &str, sha256: &str, size: u64, key: &SigningKey) -> Manifest {
        let file = archive_name(version);
        let sig = key.sign(Manifest::payload(version, &file, sha256, size).as_bytes());
        Manifest { version: version.into(), file, sha256: sha256.into(), size, signature: hex(&sig.to_bytes()) }
    }

    /// Every field, then the signature.
    pub fn check(&self, key: &VerifyingKey) -> Result<()> {
        if parse(&self.version).is_none() {
            bail!("manifeste invalide");
        }
        if self.file != archive_name(&self.version) {
            bail!("nom de fichier inattendu");
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            bail!("empreinte absente");
        }
        if self.size == 0 || self.size > MAX_SIZE {
            bail!("taille invalide");
        }
        let sig: [u8; 64] = unhex(&self.signature).and_then(|b| b.try_into().ok()).context("signature absente")?;
        key.verify_strict(
            Manifest::payload(&self.version, &self.file, &self.sha256, self.size).as_bytes(),
            &Signature::from_bytes(&sig),
        )
        .map_err(|_| anyhow!("signature invalide"))
    }
}

/// Where versions are published (`source.txt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Folder(PathBuf),
    /// `https://…` (or `http://`: the signature protects the content).
    Web(String),
}

impl Source {
    pub fn parse(s: &str) -> Option<Source> {
        let s = s.trim();
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            let base = s.trim_end_matches('/');
            let host = base.split_once("://").map_or("", |(_, r)| r);
            (!host.is_empty() && !s.chars().any(char::is_whitespace)).then(|| Source::Web(base.to_string()))
        } else if !s.is_empty() && !s.contains("://") && Path::new(s).is_absolute() {
            Some(Source::Folder(PathBuf::from(s)))
        } else {
            None
        }
    }

    /// The file, or None if the source does not have it.
    fn open(&self, agent: &ureq::Agent, name: &str) -> Result<Option<Box<dyn Read + Send>>> {
        match self {
            Source::Folder(dir) => match File::open(dir.join(name)) {
                Ok(f) => Ok(Some(Box::new(f))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
            Source::Web(base) => {
                let resp = agent.get(&format!("{base}/{name}")).call().map_err(|e| anyhow!("connexion : {e}"))?;
                match resp.status().as_u16() {
                    200 => Ok(Some(Box::new(resp.into_body().into_reader()))),
                    404 => Ok(None),
                    s => bail!("le serveur répond HTTP {s}"),
                }
            }
        }
    }
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(120)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Updates of one installation.
pub struct Updater {
    root: PathBuf,
    version: String,
    key: VerifyingKey,
    agent: ureq::Agent,
    /// Version prepared for the next start.
    ready: Mutex<Option<String>>,
    busy: Mutex<()>,
    stop: AtomicBool,
    /// Between two checks ([`EVERY`]).
    every: Duration,
}

impl Updater {
    pub fn new(root: &Path, version: &str, key: VerifyingKey) -> Updater {
        Updater {
            root: root.to_path_buf(),
            version: version.into(),
            key,
            agent: agent(),
            ready: Mutex::new(None),
            busy: Mutex::new(()),
            stop: AtomicBool::new(false),
            every: EVERY,
        }
    }

    /// The installation `exe` belongs to (`<root>/versions/<version>/meetingai.exe`
    /// next to `<root>/MeetingAI.exe`), or None (development).
    pub fn installed(exe: &Path, version: &str, key: VerifyingKey) -> Option<Updater> {
        let dir = exe.parent()?;
        let versions = dir.parent()?;
        let root = versions.parent()?;
        (dir.file_name()? == version && versions.file_name()? == "versions" && root.join(LAUNCHER_EXE).is_file())
            .then(|| Updater::new(root, version, key))
    }

    /// Another time between checks (tests).
    pub fn with_every(mut self, every: Duration) -> Self {
        self.every = every;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    fn p(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn versions(&self) -> PathBuf {
        self.root.join("versions")
    }

    pub fn source(&self) -> Option<Source> {
        Source::parse(&read_text(&self.p("source.txt")))
    }

    pub fn bad(&self) -> Vec<String> {
        read_text(&self.p("bad.txt")).split_whitespace().map(String::from).collect()
    }

    /// The version prepared for the next start, if any.
    pub fn ready(&self) -> Option<String> {
        self.ready.lock().unwrap().clone()
    }

    // ------------------------------------------------------------ start

    /// This version works: it becomes the one in use. `started.txt` is
    /// written last: the launcher waits for it.
    pub fn confirm(&self) -> io::Result<()> {
        if read_text(&self.p("pending.txt")) == self.version {
            write_text(&self.p("current.txt"), &self.version)?;
            fs::remove_file(self.p("pending.txt"))?;
        }
        write_text(&self.p("started.txt"), &self.version)
    }

    /// Keeps the version in use, the prepared one and the newest older
    /// one that is not set aside (to go back to); removes the rest and
    /// unfinished copies.
    pub fn clean(&self) {
        let Ok(list) = fs::read_dir(self.versions()) else { return };
        let names: Vec<String> = list.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let mine = parse(&self.version);
        let bad = self.bad();
        let mut keep = vec![self.version.clone(), read_text(&self.p("current.txt")), read_text(&self.p("pending.txt"))];
        let previous = names
            .iter()
            .filter(|v| parse(v).is_some_and(|p| Some(p) < mine) && !bad.contains(v))
            .max_by_key(|v| parse(v));
        keep.extend(previous.cloned());
        for n in names {
            if !keep.contains(&n) && (parse(&n).is_some() || n.starts_with('.')) {
                let p = self.versions().join(&n);
                let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
            }
        }
    }

    // ----------------------------------------------------------- search

    /// The publisher's list of models as published (still sealed: see
    /// [`crate::list::open`]), or None if the source has none.
    pub fn models(&self) -> Result<Option<String>> {
        let Some(src) = self.source() else { return Ok(None) };
        let Some(r) = src.open(&self.agent, LIST)? else { return Ok(None) };
        let mut text = String::new();
        r.take(MAX_LIST + 1).read_to_string(&mut text).context("liste illisible")?;
        Ok(Some(text))
    }

    /// The manifest of a newer version, or None.
    pub fn find(&self) -> Result<Option<Manifest>> {
        let Some(src) = self.source() else { return Ok(None) };
        let Some(r) = src.open(&self.agent, MANIFEST)? else { return Ok(None) };
        let mut text = Vec::new();
        r.take(MAX_MANIFEST + 1).read_to_end(&mut text).context("manifeste illisible")?;
        if text.len() as u64 > MAX_MANIFEST {
            bail!("manifeste trop gros");
        }
        let m: Manifest = serde_json::from_slice(&text).map_err(|e| anyhow!("manifeste illisible : {e}"))?;
        m.check(&self.key)?;
        // never back, nor a version set aside
        if parse(&m.version) <= parse(&self.version) || self.bad().contains(&m.version) {
            return Ok(None);
        }
        Ok(Some(m))
    }

    // ------------------------------------------------------ preparation

    /// Copies, checks and unpacks; the version appears only whole.
    pub fn stage(&self, m: &Manifest) -> Result<()> {
        let v = &m.version;
        let versions = self.versions();
        fs::create_dir_all(&versions)?;
        let fin = versions.join(v);
        let tmp = versions.join(format!(".staging-{v}"));
        let pkg = versions.join(format!(".download-{v}.zip"));
        let _ = fs::remove_dir_all(&tmp);
        let r = self.stage_into(m, &pkg, &tmp, &fin);
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_file(&pkg);
        r
    }

    fn stage_into(&self, m: &Manifest, pkg: &Path, tmp: &Path, fin: &Path) -> Result<()> {
        if meetingai_core::disk::free_bytes(&self.root).is_some_and(|f| f < m.size * 4 + 500_000_000) {
            bail!("espace disque insuffisant");
        }
        let src = self.source().context("source absente")?;
        let mut from = src.open(&self.agent, &m.file)?.context("archive absente")?;
        let mut to = File::create(pkg)?;
        let (mut h, mut n, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 20]);
        loop {
            if self.stop.load(Ordering::SeqCst) {
                bail!("arrêtée");
            }
            let k = from.read(&mut buf)?;
            if k == 0 {
                break;
            }
            n += k as u64;
            if n > m.size {
                break;
            }
            h.update(&buf[..k]);
            to.write_all(&buf[..k])?;
        }
        to.sync_all()?;
        drop(to);
        // checked on OUR copy: the source can no longer change it
        if n != m.size || hex(&h.finalize()) != m.sha256 {
            bail!("fichier incomplet ou modifié");
        }
        extract(pkg, tmp)?;
        if read_text(&tmp.join("version.txt")) != m.version || !tmp.join(APP_EXE).is_file() {
            bail!("contenu inattendu");
        }
        if fin.exists() {
            fs::remove_dir_all(fin)?;
        }
        fs::rename(tmp, fin)?;
        write_text(&self.p("pending.txt"), &m.version)?;
        Ok(())
    }

    /// One whole check. The version ready for the next start, or None.
    pub fn check(&self) -> Result<Option<String>> {
        let _one = self.busy.lock().unwrap();
        if let Some(m) = self.find()? {
            if self.ready().as_deref() != Some(m.version.as_str()) {
                self.stage(&m)?;
                *self.ready.lock().unwrap() = Some(m.version.clone());
            }
        }
        Ok(self.ready())
    }

    // ------------------------------------------------------- background

    /// Cleans, then checks at start and every [`EVERY`], never while
    /// `idle()` is false (nothing is copied during a recording).
    pub fn start(
        self: &Arc<Self>,
        on_ready: impl Fn(&str) + Send + 'static,
        on_error: impl Fn(&str) + Send + 'static,
        idle: impl Fn() -> bool + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        self.start_with(on_ready, on_error, idle, |_| {})
    }

    /// The same, and `also` before each check.
    pub fn start_with(
        self: &Arc<Self>,
        on_ready: impl Fn(&str) + Send + 'static,
        on_error: impl Fn(&str) + Send + 'static,
        idle: impl Fn() -> bool + Send + 'static,
        also: impl Fn(&Self) + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let me = self.clone();
        std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                me.clean();
                loop {
                    if me.wait(Duration::from_secs(5)) {
                        return;
                    }
                    if !idle() {
                        continue;
                    }
                    also(&me);
                    let before = me.ready();
                    match me.check() {
                        Ok(Some(v)) if before.as_deref() != Some(v.as_str()) => on_ready(&v),
                        Ok(_) => {}
                        Err(e) => on_error(&format!("{e:#}")),
                    }
                    if me.wait(me.every) {
                        return;
                    }
                }
            })
            .expect("update thread")
    }

    /// True once stopped.
    fn wait(&self, d: Duration) -> bool {
        let end = std::time::Instant::now() + d;
        while std::time::Instant::now() < end {
            if self.stop.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50).min(d));
        }
        self.stop.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Unpacks `pkg` into the new folder `dest`, refusing anything that would
/// leave it (absolute, `..`, drive, stream, link, Windows-trimmed names).
pub fn extract(pkg: &Path, dest: &Path) -> Result<()> {
    let mut z = zip::ZipArchive::new(File::open(pkg)?).map_err(|e| anyhow!("archive illisible : {e}"))?;
    if z.len() > MAX_FILES {
        bail!("archive démesurée");
    }
    let mut total = 0u64;
    let mut names = Vec::with_capacity(z.len());
    for i in 0..z.len() {
        let f = z.by_index_raw(i).map_err(|e| anyhow!("archive illisible : {e}"))?;
        let n = f.name().replace('\\', "/");
        let parts: Vec<&str> = n.trim_end_matches('/').split('/').collect();
        let link = f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000);
        if n.starts_with('/')
            || n.contains(':')
            || n.contains('\0')
            || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.ends_with('.') || p.ends_with(' '))
            || link
        {
            bail!("chemin refusé : {:?}", f.name());
        }
        total += f.size();
        names.push((n, f.is_dir(), f.size()));
    }
    if total > 2 * MAX_SIZE {
        bail!("archive démesurée");
    }
    fs::create_dir(dest)?;
    for (i, (n, dir, size)) in names.into_iter().enumerate() {
        let out = dest.join(&n);
        if dir {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(p) = out.parent() {
            fs::create_dir_all(p)?;
        }
        let mut f = z.by_index(i).map_err(|e| anyhow!("archive illisible : {e}"))?;
        let mut w = File::create(&out)?;
        // the CRC is checked by the reader at the end of each file
        let copied = io::copy(&mut (&mut f).take(size + 1), &mut w).map_err(|e| anyhow!("archive abîmée : {e}"))?;
        if copied != size {
            bail!("archive abîmée : {n}");
        }
    }
    Ok(())
}

/// A new signing key: 32 random bytes from the system.
pub fn new_key() -> Result<SigningKey> {
    let mut b = [0u8; 32];
    random(&mut b)?;
    Ok(SigningKey::from_bytes(&b))
}

#[cfg(unix)]
fn random(b: &mut [u8]) -> Result<()> {
    File::open("/dev/urandom")?.read_exact(b)?;
    Ok(())
}

#[cfg(windows)]
fn random(b: &mut [u8]) -> Result<()> {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(alg: *mut core::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 2;
    // SAFETY: buf/len describe `b`, a valid writable slice.
    let st = unsafe {
        BCryptGenRandom(std::ptr::null_mut(), b.as_mut_ptr(), b.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
    };
    if st != 0 {
        bail!("BCryptGenRandom: {st:#x}");
    }
    Ok(())
}

/// The key the published versions are checked with.
pub fn public_key() -> Option<VerifyingKey> {
    VerifyingKey::from_bytes(&key::PUBLIC_KEY).ok().filter(|k| !k.is_weak())
}

/// A signing key from its file (64 hex characters).
pub fn read_key(path: &Path) -> Result<SigningKey> {
    let b: [u8; 32] = unhex(read_text(path).as_str())
        .and_then(|b| b.try_into().ok())
        .with_context(|| format!("clé illisible : {}", path.display()))?;
    Ok(SigningKey::from_bytes(&b))
}

/// SHA-256 and size of a file.
pub fn digest(path: &Path) -> io::Result<(String, u64)> {
    let mut f = File::open(path)?;
    let (mut h, mut n, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 20]);
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            return Ok((hex(&h.finalize()), n));
        }
        n += k as u64;
        h.update(&buf[..k]);
    }
}
