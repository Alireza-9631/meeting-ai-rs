//! What the page may call: names, argument checks, the window's side
//! (file dialog, close), editing, and the Python app's device labels.

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine::api::{Api, Host, Updates, COMMANDS};
use engine::desk::Press;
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
    calendar: Mutex<Option<PathBuf>>,
    folder: Mutex<Option<PathBuf>>,
    /// What was opened outside the app.
    opened: Mutex<Vec<String>>,
    /// The PDF chosen, and whether printing works.
    pdf: Mutex<(String, Option<PathBuf>, bool)>,
    /// If set, the dialog stays open until the test sends something.
    hold: Mutex<Option<Receiver<()>>>,
}

struct Shared(Arc<Window>);

impl Host for Shared {
    fn open(&self, target: &str) -> bool {
        self.0.opened.lock().unwrap().push(target.into());
        true
    }
    fn pick_calendar(&self) -> Option<PathBuf> {
        self.0.calendar.lock().unwrap().clone()
    }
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
        self.0.folder.lock().unwrap().clone()
    }
    fn save_pdf(&self, start: &Path, name: &str) -> Option<PathBuf> {
        assert!(start.is_dir(), "Windows would open another folder");
        let mut w = self.0.pdf.lock().unwrap();
        w.0 = name.into();
        w.1.clone()
    }
    fn print(&self, to: &Path) -> anyhow::Result<()> {
        std::fs::write(to, "%PDF")?;
        anyhow::ensure!(self.0.pdf.lock().unwrap().2, "printer on fire");
        Ok(())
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
    assert_eq!(COMMANDS.len(), 52);
    // the commands that change nothing answer without error
    for ok in ["state", "poll", "meetings", "check_llm", "restart", "refresh_devices"] {
        assert!(r.api.call(ok, &[]).is_ok(), "{ok}");
    }
}

#[test]
fn the_licence_and_the_source_of_this_version_can_be_opened() {
    let r = rig("auto");
    for what in ["licence", "notices", "source", "commercial"] {
        assert_eq!(r.call("open", json!([what])), json!(true), "{what}");
    }
    let repo = "https://github.com/Alireza-9631/meeting-ai-rs";
    let want = [
        "LICENSE.txt".to_string(),
        "THIRD-PARTY-NOTICES.txt".into(),
        format!("{repo}/tree/v9.9.9"),
        format!("{repo}/blob/main/LICENSE-COMMERCIAL.md"),
    ];
    assert_eq!(*r.win.opened.lock().unwrap(), want);
    // the page never chooses the file or the address
    for bad in [json!(["C:\\Windows\\notepad.exe"]), json!(["https://example.com"]), json!(["LICENSE.txt"]), json!([])]
    {
        assert_eq!(r.call("open", bad), json!(false));
    }
    assert_eq!(r.win.opened.lock().unwrap().len(), 4);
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

/// The notices shown, as (title, text, meeting, offer).
fn notices(r: &Rig) -> Arc<Mutex<Vec<engine::desk::Notice>>> {
    let all = Arc::new(Mutex::new(Vec::new()));
    let a = all.clone();
    r.e().on_notice(move |n| a.lock().unwrap().push(n));
    all
}

fn titles(n: &Mutex<Vec<engine::desk::Notice>>) -> Vec<String> {
    n.lock().unwrap().iter().map(|n| n.title.clone()).collect()
}

#[test]
fn shortcuts_record_mark_and_finish_and_say_so() {
    let r = rig("auto");
    let n = notices(&r);
    r.e().press(Press::Mark);
    assert_eq!(titles(&n), ["Moment non marqué"]);
    r.e().press(Press::Record);
    assert_eq!(r.e().phase(), Phase::Recording);
    // pressed twice: the recording goes on
    r.e().press(Press::Record);
    assert_eq!(r.e().phase(), Phase::Recording, "a double press does not end it");
    r.events();
    r.e().press(Press::Mark);
    let marks: Vec<Value> = r.events().into_iter().filter(|e| e["name"] == "marks").collect();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0]["data"]["count"], 1, "the page counts a mark made by a shortcut");
    r.e().press(Press::Pause);
    assert!(r.e().paused());
    r.e().press(Press::Pause);
    assert!(!r.e().paused());
    std::thread::sleep(Duration::from_millis(3300));
    r.e().press(Press::Record);
    r.e().press(Press::Record);
    r.wait_idle();
    let t = titles(&n);
    assert_eq!(
        t[1..],
        ["Enregistrement commencé", "Moment marqué", "Enregistrement terminé", "Le compte-rendu est prêt"],
        "{t:?}"
    );
    let last = n.lock().unwrap().last().unwrap().clone();
    assert_eq!(last.meeting, Some(r.only_meeting()), "a click opens the meeting");
}

