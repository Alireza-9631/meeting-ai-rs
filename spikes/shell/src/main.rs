//! M0 spike: the Tauri window with the Python app's pages.
//!
//! Only the home page's data is real (`meetings`, read from the session
//! folders); other commands answer "not yet" so the page stays usable.
//! What this measures: start-up time, memory, installer size, and that the
//! existing HTML/CSS/JS work unchanged in Tauri.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use serde_json::{json, Value};

/// Where the meetings are: %USERPROFILE%\MeetingAI (as the installed Python app),
/// or MEETINGAI_DIR.
fn root() -> PathBuf {
    if let Some(d) = std::env::var_os("MEETINGAI_DIR") {
        return d.into();
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
    PathBuf::from(home).join("MeetingAI")
}

/// Same list as the Python library (simplified: no locks, sizes or durations).
fn list(root: &std::path::Path) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else { return out };
    for e in entries.flatten() {
        let dir = e.path();
        let Ok(text) = std::fs::read_to_string(dir.join("session.json")) else { continue };
        let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(ts) = m.get("ts").and_then(Value::as_str) else { continue };
        let state = m.get("state").and_then(Value::as_str).unwrap_or("recorded");
        if state == "empty" {
            continue;
        }
        let status = if state == "recording" { "recorded" } else { state };
        out.push(json!({
            "id": e.file_name().to_string_lossy(),
            "ts": ts,
            "status": status,
            "title": m.get("title").and_then(Value::as_str).unwrap_or(""),
            "minutes": null, "size": 0,
            "marks": m.get("marks").and_then(Value::as_array).map_or(0, |a| a.len()),
            "has_text": dir.join("transcript.json").exists(),
            "has_minutes": dir.join("minutes.json").exists(),
            "next_stage": null,
        }));
    }
    out.sort_by(|a, b| b["ts"].as_str().cmp(&a["ts"].as_str()));
    out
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
    Value::Array(list(&root()))
}

#[tauri::command]
fn meeting(args: Vec<Value>) -> Result<Value, String> {
    let id = args.first().and_then(Value::as_str).ok_or("id manquant")?;
    // an id is a folder name of the list, never a path
    let found = list(&root()).into_iter().find(|m| m["id"] == id).ok_or("introuvable")?;
    let dir = root().join(id);
    let read = |f: &str| -> Value {
        std::fs::read_to_string(dir.join(f)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
    };
    let tr = read("transcript.json");
    let mut m = found;
    m["transcript"] = tr.get("text").cloned().unwrap_or(json!(""));
    m["segments"] = tr.get("segments").cloned().unwrap_or(json!([]));
    m["summary"] = read("minutes.json").get("text").cloned().unwrap_or(json!(""));
    m["speakers"] = json!([]);
    m["moments"] = json!([]);
    m["tracks"] = json!({});
    m["rev"] = json!("m0");
    Ok(m)
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![state, poll, meetings, meeting])
        .run(tauri::generate_context!())
        .expect("error while running Meeting AI");
}
