//! The Settings page's commands: settings saved into the Python app's
//! `config.json`, checked and refused while busy; folders from the dialog
//! only; the models' state, download (resume, cancel), delete.

mod support;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine::api::{Api, Host, Updates};
use engine::models::Models;
use engine::{Engine, Phase};
use meetingai_core::config;
use serde_json::{json, Value};
use support::{entry, list, Demo};

// ------------------------------------------------------------------ window

#[derive(Default)]
struct Window {
    /// Opens with Windows (None: not an installed app), and may be changed.
    boot: Mutex<Option<bool>>,
    boot_refused: AtomicBool,
    /// What the folder dialog answers; None = cancelled.
    folder: Mutex<Option<PathBuf>>,
    /// Where the dialog was opened.
    opened_at: Mutex<Option<PathBuf>>,
    picks: AtomicUsize,
    /// What the dialog for models answers.
    models: Mutex<Vec<PathBuf>>,
    closed: AtomicBool,
}

struct Shared(Arc<Window>);

impl Host for Shared {
    fn opens_with_windows(&self) -> Option<bool> {
        *self.0.boot.lock().unwrap()
    }
    fn open_with_windows(&self, on: bool) -> bool {
        let ok = !self.0.boot_refused.load(Ordering::SeqCst);
        if ok {
            *self.0.boot.lock().unwrap() = Some(on);
        }
        ok
    }
    fn pick_audio(&self) -> Option<PathBuf> {
        None
    }
    fn close(&self) {
        self.0.closed.store(true, Ordering::SeqCst);
    }
    fn pick_folder(&self, start: &Path) -> Option<PathBuf> {
        self.0.picks.fetch_add(1, Ordering::SeqCst);
        *self.0.opened_at.lock().unwrap() = Some(start.to_path_buf());
        self.0.folder.lock().unwrap().clone()
    }
    fn save_word(&self, _: &Path, _: &str) -> Option<PathBuf> {
        None
    }
    fn pick_models(&self) -> Vec<PathBuf> {
        self.0.models.lock().unwrap().clone()
    }
}

// ------------------------------------------------------------------ server

fn data(n: usize, seed: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + seed) % 251) as u8).collect()
}

/// A local server for the model files. While `hold` is set it sends half of
/// a file and then waits.
/// The requests: file name and where the range started.
type Requests = Arc<Mutex<Vec<(String, Option<u64>)>>>;

struct Server {
    base: String,
    hold: Arc<AtomicBool>,
    ranges: Requests,
}

fn serve(files: HashMap<String, Vec<u8>>) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let hold = Arc::new(AtomicBool::new(false));
    let ranges: Requests = Arc::default();
    let (h2, r2) = (hold.clone(), ranges.clone());
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let (files, hold, ranges) = (files.clone(), h2.clone(), r2.clone());
            std::thread::spawn(move || {
                let mut rd = BufReader::new(c.try_clone().unwrap());
                let mut first = String::new();
                let _ = rd.read_line(&mut first);
                let name = first.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                let mut from = None;
                loop {
                    let mut line = String::new();
                    if rd.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = v.trim().trim_end_matches('-').parse::<u64>().ok();
                    }
                }
                ranges.lock().unwrap().push((name.clone(), from));
                let Some(body) = files.get(&name) else {
                    let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    return;
                };
                let (status, part) = match from {
                    Some(f) => ("206 Partial Content", &body[f as usize..]),
                    None => ("200 OK", &body[..]),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", part.len());
                let _ = c.write_all(head.as_bytes());
                let half = part.len() / 2;
                let _ = c.write_all(&part[..half]);
                let _ = c.flush();
                let t = Instant::now();
                while hold.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = c.write_all(&part[half..]);
            });
        }
    });
    Server { base, hold, ranges }
}

// --------------------------------------------------------------------- rig

struct Rig {
    api: Arc<Api>,
    win: Arc<Window>,
    srv: Server,
    models: Arc<Models>,
    /// Where the models of each task go.
    whisper: PathBuf,
    llm: PathBuf,
    dir: tempfile::TempDir,
}

/// `bad_llm`: the summary model's checksum is wrong (a damaged download).
struct Ready;

impl Updates for Ready {
    fn ready(&self) -> Option<String> {
        Some("1.1.0".into())
    }
    fn restart(&self) -> bool {
        true
    }
}