#[test]
fn a_question_waiting_is_a_notice_and_notifications_can_be_off() {
    let r = rig("ask");
    let n = notices(&r);
    r.record(0.4);
    r.wait_phase(Phase::Finishing);
    let t = Instant::now();
    while titles(&n).is_empty() {
        assert!(t.elapsed() < Duration::from_secs(10), "no notice");
        std::thread::sleep(Duration::from_millis(10));
    }
    {
        let n = n.lock().unwrap();
        assert_eq!(n[0].title, "Meeting AI attend votre réponse");
        assert_eq!(n[0].text, "Enregistrement terminé. Passer à la transcription ?");
    }
    r.call("answer", json!([false]));
    r.wait_idle();
    n.lock().unwrap().clear();
    assert_eq!(r.call("save_settings", json!([{"notifications": false}])), json!({"ok": true}));
    r.record(0.4);
    std::thread::sleep(Duration::from_millis(800));
    r.call("answer", json!([false]));
    r.wait_idle();
    assert!(titles(&n).is_empty(), "{:?}", titles(&n));
    // a shortcut always says what it did
    r.e().press(Press::Mark);
    assert_eq!(titles(&n), ["Moment non marqué"]);
}

#[test]
fn the_settings_show_the_shortcuts_in_place() {
    let r = rig("ask");
    assert_eq!(r.call("settings", json!([]))["shortcut_keys"], json!(["Ctrl+Alt+R", "Ctrl+Alt+M"]));
    r.e().set_shortcuts([Some("Ctrl+Alt+R"), None]);
    assert_eq!(r.call("settings", json!([]))["shortcut_keys"], json!(["Ctrl+Alt+R", null]));
}

#[test]
fn a_shortcut_that_cannot_record_says_so_once() {
    let r = rig("auto");
    let n = notices(&r);
    std::fs::write(r.dir.path().join("rec"), "a file where the folder should be").unwrap();
    r.e().press(Press::Record);
    r.wait_idle();
    assert_eq!(titles(&n), ["L'enregistrement n'a pas commencé"]);
}

#[test]
fn a_call_without_a_recording_is_offered() {
    let r = rig("ask");
    let n = notices(&r);
    let zoom = ["Zoom.exe".to_string()];
    let look = |s: u64| r.e().mic_users(Duration::from_secs(s), &zoom);
    // before the first-launch assistant has chosen a microphone: nothing
    let mic = r.e().state()["mic"].as_str().unwrap().to_string();
    assert!(!mic.is_empty(), "the demo has a microphone");
    look(0);
    look(10);
    assert_eq!(titles(&n), ["Zoom utilise votre micro"]);
    assert!(n.lock().unwrap()[0].offer);
    look(20);
    assert_eq!(titles(&n).len(), 1);
    // not wanted
    assert_eq!(r.call("save_settings", json!([{"call_reminder": false}])), json!({"ok": true}));
    look(500);
    look(510);
    assert_eq!(titles(&n).len(), 1);
}

#[test]
fn no_offer_before_a_microphone_is_chosen() {
    let e = Engine::new(Box::new(Demo::default()), config::defaults(), None);
    let n = Arc::new(Mutex::new(0));
    let c = n.clone();
    e.on_notice(move |_| *c.lock().unwrap() += 1);
    for s in [0, 10, 20] {
        e.mic_users(Duration::from_secs(s), &["Zoom.exe".into()]);
    }
    assert_eq!(*n.lock().unwrap(), 0);
}

