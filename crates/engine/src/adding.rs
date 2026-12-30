//! Adding model files from a folder or a USB drive, for a PC that cannot
//! reach Hugging Face. A file of the list goes where a download would put
//! it, once its fingerprint is checked; any other is loaded once to see
//! that it works, then kept apart as a file of the user.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{bail, Context, Result};
use meetingai_core::lang::tr;
use meetingai_core::t;
use sha2::{Digest, Sha256};
use transcribe::Cancelled;

use crate::models::{present, task_of, ModelFile, Models, TASKS, VAD};

/// What was added: names to show.
#[derive(Debug, Default, PartialEq)]
pub struct Added {
    pub names: Vec<String>,
    /// Already on this PC, nothing done.
    pub same: Vec<String>,
}

/// The end of the name of a copy in progress.
const COPY: &str = "adding";

/// Pieces of a copy cut by a closed app or an unplugged PC.
pub fn clean(models: &Models) {
    for dir in TASKS.iter().flat_map(|t| [models.dir(t.0).to_path_buf(), models.own_dir(t.0)]) {
        for f in fs::read_dir(dir).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e == COPY) {
                let _ = fs::remove_file(f.path());
            }
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Adds `files`, one after the other; stops at the first problem, keeping
/// those already added. `progress(done, total, name)`; `check(task, file)`
/// loads an unknown model.
pub fn add(
    models: &Models,
    files: &[PathBuf],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64, &str),
    check: &dyn Fn(&str, &Path) -> Result<()>,
    out: &mut Added,
) -> Result<()> {
    clean(models);
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    for f in files {
        if !queue.contains(f) {
            queue.push_back(f.clone());
        }
    }
    let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    let mut total: u64 = queue.iter().map(|p| size(p)).sum();
    let mut before = 0;
    let mut seen = queue.clone();
    while let Some(src) = queue.pop_front() {
        let name = name_of(&src);
        let mut step = |n: u64| progress(before + n, total.max(1), &name);
        let beside = one(models, &src, &name, cancel, &mut step, check, out)
            .with_context(|| name.clone())
            .map_err(|e| if e.is::<Cancelled>() { Cancelled.into() } else { e })?;
        before += size(&src);
        // what goes with this model is often in the same folder
        for (f, dir) in beside {
            let p = src.with_file_name(&f.0);
            if size(&p) == f.1 && !dir.join(&f.0).exists() && !seen.contains(&p) {
                total += f.1;
                seen.push_back(p.clone());
                queue.push_back(p);
            }
        }
    }
    Ok(())
}

/// Name and size of a file, and where it would go.
type Beside = Vec<((String, u64), PathBuf)>;

fn one(
    models: &Models,
    src: &Path,
    name: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    check: &dyn Fn(&str, &Path) -> Result<()>,
    out: &mut Added,
) -> Result<Beside> {
    let mut f = File::open(src).context(tr("Fichier illisible", "Unreadable file"))?;
    let size = f.metadata()?.len();
    let mut start = [0u8; 4];
    let read = f.read_exact(&mut start);
    let Some(key) = read.ok().and_then(|()| task_of(src, &start)) else {
        bail!(tr(
            "Ce n'est pas un modèle que cette appli peut lire. Il faut un fichier .bin de whisper.cpp ou un fichier .gguf.",
            "This is not a model this app can read. It needs a whisper.cpp .bin file or a .gguf file."
        ));
    };
    drop(f);
    let own = models.own_dir(key);
    // a transcription model can be a .gguf file too: the list tells
    let known = models.of_size(key, size).or_else(|| TASKS.iter().find_map(|t| models.of_size(t.0, size)));
    let helper = |f: &ModelFile, dir: &Path| ((f.name.to_string(), f.size), dir.to_path_buf());
    // the file in use, or already added, chosen again
    let same_file = |p: &Path| p.exists() && fs::canonicalize(p).ok() == fs::canonicalize(src).ok();
    if same_file(&own.join(name)) || known.as_ref().is_some_and(|k| same_file(&k.0.dir.join(&*k.1.name))) {
        out.same.push(name.into());
        return Ok(vec![]);
    }
    let dir = known.as_ref().map_or_else(|| own.clone(), |k| k.0.dir.clone());
    fs::create_dir_all(&dir)?;
    if meetingai_core::disk::free_bytes(&dir).is_some_and(|b| b < size + meetingai_core::disk::REFUSE) {
        bail!(t!(
            "Pas assez de place sur le disque ({} à copier).",
            "Not enough room on the disk ({} to copy).",
            meetingai_core::text::human_size(Some(size))
        ));
    }
    let tmp = dir.join(format!("{name}.{COPY}"));
    let copied = Copied(tmp.clone());
    let sha = copy(src, &tmp, size, cancel, progress)?;
    if let Some((m, f)) = known.filter(|k| k.1.sha256 == sha) {
        let shown = if m.entry.files[0] == f { m.entry.name.clone() } else { f.name.to_string() };
        if present(&f, &m.dir) {
            out.same.push(shown);
        } else {
            fs::rename(&tmp, m.dir.join(&*f.name))?;
            out.names.push(shown);
        }
        let _ = fs::remove_file(crate::models::part(&m.dir, &f));
        return Ok(m.entry.files.iter().map(|f| helper(f, &m.dir)).collect());
    }
    let dest = own.join(name);
    if dest.exists() {
        bail!(tr(
            "Vous avez déjà ajouté un modèle de ce nom : supprimez-le d'abord, ou renommez le fichier.",
            "You have already added a model with this name: delete it first, or rename the file."
        ));
    }
    if let Err(e) = check(key, &tmp) {
        // the reason is technical: for the log only
        log::error!("{name} does not load: {e:#}");
        bail!(tr(
            "Ce modèle ne fonctionne pas avec cette version de l'appli, ou ne tient pas sur ce PC.",
            "This model does not work with this version of the app, or does not fit on this PC."
        ));
    }
    if cancel.load(Ordering::SeqCst) {
        bail!(Cancelled);
    }
    fs::create_dir_all(&own)?;
    fs::rename(&tmp, &dest)?;
    drop(copied);
    out.names.push(dest.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    Ok(if key == "asr" { vec![helper(&VAD, models.dir(key))] } else { vec![] })
}

/// Removes the copy however the work ends (nothing to do once renamed).
struct Copied(PathBuf);

impl Drop for Copied {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Copies and returns the SHA-256 of what was written.
fn copy(src: &Path, dest: &Path, size: u64, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<String> {
    let cut = || {
        tr(
            "La copie s'est interrompue : le disque a-t-il été débranché ?",
            "The copy was cut: was the drive unplugged?",
        )
    };
    let (mut from, mut to) = (File::open(src).context(cut())?, File::create(dest)?);
    let (mut h, mut done, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 20]);
    loop {
        if cancel.load(Ordering::SeqCst) {
            bail!(Cancelled);
        }
        let n = from.read(&mut buf).context(cut())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        to.write_all(&buf[..n])?;
        done += n as u64;
        progress(done);
    }
    to.sync_all()?;
    if done != size {
        bail!(cut());
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