fn rig_with(bad_llm: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (w, v, q, w2) = (data(300_000, 1), data(20_000, 2), data(500_000, 3), data(400_000, 4));
    let srv = serve(HashMap::from([
        ("w.bin".to_string(), w.clone()),
        ("v.bin".to_string(), v.clone()),
        ("w2.bin".to_string(), w2.clone()),
        ("q.gguf".to_string(), q.clone()),
    ]));
    let at = |n: &str| format!("{}/{n}", srv.base);
    let v = ("v.bin", v, at("v.bin"), true);
    let json = list(
        5,
        &[
            entry("asr", "w", 2000, &[("w.bin", w, at("w.bin"), true), v.clone()]),
            entry("asr", "w2", 5000, &[("w2.bin", w2, at("w2.bin"), true), v]),
            entry("llm", "q", 6500, &[("q.gguf", q, at("q.gguf"), !bad_llm)]),
        ],
    );
    let (whisper, llm) = (dir.path().join("models/whisper"), dir.path().join("models/llm"));
    let models = Arc::new(Models::with_list(&json, "9.9.9", whisper.clone(), llm.clone(), true).unwrap());
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("run_mode".into(), json!("Manuel (étape par étape)"));
    let demo = Demo { models: Some(models.clone()), ..Default::default() };
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    let win = Arc::new(Window::default());
    let api = Arc::new(
        Api::new(e, Box::new(Shared(win.clone())), "9.9.9").with_models(models.clone()).with_updates(Box::new(Ready)),
    );
    Rig { api, win, srv, models, whisper, llm, dir }
}

