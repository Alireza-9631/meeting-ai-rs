//! Voices known from one meeting to the next: learned by renaming someone
//! or by recording oneself, used at the next transcription, forgotten.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use engine::api::{Api, Host};
use engine::Engine;
use meetingai_core::config;
use serde_json::{json, Value};
use support::Demo;

struct Pick(PathBuf);

impl Host for Pick {
    fn pick_audio(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
    fn close(&self) {}
    fn pick_folder(&self, _: &Path) -> Option<PathBuf> {
        None
    }
    fn save_word(&self, _: &Path, _: &str) -> Option<PathBuf> {
        None
    }
}

struct Rig {
    api: Api,
    dir: tempfile::TempDir,
    has_mic: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn rig(remember: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("run_mode".into(), json!(engine::MODES.iter().find(|m| m.0 == "auto").unwrap().1));
    s.insert("name_me".into(), json!("Alireza"));
    s.insert("remember_voices".into(), json!(remember));
    let demo = Demo::default();
    demo.voices.store(true, Ordering::SeqCst);
    let has_mic = demo.has_mic.clone();
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    let wav = dir.path().join("Appel.wav");
    let mut w = audio::OpusWriter::create(&wav.with_extension("opus"), 64_000).unwrap();
    w.write(&(0..40 * 16_000).map(|i| 0.3 * (i as f32 * 0.17).sin()).collect::<Vec<_>>()).unwrap();
    w.finish().unwrap();
    std::fs::create_dir(dir.path().join("tmp")).unwrap();
    let api = Api::new(e, Box::new(Pick(wav.with_extension("opus"))), "9.9.9")
        .with_trial(Duration::from_millis(400), &dir.path().join("tmp"));
    Rig { api, dir, has_mic }
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> Value {
        self.api.call(name, args.as_array().unwrap()).unwrap()
    }
    /// Imports the call (two people) and returns the new meeting.
    fn import(&self) -> Value {
        let ids = |r: &Self| -> Vec<Value> {
            r.call("meetings", json!([])).as_array().unwrap().iter().map(|m| m["id"].clone()).collect()
        };
        let before = ids(self);
        assert_eq!(self.call("import_audio", json!([])), json!(true));
        assert!(self.api.engine().wait_idle(Duration::from_secs(20)));
        let new: Vec<Value> = ids(self).into_iter().filter(|i| !before.contains(i)).collect();
        assert_eq!(new.len(), 1);
        self.call("meeting", json!([new[0]]))
    }
    fn rename(&self, m: &Value, old: &str, new: &str, remember: bool) -> Value {
        // the revision may have changed since `m`
        let now = self.call("meeting", json!([m["id"]]));
        let r = self.call("rename_speaker", json!([m["id"], old, new, now["rev"], remember]));
        assert!(r.is_object(), "{r}");
        r
    }
    fn known(&self) -> Vec<String> {
        let v = self.call("voices", json!([]));
        v.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
    }
    fn learn_me(&self) -> Value {
        assert_eq!(self.call("learn_me", json!([])), json!(true));
        let t = Instant::now();
        loop {
            let ev = self.call("poll", json!([]))["events"].as_array().unwrap().clone();
            if let Some(e) = ev.iter().find(|e| e["name"] == "me_done") {
                assert!(self.api.engine().wait_idle(Duration::from_secs(5)));
                return e["data"].clone();
            }
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn someone_renamed_is_recognised_in_the_next_meeting() {
    let r = rig(true);
    let a = r.import();
    assert_eq!(a["speakers"], json!(["Intervenant 1", "Intervenant 2"]));
    assert_eq!(a["voices"], json!(["Intervenant 1", "Intervenant 2"]), "both can be remembered");
    let a = r.rename(&a, "Intervenant 1", "  Nicolas ", true);
    assert_eq!(
        (&a["speakers"], &a["voices"]),
        (&json!(["Nicolas", "Intervenant 2"]), &json!(["Intervenant 2", "Nicolas"]))
    );
    assert_eq!(r.call("voices", json!([])), json!([{"name": "Nicolas", "me": false, "recordings": 1}]));
    let b = r.import();
    assert_eq!(b["speakers"], json!(["Nicolas", "Intervenant 1"]));
    // not remembered when not wanted
    r.rename(&b, "Intervenant 1", "Marc", false);
    assert_eq!(r.known(), ["Nicolas"]);
    // forgotten
    assert_eq!(r.call("forget_voice", json!(["Nicolas", false])), json!(true));
    assert_eq!(r.call("forget_voice", json!(["Nicolas", false])), json!(false));
    assert_eq!(r.import()["speakers"], json!(["Intervenant 1", "Intervenant 2"]));
}

/// The old meeting, transcribed again: the people named since have their
/// name, the corrected text is kept aside, and nothing is added.
#[test]
fn a_finished_meeting_is_transcribed_again() {
    let r = rig(true);
    let a = r.import();
    r.rename(&a, "Intervenant 1", "Nicolas", true);
    r.rename(&a, "Intervenant 2", "Marc", false);
    let folder = r.dir.path().join("rec").join(a["id"].as_str().unwrap());
    let copies = || {
        let names = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        names.filter(|n| n.contains("edited")).count()
    };
    assert_eq!(copies(), 0);
    assert_eq!(r.call("transcribe_again", json!([a["id"]])), json!(true));
    assert_eq!(r.call("transcribe_again", json!([a["id"]])), json!(false), "already at work");
    assert!(r.api.engine().wait_idle(Duration::from_secs(20)));
    let b = r.call("meeting", json!([a["id"]]));
    assert_eq!(b["speakers"], json!(["Nicolas", "Intervenant 1"]));
    assert_eq!((&b["status"], b["has_text"].as_bool()), (&json!("summarized"), Some(true)));
    assert_eq!(copies(), 1, "the names given by hand");
    assert_eq!(r.call("meetings", json!([])).as_array().unwrap().len(), 1);
    // without its audio: refused, the text stays
    for f in std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()) {
        if f.extension().is_some_and(|x| x == "opus") {
            std::fs::remove_file(f).unwrap();
        }
    }
    assert_eq!(r.call("transcribe_again", json!([a["id"]])), json!(false));
    assert_eq!(r.call("meeting", json!([a["id"]]))["speakers"], b["speakers"]);
    assert_eq!(r.api.engine().phase(), engine::Phase::Idle);
    assert_eq!(r.call("transcribe_again", json!([])), json!(false));
}

#[test]
fn a_name_corrected_is_not_learned_twice() {
    let r = rig(true);
    let a = r.import();
    r.rename(&a, "Intervenant 1", "Nicolas", true);
    r.rename(&a, "Nicolas", "Paul", true);
    assert_eq!(r.known(), ["Paul"]);
    r.rename(&a, "Paul", "Paule", false);
    assert!(r.known().is_empty(), "no longer Paul's voice, and Paule's not wanted");
    // a name that says nothing is not a person
    r.rename(&a, "Intervenant 2", "Intervenant 7", true);
    r.rename(&a, "Intervenant 7", "Autres", true);
    assert!(r.known().is_empty());
    r.rename(&a, "Autres", "Zoé", true);
    assert_eq!(r.known(), ["Zoé"], "the voice followed the names");
}

#[test]
fn turned_off_nothing_is_kept_or_recognised() {
    let r = rig(false);
    let a = r.import();
    assert_eq!(a["voices"], json!([]));
    r.rename(&a, "Intervenant 1", "Nicolas", true);
    assert!(r.known().is_empty());
    assert!(!r.dir.path().join("voices.json").exists());
    let kept = r.dir.path().join("rec").join(a["id"].as_str().unwrap()).join("voices.json");
    assert!(!kept.exists(), "no fingerprint in the meeting either");
    assert_eq!(r.call("learn_me", json!([])), json!(false));
    assert_eq!(r.import()["speakers"], json!(["Intervenant 1", "Intervenant 2"]));
}

#[test]
fn the_user_records_their_own_voice() {
    let r = rig(true);
    assert_eq!(r.learn_me(), json!({"ok": true}));
    assert_eq!(r.call("voices", json!([])), json!([{"name": "Alireza", "me": true, "recordings": 1}]));
    assert_eq!(r.learn_me(), json!({"ok": true}));
    assert_eq!(r.call("voices", json!([]))[0]["recordings"], json!(1), "replaced, not added");
    // the recording is gone, and is no meeting
    assert_eq!(std::fs::read_dir(r.dir.path().join("tmp")).unwrap().count(), 0);
    assert_eq!(r.call("meetings", json!([])), json!([]));
    assert_eq!(r.call("forget_voice", json!(["Alireza", true])), json!(true));
    assert!(r.known().is_empty());
    // without a microphone: says why
    r.has_mic.store(false, Ordering::SeqCst);
    let d = r.learn_me();
    assert!(d["ok"] == false && d["error"].as_str().unwrap().contains("Aucun micro"), "{d}");
}