/// Minutes written slowly: there is time to do something else meanwhile.
fn slow_rig(mode: &str) -> Rig {
    let r = rig(mode);
    let dir = tempfile::tempdir().unwrap();
    let s = {
        let mut s = r.e().settings();
        s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
        s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
        s
    };
    let demo = Demo { word_ms: 40, ..Demo::default() };
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    let api = Arc::new(Api::new(e, Box::new(Shared(r.win.clone())), "9.9.9"));
    Rig { api, win: r.win, llm: r.llm, dir }
}

fn until(what: &str, ok: impl Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The ids of the meetings with minutes, and of all of them.
fn done(r: &Rig) -> (usize, usize) {
    let l = r.call("meetings", json!([]));
    let l = l.as_array().unwrap();
    (l.iter().filter(|m| m["status"] == "summarized").count(), l.len())
}

#[test]
fn a_new_recording_goes_first_and_the_last_meeting_goes_on_after_it() {
    let r = slow_rig("auto");
    r.record(0.4);
    until("minutes being written", || r.events().iter().any(|e| e["name"] == "minutes_text"));
    let first = r.only_meeting();
    let t = Instant::now();
    assert_eq!(r.call("start", json!([])), json!(true), "recording while the last one is at work");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert_eq!(r.e().phase(), Phase::Recording);
    let events = r.events();
    let phases: Vec<&str> =
        events.iter().filter(|e| e["name"] == "phase").map(|e| e["data"]["phase"].as_str().unwrap()).collect();
    assert_eq!(phases, ["starting", "recording"], "never idle in between: {events:?}");
    let says = |t: &str| events.iter().any(|e| e["name"] == "toast" && e["data"]["msg"].as_str().unwrap().contains(t));
    assert!(says("sera traitée après") && !says("Annulé"), "{events:?}");
    // a crash now would lose nothing: it is offered again
    let s = meetingai_core::library::find(&r.e().root(), &first).unwrap();
    assert_eq!(s.active(), Some(&json!("llm")));
    std::thread::sleep(Duration::from_millis(400));
    r.call("stop", json!([]));
    until("both meetings have their minutes", || done(&r) == (2, 2));
    r.wait_idle();
}

#[test]
fn a_question_left_without_an_answer_is_offered_again_not_done() {
    let r = slow_rig("ask");
    r.record(0.4);
    until("the question", || !r.call("state", json!([]))["gate"].is_null());
    let first = r.only_meeting();
    assert_eq!(r.call("start", json!([])), json!(true));
    r.call("cancel", json!([]));
    r.wait_idle();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.e().phase(), Phase::Idle, "nothing starts without the user's yes");
    let l = r.call("meetings", json!([]));
    let m = l.as_array().unwrap().iter().find(|m| m["id"] == json!(first)).unwrap().clone();
    assert_eq!(m["status"], "interrupted", "{m}");
}

#[test]
fn transcribing_again_goes_on_from_the_transcription() {
    let r = slow_rig("auto");
    r.record(0.4);
    until("done once", || done(&r) == (1, 1));
    r.wait_idle();
    let id = r.only_meeting();
    // stopped at the very start of the work: still the transcription
    r.events();
    assert_eq!(r.call("transcribe_again", json!([id])), json!(true));
    assert_eq!(r.call("start", json!([])), json!(true));
    r.events();
    r.call("cancel", json!([]));
    until("transcribed again", || r.events().iter().any(|e| e["name"] == "transcript" && e["data"]["id"] == json!(id)));
    r.wait_idle();
}

#[test]
fn a_file_being_imported_is_not_lost_to_a_recording() {
    let r = slow_rig("auto");
    let wav = r.dir.path().join("reunion.wav");
    write_wav(&wav, 30.0);
    *r.win.file.lock().unwrap() = Some(wav);
    assert_eq!(r.call("import_audio", json!([])), json!(true));
    assert_eq!(r.call("start", json!([])), json!(true));
    assert_eq!(done(&r).0, 0, "the recording waits for the copy, not for the minutes");
    std::thread::sleep(Duration::from_millis(400));
    r.call("stop", json!([]));
    until("both have their minutes", || done(&r) == (2, 2));
}

