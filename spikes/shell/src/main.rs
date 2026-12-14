//! M0 spike: the Tauri window with the Python app's pages.
//!
//! The library and the meeting page are real (through `meetingai-core`:
//! list, open, listen, edit, rename); recording and AI are not wired yet.
//! What this measures: start-up time, memory, installer size, and that the
//! existing HTML/CSS/JS work unchanged in Tauri.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use base64::Engine as _;
use meetingai_core::editing::{self as e, EditError, MeetingView};
use meetingai_core::{config, library, paths};
use serde_json::{json, Value};

/// Where the meetings are: the Python app's setting (`record_dir` in
/// %LOCALAPPDATA%\MeetingAI\config.json), else %USERPROFILE%\MeetingAI\Enregistrements.
/// MEETINGAI_DIR overrides it (tests).
fn root() -> PathBuf {
    if let Some(d) = std::env::var_os("MEETINGAI_DIR") {
        return d.into();
    }
    let (c, _) = config::load(&paths::config_file());
    paths::record_dir(c.get("record_dir").and_then(Value::as_str).unwrap_or(""))
}

fn arg(args: &[Value], i: usize) -> Option<&str> {
    args.get(i).and_then(Value::as_str)
}

/// The page gets the updated meeting, or an error code (missing, busy,
/// invalid, stale, io), as with the Python app.
fn answer(r: Result<MeetingView, EditError>) -> Value {
    match r {
        Ok(v) => serde_json::to_value(v).unwrap_or(Value::Null),
        Err(err) => json!(err.code()),
    }
}

fn edit(args: &[Value], change: impl FnOnce(&mut meetingai_core::Session, &[Value]) -> e::Result<()>) -> Value {
    let Some(id) = arg(args, 0) else { return json!("missing") };
    answer(e::edit(&root(), id, |s| change(s, &args[1..])))
}

// The page calls every command as invoke(name, { args: [...] }).

#[tauri::command]
fn state(args: Vec<Value>) -> Value {
    let _ = args;
    json!({
        "status": {"text": "Prêt (aperçu Rust M0)", "kind": "ok", "pulse": false},
        "gate": null, "paused": false, "version": "0.0.1-m0", "update": null,
        "llm": true, "phase": "idle", "stages": {}, "speakers": [], "mics": [],
        "speaker": "", "mic": "", "mode": "ask", "language": "fr",
        "languages": ["auto", "fr", "en"], "conflict": false, "marks": 0, "lost": []
    })
}

#[tauri::command]
fn poll(args: Vec<Value>) -> Value {
    let _ = args;
    json!({"events": [], "levels": {}, "elapsed": 0, "phase": "idle"})
}

#[tauri::command]
fn meetings(args: Vec<Value>) -> Value {
    let _ = args;
    serde_json::to_value(library::meetings(&root())).unwrap_or(json!([]))
}

#[tauri::command]
fn meeting(args: Vec<Value>) -> Value {
    arg(&args, 0).and_then(|id| e::view(&root(), id)).map_or(Value::Null, |v| json!(v))
}

/// A piece of a track for the player, in base64 (as the page expects).
#[tauri::command]
fn audio(args: Vec<Value>) -> Value {
    let (Some(id), Some(track), Some(offset)) = (arg(&args, 0), arg(&args, 1), args.get(2).and_then(Value::as_u64))
    else {
        return Value::Null;
    };
    let Some(s) = library::find(&root(), id) else { return Value::Null };
    match e::read_chunk(&s, track, offset) {
        Some((data, info)) => json!({
            "data": base64::engine::general_purpose::STANDARD.encode(data),
            "size": info.size, "type": info.mime,
        }),
        None => Value::Null,
    }
}

fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    v?.as_array()?.iter().map(|x| x.as_str().map(String::from)).collect()
}

#[tauri::command]
fn save_transcript(args: Vec<Value>) -> Value {
    edit(&args, |s, a| {
        let texts = strings(a.first()).ok_or(EditError::Invalid)?;
        e::save_texts(s, &texts, arg(a, 1).unwrap_or(""))
    })
}

#[tauri::command]
fn save_summary(args: Vec<Value>) -> Value {
    edit(&args, |s, a| e::save_minutes(s, arg(a, 0).ok_or(EditError::Invalid)?, arg(a, 1).unwrap_or("")))
}

#[tauri::command]
fn rename_speaker(args: Vec<Value>) -> Value {
    edit(&args, |s, a| {
        let (old, new) = (arg(a, 0).ok_or(EditError::Invalid)?, arg(a, 1).ok_or(EditError::Invalid)?);
        e::rename_speaker(s, old, new, arg(a, 2).unwrap_or(""))
    })
}

#[tauri::command]
fn rename(args: Vec<Value>) -> Value {
    edit(&args, |s, a| e::set_title(s, arg(a, 0).ok_or(EditError::Invalid)?))
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            state,
            poll,
            meetings,
            meeting,
            audio,
            save_transcript,
            save_summary,
            rename_speaker,
            rename
        ])
        .run(tauri::generate_context!())
        .expect("error while running Meeting AI");
}
