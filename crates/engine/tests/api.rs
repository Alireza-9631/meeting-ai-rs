//! What the page may call: names, argument checks, the window's side
//! (file dialog, close), editing, and the Python app's device labels.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine::api::{Api, Host, Updates, COMMANDS};
use engine::devices::{mic_label, output_label, short_id};
use engine::{Engine, Phase};
use meetingai_core::config;
use serde_json::{json, Value};
use support::Demo;

#[derive(Default)]
struct Window {
    closed: AtomicBool,
    picks: AtomicUsize,
    /// What the dialog returns; None = cancelled.
    file: Mutex<Option<PathBuf>>,
    /// The name proposed for the Word file, and where it goes.
    word: Mutex<(String, Option<PathBuf>)>,
    /// If set, the dialog stays open until the test sends something.
    hold: Mutex<Option<Receiver<()>>>,
}

struct Shared(Arc<Window>);

impl Host for Shared {
    fn pick_audio(&self) -> Option<PathBuf> {
        self.0.picks.fetch_add(1, Ordering::SeqCst);
        // not under the lock: a second dialog must not wait for the first
        let hold = self.0.hold.lock().unwrap().take();
        if let Some(rx) = hold {
            let _ = rx.recv();
        }
        self.0.file.lock().unwrap().clone()
    }
    fn close(&self) {
        self.0.closed.store(true, Ordering::SeqCst);
    }
    fn pick_folder(&self, _start: &std::path::Path) -> Option<PathBuf> {
        None
    }
    fn save_word(&self, _: &Path, name: &str) -> Option<PathBuf> {
        let mut w = self.0.word.lock().unwrap();
        w.0 = name.into();
        w.1.clone()
    }
}

struct Rig {
    api: Arc<Api>,
    win: Arc<Window>,
    llm: Arc<AtomicBool>,
    dir: tempfile::TempDir,
}

fn rig(mode: &str) -> Rig {
    rig_with(mode, |a| a)
}