#[test]
fn closing_while_a_meeting_waits_keeps_it() {
    let r = slow_rig("auto");
    r.record(0.4);
    until("minutes being written", || r.events().iter().any(|e| e["name"] == "minutes_text"));
    let first = r.only_meeting();
    assert_eq!(r.call("start", json!([])), json!(true));
    r.e().close();
    let s = meetingai_core::library::find(&r.e().root(), &first).unwrap();
    assert_eq!(s.active(), Some(&json!("llm")));
}

/// A calendar with meetings given as (title, minutes from now, length).
fn ics(path: &Path, events: &[(&str, i64, i64)]) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let at = |m: i64| chrono::DateTime::from_timestamp(now + m * 60, 0).unwrap().format("%Y%m%dT%H%M%SZ").to_string();
    let mut t = String::from("BEGIN:VCALENDAR\r\n");
    for (title, start, len) in events {
        let (s, e) = (at(*start), at(start + len));
        t += &format!(
            "BEGIN:VEVENT\r\nUID:{title}\r\nSUMMARY:{title}\r\nDTSTART:{s}\r\nDTEND:{e}\r\n\
             ATTENDEE;CN=Marc Dubois:mailto:m@x.fr\r\nATTENDEE;CN=Zoé:mailto:z@x.fr\r\nEND:VEVENT\r\n"
        );
    }
    std::fs::write(path, t + "END:VCALENDAR\r\n").unwrap();
}

#[test]
fn the_calendar_gives_the_title_and_the_people() {
    let r = rig("ask");
    assert_eq!(r.call("calendar", json!([]))["file"], Value::Null);
    assert_eq!(r.call("calendar", json!(["pick"])), Value::Null, "cancelled");
    let f = r.dir.path().join("agenda.ics");
    std::fs::write(&f, "pas un agenda").unwrap();
    *r.win.calendar.lock().unwrap() = Some(f.clone());
    assert_eq!(r.call("calendar", json!(["pick"])), json!("invalid"));
    assert_eq!(r.call("calendar", json!([]))["file"], Value::Null, "a wrong file is not kept");
    let long = "T".repeat(300);
    ics(&f, &[("Budget", -20, 60), (&long, 24 * 60, 30), ("Loin", 30 * 24 * 60, 30), ("Finie", -300, 30)]);
    let c = r.call("calendar", json!(["pick"]));
    assert_eq!(c["file"], "agenda.ics");
    let ev = c["events"].as_array().unwrap();
    assert_eq!(ev.len(), 2, "{c}");
    assert_eq!((&ev[0]["title"], &ev[0]["now"]), (&json!("Budget"), &json!(true)));
    assert_eq!(ev[0]["people"], "Marc Dubois ; Zoé");
    assert_eq!(ev[1]["now"], false);
    // what the page proposes, the start accepts
    let title = ev[1]["title"].as_str().unwrap();
    assert_eq!(title.chars().count(), 120);
    assert_eq!(r.call("start", json!(["", "", "", "", title])), json!(true));
    std::thread::sleep(Duration::from_millis(400));
    r.call("cancel", json!([]));
    r.wait_idle();
    assert_eq!(r.call("meetings", json!([]))[0]["title"], title);
    // moved or deleted since
    std::fs::remove_file(&f).unwrap();
    let c = r.call("calendar", json!([]));
    assert_eq!((&c["file"], &c["readable"]), (&json!("agenda.ics"), &json!(false)));
    assert_eq!(r.call("calendar", json!(["forget"]))["file"], Value::Null);
}

#[test]
fn a_shortcut_takes_the_meeting_of_the_calendar() {
    let r = rig("manual");
    let f = r.dir.path().join("agenda.ics");
    ics(&f, &[("Budget", -20, 60)]);
    *r.win.calendar.lock().unwrap() = Some(f.clone());
    r.call("calendar", json!(["pick"]));
    let n = notices(&r);
    r.e().press(Press::Record);
    assert_eq!(n.lock().unwrap()[0].text, "« Budget ». Prévenez les participants.");
    std::thread::sleep(Duration::from_millis(400));
    r.call("cancel", json!([]));
    r.wait_idle();
    let id = r.only_meeting();
    let m = r.call("meeting", json!([id]));
    assert_eq!((&m["title"], &m["participants"]), (&json!("Budget"), &json!("Marc Dubois ; Zoé")));
    // two at once: the user chooses, nothing is guessed
    ics(&f, &[("Budget", -20, 60), ("Autre", -10, 60)]);
    r.e().press(Press::Record);
    std::thread::sleep(Duration::from_millis(400));
    r.call("cancel", json!([]));
    r.wait_idle();
    let titles: Vec<Value> =
        r.call("meetings", json!([])).as_array().unwrap().iter().map(|m| m["title"].clone()).collect();
    assert!(titles.contains(&json!("")), "{titles:?}");
}

