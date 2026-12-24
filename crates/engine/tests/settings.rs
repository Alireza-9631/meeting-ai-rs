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
use engine::models::{ModelFile, ModelSet, Models};
use engine::{Engine, Phase};
use meetingai_core::config;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use support::Demo;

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
}

// ------------------------------------------------------------------ server

fn data(n: usize, seed: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 7 + seed) % 251) as u8).collect()
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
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

fn model(base: &str, name: &str, body: &[u8], good: bool) -> ModelFile {
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    ModelFile {
        name: leak(name.into()),
        url: leak(format!("{base}/{name}")),
        size: body.len() as u64,
        sha256: leak(if good { sha(body) } else { "0".repeat(64) }),
    }
}

// --------------------------------------------------------------------- rig

struct Rig {
    api: Arc<Api>,
    win: Arc<Window>,
    srv: Server,
    sets: Vec<ModelSet>,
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
    let (w, v, q) = (data(300_000, 1), data(20_000, 2), data(500_000, 3));
    let srv = serve(HashMap::from([
        ("w.bin".to_string(), w.clone()),
        ("v.bin".to_string(), v.clone()),
        ("q.gguf".to_string(), q.clone()),
    ]));
    let sets = vec![
        ModelSet {
            key: "asr",
            dir: dir.path().join("models/whisper"),
            files: vec![model(&srv.base, "w.bin", &w, true), model(&srv.base, "v.bin", &v, true)],
        },
        ModelSet {
            key: "llm",
            dir: dir.path().join("models/llm"),
            files: vec![model(&srv.base, "q.gguf", &q, !bad_llm)],
        },
    ];
    let mut s = config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    s.insert("run_mode".into(), json!("Manuel (étape par étape)"));
    let llm_file = sets[1].dir.join("q.gguf");
    let demo = Demo { llm_file: Some(llm_file), ..Default::default() };
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    let win = Arc::new(Window::default());
    let models = Models { sets: sets.clone(), direct: true };
    let api =
        Arc::new(Api::new(e, Box::new(Shared(win.clone())), "9.9.9").with_models(models).with_updates(Box::new(Ready)));
    Rig { api, win, srv, sets, dir }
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
        all.as_array().unwrap().iter().find(|m| m["key"] == key).cloned().unwrap()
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
        while self.model(key)["have"] == json!(0) {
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
    assert_eq!(asr, json!({"key": "asr", "present": false, "total": 320_000, "have": 0, "downloading": false}));
    assert_eq!(r.call("check_llm", json!([])), json!(false));
    assert_eq!(r.call("download_model", json!(["asr"])), json!(true));
    let ev = r.wait_event("model_done");
    assert_eq!(done_of(&ev), json!({"key": "asr", "ok": true}));
    // progress over the two files, up to the whole set
    let prog: Vec<u64> =
        ev.iter().filter(|e| e["name"] == "model_progress").map(|e| e["data"]["done"].as_u64().unwrap()).collect();
    assert_eq!(prog.last(), Some(&320_000), "{prog:?}");
    assert!(prog.windows(2).all(|w| w[0] <= w[1]), "{prog:?}");
    assert!(ev.iter().any(|e| e["name"] == "model_progress" && e["data"]["total"] == 320_000));
    assert_eq!(r.model("asr")["present"], json!(true));
    for f in &r.sets[0].files {
        assert_eq!(std::fs::read(r.sets[0].dir.join(f.name)).unwrap().len() as u64, f.size);
    }
    assert_eq!(r.call("download_model", json!(["asr"])), json!("present"));
    // the summary model: the page hears that it is ready
    assert_eq!(r.call("download_model", json!(["llm"])), json!(true));
    let ev = r.wait_event("model_done");
    assert!(ev.iter().any(|e| e["name"] == "llm" && e["data"]["ok"] == json!(true)), "{ev:?}");
    assert_eq!(r.call("check_llm", json!([])), json!(true));
    // deleted: gone, and the page hears it
    assert_eq!(r.call("delete_model", json!(["llm"])), json!(true));
    assert!(!r.sets[1].dir.join("q.gguf").exists());
    assert_eq!(r.call("check_llm", json!([])), json!(false));
    assert!(r.call("poll", json!([]))["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["name"] == "llm" && e["data"]["ok"] == json!(false)));
    assert_eq!(r.model("asr")["present"], json!(true), "the other one stays");
    for bad in [json!([]), json!(["qwen"]), json!([1])] {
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
    assert_eq!(done_of(&ev), json!({"key": "llm", "ok": false, "cancelled": true}));
    assert_eq!(r.call("cancel_download", json!([])), json!(false), "nothing left to cancel");
    // the piece is kept and counted
    let m = r.model("llm");
    let have = m["have"].as_u64().unwrap();
    assert!((250_000..500_000).contains(&have), "{m}");
    assert_eq!(m["downloading"], json!(false));
    assert!(r.sets[1].dir.join("q.gguf.part").exists());
    // the next try asks for the rest only
    assert_eq!(r.call("download_model", json!(["llm"])), json!(true));
    assert_eq!(done_of(&r.wait_event("model_done")), json!({"key": "llm", "ok": true}));
    let ranges = r.srv.ranges.lock().unwrap().clone();
    assert_eq!(ranges.last(), Some(&("q.gguf".to_string(), Some(have))), "{ranges:?}");
    assert_eq!(std::fs::read(r.sets[1].dir.join("q.gguf")).unwrap(), data(500_000, 3));
}

#[test]
fn a_file_already_there_is_kept_and_counted() {
    let r = rig();
    std::fs::create_dir_all(&r.sets[0].dir).unwrap();
    std::fs::write(r.sets[0].dir.join("w.bin"), data(300_000, 1)).unwrap();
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
    assert!(!r.sets[0].dir.join("w.bin.part").exists());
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
    assert!(r.sets[1].dir.join("q.gguf.part").exists());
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