fn rig_with(mode: &str, more: impl FnOnce(Api) -> Api) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("run_mode".into(), json!(engine::MODES.iter().find(|m| m.0 == mode).unwrap().1));
    let demo = Demo::default();
    let llm = demo.llm_ready.clone();
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    let win = Arc::new(Window::default());
    let api = Arc::new(more(Api::new(e, Box::new(Shared(win.clone())), "9.9.9")));
    Rig { api, win, llm, dir }
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> Value {
        self.api.call(name, args.as_array().unwrap()).unwrap()
    }
    fn e(&self) -> &Engine {
        self.api.engine()
    }
    fn wait_idle(&self) {
        assert!(self.e().wait_idle(Duration::from_secs(20)), "still {:?}", self.e().phase());
    }
    fn wait_phase(&self, p: Phase) {
        let t = Instant::now();
        while self.e().phase() != p {
            assert!(t.elapsed() < Duration::from_secs(20), "never {p:?}, still {:?}", self.e().phase());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn record(&self, secs: f64) {
        assert_eq!(self.call("start", json!([])), json!(true));
        std::thread::sleep(Duration::from_secs_f64(secs));
        self.call("stop", json!([]));
    }
    fn only_meeting(&self) -> String {
        let list = self.call("meetings", json!([]));
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        list[0]["id"].as_str().unwrap().to_string()
    }
    fn events(&self) -> Vec<Value> {
        self.call("poll", json!([]))["events"].as_array().unwrap().clone()
    }
}

fn write_wav(path: &Path, secs: f32) {
    let pcm: Vec<f32> = (0..(16_000.0 * secs) as usize).map(|i| 0.3 * (i as f32 * 0.17).sin()).collect();
    let data: Vec<u8> = pcm.iter().flat_map(|x| ((x * 32767.0) as i16).to_le_bytes()).collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32.to_le_bytes(), [1, 0, 1, 0], 16_000u32.to_le_bytes(), 32_000u32.to_le_bytes(), [2, 0, 16, 0]] {
        b.extend_from_slice(&v);
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    std::fs::write(path, b).unwrap();
}

// ------------------------------------------------------------------ tests

#[test]
fn only_the_commands_can_be_called() {
    let r = rig("auto");
    for bad in ["", "emit", "close", "config", "_e", "state ", "STATE", "import", "__proto__"] {
        assert!(r.api.call(bad, &[]).is_err(), "{bad:?} was accepted");
    }
    assert_eq!(COMMANDS.len(), 46);
    // the commands that change nothing answer without error
    for ok in ["state", "poll", "meetings", "check_llm", "restart", "refresh_devices"] {
        assert!(r.api.call(ok, &[]).is_ok(), "{ok}");
    }
}

#[test]
fn the_state_has_the_version_and_the_model() {
    let r = rig("auto");
    let s = r.call("state", json!([]));
    assert_eq!(
        (&s["version"], &s["update"], &s["llm"], &s["phase"]),
        (&json!("9.9.9"), &Value::Null, &json!(true), &json!("idle"))
    );
    assert_eq!(s["speaker"], "Haut-parleurs   ·a1b2c3");
    assert_eq!(r.call("check_llm", json!([])), json!(true));
    r.llm.store(false, Ordering::SeqCst);
    assert_eq!(r.call("check_llm", json!([])), json!(false));
    assert_eq!(r.call("state", json!([]))["llm"], json!(false));
    // not installed: no updates
    assert_eq!(r.call("restart", json!([])), json!(false));
    assert!(!r.win.closed.load(Ordering::SeqCst));
}

#[derive(Default)]
struct FakeUpdates {
    ready: Mutex<Option<String>>,
    launcher_fails: AtomicBool,
    restarts: AtomicUsize,
}

struct SharedUpdates(Arc<FakeUpdates>);

impl Updates for SharedUpdates {
    fn ready(&self) -> Option<String> {
        self.0.ready.lock().unwrap().clone()
    }
    fn restart(&self) -> bool {
        self.0.restarts.fetch_add(1, Ordering::SeqCst);
        !self.0.launcher_fails.load(Ordering::SeqCst)
    }
}

#[test]
fn a_prepared_version_is_shown_and_restarts_only_when_idle() {
    let up = Arc::new(FakeUpdates::default());
    let r = rig_with("auto", |a| a.with_updates(Box::new(SharedUpdates(up.clone()))));
    assert_eq!(r.call("state", json!([]))["update"], Value::Null);
    assert_eq!(r.call("restart", json!([])), json!(false), "nothing prepared");
    assert_eq!(up.restarts.load(Ordering::SeqCst), 0);

    *up.ready.lock().unwrap() = Some("1.1.0".into());
    assert_eq!(r.call("state", json!([]))["update"], json!("1.1.0"));

    // never during a recording or a transcription
    assert_eq!(r.call("start", json!([])), json!(true));
    r.wait_phase(Phase::Recording);
    assert_eq!(r.call("restart", json!([])), json!(false));
    r.call("stop", json!([]));
    assert_ne!(r.e().phase(), Phase::Idle);
    assert_eq!(r.call("restart", json!([])), json!(false));
    r.wait_idle();
    assert_eq!(up.restarts.load(Ordering::SeqCst), 0);
    assert!(!r.win.closed.load(Ordering::SeqCst));

    // the launcher cannot be started: the app stays open
    up.launcher_fails.store(true, Ordering::SeqCst);
    assert_eq!(r.call("restart", json!([])), json!(false));
    assert!(!r.win.closed.load(Ordering::SeqCst));
    assert_eq!(r.call("start", json!([])), json!(true), "still working");
    r.call("cancel", json!([]));
    r.wait_idle();

    up.launcher_fails.store(false, Ordering::SeqCst);
    assert_eq!(r.call("restart", json!([])), json!(true));
    assert!(r.win.closed.load(Ordering::SeqCst));
    assert!(r.api.may_close(), "no question on the way out");
    assert_eq!(r.call("start", json!([])), json!(false), "the engine is closed");
}

#[test]
fn options_take_only_text() {
    let r = rig("auto");
    for bad in [
        json!([]),
        json!(["mode"]),
        json!(["mode", 1]),
        json!([1, "ask"]),
        json!(["mode", "vite"]),
        json!(["record_dir", "C:\\"]),
    ] {
        assert_eq!(r.call("set_option", bad.clone()), json!(false), "{bad}");
    }
    assert_eq!(r.call("set_option", json!(["mode", "manual"])), json!(true));
    assert_eq!(r.call("state", json!([]))["mode"], "manual");
    let (c, _) = config::load(&r.dir.path().join("config.json"));
    assert_eq!(c["run_mode"], "Manuel (étape par étape)");
}

#[test]
fn only_a_real_true_is_a_yes() {
    let r = rig("ask");
    r.record(0.6);
    r.wait_phase(Phase::Finishing);
    // wait for the question
    let t = Instant::now();
    while r.call("state", json!([]))["gate"].is_null() {
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    r.call("answer", json!(["yes"]));
    r.wait_idle();
    let id = r.only_meeting();
    assert_eq!(r.call("meeting", json!([id]))["status"], "recorded", "\"yes\" is not a yes");

    let r = rig("ask");
    r.record(0.6);
    let t = Instant::now();
    while r.call("state", json!([]))["gate"].is_null() {
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    r.call("answer", json!([true]));
    // the next question (minutes?) comes after the transcription
    let t = Instant::now();
    loop {
        let g = r.call("state", json!([]))["gate"].clone();
        if g.as_str().is_some_and(|q| q.starts_with('②')) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{g}");
        std::thread::sleep(Duration::from_millis(10));
    }
    r.call("answer", json!([false]));
    r.wait_idle();
    let id = r.only_meeting();
    assert_eq!(r.call("meeting", json!([id]))["status"], "transcribed");
}

#[test]
fn import_takes_the_path_from_the_dialog_only() {
    let r = rig("auto");
    // cancelled dialog: nothing
    assert_eq!(r.call("import_audio", json!(["C:\\Windows\\win.ini"])), json!(false));
    assert_eq!(r.win.picks.load(Ordering::SeqCst), 1);
    assert_eq!(r.call("meetings", json!([])), json!([]));
    // a file chosen in the dialog: imported and processed
    let f = r.dir.path().join("Point équipe.wav");
    write_wav(&f, 1.0);
    *r.win.file.lock().unwrap() = Some(f);
    assert_eq!(r.call("import_audio", json!([])), json!(true));
    r.wait_idle();
    let id = r.only_meeting();
    let m = r.call("meeting", json!([id]));
    assert_eq!((&m["status"], &m["title"]), (&json!("summarized"), &json!("Point équipe")));
}

#[test]
fn one_file_dialog_at_a_time() {
    let r = rig("auto");
    let (tx, rx): (Sender<()>, Receiver<()>) = channel();
    *r.win.hold.lock().unwrap() = Some(rx);
    let api = r.api.clone();
    let first = std::thread::spawn(move || api.call("import_audio", &[]).unwrap());
    let t = Instant::now();
    while r.win.picks.load(Ordering::SeqCst) == 0 {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    // the second click while the dialog is open opens nothing
    assert_eq!(r.call("import_audio", json!([])), json!(false));
    assert_eq!(r.win.picks.load(Ordering::SeqCst), 1);
    tx.send(()).unwrap();
    assert_eq!(first.join().unwrap(), json!(false));
    // closed: a new dialog may open
    assert_eq!(r.call("import_audio", json!([])), json!(false));
    assert_eq!(r.win.picks.load(Ordering::SeqCst), 2);
}

#[test]
fn closing_while_idle_closes_at_once() {
    let r = rig("auto");
    assert!(r.api.may_close());
    assert!(!r.events().iter().any(|e| e["name"] == "confirm_close"));
}

#[test]
fn closing_during_a_recording_asks_first() {
    let r = rig("auto");
    assert_eq!(r.call("start", json!([])), json!(true));
    r.wait_phase(Phase::Recording);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!r.api.may_close(), "closed without asking");
    let ev = r.events();
    assert!(ev.iter().any(|e| e["name"] == "confirm_close" && e["data"]["phase"] == "recording"), "{ev:?}");
    assert_eq!(r.e().phase(), Phase::Recording, "asking does not stop anything");
    assert!(!r.win.closed.load(Ordering::SeqCst));
    // the user agrees: the engine closes, the window closes, and the
    // window's own close request then goes through
    r.call("close_window", json!([]));
    assert!(r.win.closed.load(Ordering::SeqCst));
    assert_eq!(r.call("poll", json!([]))["levels"], json!({}), "the recording goes on");
    assert_eq!(r.call("start", json!([])), json!(false), "the engine is closed");
    assert!(r.api.may_close());
    // closing is not cancelling: the meeting is offered at the next start
    let id = r.only_meeting();
    let m = meetingai_core::library::find(&r.dir.path().join("rec"), &id).unwrap();
    assert_eq!(m.active().cloned(), Some(json!("rec")));
}

#[test]
fn meetings_are_read_and_edited_through_the_page() {
    let r = rig("auto");
    r.record(0.8);
    r.wait_idle();
    let id = r.only_meeting();
    let m = r.call("meeting", json!([id]));
    assert_eq!(m["status"], "summarized");
    assert!(m["summary"].as_str().unwrap().contains("20 000 €"), "{m}");
    let rev = m["rev"].as_str().unwrap().to_string();
    // rename, save the minutes, a stale revision refused
    assert_eq!(r.call("rename", json!([id, "Point budget"]))["title"], "Point budget");
    let saved = r.call("save_summary", json!([id, "## Nouveau", rev]));
    assert_eq!(saved["summary"], "## Nouveau\n", "{saved}");
    assert_eq!(r.call("save_summary", json!([id, "## Autre", rev])), json!("stale"));
    // a renamed speaker
    let rev = saved["rev"].as_str().unwrap();
    let v = r.call("rename_speaker", json!([id, "Autres", "Sophie", rev]));
    assert!(v["speakers"].as_array().unwrap().contains(&json!("Sophie")), "{v}");
    // the transcript, line by line
    let n = v["segments"].as_array().unwrap().len();
    let texts: Vec<String> = (0..n).map(|i| format!("Ligne {i}.")).collect();
    let v = r.call("save_transcript", json!([id, texts, v["rev"]]));
    assert_eq!(v["segments"][0]["text"], "Ligne 0.", "{v}");
    // bad arguments
    assert_eq!(r.call("save_transcript", json!([id, "pas une liste", v["rev"]])), json!("invalid"));
    assert_eq!(r.call("rename", json!([id])), json!("invalid"));
    assert_eq!(r.call("rename", json!(["inconnue", "x"])), json!("missing"));
    assert_eq!(r.call("rename", json!([])), json!("missing"));
    assert_eq!(r.call("meeting", json!(["inconnue"])), Value::Null);
    // the player gets audio in base64, never a path
    let a = r.call("audio", json!([id, "spk", 0]));
    assert!(a["size"].as_u64().unwrap() > 0 && !a["data"].as_str().unwrap().is_empty(), "{a}");
    for bad in
        [json!([id, "spk"]), json!([id, "../session.json", 0]), json!([id, "spk", "0"]), json!(["inconnue", "spk", 0])]
    {
        assert_eq!(r.call("audio", bad.clone()), Value::Null, "{bad}");
    }
}

#[test]
fn devices_are_listed_again_only_when_idle() {
    let r = rig("auto");
    r.events();
    r.call("refresh_devices", json!([]));
    assert!(r.events().iter().any(|e| e["name"] == "devices"));
    assert_eq!(r.call("start", json!([])), json!(true));
    r.wait_phase(Phase::Recording);
    r.events();
    r.call("refresh_devices", json!([]));
    assert!(!r.events().iter().any(|e| e["name"] == "devices"), "listed again during a recording");
    r.call("cancel", json!([]));
    r.wait_idle();
}

#[test]
fn resume_and_dismiss_need_a_meeting() {
    let r = rig("auto");
    for name in ["resume", "dismiss"] {
        assert_eq!(r.call(name, json!([])), json!(false));
        assert_eq!(r.call(name, json!([7])), json!(false));
        assert_eq!(r.call(name, json!(["inconnue"])), json!(false));
    }
}

#[test]
fn the_page_lists_and_ticks_the_actions() {
    let r = rig("manual");
    assert_eq!(r.call("actions", json!([])), json!([]));
    let root = r.api.engine().root();
    let mut s = meetingai_core::Session::create(&root, "m", "2026-12-01_10-00-00").unwrap();
    assert!(s.save_minutes("## Actions\n- Payer", false));
    s.release();
    let done = || r.call("actions", json!([]))[0]["actions"][0]["done"].clone();
    assert_eq!(done(), json!(false));
    assert_eq!(r.call("tick", json!([s.id(), "payer", true])), json!("ok"));
    assert_eq!(done(), json!(true));
    assert_eq!(r.call("tick", json!([s.id(), "autre", true])), json!("stale"));
    assert_eq!(r.call("tick", json!(["../m", "payer", true])), json!("missing"));
    // only a real yes or no
    assert_eq!(r.call("tick", json!([s.id(), "payer", "false"])), json!("invalid"));
    assert_eq!(done(), json!(true));
}

#[test]
fn the_page_searches_what_was_said() {
    let r = rig("auto");
    r.record(0.5);
    r.wait_idle();
    let found = r.call("search", json!(["PHRASE bonj"]));
    assert_eq!(found["words"], json!(["phrase", "bonj"]));
    assert_eq!(found["meetings"][0]["id"], json!(r.only_meeting()));
    assert_eq!(found["meetings"][0]["passages"][0]["text"][0], json!(["Bonj", true]));
    assert_eq!(r.call("search", json!([""])), json!({"words": [], "meetings": []}));
    assert_eq!(r.call("search", json!(["x".repeat(201)])), Value::Null);
    assert_eq!(r.call("search", json!([])), Value::Null);
}

#[test]
fn a_question_is_answered_with_the_times_of_its_lines() {
    let r = rig("auto");
    r.record(0.5);
    r.wait_idle();
    let id = r.only_meeting();
    let folder = r.dir.path().join("rec").join(&id);
    let read = |f: &str| std::fs::read(folder.join(f)).unwrap();
    let before = ["session.json", "transcript.json", "minutes.json"].map(read);
    let start = r.call("meeting", json!([id]))["segments"][0]["start"].clone();
    r.events();
    assert_eq!(r.call("question", json!([id, " Quel budget ? "])), json!(true));
    assert_eq!(r.call("question", json!([id, "Et après ?"])), json!(false), "one at a time");
    r.wait_idle();
    let ev = r.events();
    let replies: Vec<_> = ev.iter().filter(|e| e["name"] == "reply").collect();
    assert_eq!(replies.len(), 1);
    let d = &replies[0]["data"];
    assert_eq!((&d["id"], &d["question"], &d["truncated"]), (&json!(id), &json!("Quel budget ?"), &json!(false)));
    assert!(d["text"].as_str().unwrap().starts_with("Le budget est de **20 000 €** [1]"));
    assert_eq!(d["times"]["1"], start);
    assert!(d["times"].get("99").is_none());
    let at = |n: &str| ev.iter().rposition(|e| e["name"] == n).unwrap();
    assert!(at("reply") < at("phase"), "the page still waits when the answer comes");
    // the meeting is only read
    assert_eq!(["session.json", "transcript.json", "minutes.json"].map(read), before);
    for bad in [json!([id, "  "]), json!([id, "x".repeat(501)]), json!(["nope", "Quoi ?"]), json!([id]), json!([])] {
        assert_eq!(r.call("question", bad), json!(false));
        assert_eq!(r.e().phase(), Phase::Idle);
    }
}

#[test]
fn a_text_is_made_from_the_minutes_and_nothing_is_saved() {
    let r = rig("auto");
    r.record(0.5);
    r.wait_idle();
    let id = r.only_meeting();
    let folder = r.dir.path().join("rec").join(&id);
    let read = |f: &str| std::fs::read(folder.join(f)).unwrap();
    let before = ["session.json", "transcript.json", "minutes.json"].map(read);
    r.events();
    assert_eq!(r.call("compose", json!([id, "mail"])), json!(true));
    assert_eq!(r.call("compose", json!([id, "en"])), json!(false), "one at a time");
    r.wait_idle();
    let ev = r.events();
    let d = &ev.iter().find(|e| e["name"] == "reply").expect("a text")["data"];
    assert_eq!((&d["id"], &d["question"], &d["times"]), (&json!(id), &json!("E-mail de suivi"), &json!({})));
    assert!(!d["text"].as_str().unwrap().is_empty());
    assert_eq!(["session.json", "transcript.json", "minutes.json"].map(read), before);
    for bad in [json!([id, "fr"]), json!(["nope", "mail"]), json!([id]), json!([])] {
        assert_eq!(r.call("compose", bad), json!(false));
        assert_eq!(r.e().phase(), Phase::Idle);
    }
    // no minutes: refused, and the engine is free again
    std::fs::remove_file(folder.join("minutes.json")).unwrap();
    assert_eq!(r.call("compose", json!([id, "mail"])), json!(false));
    assert_eq!(r.e().phase(), Phase::Idle);
}

#[test]
fn notes_template_and_label_go_with_the_meeting() {
    let r = rig("auto");
    let own = json!([{"name": " Client ", "text": "Écris POUR LE CLIENT."}]);
    assert_eq!(r.call("save_settings", json!([{ "templates": own }]))["ok"], json!(true));
    let own = json!([{"name": "Client", "text": "Écris POUR LE CLIENT."}]);
    assert_eq!(r.call("settings", json!([]))["templates"], own);
    let t = |n: &str, x: &str| json!([{ "templates": [{"name": n, "text": x}] }]);
    let twice = json!([{ "templates": [own[0], {"name": "CLIENT", "text": "x"}] }]);
    let long = "x".repeat(8001);
    for bad in [t("", "x"), t("a", " "), t("Actions uniquement", "x"), t("a", &long), twice, json!([{"templates": 3}])]
    {
        assert_eq!(r.call("save_settings", bad)["ok"], json!(false));
    }
    assert_eq!(r.call("note", json!(["trop tôt"])), json!(false));
    assert_eq!(r.call("start", json!(["", "", "Inconnu", ""])), json!(false));
    assert_eq!(r.call("start", json!(["", "", "", "x".repeat(41)])), json!(false));
    assert_eq!(r.call("start", json!(["", "", "Client", " Projet  A "])), json!(true));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(r.call("note", json!(["Budget : 30\r\nZoé absente\u{0}"])), json!(true));
    assert_eq!(r.call("note", json!(["x".repeat(4001)])), json!(false));
    assert_eq!(r.call("state", json!([]))["notes"], "Budget : 30\nZoé absente");
    assert!(r.call("mark", json!([])).is_number());
    r.call("stop", json!([]));
    r.wait_idle();
    assert_eq!(r.call("state", json!([]))["notes"], "");
    let id = r.only_meeting();
    let m = r.call("meeting", json!([id]));
    assert_eq!(
        (&m["notes"], &m["template"], &m["label"]),
        (&json!("Budget : 30\nZoé absente"), &json!("Client"), &json!("Projet A"))
    );
    let text = || {
        let s = meetingai_core::Session::load(&r.dir.path().join("rec").join(&id)).unwrap();
        s.template().1.to_string()
    };
    assert_eq!(text(), "Écris POUR LE CLIENT.");
    // the template goes away: the meeting keeps it until another is chosen
    r.call("save_settings", json!([{ "templates": [] }]));
    let m = r.call("about", json!([id, "Paul", "", "n", "Client", ""]));
    assert_eq!((&m["notes"], &m["template"], &m["label"]), (&json!("n"), &json!("Client"), &json!("")));
    assert_eq!(text(), "Écris POUR LE CLIENT.");
    r.call("about", json!([id, "", ""]));
    assert_eq!(r.call("meeting", json!([id]))["notes"], "n", "absent: unchanged");
    assert_eq!(r.call("about", json!([id, "", "", "", "Inconnu"])), "invalid");
    r.call("about", json!([id, "", "", "", "", ""]));
    assert_eq!((text(), r.call("meeting", json!([id]))["template"].clone()), (String::new(), json!("")));
}

#[test]
fn a_question_to_every_meeting_or_one_label() {
    let r = rig("auto");
    assert_eq!(r.call("question_all", json!(["Quel budget ?"])), json!(true), "nothing there yet: said later");
    r.wait_idle();
    assert!(!r.events().iter().any(|e| e["name"] == "reply_all"));
    let mut ids = Vec::new();
    for (name, label) in [("a", "Projet A"), ("b", "")] {
        let mut s = meetingai_core::Session::create(&r.e().root(), name, "2026-12-01_10-00-00").unwrap();
        s.update([("label", json!(label))]);
        assert!(s.save_transcript("x", &json!([{"start": 7, "end": 8, "speaker": "Zoé", "text": "Le budget"}])));
        s.release();
        ids.push(s.id());
    }
    let ask = |label: &str| {
        r.events();
        assert_eq!(r.call("question_all", json!([" Quel budget ? ", label])), json!(true));
        r.wait_idle();
        r.events().into_iter().find(|e| e["name"] == "reply_all").map(|e| e["data"].clone())
    };
    let d = ask("").unwrap();
    assert_eq!((&d["question"], &d["read"], &d["of"]), (&json!("Quel budget ?"), &json!(2), &json!(2)));
    assert_eq!(d["cited"].as_object().unwrap().len(), 2);
    let d = ask("Projet A").unwrap();
    assert_eq!(d["cited"], json!({"1": {"id": ids[0], "line": 0, "start": 7.0}}));
    assert_eq!(d["of"], json!(1));
    assert!(ask("Rien").is_none());
    for bad in [json!([" "]), json!(["x".repeat(501)]), json!([])] {
        assert_eq!(r.call("question_all", bad), json!(false));
    }
}

#[test]
fn settings_changed_at_the_same_time_are_all_saved() {
    let r = rig("auto");
    for _ in 0..15 {
        std::thread::scope(|s| {
            for (k, v) in [("mode", "manual"), ("language", "en"), ("mode", "auto"), ("language", "fr")] {
                let api = &r.api;
                s.spawn(move || assert_eq!(api.call("set_option", &[json!(k), json!(v)]).unwrap(), json!(true)));
            }
        });
    }
    let bad: Vec<_> = r.events().into_iter().filter(|e| e["name"] == "toast").collect();
    assert!(bad.is_empty(), "{bad:?}");
    let saved = config::load(&r.dir.path().join("config.json")).0;
    assert_eq!(saved["run_mode"], r.e().settings()["run_mode"]);
    assert_eq!(saved["language"], r.e().settings()["language"]);
}

#[test]
fn a_question_can_be_cancelled() {
    let r = rig_slow(100);
    let id = r.only_meeting();
    r.events();
    assert_eq!(r.call("question", json!([id, "Quel budget ?"])), json!(true));
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    r.call("cancel", json!([]));
    r.wait_idle();
    assert!(t.elapsed() < Duration::from_secs(1));
    assert!(!r.events().iter().any(|e| e["name"] == "reply"));
    // nothing is due on the meeting
    let m = r.call("meeting", json!([id]));
    assert_eq!(m["status"], json!("transcribed"), "{m}");
    // and the next question is not cancelled too
    assert_eq!(r.call("question", json!([id, "Quel budget ?"])), json!(true));
    r.wait_idle();
    assert!(r.events().iter().any(|e| e["name"] == "reply"));
}

/// A transcribed meeting, and a model that writes a word every `ms`.
fn rig_slow(ms: u64) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    let mut m = meetingai_core::Session::create(&dir.path().join("rec"), "a", "2026-12-01_10-00-00").unwrap();
    m.save_transcript("Moi: oui", &json!([{"start": 0, "end": 1, "speaker": "Moi", "text": "oui"}]));
    m.update([("state", json!("transcribed")), ("active", Value::Null)]);
    drop(m);
    let demo = Demo { word_ms: ms, ..Demo::default() };
    let llm = demo.llm_ready.clone();
    let win = Arc::new(Window::default());
    let api = Api::new(Engine::new(Box::new(demo), s, None), Box::new(Shared(win.clone())), "9.9.9");
    Rig { api: Arc::new(api), win, llm, dir }
}

#[test]
fn a_word_file_goes_where_the_user_says() {
    let r = rig("auto");
    r.record(0.5);
    r.wait_idle();
    let id = r.only_meeting();
    let minutes = json!([{"type": "p", "lines": [[{"t": "text", "s": "Validé."}]]}]);
    let go = || r.call("export_word", json!([id, "Point: budget", "mardi", minutes]));
    assert_eq!(go(), Value::Null, "cancelled");
    assert_eq!(r.win.word.lock().unwrap().0, "Compte-rendu - Point- budget.docx");
    let out = r.dir.path().join("mon fichier v1.2");
    r.win.word.lock().unwrap().1 = Some(out);
    assert_eq!(go(), json!({"file": "mon fichier v1.2.docx"}));
    let file = r.dir.path().join("mon fichier v1.2.docx");
    assert!(std::fs::read(&file).unwrap().starts_with(b"PK"));
    // replaced, nothing left beside
    std::fs::write(&file, "old").unwrap();
    r.win.word.lock().unwrap().1 = Some(file.clone());
    assert_eq!(go(), json!({"file": "mon fichier v1.2.docx"}));
    assert!(std::fs::read(&file).unwrap().starts_with(b"PK"));
    // a place that cannot be written: said, and nothing left
    let taken = r.dir.path().join("pris.docx");
    std::fs::create_dir(&taken).unwrap();
    r.win.word.lock().unwrap().1 = Some(taken);
    assert_eq!(go(), json!("word"));
    assert!(!r.dir.path().join("pris.docx.tmp").exists());
    assert_eq!(r.call("export_word", json!(["inconnue", "t", "", []])), json!("missing"));
    assert_eq!(r.call("export_word", json!([id, "t"])), json!("invalid"));
}

#[test]
fn device_labels_are_the_python_apps() {
    let id = "{0.0.0.00000000}.{a1b2c3d4-e5f6-4711-8899-0011aabbccdd}";
    assert_eq!(short_id(id), "bbccdd");
    assert_eq!(short_id(" abc} "), "abc");
    assert_eq!(short_id("1234567"), "234567");
    assert_eq!(short_id("éàçèùô€"), "àçèùô€", "characters, not bytes");
    assert_eq!(output_label("Haut-parleurs (Realtek)", id), "Haut-parleurs (Realtek)   ·bbccdd");
    assert_eq!(mic_label("Micro", id, 1), "Micro   ·bbccdd (mono)");
    assert_eq!(mic_label("Micro", id, 2), "Micro   ·bbccdd (2ch)");
}

#[test]
fn participants_are_typed_before_or_after() {
    let r = rig("auto");
    let big = "x".repeat(1001);
    assert_eq!(r.call("start", json!([big, ""])), json!(false));
    assert_eq!(r.call("start", json!(["", big])), json!(false));
    assert_eq!(r.e().phase(), Phase::Idle);
    assert_eq!(r.call("start", json!([" Marc,  secrétaire \nJulie", "Lerian"])), json!(true));
    std::thread::sleep(Duration::from_millis(400));
    r.call("stop", json!([]));
    r.wait_idle();
    let id = r.only_meeting();
    let m = r.call("meeting", json!([id]));
    assert_eq!((&m["participants"], &m["words"]), (&json!("Marc, secrétaire ; Julie"), &json!("Lerian")));
    let m = r.call("about", json!([id, "Paul", ""]));
    assert_eq!((&m["participants"], &m["words"]), (&json!("Paul"), &json!("")));
    assert_eq!(r.call("about", json!([id, big, ""])), "invalid");
    assert_eq!(r.call("about", json!([id, "Paul"])), "invalid");
    assert_eq!(r.call("about", json!(["inconnue", "", ""])), "missing");
    assert_eq!(r.call("meeting", json!([id]))["participants"], "Paul", "a refused change changes nothing");
    assert_eq!(r.call("rewrite", json!([id])), json!(true));
    r.wait_idle();
    let text = r.call("meeting", json!([id]))["summary"].as_str().unwrap().to_string();
    assert!(text.starts_with("**Participants :** Paul\n"), "{text}");
    assert_eq!(r.call("rewrite", json!([])), json!(false));
}
