//! Writing the minutes of a meeting folder, as the Python app's step 3.

use meetingai_core::lang::{tr, w};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};
use meetingai_core::files::write_new;
use meetingai_core::session::MINUTES;
use meetingai_core::Session;
use serde_json::{json, Value};

use crate::{summarize, About, Event, Llm, Minutes, Options};

/// Hand-edited minutes are copied to `minutes.edited.json` (then `_2`, …)
/// before a regeneration replaces them: nothing typed is ever lost.
pub const EDITED_PREFIX: &str = "minutes.edited";

#[derive(Debug, Clone)]
pub struct Saved {
    pub minutes: Minutes,
    /// Copies in the output folder (txt, and md if asked).
    pub exports: Vec<PathBuf>,
    /// Where the hand-edited minutes were kept, if there were any.
    pub kept_edit: Option<PathBuf>,
}

/// Summarises the session's transcript into `minutes.json`, with what the
/// user said about the meeting and the global `vocabulary`. The caller
/// holds the session lock. After a failure the session stays
/// `active: "llm"`, so it is offered again; after a cancel nothing is due.
#[allow(clippy::too_many_arguments)]
pub fn summarize_session(
    s: &mut Session,
    llm: &mut dyn Llm,
    prompt: &str,
    vocabulary: &str,
    opts: &Options,
    output_dir: Option<(&Path, &str, bool)>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(Event),
) -> Result<Saved> {
    let opts = &Options { about: About::of(s, vocabulary), ..opts.clone() };
    let Some((text, _)) = s.transcript() else { bail!(tr("Aucun texte à analyser.", "No text to analyse.")) };
    s.update([("active", json!("llm"))]);
    // the meeting's own template, or the usual one
    let prompt = Some(s.template().1).filter(|t| !t.trim().is_empty()).unwrap_or(prompt).to_string();
    let minutes = match summarize(llm, &text, &prompt, opts, cancel, on_event) {
        Ok(m) => m,
        Err(e) => {
            // cancelled: the user chose to stop; nothing more is due
            if e.is::<crate::Cancelled>() {
                s.update([("active", Value::Null)]);
            }
            return Err(e);
        }
    };
    let kept_edit = keep_edited(&s.folder)?;
    if !s.save_minutes(&format!("{}\n", minutes.text), minutes.truncated) {
        bail!(tr(
            "Compte-rendu non enregistré dans le dossier de la réunion.",
            "Minutes not saved in the meeting's folder."
        ));
    }
    s.update([("state", json!("summarized")), ("active", Value::Null)]);
    let mut exports = Vec::new();
    if let Some((dir, prefix, markdown)) = output_dir {
        exports = export(dir, prefix, s.ts(), &minutes.text, &text, &llm.name(), markdown)?;
    }
    Ok(Saved { minutes, exports, kept_edit })
}

fn keep_edited(folder: &Path) -> Result<Option<PathBuf>> {
    let Ok(bytes) = fs::read(folder.join(MINUTES)) else { return Ok(None) };
    let edited = serde_json::from_slice::<Value>(&bytes).ok().is_some_and(|v| v.get("edited") == Some(&json!(true)));
    if !edited {
        return Ok(None);
    }
    let name = write_new(folder, &format!("{EDITED_PREFIX}.json"), &String::from_utf8_lossy(&bytes))?;
    Ok(Some(folder.join(name)))
}

/// Same files as the Python app in the output folder: `<prefix>_<ts>_minutes.txt`
/// and, if asked, a Markdown page with the transcript.
fn export(
    dir: &Path,
    prefix: &str,
    ts: &str,
    minutes: &str,
    transcript: &str,
    model: &str,
    md: bool,
) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dir)?;
    let base = format!("{prefix}_{ts}");
    let mut out = vec![dir.join(write_new(dir, &format!("{base}_minutes.txt"), minutes)?)];
    if md {
        let page = format!(
            "# {}\n\n**Date{colon}** {}  \n**LLM{colon}** {model}\n\n---\n\n{minutes}\n\n---\n\n## {}\n\n```\n{transcript}```\n",
            w("Compte-rendu de réunion", "Meeting minutes"),
            ts.replace('_', " "),
            w("Transcription", "Transcript"),
            colon = w(" :", ":"),
        );
        out.push(dir.join(write_new(dir, &format!("{base}_minutes.md"), &page)?));
    }
    Ok(out)
}
