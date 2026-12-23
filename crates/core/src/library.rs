//! Library: the meetings on disk.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::session::{sessions, Session, AUDIO_EXT};

/// One meeting as the home page shows it (same keys as the Python app).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Meeting {
    pub id: String,
    pub ts: String,
    /// recorded, transcribed, summarized, interrupted (resumable) or working.
    pub status: String,
    pub active: Option<Value>,
    pub title: String,
    pub label: String,
    pub minutes: Option<f64>,
    pub size: u64,
    pub marks: usize,
    pub has_text: bool,
    pub has_minutes: bool,
    pub next_stage: Option<u8>,
}

pub fn describe(s: &mut Session) -> Meeting {
    let mut status = if s.state() == "recording" { "recorded".to_string() } else { s.state().to_string() };
    if s.active().is_some() && !s.dismissed() {
        // locked: someone is working on it, it is not interrupted
        // (held by us counts as working too; Python's claim() would say free)
        status = if s.is_free() { "interrupted" } else { "working" }.into();
    }
    Meeting {
        id: s.id(),
        ts: s.ts().to_string(),
        status,
        active: s.active().cloned(),
        title: s.title().to_string(),
        label: s.label().to_string(),
        minutes: s.minutes(),
        size: s.size(),
        marks: s.data.get("marks").and_then(Value::as_array).map_or(0, Vec::len),
        has_text: s.transcript().is_some(),
        has_minutes: s.minutes_text().is_some(),
        next_stage: s.next_stage(),
    }
}

/// Meetings of `root`, newest first.
pub fn meetings(root: &Path) -> Vec<Meeting> {
    let mut out: Vec<Meeting> = sessions(root)
        .into_iter()
        .filter(|s| s.state() != "empty")
        .map(|mut s| describe(&mut s))
        // folder created but nothing left to show or resume
        .filter(|d| d.next_stage.is_some() || d.has_text || d.has_minutes || d.status == "working")
        .collect();
    out.sort_by(|a, b| b.ts.cmp(&a.ts));
    out
}

/// The audio files of the meetings created before `before` (Unix time) that
/// need them no more: transcribed, nothing left to do on them.
pub fn old_audio(root: &Path, before: f64) -> Vec<(Session, Vec<PathBuf>)> {
    let old = |s: &Session| s.created().is_some_and(|c| c < before);
    let done = |s: &Session| {
        matches!(s.state(), "transcribed" | "summarized") && s.active().is_none() && s.transcript().is_some()
    };
    sessions(root)
        .into_iter()
        .filter(|s| old(s) && done(s))
        .filter_map(|s| {
            let is_audio = |p: &PathBuf| {
                let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                p.is_file() && AUDIO_EXT.contains(&ext.as_str())
            };
            let mut files: Vec<PathBuf> =
                std::fs::read_dir(&s.folder).ok()?.filter_map(|e| Some(e.ok()?.path())).filter(is_audio).collect();
            files.sort();
            (!files.is_empty()).then_some((s, files))
        })
        .collect()
}

/// Session by id. The id must be the name of a folder in `root`: no path
/// is ever accepted from the page.
pub fn find(root: &Path, id: &str) -> Option<Session> {
    let known = std::fs::read_dir(root).ok()?.filter_map(|e| e.ok()).any(|e| e.file_name() == id);
    if !known {
        return None;
    }
    Session::load(&root.join(id))
}
