//! The real backends end to end, without a window or devices: a recorded
//! two-track meeting is resumed, transcribed by whisper.cpp in this process
//! and summarised by the `meetingai-llm` helper with the real model.
//!
//!   MEETINGAI_E2E_MEETING=<meeting folder with *_speaker / *_mic audio>
//!   MEETINGAI_E2E_MODELS=<folder with the three model files>
//!   MEETINGAI_E2E_APP=<folder with the built meetingai-llm>
//!   cargo test -r -p meetingai --test real -- --ignored --nocapture

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::models::{Models, VAD, WHISPER};
use engine::{Backends, Engine};
use meetingai::backends::Real;
use meetingai_core::{config, library};
use serde_json::json;

fn var(name: &str) -> PathBuf {
    std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")).into()
}

fn link(src: &Path, dest: &Path) {
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(src, dest).unwrap();
    #[cfg(windows)]
    std::fs::copy(src, dest).unwrap();
}

#[test]
#[ignore]
fn a_real_meeting_with_the_real_models() {
    let (meeting, models, app) = (var("MEETINGAI_E2E_MEETING"), var("MEETINGAI_E2E_MODELS"), var("MEETINGAI_E2E_APP"));
    let dir = tempfile::tempdir().unwrap();
    // the models where the app looks for them, in a temporary data folder
    std::env::set_var("MEETINGAI_DATA", dir.path().join("data"));
    let m = dir.path().join("data/models");
    for (f, sub) in [(&*WHISPER.name, "whisper"), (&*VAD.name, "whisper"), ("Qwen3.5-9B-Q4_K_M.gguf", "llm")] {
        link(&models.join(f), &m.join(sub).join(f));
    }
    // the meeting, recorded and waiting for its transcription
    let rec = dir.path().join("rec");
    let id = meeting.file_name().unwrap().to_string_lossy().to_string();
    let copy = rec.join(&id);
    std::fs::create_dir_all(&copy).unwrap();
    for e in std::fs::read_dir(&meeting).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.contains("_speaker.") || n.contains("_mic.") {
            std::fs::copy(e.path(), copy.join(&n)).unwrap();
        }
    }
    let ts = id.trim_start_matches("meeting_");
    let session = json!({"version": 1, "ts": ts, "created": 0, "state": "recorded", "active": "asr", "dismissed": false, "title": ""});
    std::fs::write(copy.join("session.json"), session.to_string()).unwrap();

    let back = Real::new(app, std::sync::Arc::new(Models::app("0.0.1")));
    assert!(back.llm_ready(&config::defaults()), "model or helper missing");
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(rec.to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("run_mode".into(), json!(engine::MODES[2].1)); // automatic
    let e = Engine::new(Box::new(back), s, Some(dir.path().join("config.json")));
    let t = Instant::now();
    assert!(e.resume(&id));
    let mut seen = Vec::new();
    while !e.wait_idle(Duration::from_secs(5)) {
        for ev in e.poll()["events"].as_array().unwrap() {
            if ev["name"] == "status" || ev["name"] == "toast" || ev["name"] == "stage" {
                eprintln!("[{:>6.1}s] {} {}", t.elapsed().as_secs_f64(), ev["name"], ev["data"]);
            }
            seen.push(ev.clone());
        }
        assert!(t.elapsed() < Duration::from_secs(3600), "still working after an hour");
    }
    seen.extend(e.poll()["events"].as_array().unwrap().iter().cloned());
    for ev in seen.iter().filter(|ev| ev["name"] == "toast") {
        eprintln!("toast: {}", ev["data"]);
    }
    let sess = library::find(&rec, &id).unwrap();
    let (text, _) = sess.transcript().expect("no transcript");
    let minutes = sess.minutes_text().expect("no minutes");
    eprintln!("done in {:.1}s\n--- transcript ---\n{text}\n--- minutes ---\n{minutes}", t.elapsed().as_secs_f64());
    assert_eq!((sess.state(), sess.active().cloned()), ("summarized", None));
    assert!(text.contains("Moi:") && text.contains("Autres:"), "both tracks transcribed");
    assert!(!minutes.trim().is_empty());
    assert!(!seen.iter().any(|ev| ev["name"] == "toast" && ev["data"]["kind"] == "err"), "an error was shown");
}
