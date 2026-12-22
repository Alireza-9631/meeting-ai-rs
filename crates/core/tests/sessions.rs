//! Port of the Python SessionTests and LibraryTests.

mod common;

use std::fs;

use common::{make, put, read_json, Make, TS};
use meetingai_core::library::meetings;
use meetingai_core::session::{find_interrupted, MANIFEST, MINUTES, TRANSCRIPT, VERSION};
use meetingai_core::Session;
use serde_json::json;
use tempfile::tempdir;

fn found(root: &std::path::Path) -> Vec<String> {
    find_interrupted(root).iter().map(|s| s.ts().to_string()).collect()
}

#[test]
fn interrupted_is_found() {
    let d = tempdir().unwrap();
    make(d.path(), Make::default());
    assert_eq!(found(d.path()), [TS]);
}

#[test]
fn live_session_is_not_offered() {
    let d = tempdir().unwrap();
    let _live = make(d.path(), Make { release: false, ..Default::default() });
    assert!(found(d.path()).is_empty());
}

#[test]
fn finished_dismissed_or_silent_are_not_offered() {
    let d = tempdir().unwrap();
    make(d.path(), Make { ts: "2026-01-01_00-00-01", kv: vec![("active", json!(null))], ..Default::default() });
    make(d.path(), Make { ts: "2026-01-01_00-00-02", kv: vec![("dismissed", json!(true))], ..Default::default() });
    make(d.path(), Make { ts: "2026-01-01_00-00-03", audio: false, ..Default::default() });
    assert!(found(d.path()).is_empty());
}

#[test]
fn newest_first() {
    let d = tempdir().unwrap();
    let ts = ["2026-01-01_00-00-00", "2026-01-03_00-00-00", "2026-01-02_00-00-00"];
    for t in ts {
        make(d.path(), Make { ts: t, ..Default::default() });
    }
    assert_eq!(found(d.path()), ["2026-01-03_00-00-00", "2026-01-02_00-00-00", "2026-01-01_00-00-00"]);
}

#[test]
fn same_second_never_reuses_a_folder() {
    let d = tempdir().unwrap();
    let (a, b) = (make(d.path(), Make::default()), make(d.path(), Make::default()));
    assert_ne!(a.folder, b.folder);
    assert!(b.folder.ends_with(format!("meeting_{TS}_2")));
    assert_eq!(found(d.path()).len(), 2);
}

#[test]
fn corrupt_manifest_still_recoverable() {
    for bad in ["", "{", "[]", r#"{"ts": 5}"#, "\0\0"] {
        let d = tempdir().unwrap();
        let s = make(d.path(), Make::default());
        put(&s.folder, MANIFEST, bad);
        assert_eq!(found(d.path()), [TS], "{bad:?}");
        assert!(find_interrupted(d.path())[0].recovered);
    }
}

#[test]
fn missing_manifest_still_recoverable() {
    let d = tempdir().unwrap();
    fs::remove_file(make(d.path(), Make::default()).folder.join(MANIFEST)).unwrap();
    assert_eq!(found(d.path()).len(), 1);
}

#[test]
fn foreign_folders_and_newer_versions_ignored() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join(format!("holiday_{TS}"))).unwrap();
    make(d.path(), Make { kv: vec![("version", json!(VERSION + 1))], ..Default::default() });
    assert!(found(d.path()).is_empty());
    assert!(found(&d.path().join("no")).is_empty());
}

#[test]
fn folder_without_manifest_or_lock_is_not_a_session() {
    let d = tempdir().unwrap();
    let f = d.path().join(format!("meeting_{TS}"));
    fs::create_dir(&f).unwrap();
    put(&f, &format!("meeting_{TS}_speaker.opus"), &"S".repeat(600));
    assert!(Session::load(&f).is_none());
    assert!(found(d.path()).is_empty());
    put(&f, "session.lock", "");
    assert_eq!(found(d.path()), [TS], "with its lock file it is ours");
}

#[test]
fn failed_write_keeps_previous_manifest() {
    let d = tempdir().unwrap();
    let mut s = make(d.path(), Make::default());
    // a folder where the temporary file should go: the write must fail
    fs::create_dir(s.folder.join("session.json.tmp")).unwrap();
    assert!(!s.update([("state", json!("recorded"))]));
    assert_eq!(read_json(&s.folder.join(MANIFEST))["state"], "recording");
}

#[test]
fn unreadable_transcript_falls_back_to_audio() {
    let d = tempdir().unwrap();
    let mut s = make(d.path(), Make::default());
    assert!(s.save_transcript("hello", &json!([])));
    assert_eq!(s.next_stage(), Some(3));
    put(&s.folder, TRANSCRIPT, "{");
    assert_eq!(s.next_stage(), Some(2));
}

#[test]
fn compressed_copies_and_tiny_files_are_not_tracks() {
    let d = tempdir().unwrap();
    let s = make(d.path(), Make { audio: false, ..Default::default() });
    put(&s.folder, &format!("m_{TS}_speaker_compressed.opus"), &"S".repeat(600));
    put(&s.folder, &format!("m_{TS}_mic.opus"), &"S".repeat(100));
    put(&s.folder, &format!("m_{TS}_mic.txt"), &"S".repeat(600));
    assert!(!s.audio().any());
    put(&s.folder, &format!("m_{TS}_mic.OPUS"), &"S".repeat(600));
    assert!(s.audio().mic.is_some());
}

