//! Deleting a meeting, and the audio of old ones: always to the Recycle
//! Bin, here a folder of the test.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use engine::api::{Api, Host};
use engine::Engine;
use meetingai_core::{config, Session};
use serde_json::{json, Value};
use support::Demo;

struct NoWindow;

impl Host for NoWindow {
    fn pick_audio(&self) -> Option<PathBuf> {
        None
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
}

fn rig(days: i64, bin: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("audio_days".into(), json!(days));
    let demo = Demo { bin: bin.then(|| dir.path().join("bin")), ..Demo::default() };
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    Rig { api: Api::new(e, Box::new(NoWindow), "9.9.9"), dir }
}

const DAY: f64 = 86_400.0;
/// "Now" of the clean-up in these tests.
const NOW: f64 = 1_000.0 * DAY;

impl Rig {
    fn delete(&self, id: &str) -> Value {
        self.api.call("delete_meeting", &[json!(id)]).unwrap()
    }
    fn files(&self, id: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.dir.path().join("rec").join(id))
            .map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect())
            .unwrap_or_default();
        v.retain(|n| n != "session.lock");
        v.sort();
        v
    }
    /// A meeting `days` old with both tracks, released. Returns its id.
    fn meeting(&self, name: &str, days: f64, state: &str, active: Value, text: bool) -> String {
        let mut s = Session::create(&self.dir.path().join("rec"), name, "2026-12-01_10-00-00").unwrap();
        for f in ["_speaker.opus", "_mic.opus", "_mic_clean.opus"] {
            std::fs::write(s.folder.join(format!("{name}{f}")), [1u8; 600]).unwrap();
        }
        if text {
            assert!(s.save_transcript("Moi: oui", &json!([{"start": 0, "end": 1, "speaker": "Moi", "text": "oui"}])));
        }
        assert!(s.update([("state", json!(state)), ("active", active), ("created", json!(NOW - days * DAY))]));
        s.release();
        s.id()
    }
}

#[test]
fn a_meeting_goes_whole_to_the_recycle_bin() {
    let r = rig(0, true);
    let (a, b) =
        (r.meeting("a", 1.0, "summarized", Value::Null, true), r.meeting("b", 1.0, "recorded", json!("asr"), false));
    let before = r.files(&a);
    assert_eq!(r.delete(&a), json!(true));
    assert!(!r.dir.path().join("rec").join(&a).exists());
    let bin = r.dir.path().join("bin").join(&a);
    assert!(before.iter().all(|f| bin.join(f).exists()), "it can be taken back");
    assert_eq!(r.delete(&a), json!("missing"));
    // someone is working on it
    let mut other = Session::load(&r.dir.path().join("rec").join(&b)).unwrap();
    assert!(other.claim());
    assert_eq!(r.delete(&b), json!("busy"));
    assert_eq!(r.files(&b).len(), 4);
    other.release();
    assert_eq!(r.delete(&b), json!(true), "an unfinished one too");
    // only the name of a meeting: never a path
    std::fs::write(r.dir.path().join("rec").join("note.txt"), "x").unwrap();
    for bad in ["", ".", "..", "../rec", "note.txt"] {
        assert_eq!(r.delete(bad), json!("missing"), "{bad}");
    }
    assert_eq!(r.api.call("delete_meeting", &[]).unwrap(), json!("missing"));
}

#[test]
fn what_windows_refuses_stays() {
    let r = rig(30, false);
    let a = r.meeting("a", 100.0, "summarized", Value::Null, true);
    assert_eq!(r.delete(&a), json!("trash"));
    assert_eq!(r.api.engine().clean_audio(NOW), 0);
    assert_eq!(r.files(&a).len(), 5);
    let mut s = Session::load(&r.dir.path().join("rec").join(&a)).unwrap();
    assert!(s.claim(), "not left locked");
}

#[test]
fn only_the_audio_of_old_finished_meetings_goes() {
    let r = rig(30, true);
    let old = r.meeting("old", 31.0, "summarized", Value::Null, true);
    let text = r.meeting("text", 400.0, "transcribed", Value::Null, true);
    let kept = [
        r.meeting("recent", 29.0, "summarized", Value::Null, true),
        r.meeting("untranscribed", 400.0, "recorded", Value::Null, false),
        r.meeting("interrupted", 400.0, "transcribed", json!("llm"), true),
        r.meeting("empty", 400.0, "summarized", Value::Null, false),
    ];
    let locked = r.meeting("locked", 400.0, "summarized", Value::Null, true);
    let mut other = Session::load(&r.dir.path().join("rec").join(&locked)).unwrap();
    assert!(other.claim());
    let before: Vec<_> = kept.iter().map(|k| r.files(k)).collect();
    assert_eq!(r.api.engine().clean_audio(NOW), 2);
    assert_eq!(r.files(&old), ["session.json", "transcript.json"]);
    assert_eq!(r.files(&text), ["session.json", "transcript.json"]);
    assert_eq!(kept.iter().map(|k| r.files(k)).collect::<Vec<_>>(), before);
    assert_eq!(r.files(&locked).len(), 5);
    assert_eq!(std::fs::read_dir(r.dir.path().join("bin")).unwrap().count(), 6, "it can be taken back");
    // still in the library, with its text and nothing to do
    let m = r.api.call("meeting", &[json!(old)]).unwrap();
    assert_eq!((&m["has_text"], &m["next_stage"], &m["tracks"]), (&json!(true), &Value::Null, &json!({})));
    assert!(m["status"] == "summarized" && !m["segments"].as_array().unwrap().is_empty());
    // said once; the second time there is nothing to do
    let poll = || r.api.call("poll", &[]).unwrap()["events"].to_string();
    assert!(poll().contains("Audio de 2 anciennes réunions mis à la Corbeille"));
    assert_eq!(r.api.engine().clean_audio(NOW), 0);
    assert!(!poll().contains("Corbeille"));
    assert!(r.api.engine().wait_idle(Duration::from_secs(1)));
}

#[test]
fn audio_is_kept_unless_asked() {
    // off, or a number the page does not offer (config.json edited by hand)
    for days in [0, -1, 1] {
        let r = rig(days, true);
        let a = r.meeting("a", 5000.0, "summarized", Value::Null, true);
        assert_eq!(r.api.engine().clean_audio(NOW), 0);
        assert_eq!(r.files(&a).len(), 5);
    }
}
