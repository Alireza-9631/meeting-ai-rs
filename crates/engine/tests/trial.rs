//! The device test of the first-launch assistant: a few seconds recorded
//! and transcribed in a temporary folder, then deleted; nothing in the
//! library.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use engine::api::{Api, Host};
use engine::{Engine, Phase};
use meetingai_core::config;
use serde_json::{json, Value};
use support::Demo;

struct NoWindow;

impl Host for NoWindow {
    fn pick_audio(&self) -> Option<PathBuf> {
        None
    }
    fn close(&self) {}
    fn pick_folder(&self, _start: &Path) -> Option<PathBuf> {
        None
    }
    fn save_word(&self, _: &Path, _: &str) -> Option<PathBuf> {
        None
    }
}

struct Rig {
    api: Api,
    dir: tempfile::TempDir,
    demo_mic: std::sync::Arc<std::sync::atomic::AtomicBool>,
    deaf: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn rig(length_ms: u64) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("name_me".into(), json!("Alireza"));
    let demo = Demo::default();
    let (demo_mic, deaf) = (demo.has_mic.clone(), demo.deaf.clone());
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    std::fs::create_dir(dir.path().join("tmp")).unwrap();
    let api =
        Api::new(e, Box::new(NoWindow), "9.9.9").with_trial(Duration::from_millis(length_ms), &dir.path().join("tmp"));
    Rig { api, dir, demo_mic, deaf }
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> Value {
        self.api.call(name, args.as_array().unwrap()).unwrap()
    }
    fn wait_event(&self, name: &str) -> Vec<Value> {
        let t = Instant::now();
        let mut seen = Vec::new();
        loop {
            let ev = self.call("poll", json!([]))["events"].as_array().unwrap().clone();
            let done = ev.iter().any(|e| e["name"] == name);
            seen.extend(ev);
            if done {
                return seen;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "no {name} in {seen:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// Nothing left: no meeting, no trial folder.
    fn assert_nothing_left(&self) {
        let rec = self.dir.path().join("rec");
        let meetings = std::fs::read_dir(&rec).map(|d| d.count()).unwrap_or(0);
        assert_eq!(meetings, 0, "a meeting in the library");
        let left: Vec<_> = std::fs::read_dir(self.dir.path().join("tmp")).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(self.call("meetings", json!([])).as_array().map(Vec::len), Some(0));
    }
}

fn done_of(events: &[Value]) -> Value {
    events.iter().find(|e| e["name"] == "trial_done").unwrap()["data"].clone()
}

fn wait_idle(r: &Rig) {
    let t = Instant::now();
    while r.api.engine().phase() != Phase::Idle {
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_trial_records_and_transcribes_both_tracks_then_cleans_up() {
    let r = rig(600);
    assert_eq!(r.call("trial", json!([])), json!(true));
    assert_eq!(r.api.engine().phase(), Phase::Busy);
    assert_eq!(r.call("start", json!([])), json!(false), "no recording meanwhile");
    let ev = r.wait_event("trial_done");
    // the levels while it records: the demo tones are 0.3 (PC) and 0.2 (mic)
    let levels: Vec<&Value> = ev.iter().filter(|e| e["name"] == "trial_level").map(|e| &e["data"]).collect();
    assert!(levels.len() >= 3, "{levels:?}");
    assert!(levels.iter().any(|l| l["others"].as_f64().unwrap() > 0.25), "{levels:?}");
    assert!(levels.iter().any(|l| l["me"].as_f64().unwrap() > 0.15), "{levels:?}");
    let d = done_of(&ev);
    assert_eq!(d["ok"], json!(true), "{d}");
    let (o, m) = (d["levels"]["others"].as_f64().unwrap(), d["levels"]["me"].as_f64().unwrap());
    assert!((0.25..0.35).contains(&o) && (0.15..0.25).contains(&m), "{d}");
    // each track has its own words (the PC sound is transcribed first)
    assert_eq!(d["text"], json!({"others": "Bonjour, ceci est la phrase 1.", "me": "Bonjour, ceci est la phrase 2."}));
    wait_idle(&r);
    r.assert_nothing_left();
    // and again
    assert_eq!(r.call("trial", json!([])), json!(true));
    assert_eq!(done_of(&r.wait_event("trial_done"))["ok"], json!(true));
}

#[test]
fn without_a_mic_the_trial_has_the_pc_sound_only() {
    let r = rig(300);
    r.demo_mic.store(false, Ordering::SeqCst);
    assert_eq!(r.call("trial", json!([])), json!(true));
    let ev = r.wait_event("trial_done");
    assert!(ev.iter().filter(|e| e["name"] == "trial_level").all(|e| e["data"]["me"].is_null()));
    let d = done_of(&ev);
    assert_eq!((&d["ok"], &d["levels"]["me"], &d["text"]["me"]), (&json!(true), &Value::Null, &Value::Null), "{d}");
    assert!(!d["text"]["others"].as_str().unwrap().is_empty());
    wait_idle(&r);
    r.assert_nothing_left();
}

#[test]
fn no_words_heard_is_an_answer_not_an_error() {
    let r = rig(300);
    r.deaf.store(true, Ordering::SeqCst);
    assert_eq!(r.call("trial", json!([])), json!(true));
    let d = done_of(&r.wait_event("trial_done"));
    assert_eq!((&d["ok"], &d["text"]), (&json!(true), &json!({"others": "", "me": ""})), "{d}");
    assert!(d["levels"]["others"].as_f64().unwrap() > 0.25, "the levels are still there: {d}");
    wait_idle(&r);
    r.assert_nothing_left();
}

#[test]
fn the_trial_can_be_cancelled() {
    let r = rig(20_000);
    assert_eq!(r.call("trial", json!([])), json!(true));
    std::thread::sleep(Duration::from_millis(300));
    r.call("cancel", json!([]));
    let t = Instant::now();
    let d = done_of(&r.wait_event("trial_done"));
    assert!(t.elapsed() < Duration::from_secs(3), "stopped at once");
    assert_eq!(d, json!({"ok": false, "cancelled": true}));
    wait_idle(&r);
    r.assert_nothing_left();
    // the next one is not stopped by the old cancel
    let r = Rig { api: r.api.with_trial(Duration::from_millis(300), &r.dir.path().join("tmp")), ..r };
    assert_eq!(r.call("trial", json!([])), json!(true));
    assert_eq!(done_of(&r.wait_event("trial_done"))["ok"], json!(true));
}

#[test]
fn no_trial_while_recording_or_with_wrong_devices() {
    let r = rig(300);
    assert_eq!(r.call("start", json!([])), json!(true));
    let t = Instant::now();
    while r.api.engine().phase() != Phase::Recording {
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(r.call("trial", json!([])), json!(false));
    assert_eq!(r.api.engine().phase(), Phase::Recording, "the recording goes on");
    r.call("stop", json!([]));
    assert!(r.api.engine().wait_idle(Duration::from_secs(20)));
    // the same headset for both: refused as for a recording
    r.call("set_option", json!(["speaker", "Casque   ·d4e5f6"]));
    r.call("set_option", json!(["mic", "Casque   ·1a1b1c (mono)"]));
    r.call("poll", json!([]));
    assert_eq!(r.call("trial", json!([])), json!(false));
    assert!(r.call("poll", json!([]))["events"].as_array().unwrap().iter().any(|e| e["name"] == "device_refused"));
    assert_eq!(r.api.engine().phase(), Phase::Idle);
}
