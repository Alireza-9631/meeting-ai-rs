//! Importing an audio file as a new meeting (one track, "Autres").
//!
//! The file is copied as is (no re-encoding, nothing lost) into a new
//! session. On any failure only OUR copy is removed, never the original,
//! and the session is marked empty.

use meetingai_core::lang::tr;
use meetingai_core::t;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{bail, Context, Result};
use meetingai_core::disk;
use meetingai_core::files::now_ts;
use meetingai_core::session::AUDIO_EXT;
use meetingai_core::Session;
use serde_json::{json, Value};

/// Copies `src` into a new session of `root`, left locked and marked
/// `recorded` with the transcription due (`active: "asr"`). `cancel` is
/// checked between blocks.
pub fn import(root: &Path, prefix: &str, src: &Path, cancel: &AtomicBool) -> Result<Session> {
    let ext = src.extension().and_then(|e| e.to_str()).map(str::to_lowercase).unwrap_or_default();
    if !AUDIO_EXT.contains(&ext.as_str()) {
        bail!(t!("Format audio non pris en charge : .{ext}", "Audio format not supported: .{ext}"));
    }
    if !audio::readable(src) {
        bail!(tr("Ce fichier ne contient pas d'audio lisible.", "This file contains no readable audio."));
    }
    fs::create_dir_all(root)?;
    let size = fs::metadata(src)?.len();
    if disk::free_bytes(root).is_some_and(|f| f.saturating_sub(size) < disk::REFUSE) {
        bail!(tr("Espace disque insuffisant pour l'import.", "Not enough disk space for the import."));
    }
    let ts = now_ts();
    let mut s = Session::create(root, prefix, &ts)?;
    let stem = src.file_stem().map(|n| n.to_string_lossy().chars().take(120).collect::<String>()).unwrap_or_default();
    s.update([("title", json!(stem)), ("imported", json!(true))]);
    let dst = s.folder.join(format!("{prefix}_{ts}_speaker.{ext}"));
    match copy(src, &dst, cancel) {
        Ok(()) => {
            s.update([("state", json!("recorded")), ("active", json!("asr"))]);
            Ok(s)
        }
        Err(e) => {
            let _ = fs::remove_file(&dst);
            s.update([("state", json!("empty")), ("active", Value::Null)]);
            s.release();
            Err(e)
        }
    }
}

fn copy(src: &Path, dst: &Path, cancel: &AtomicBool) -> Result<()> {
    let mut a = File::open(src).with_context(|| format!("open {}", src.display()))?;
    let mut b = File::create(dst)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::SeqCst) {
            bail!(tr("Import annulé.", "Import cancelled."));
        }
        let n = a.read(&mut buf)?;
        if n == 0 {
            break;
        }
        b.write_all(&buf[..n])?;
    }
    b.sync_all()?;
    Ok(())
}