#[test]
fn new_session_manifest_has_the_python_fields() {
    let d = tempdir().unwrap();
    let s = Session::create(d.path(), "meeting", TS).unwrap();
    let m = read_json(&s.folder.join(MANIFEST));
    let keys: Vec<_> = m.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["version", "ts", "created", "state", "active", "dismissed"]);
    assert_eq!((m["state"].as_str(), m["active"].as_str()), (Some("recording"), Some("rec")));
    assert!(!Session::load(&s.folder).unwrap().is_free(), "created locked");
}

#[test]
fn minutes_length_comes_from_the_files() {
    let d = tempdir().unwrap();
    let mut s = make(d.path(), Make::default());
    let created = s.created().unwrap();
    s.update([("created", json!(created - 600.0))]);
    let m = s.minutes().unwrap();
    assert!((9.9..10.2).contains(&m), "{m}");
    s.update([("created", json!("x"))]);
    assert_eq!(s.minutes(), None);
}

// ---------------------------------------------------------------- library

fn statuses(root: &std::path::Path) -> Vec<String> {
    meetings(root).into_iter().map(|m| m.status).collect()
}

#[test]
fn library_statuses() {
    let d = tempdir().unwrap();
    let rec = |ts| Make { ts, kv: vec![("active", json!(null)), ("state", json!("recorded"))], ..Default::default() };
    make(d.path(), rec("2026-01-05_00-00-00"));
    make(d.path(), Make { ts: "2026-01-04_00-00-00", ..Default::default() });
    let _held = make(d.path(), Make { ts: "2026-01-03_00-00-00", release: false, ..Default::default() });
    let s = make(
        d.path(),
        Make {
            ts: "2026-01-02_00-00-00",
            kv: vec![("active", json!(null)), ("state", json!("summarized"))],
            ..Default::default()
        },
    );
    assert!(s.save_minutes("M", false));
    make(
        d.path(),
        Make {
            ts: "2026-01-01_00-00-00",
            kv: vec![("dismissed", json!(true)), ("state", json!("recorded"))],
            ..Default::default()
        },
    );
    assert_eq!(statuses(d.path()), ["recorded", "interrupted", "working", "summarized", "recorded"]);
}

#[test]
fn library_hides_empty_and_foreign() {
    let d = tempdir().unwrap();
    let empty = || vec![("active", json!(null)), ("state", json!("empty"))];
    make(d.path(), Make { audio: false, kv: empty(), ..Default::default() });
    make(d.path(), Make { kv: empty(), ..Default::default() });
    fs::create_dir(d.path().join("photos")).unwrap();
    put(d.path(), "x.opus", &"S".repeat(600));
    assert!(statuses(d.path()).is_empty());
    assert!(statuses(&d.path().join("no")).is_empty());
}

#[test]
fn library_meeting_without_audio_keeps_its_text() {
    let d = tempdir().unwrap();
    let mut s = make(d.path(), Make { audio: false, kv: vec![("active", json!(null))], ..Default::default() });
    s.save_transcript("T", &json!([]));
    s.update([("state", json!("summarized"))]);
    assert_eq!(statuses(d.path()), ["summarized"]);
}

#[test]
fn library_bad_values_do_not_break_the_list() {
    let d = tempdir().unwrap();
    let s = make(
        d.path(),
        Make {
            kv: vec![
                ("active", json!(null)),
                ("state", json!("recorded")),
                ("title", json!(["x"])),
                ("marks", json!("x")),
                ("created", json!("x")),
            ],
            ..Default::default()
        },
    );
    put(&s.folder, MINUTES, "[]");
    let m = &meetings(d.path())[0];
    assert_eq!((m.title.as_str(), m.marks, m.has_minutes, m.minutes), ("", 0, false, None));
}

#[test]
fn library_find_accepts_only_folder_names() {
    let d = tempdir().unwrap();
    let s = make(d.path(), Make::default());
    let id = s.id();
    assert!(meetingai_core::library::find(d.path(), &id).is_some());
    for bad in ["..", "", ".", "../x", &s.folder.to_string_lossy(), &format!("../{id}"), &format!("{id}/")] {
        assert!(meetingai_core::library::find(d.path(), bad).is_none(), "{bad}");
    }
}

#[test]
fn the_player_reads_the_mic_without_echo_and_nothing_else_does() {
    let d = tempdir().unwrap();
    let s = make(d.path(), Make { audio: false, ..Default::default() });
    let mic = s.folder.join(format!("m_{TS}_mic.opus"));
    let clean = s.folder.join(format!("m_{TS}_mic_clean.opus"));
    // a copy without its track is nothing
    put(&s.folder, &format!("m_{TS}_mic_clean.opus"), &"C".repeat(700));
    assert!(!s.audio().any() && !s.playback().any());
    put(&s.folder, &format!("m_{TS}_mic.opus"), &"S".repeat(600));
    assert_eq!(Session::clean_mic(&mic), clean);
    assert_eq!((s.audio().mic.as_ref(), s.size()), (Some(&mic), 600));
    assert_eq!(s.playback().mic.as_ref(), Some(&clean));
    let t = meetingai_core::editing::tracks(&s);
    assert_eq!((t.len(), t[0].1.size), (1, 700));
    assert_eq!(meetingai_core::editing::read_chunk(&s, "mic", 0).unwrap().0, "C".repeat(700).as_bytes());
    // an empty copy does not hide the track
    put(&s.folder, &format!("m_{TS}_mic_clean.opus"), "C");
    assert_eq!(s.playback().mic.as_ref(), Some(&mic));
}