/// A finished meeting of `secs` seconds, written directly.
fn finished(r: &Rig, name: &str, label: &str, secs: f64, minutes: &str) -> String {
    let mut s = meetingai_core::Session::create(&r.e().root(), name, &format!("2026-12-0{name}_10-00-00")).unwrap();
    s.update([("label", json!(label))]);
    let segs = json!([{"start": 0, "end": 5, "speaker": "Zoé", "text": "Le budget"},
                      {"start": secs - 5.0, "end": secs, "speaker": "Marc", "text": "La date"}]);
    assert!(s.save_transcript("x", &segs));
    if !minutes.is_empty() {
        assert!(s.save_minutes(minutes, false));
        s.update([("state", json!("done"))]);
    }
    s.release();
    s.id()
}

#[test]
fn the_next_meeting_is_prepared_from_its_folder() {
    let r = rig("auto");
    let old = finished(&r, "1", "Projet A", 60.0, "## Actions\n- Appeler Marc\n- Payer Zoé");
    finished(&r, "2", "Autre", 60.0, "## Actions\n- Autre chose");
    let last = finished(
        &r,
        "3",
        "Projet A",
        60.0,
        "## Actions\n| Tâche | Qui | Quand |\n| - | - | - |\n| Écrire | Julie | lundi |",
    );
    let key = r.call("actions", json!([]))[2]["actions"][1]["key"].clone();
    assert_eq!(r.call("tick", json!([old, key, true])), "ok");
    r.events();
    assert_eq!(r.call("prepare", json!(["Projet A"])), json!(true));
    r.wait_idle();
    let d = r.events().into_iter().find(|e| e["name"] == "reply_all").unwrap()["data"].clone();
    let text = d["text"].as_str().unwrap();
    assert!(text.ends_with("### Tâches encore ouvertes\n- Écrire (Julie, lundi) [2]\n- Appeler Marc [1]\n"), "{text}");
    assert_eq!((&d["prepared"], &d["read"], &d["label"]), (&json!(true), &json!(2), &json!("Projet A")));
    assert_eq!((&d["cited"]["1"]["id"], &d["cited"]["2"]["id"]), (&json!(old), &json!(last)));
    for bad in [json!([""]), json!([])] {
        assert_eq!(r.call("prepare", bad), json!(false));
    }
    assert_eq!(r.call("prepare", json!(["Vide"])), json!(true));
    r.wait_idle();
    assert!(!r.events().iter().any(|e| e["name"] == "reply_all"));
}

#[test]
fn chapters_come_with_long_minutes_or_when_asked() {
    let r = rig("auto");
    let (short, long) = (finished(&r, "1", "", 590.0, ""), finished(&r, "2", "", 700.0, ""));
    let of = |id: &str| r.call("meeting", json!([id]))["chapters"].clone();
    let both = |t: f64| json!([[0.0, "Budget de l'année"], [t, "Date du lancement"]]);
    for id in [&short, &long] {
        assert_eq!(of(id), json!([]));
        assert_eq!(r.call("rewrite", json!([id])), json!(true));
        r.wait_idle();
        assert!(r.call("meeting", json!([id]))["summary"].as_str().unwrap().contains("20 000"));
    }
    assert_eq!((of(&short), of(&long)), (json!([]), both(695.0)));
    r.events();
    assert_eq!(r.call("chapters", json!([short])), json!(true));
    r.wait_idle();
    assert_eq!(of(&short), both(585.0));
    assert!(r.events().iter().any(|e| e["name"] == "chapters" && e["data"]["id"] == json!(short)));
    assert_eq!(r.call("chapters", json!(["inconnue"])), json!(false));
    assert_eq!(r.call("chapters", json!([])), json!(false));
    // open elsewhere: nothing is written, and the app is free again
    let mut s = meetingai_core::Session::load(&r.e().root().join(&short)).unwrap();
    assert!(s.claim());
    assert_eq!(r.call("chapters", json!([short])), json!(false));
    s.release();
    r.wait_idle();
}