fn rig() -> Rig {
    rig_with(false)
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> Value {
        self.api.call(name, args.as_array().unwrap()).unwrap()
    }
    fn saved(&self) -> serde_json::Map<String, Value> {
        config::load(&self.dir.path().join("config.json")).0
    }
    fn model(&self, key: &str) -> Value {
        let all = self.call("models", json!([]));
        let task = all.as_array().unwrap().iter().find(|m| m["key"] == key).cloned().unwrap();
        task["models"].as_array().unwrap().iter().find(|m| m["id"] == task["active"]).cloned().unwrap()
    }
    /// Events until `name` comes; all of them.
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
    fn wait_downloading(&self, key: &str) {
        let t = Instant::now();
        // all that the server sends while it holds: half of the first file
        let half = if key == "asr" { 150_000 } else { 250_000 };
        while self.model(key)["have"].as_u64().unwrap() < half {
            assert!(t.elapsed() < Duration::from_secs(10), "the download never started");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn start_recording(&self) {
        assert_eq!(self.call("start", json!([])), json!(true));
        let t = Instant::now();
        while self.api.engine().phase() != Phase::Recording {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop_recording(&self) {
        self.call("stop", json!([]));
        assert!(self.api.engine().wait_idle(Duration::from_secs(20)));
    }
}

fn done_of(events: &[Value]) -> Value {
    events.iter().find(|e| e["name"] == "model_done").unwrap()["data"].clone()
}

// ------------------------------------------------------------ settings

#[test]
fn the_settings_shown_are_the_saved_ones() {
    let r = rig();
    let s = r.call("settings", json!([]));
    assert_eq!((&s["name_me"], &s["name_others"]), (&json!("Moi"), &json!("Autres")));
    assert!(s["prompt"].as_str().unwrap().starts_with("Analyse ce dialogue"));
    assert_eq!(s["presets"].as_array().unwrap().len(), config::PROMPT_PRESETS.len());
    assert_eq!(s["presets"][1]["name"], config::PROMPT_PRESETS[1].0);
    assert_eq!(s["record_dir"], json!(r.dir.path().join("rec").to_string_lossy()));
    assert_eq!((&s["autostop_min"], &s["warn_same_device"]), (&json!(0), &json!(true)));
    assert_eq!(s["transcribe_ahead"], true);
    assert_eq!(s["audio_days"], 0, "audio is kept unless asked");
    assert_eq!(s["separate_voices"], true);
    assert_eq!(
        (&s["shortcuts"], &s["keep_in_tray"]),
        (&json!(true), &json!(false)),
        "closing the window closes the app"
    );
    assert_eq!(s["limits"], json!({"name": 40, "prompt": 8000, "words": 2000, "autostop": 720}));
}

#[test]
fn saved_settings_go_into_the_python_apps_file() {
    let r = rig();
    let ok = r.call(
        "save_settings",
        json!([{
            "name_me": "  Alireza ", "name_others": "Équipe", "prompt": "Résume en 5 lignes.",
            "autostop_min": 90, "warn_same_device": false, "transcribe_ahead": false, "language": "en", "mode": "auto",
            "separate_voices": false,
            "remember_voices": false,
            "notifications": false, "call_reminder": false, "shortcuts": false, "keep_in_tray": true,
            "audio_days": 90,
        }]),
    );
    assert_eq!(ok, json!({"ok": true}));
    let c = r.saved();
    assert_eq!((c["name_me"].as_str(), c["name_others"].as_str()), (Some("Alireza"), Some("Équipe")));
    assert_eq!(c["prompt"], "Résume en 5 lignes.");
    assert_eq!((c["autostop_min"].clone(), c["warn_same_device"].clone()), (json!(90), json!(false)));
    assert_eq!(c["transcribe_ahead"], false);
    assert_eq!(c["separate_voices"], false);
    assert_eq!(c["remember_voices"], false);
    let tray = |k: &str| c[k].clone();
    assert_eq!(["notifications", "call_reminder", "shortcuts", "keep_in_tray"].map(tray), [false, false, false, true]);
    assert_eq!(c["audio_days"], 90);
    assert_eq!(c["language"], "en");
    assert_eq!(c["run_mode"], "Chaîne automatique", "the Python app's text");
    // the engine uses them at once
    let st = r.call("state", json!([]));
    assert_eq!((&st["language"], &st["mode"]), (&json!("en"), &json!("auto")));
    assert_eq!(r.call("settings", json!([]))["name_me"], "Alireza");
    // a part is enough; the rest stays
    assert_eq!(r.call("save_settings", json!([{"autostop_min": 0}])), json!({"ok": true}));
    assert_eq!(r.saved()["name_others"], "Équipe");
}

#[test]
fn wrong_settings_are_refused_whole() {
    let r = rig();
    let long = "x".repeat(41);
    let huge = "y".repeat(8001);
    for (bad, key) in [
        (json!({"name_me": ""}), "name_me"),
        (json!({"name_me": "   "}), "name_me"),
        (json!({"name_me": long}), "name_me"),
        (json!({"name_me": "Moi\nmême"}), "name_me"),
        (json!({"name_me": 3}), "name_me"),
        (json!({"name_others": "moi"}), "name_others"),
        (json!({"name_me": "Équipe", "name_others": "équipe"}), "name_others"),
        (json!({"words": "é".repeat(2001)}), "words"),
        (json!({"words": 3}), "words"),
        (json!({"prompt": " "}), "prompt"),
        (json!({"prompt": huge}), "prompt"),
        (json!({"autostop_min": -1}), "autostop_min"),
        (json!({"audio_days": 1}), "audio_days"),
        (json!({"audio_days": "90"}), "audio_days"),
        (json!({"autostop_min": 721}), "autostop_min"),
        (json!({"autostop_min": 1.5}), "autostop_min"),
        (json!({"autostop_min": "10"}), "autostop_min"),
        (json!({"warn_same_device": "non"}), "warn_same_device"),
        (json!({"transcribe_ahead": 1}), "transcribe_ahead"),
        (json!({"separate_voices": "oui"}), "separate_voices"),
        (json!({"remember_voices": 1}), "remember_voices"),
        (json!({"keep_in_tray": "non"}), "keep_in_tray"),
        (json!({"language": "xx"}), "language"),
        (json!({"mode": "Chaîne automatique"}), "mode"),
        (json!({"record_dir": "C:\\"}), "record_dir"),
        (json!({"ollama_url": "http://x"}), "ollama_url"),
    ] {
        // a good value next to it is not saved either
        let mut m = bad.as_object().unwrap().clone();
        if !m.contains_key("language") {
            m.insert("language".into(), json!("de"));
        }
        let got = r.call("save_settings", json!([m]));
        assert_eq!(got, json!({"ok": false, "error": key}), "{bad}");
    }
    for not_a_map in [json!([]), json!(["name_me"]), json!([["name_me", "x"]])] {
        assert_eq!(r.call("save_settings", not_a_map)["error"], "invalid");
    }
    assert!(!r.dir.path().join("config.json").exists(), "nothing written");
    assert_eq!(r.call("state", json!([]))["language"], "fr");
    // exactly at the limits is fine
    let max = "z".repeat(8000);
    assert_eq!(
        r.call("save_settings", json!([{"name_me": "n".repeat(40), "autostop_min": 720, "prompt": max}])),
        json!({"ok": true})
    );
}

#[test]
fn settings_wait_for_the_end_of_a_recording() {
    let r = rig();
    r.start_recording();
    assert_eq!(r.call("save_settings", json!([{"name_me": "Alireza"}])), json!({"ok": false, "error": "busy"}));
    r.win.folder.lock().unwrap().replace(r.dir.path().to_path_buf());
    assert_eq!(r.call("pick_folder", json!(["record_dir"])), Value::Null);
    assert_eq!(r.win.picks.load(Ordering::SeqCst), 0, "no dialog while recording");
    r.stop_recording();
    assert_eq!(r.saved()["name_me"], "Moi");
    assert_eq!(r.call("save_settings", json!([{"name_me": "Alireza"}])), json!({"ok": true}));
}

#[test]
fn folders_come_from_the_dialog_only() {
    let r = rig();
    let chosen = r.dir.path().join("Mes réunions");
    std::fs::create_dir(&chosen).unwrap();
    for bad in [json!([]), json!(["prompt"]), json!(["C:\\Windows"]), json!([1])] {
        assert_eq!(r.call("pick_folder", bad.clone()), Value::Null, "{bad}");
    }
    assert_eq!(r.win.picks.load(Ordering::SeqCst), 0);
    // cancelled: nothing changes
    assert_eq!(r.call("pick_folder", json!(["record_dir"])), Value::Null);
    assert_eq!(r.win.opened_at.lock().unwrap().clone(), Some(r.dir.path().join("rec")), "opened at the current one");
    // a folder that is not there, or relative, is refused
    for p in [r.dir.path().join("absent"), PathBuf::from("relatif")] {
        r.win.folder.lock().unwrap().replace(p);
        assert_eq!(r.call("pick_folder", json!(["output_dir"])), Value::Null);
    }
    r.win.folder.lock().unwrap().replace(chosen.clone());
    assert_eq!(r.call("pick_folder", json!(["record_dir"])), json!(chosen.to_string_lossy()));
    assert_eq!(r.saved()["record_dir"], json!(chosen.to_string_lossy()));
    assert_eq!(r.api.engine().root(), chosen, "new meetings go there");
    assert_eq!(r.call("settings", json!([]))["record_dir"], json!(chosen.to_string_lossy()));
    assert_eq!(r.call("pick_folder", json!(["output_dir"])), json!(chosen.to_string_lossy()));
    assert_eq!(r.saved()["output_dir"], json!(chosen.to_string_lossy()));
}

// -------------------------------------------------------------- models

#[test]
fn models_are_shown_downloaded_and_deleted() {
    let r = rig();
    let asr = r.model("asr");
    let shown = ["present", "total", "have", "downloading"].map(|k| asr[k].clone());
    assert_eq!(shown, [json!(false), json!(320_000), json!(0), json!(false)]);
    assert_eq!(r.call("check_llm", json!([])), json!(false));
    assert_eq!(r.call("download_model", json!(["asr"])), json!(true));
    let ev = r.wait_event("model_done");
    assert_eq!(done_of(&ev), json!({"key": "asr", "id": "w", "ok": true, "chosen": true}));
    // progress over the two files, up to the whole set
    let prog: Vec<u64> =
        ev.iter().filter(|e| e["name"] == "model_progress").map(|e| e["data"]["done"].as_u64().unwrap()).collect();
    assert_eq!(prog.last(), Some(&320_000), "{prog:?}");
    assert!(prog.windows(2).all(|w| w[0] <= w[1]), "{prog:?}");
    assert!(ev.iter().any(|e| e["name"] == "model_progress" && e["data"]["total"] == 320_000));
    assert_eq!(r.model("asr")["present"], json!(true));
    for (f, size) in [("w.bin", 300_000), ("v.bin", 20_000)] {
        assert_eq!(std::fs::read(r.whisper.join(f)).unwrap().len(), size);
    }
    assert_eq!(r.call("download_model", json!(["asr"])), json!("present"));
    // the summary model: the page hears that it is ready
    assert_eq!(r.call("download_model", json!(["llm"])), json!(true));
    let ev = r.wait_event("model_done");
    assert!(ev.iter().any(|e| e["name"] == "llm" && e["data"]["ok"] == json!(true)), "{ev:?}");
    assert_eq!(r.call("check_llm", json!([])), json!(true));
    // deleted: gone, and the page hears it
    assert_eq!(r.call("delete_model", json!(["llm"])), json!(true));
    assert!(!r.llm.join("q.gguf").exists());
    assert_eq!(r.call("check_llm", json!([])), json!(false));
    assert!(r.call("poll", json!([]))["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["name"] == "llm" && e["data"]["ok"] == json!(false)));
    assert_eq!(r.model("asr")["present"], json!(true), "the other one stays");
    for bad in [json!([]), json!(["qwen"]), json!([1]), json!(["asr", "q"]), json!(["llm", "own:../q.gguf"])] {
        assert_eq!(r.call("download_model", bad.clone()), json!("unknown"), "{bad}");
        assert_eq!(r.call("delete_model", bad.clone()), json!("unknown"), "{bad}");
    }
}

#[test]
fn a_cancelled_download_resumes_where_it_stopped() {
    let r = rig();
    r.srv.hold.store(true, Ordering::SeqCst);
    assert_eq!(r.call("download_model", json!(["llm"])), json!(true));
    r.wait_downloading("llm");
    let m = r.model("llm");
    assert_eq!((&m["downloading"], &m["present"]), (&json!(true), &json!(false)));
    assert_eq!(r.model("asr")["downloading"], json!(false), "only the one downloaded");
    // one at a time
    assert_eq!(r.call("download_model", json!(["asr"])), json!("busy"));
    assert_eq!(r.call("delete_model", json!(["llm"])), json!("busy"));
    assert_eq!(r.call("trial", json!([])), json!(false), "no device test meanwhile");
    assert_eq!(r.api.engine().phase(), Phase::Idle);
    assert_eq!(r.call("cancel_download", json!([])), json!(true));
    r.srv.hold.store(false, Ordering::SeqCst);
    let ev = r.wait_event("model_done");
    assert_eq!(done_of(&ev), json!({"key": "llm", "id": "q", "ok": false, "cancelled": true}));
    assert_eq!(r.call("cancel_download", json!([])), json!(false), "nothing left to cancel");
    // the piece is kept and counted
    let m = r.model("llm");
    let have = m["have"].as_u64().unwrap();
    assert!((250_000..500_000).contains(&have), "{m}");
    assert_eq!(m["downloading"], json!(false));
    assert!(r.llm.join("q.gguf.part").exists());
    // the next try asks for the rest only
    assert_eq!(r.call("download_model", json!(["llm"])), json!(true));
    assert_eq!(done_of(&r.wait_event("model_done")), json!({"key": "llm", "id": "q", "ok": true, "chosen": true}));
    let ranges = r.srv.ranges.lock().unwrap().clone();
    assert_eq!(ranges.last(), Some(&("q.gguf".to_string(), Some(have))), "{ranges:?}");
    assert_eq!(std::fs::read(r.llm.join("q.gguf")).unwrap(), data(500_000, 3));
}

#[test]
fn a_file_already_there_is_kept_and_counted() {
    let r = rig();
    std::fs::create_dir_all(&r.whisper).unwrap();
    std::fs::write(r.whisper.join("w.bin"), data(300_000, 1)).unwrap();
    assert_eq!(r.model("asr")["have"], json!(300_000));
    assert_eq!(r.call("download_model", json!(["asr"])), json!(true));
    let ev = r.wait_event("model_done");
    assert_eq!(done_of(&ev)["ok"], json!(true));
    let prog: Vec<u64> =
        ev.iter().filter(|e| e["name"] == "model_progress").map(|e| e["data"]["done"].as_u64().unwrap()).collect();
    assert_eq!(prog.last(), Some(&320_000), "{prog:?}");
    assert!(prog.iter().all(|d| *d > 300_000), "{prog:?}");
    let asked: Vec<String> = r.srv.ranges.lock().unwrap().iter().map(|x| x.0.clone()).collect();
    assert_eq!(asked, ["v.bin"], "only the missing file");
}

#[test]
fn a_piece_can_be_deleted_too() {
    let r = rig();
    r.srv.hold.store(true, Ordering::SeqCst);
    r.call("download_model", json!(["asr"]));
    r.wait_downloading("asr");
    r.call("cancel_download", json!([]));
    r.srv.hold.store(false, Ordering::SeqCst);
    r.wait_event("model_done");
    assert!(r.model("asr")["have"].as_u64().unwrap() > 0);
    assert_eq!(r.call("delete_model", json!(["asr"])), json!(true));
    assert_eq!(r.model("asr")["have"], json!(0));
    assert!(!r.whisper.join("w.bin.part").exists());
}

#[test]
fn a_damaged_download_is_reported_and_removed() {
    let r = rig_with(true);
    assert_eq!(r.call("download_model", json!(["llm"])), json!(true));
    let done = done_of(&r.wait_event("model_done"));
    assert_eq!((&done["ok"], &done["key"]), (&json!(false), &json!("llm")));
    assert!(done["error"].as_str().unwrap().contains("abîmé"), "{done}");
    let m = r.model("llm");
    assert_eq!((&m["present"], &m["have"]), (&json!(false), &json!(0)));
}

#[test]
fn no_download_or_delete_during_a_recording() {
    let r = rig();
    r.start_recording();
    assert_eq!(r.call("download_model", json!(["asr"])), json!("busy"));
    assert_eq!(r.call("delete_model", json!(["asr"])), json!("busy"));
    r.stop_recording();
    assert_eq!(r.call("download_model", json!(["asr"])), json!(true));
    r.wait_event("model_done");
}

#[test]
fn closing_stops_a_download_and_keeps_the_piece() {
    let r = rig();
    r.srv.hold.store(true, Ordering::SeqCst);
    r.call("download_model", json!(["llm"]));
    r.wait_downloading("llm");
    r.call("close_window", json!([]));
    r.srv.hold.store(false, Ordering::SeqCst);
    assert_eq!(done_of(&r.wait_event("model_done"))["cancelled"], json!(true));
    assert!(r.llm.join("q.gguf.part").exists());
}

#[test]
fn no_restart_for_an_update_during_a_download() {
    let r = rig();
    r.srv.hold.store(true, Ordering::SeqCst);
    r.call("download_model", json!(["llm"]));
    r.wait_downloading("llm");
    assert_eq!(r.call("restart", json!([])), json!(false));
    assert!(!r.win.closed.load(Ordering::SeqCst));
    r.srv.hold.store(false, Ordering::SeqCst);
    r.wait_event("model_done");
    assert_eq!(r.call("restart", json!([])), json!(true));
    assert!(r.win.closed.load(Ordering::SeqCst));
}

#[test]
fn the_usual_names_are_kept_in_the_python_apps_glossary() {
    let r = rig();
    assert_eq!(r.call("settings", json!([]))["words"], "");
    assert_eq!(r.call("save_settings", json!([{"words": " Hilde  Gerhards\n\nLerian \n"}])), json!({"ok": true}));
    assert_eq!(r.saved()["initial_prompt"], "Hilde Gerhards ; Lerian");
    assert_eq!(r.call("settings", json!([]))["words"], "Hilde Gerhards ; Lerian");
    // an empty list is allowed
    assert_eq!(r.call("save_settings", json!([{"words": ""}])), json!({"ok": true}));
    assert_eq!(r.saved()["initial_prompt"], "");
}

#[test]
fn opening_with_windows_is_asked_of_windows() {
    let r = rig();
    let shown = || r.call("settings", json!([]))["open_with_windows"].clone();
    let save = |v: Value| r.call("save_settings", json!([{ "open_with_windows": v }]));
    let refused = json!({"ok": false, "error": "open_with_windows"});
    // not installed: not offered
    assert_eq!(shown(), Value::Null);
    assert_eq!(save(json!(true)), refused);
    *r.win.boot.lock().unwrap() = Some(false);
    assert_eq!(shown(), json!(false), "off unless asked");
    assert_eq!(save(json!("oui")), refused);
    assert_eq!(save(json!(true)), json!({"ok": true}));
    assert_eq!(shown(), json!(true));
    assert!(r.saved().get("open_with_windows").is_none(), "Windows keeps it, not our file");
    r.win.boot_refused.store(true, Ordering::SeqCst);
    assert_eq!(save(json!(false)), refused);
}

// ------------------------------------------------- the choice of a model

impl Rig {
    fn put(&self, dir: &Path, name: &str, body: &[u8]) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }
    fn active(&self, key: &str) -> Value {
        self.model(key)["id"].clone()
    }
    fn models_of(&self, key: &str) -> Vec<Value> {
        let all = self.call("models", json!([]));
        let task = all.as_array().unwrap().iter().find(|m| m["key"] == key).unwrap();
        task["models"].as_array().unwrap().clone()
    }
    /// Adds these files from a « USB drive »; the `added` event.
    fn add(&self, files: &[&PathBuf]) -> Value {
        *self.win.models.lock().unwrap() = files.iter().map(|p| p.to_path_buf()).collect();
        assert_eq!(self.call("add_models", json!([])), json!(true));
        let ev = self.wait_event("added");
        ev.iter().find(|e| e["name"] == "added").unwrap()["data"].clone()
    }
    fn files(&self) -> Vec<String> {
        let mut out = Vec::new();
        for d in [self.whisper.clone(), self.whisper.join("own"), self.llm.clone(), self.llm.join("own")] {
            for f in std::fs::read_dir(d).into_iter().flatten().flatten().filter(|f| f.path().is_file()) {
                out.push(f.file_name().into_string().unwrap());
            }
        }
        out.sort();
        out
    }
}

/// A model file of this kind.
fn model_file(magic: &[u8], n: usize, end: &[u8]) -> Vec<u8> {
    [magic, &data(n, 9), end].concat()
}

#[test]
fn an_installed_model_is_chosen_and_kept() {
    let r = rig();
    r.put(&r.whisper, "w.bin", &data(300_000, 1));
    r.put(&r.whisper, "v.bin", &data(20_000, 2));
    assert_eq!(r.active("asr"), "w");
    assert_eq!(r.call("choose_model", json!(["asr", "w2"])), json!("absent"), "never one that is not there");
    for bad in [json!([]), json!(["asr"]), json!(["asr", "q"]), json!(["x", "w"]), json!(["asr", 1])] {
        assert_eq!(r.call("choose_model", bad.clone()), json!("unknown"), "{bad}");
    }
    assert_eq!(r.active("asr"), "w");
    r.put(&r.whisper, "w2.bin", &data(400_000, 4));
    assert_eq!(r.active("asr"), "w", "a second one changes nothing by itself");
    assert_eq!(r.call("choose_model", json!(["asr", "w2"])), json!(true));
    assert_eq!((r.active("asr"), r.saved()["asr_model"].clone()), (json!("w2"), json!("w2")));
    // its file disappears: the meetings go on with the other one
    std::fs::remove_file(r.whisper.join("w2.bin")).unwrap();
    assert_eq!(r.active("asr"), "w");
    r.put(&r.whisper, "w2.bin", &data(400_000, 4));
    r.start_recording();
    assert_eq!(r.call("choose_model", json!(["asr", "w"])), json!("busy"));
    assert_eq!(r.call("add_models", json!([])), json!("busy"));
    r.stop_recording();
    assert_eq!(r.active("asr"), "w2");
}

#[test]
fn a_downloaded_model_is_then_used_and_shares_the_voice_detection() {
    let r = rig();
    r.put(&r.whisper, "w.bin", &data(300_000, 1));
    r.put(&r.whisper, "v.bin", &data(20_000, 2));
    let w2 = r.models_of("asr")[1].clone();
    assert_eq!((&w2["id"], &w2["have"]), (&json!("w2"), &json!(0)), "the voice detection is not a beginning");
    assert_eq!(r.call("download_model", json!(["asr", "w2"])), json!(true));
    assert_eq!(done_of(&r.wait_event("model_done"))["chosen"], json!(true));
    assert_eq!(r.active("asr"), "w2");
    let asked: Vec<String> = r.srv.ranges.lock().unwrap().iter().map(|x| x.0.clone()).collect();
    assert_eq!(asked, ["w2.bin"]);
    // one deleted: the other keeps what it needs, and is used
    assert_eq!(r.call("delete_model", json!(["asr", "w2"])), json!(true));
    assert_eq!(r.files(), ["v.bin", "w.bin"]);
    assert_eq!(r.active("asr"), "w");
    assert_eq!(r.call("delete_model", json!(["asr", "w"])), json!(true));
    assert_eq!(r.files(), [""; 0], "the last one takes it away");
}

#[test]
fn the_files_of_a_usb_drive_need_no_download() {
    let r = rig();
    let usb = r.dir.path().join("usb");
    let start = b"lmgg";
    // the list's own files begin like models too
    let w = [&start[..], &data(299_996, 1)].concat();
    let v = [&start[..], &data(19_996, 2)].concat();
    let at = |n: &str| format!("{}/{n}", r.srv.base);
    let q = entry("llm", "q", 6500, &[("q.gguf", data(500_000, 3), at("q.gguf"), true)]);
    let asr =
        entry("asr", "w", 2000, &[("w.bin", w.clone(), at("w.bin"), true), ("v.bin", v.clone(), at("v.bin"), true)]);
    assert!(r.models.offer(&list(6, &[asr, q])).unwrap());
    let copy = r.put(&usb, "renamed.bin", &w);
    r.put(&usb, "v.bin", &v);
    assert_eq!(r.add(&[&copy]), json!({"ok": true, "names": ["Modèle w", "v.bin"], "same": []}));
    assert_eq!(r.files(), ["v.bin", "w.bin"], "under its own name, with what goes with it");
    assert_eq!((r.model("asr")["present"].clone(), r.model("asr")["own"].clone()), (json!(true), json!(false)));
    assert_eq!(std::fs::read(r.whisper.join("w.bin")).unwrap(), w);
    assert!(r.srv.ranges.lock().unwrap().is_empty(), "nothing asked of the network");
    // again: nothing to do, even from the models folder itself
    assert_eq!(r.add(&[&copy])["same"], json!(["Modèle w"]));
    assert_eq!(r.add(&[&r.whisper.join("w.bin")])["same"], json!(["w.bin"]));
    assert_eq!(std::fs::read(r.whisper.join("w.bin")).unwrap(), w);
    // the same size but another content is not the list's model
    let mut other = w.clone();
    other[1000] ^= 1;
    std::fs::remove_file(r.whisper.join("w.bin")).unwrap();
    let other = r.put(&usb, "other.bin", &other);
    assert_eq!(r.add(&[&other])["names"], json!(["other"]));
    assert_eq!(r.active("asr"), "own:other.bin");
    assert_eq!(r.model("asr")["own"], json!(true));
}

#[test]
fn a_transcription_model_can_be_a_gguf_file_of_the_list() {
    let r = rig();
    let usb = r.dir.path().join("usb");
    let (c, v) = ([&b"GGUF"[..], &data(299_996, 1)].concat(), [&b"lmgg"[..], &data(19_996, 2)].concat());
    let at = |n: &str| format!("{}/{n}", r.srv.base);
    let q = entry("llm", "q", 6500, &[("q.gguf", data(500_000, 3), at("q.gguf"), true)]);
    let files = [("c.gguf", c.clone(), at("c.gguf"), true), ("v.bin", v.clone(), at("v.bin"), true)];
    let mut asr = entry("asr", "c", 2000, &files);
    asr["engine"] = json!("transcribe.cpp");
    asr["codes"] = json!(["fr", "en"]);
    assert!(r.models.offer(&list(6, &[asr, q])).unwrap());
    let mine = r.put(&usb, "copy.gguf", &c);
    r.put(&usb, "v.bin", &v);
    assert_eq!(r.add(&[&mine]), json!({"ok": true, "names": ["Modèle c", "v.bin"], "same": []}));
    assert!(r.whisper.join("c.gguf").is_file() && r.whisper.join("v.bin").is_file());
    // again: what goes with it is there too, not looked at twice
    assert_eq!(r.add(&[&mine])["same"], json!(["Modèle c"]));
    let m = r.model("asr");
    assert_eq!((&m["id"], &m["present"], &m["codes"]), (&json!("c"), &json!(true), &json!(["fr", "en"])));
    // any other .gguf file is for the minutes
    let mut other = c.clone();
    other[1000] ^= 1;
    let other = r.put(&usb, "other.gguf", &other);
    assert_eq!(r.add(&[&other])["names"], json!(["other"]));
    assert_eq!((r.active("llm"), r.active("asr")), (json!("own:other.gguf"), json!("c")));
    assert_eq!(r.files(), ["c.gguf", "other.gguf", "v.bin"]);
}

#[test]
fn a_model_of_the_user_is_tried_kept_apart_and_deleted() {
    let r = rig();
    let usb = r.dir.path().join("usb");
    let mine = r.put(&usb, "Mon modèle.gguf", &model_file(b"GGUF", 1000, b""));
    assert_eq!(r.add(&[&mine]), json!({"ok": true, "names": ["Mon modèle"], "same": []}));
    let m = r.model("llm");
    assert_eq!((&m["id"], &m["name"], &m["own"]), (&json!("own:Mon modèle.gguf"), &json!("Mon modèle"), &json!(true)));
    assert_eq!(r.call("check_llm", json!([])), json!(true));
    // the same name again, with another content
    let twin = r.put(&usb.join("2"), "Mon modèle.gguf", &model_file(b"GGUF", 2000, b""));
    let e = r.add(&[&twin]);
    assert!(e["error"].as_str().unwrap().contains("déjà ajouté"), "{e}");
    // what is no model, or does not load, leaves nothing behind
    for (name, body) in [
        ("photo.gguf", data(5000, 1)),
        ("short.gguf", b"GG".to_vec()),
        ("whisper.gguf", model_file(b"lmgg", 100, b"")),
        ("text.txt", model_file(b"GGUF", 100, b"")),
        ("bad.gguf", model_file(b"GGUF", 100, b"broken")),
    ] {
        let e = r.add(&[&r.put(&usb, name, &body)]);
        assert!(e["ok"] == json!(false) && e["error"].as_str().unwrap().contains(name), "{e}");
        assert_eq!(r.files(), ["Mon modèle.gguf"], "{name}");
    }
    let gone = r.add(&[&usb.join("absent.gguf")]);
    assert_eq!(gone["ok"], json!(false));
    // the voice detection stays for a model of the user
    r.put(&r.whisper, "w.bin", &data(300_000, 1));
    r.put(&r.whisper, "ggml-silero-v5.1.2.bin", &data(20_000, 2));
    r.add(&[&r.put(&usb, "mine.bin", &model_file(b"lmgg", 1000, b""))]);
    let asr = entry(
        "asr",
        "w",
        2000,
        &[
            ("w.bin", data(300_000, 1), format!("{}/w.bin", r.srv.base), true),
            ("ggml-silero-v5.1.2.bin", data(20_000, 2), format!("{}/v.bin", r.srv.base), true),
        ],
    );
    let q = entry("llm", "q", 6500, &[("q.gguf", data(500_000, 3), format!("{}/q.gguf", r.srv.base), true)]);
    assert!(r.models.offer(&list(6, &[asr, q])).unwrap());
    assert_eq!(r.call("delete_model", json!(["asr", "w"])), json!(true));
    assert_eq!(r.files(), ["Mon modèle.gguf", "ggml-silero-v5.1.2.bin", "mine.bin"]);
    assert_eq!(r.call("delete_model", json!(["asr", "own:mine.bin"])), json!(true));
    std::fs::remove_file(r.whisper.join("ggml-silero-v5.1.2.bin")).unwrap();
    // no voice detection: said for a transcription model of the user
    r.add(&[&r.put(&usb, "w.bin", &model_file(b"lmgg", 1000, b""))]);
    assert_eq!(r.model("asr")["no_vad"], json!(true));
    assert_eq!(r.call("delete_model", json!(["llm", "own:Mon modèle.gguf"])), json!(true));
    assert_eq!(r.files(), ["w.bin"]);
    assert!(mine.exists(), "the user's own copy stays");
    // cancelled in the dialog
    r.win.models.lock().unwrap().clear();
    assert_eq!(r.call("add_models", json!([])), json!(false));
    assert_eq!(r.call("download_model", json!(["llm", "q"])), json!(true), "the place is free again");
    r.wait_event("model_done");
}

#[test]
fn a_new_list_brings_a_model_without_a_new_version() {
    let r = rig();
    r.put(&r.llm, "q.gguf", &data(500_000, 3));
    let at = |n: &str| format!("{}/{n}", r.srv.base);
    let asr = entry("asr", "w", 2000, &[("w.bin", data(300_000, 1), at("w.bin"), true)]);
    let new = entry("llm", "new", 100, &[("new.gguf", data(100, 7), at("new.gguf"), true)]);
    let json = |n| list(n, &[asr.clone(), new.clone()]);
    for old in [4, 5] {
        assert!(!r.models.offer(&json(old)).unwrap(), "never back");
    }
    assert_eq!(r.models_of("llm").len(), 1);
    assert!(r.models.offer(&json(6)).unwrap());
    let ids: Vec<Value> = r.models_of("llm").iter().map(|m| m["id"].clone()).collect();
    assert_eq!(ids, ["new", "q"], "the one installed here stays");
    assert_eq!(r.active("llm"), "q", "and stays in use");
    assert!(r.models.offer("{}").is_err());
    assert_eq!(r.models_of("llm").len(), 2, "a wrong list changes nothing");
}

#[test]
fn a_model_too_big_for_the_card_is_said_and_not_recommended() {
    let at = |n: &str| (n.to_string(), format!("http://127.0.0.1:1/{n}"));
    let f = |n: &'static str| (n, data(100, 1), at(n).1, true);
    let json = list(
        1,
        &[
            entry("asr", "w", 2000, &[f("w.bin")]),
            entry("llm", "big", 12_000, &[f("big.gguf")]),
            entry("llm", "mid", 6000, &[f("mid.gguf")]),
            entry("llm", "small", 3000, &[f("small.gguf")]),
        ],
    );
    let on = |card: fn() -> Option<u64>| {
        let d = std::env::temp_dir().join("meetingai-no-such-folder");
        Models::with_list(&json, "1.0.0", d.clone(), d, true).unwrap().with_card(card).recommended("llm")
    };
    assert_eq!(on(|| Some(16 << 30)), "big");
    assert_eq!(on(|| Some(8 << 30)), "mid");
    assert_eq!(on(|| Some(2 << 30)), "small", "nothing fits: the smallest");
    assert_eq!(on(|| None), "big");
}