#[test]
fn a_backup_is_made_and_brought_back_from_the_page() {
    let r = rig("auto");
    let id = finished(&r, "1", "", 60.0, "un");
    assert_eq!(r.call("backup", json!([])), json!({"dir": null}));
    assert_eq!(r.call("backup", json!(["now"])), json!(false), "no folder yet");
    assert_eq!(r.call("backup", json!(["pick"])), Value::Null, "cancelled");
    *r.win.folder.lock().unwrap() = Some(r.e().root());
    assert_eq!(r.call("backup", json!(["pick"])), "inside");
    let drive = r.dir.path().join("drive");
    std::fs::create_dir(&drive).unwrap();
    *r.win.folder.lock().unwrap() = Some(drive.clone());
    let s = r.call("backup", json!(["pick"]));
    assert_eq!((&s["reachable"], &s["last"]), (&json!(true), &Value::Null));
    assert_eq!(s["same_disk"], json!(cfg!(windows)));
    let done = |what: &str| {
        r.events();
        assert_eq!(r.call("backup", json!([what])), json!(true));
        r.wait_idle();
        r.events().into_iter().find(|e| e["name"] == "backup").map(|e| e["data"].clone())
    };
    let d = done("now").unwrap();
    assert_eq!((&d["back"], &d["report"]["copied"]), (&json!(false), &json!(1)));
    assert!(r.call("backup", json!([]))["last"].is_string());
    assert!(drive.join("Sauvegarde Meeting AI/Réglages/config.json").is_file());
    std::fs::remove_dir_all(r.e().root().join(&id)).unwrap();
    let d = done("restore").unwrap();
    assert_eq!((&d["back"], &d["report"]["copied"]), (&json!(true), &json!(1)));
    assert_eq!(r.call("meeting", json!([id]))["summary"], "un");
    std::fs::remove_dir_all(&drive).unwrap();
    assert_eq!(r.call("backup", json!([]))["reachable"], json!(false));
    assert!(done("now").is_none(), "unplugged: said, not done");
    assert_eq!(r.call("backup", json!(["x"])), "invalid");
}

#[test]
fn a_pdf_goes_where_the_user_says() {
    let r = rig("auto");
    let id = finished(&r, "1", "", 60.0, "un");
    let to = r.dir.path().join("x");
    let set = |p: Option<PathBuf>, works: bool| *r.win.pdf.lock().unwrap() = (String::new(), p, works);
    assert_eq!(r.call("export_pdf", json!([id, "A/B"])), Value::Null, "cancelled");
    assert_eq!(r.win.pdf.lock().unwrap().0, "Compte-rendu - A-B.pdf");
    set(Some(to.clone()), true);
    assert_eq!(r.call("export_pdf", json!([id, "T"])), json!({"file": "x.pdf"}));
    let pdf = r.dir.path().join("x.pdf");
    std::fs::write(&pdf, "old").unwrap();
    set(Some(to), false);
    assert_eq!(r.call("export_pdf", json!([id, "T"])), "pdf");
    assert_eq!(std::fs::read(&pdf).unwrap(), b"old", "a failure leaves the old one");
    assert!(!r.dir.path().join("x.pdf.tmp").exists());
    assert_eq!(r.call("export_pdf", json!(["inconnue", "T"])), "missing");
    assert_eq!(r.call("export_pdf", json!([id])), "invalid");
}

#[test]
fn speaking_time_is_added_up() {
    let r = rig("auto");
    let mut s = meetingai_core::Session::create(&r.e().root(), "a", "2026-12-01_10-00-00").unwrap();
    let seg = |a: f64, b: f64, who: &str| json!({"start": a, "end": b, "speaker": who, "text": "x"});
    s.save_transcript("x", &json!([seg(0.0, 2.0, "Zoé"), seg(2.0, 9.0, "Marc"), seg(9.0, 12.0, "Zoé")]));
    s.release();
    assert_eq!(r.call("meeting", json!([s.id()]))["speaking"], json!([["Marc", 7.0], ["Zoé", 5.0]]));
}
