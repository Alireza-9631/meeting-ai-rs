//! The app in English: nothing French reaches the user, what is written
//! into the meetings follows its own setting, and no text can be added in
//! French only. The language is one for the whole program: this file has
//! its own, and one test that changes it.

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine::api::{Api, Host};
use engine::desk::Press;
use engine::{Engine, Phase};
use meetingai_core::{config, lang, text::human_size};
use serde_json::{json, Value};
use support::Demo;

struct Window(PathBuf);

impl Host for Window {
    fn pick_audio(&self) -> Option<PathBuf> {
        None
    }
    fn close(&self) {}
    fn pick_folder(&self, _: &Path) -> Option<PathBuf> {
        None
    }
    fn save_word(&self, _: &Path, name: &str) -> Option<PathBuf> {
        Some(self.0.join(name))
    }
}

struct Rig {
    api: Arc<Api>,
    /// All that was said: statuses, toasts, notices, questions.
    said: Arc<Mutex<Vec<String>>>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn call(&self, name: &str, args: Value) -> Value {
        self.api.call(name, args.as_array().unwrap()).unwrap()
    }
    fn hear(&self) -> Vec<Value> {
        let p = self.call("poll", json!([]));
        let events = p["events"].as_array().unwrap().clone();
        let mut said = self.said.lock().unwrap();
        for e in &events {
            let d = &e["data"];
            said.extend(
                ["text", "msg", "question"]
                    .iter()
                    .filter_map(|k| d[k].as_str())
                    .map(String::from)
                    .filter(|s| !s.is_empty()),
            );
        }
        events
    }
    fn until(&self, what: &str, ok: impl Fn(&Rig) -> bool) {
        let t = Instant::now();
        while !ok(self) {
            assert!(t.elapsed() < Duration::from_secs(20), "waiting for {what}: {:?}", self.said.lock().unwrap());
            self.hear();
            std::thread::sleep(Duration::from_millis(10));
        }
        self.hear();
    }
    fn idle(&self) {
        self.until("idle", |r| r.api.engine().phase() == Phase::Idle);
    }
}

/// Words and letters that only French has.
fn french(s: &str) -> bool {
    s.chars().any(|c| "éèêàâçùûôîïœÉÀÊ«»".contains(c))
        || s.split(|c: char| !c.is_alphabetic()).any(|w| {
            ["le", "la", "les", "une", "du", "réunion", "enregistrement", "compte", "partie", "Moi", "Autres"]
                .contains(&w)
        })
}

#[test]
fn all_in_english_then_back() {
    // first launch on an English Windows
    let first = config::first("en");
    assert_eq!(
        (&first["name_me"], &first["name_others"], &first["language"]),
        (&json!("Me"), &json!("Others"), &json!("auto"))
    );
    assert_eq!(config::first("fr"), config::defaults(), "nothing new on a French one");

    let dir = tempfile::tempdir().unwrap();
    let mut s = first;
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    let demo = Demo { card_free: Some(1), ..Demo::default() };
    let e = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    e.refresh_devices();
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let heard = said.clone();
    e.on_notice(move |n| heard.lock().unwrap().extend([n.title, n.text]));
    let r = Rig { api: Arc::new(Api::new(e, Box::new(Window(dir.path().into())), "1.0.0")), said, dir };

    assert_eq!(human_size(Some(1_572_864)), "1.5 MB");
    let state = r.call("state", json!([]));
    assert_eq!((&state["ui_language"], &state["minutes_language"]), (&json!("en"), &json!("en")));
    assert_eq!(state["status"]["text"], "Ready");

    // a call, a recording, both questions, the minutes
    r.api.engine().mic_users(Duration::ZERO, &["chrome.exe".into()]);
    r.api.engine().mic_users(Duration::from_secs(9), &["chrome.exe".into()]);
    r.api.engine().press(Press::Mark);
    r.api.engine().press(Press::Record);
    r.until("recording", |r| r.api.engine().phase() == Phase::Recording);
    std::thread::sleep(Duration::from_millis(600));
    r.call("mark", json!([]));
    r.call("stop", json!([]));
    for q in ["①", "②"] {
        r.until(q, |r| r.said.lock().unwrap().iter().any(|s| s.starts_with(q)));
        r.call("answer", json!([true]));
    }
    r.idle();

    let id = r.call("meetings", json!([]))[0]["id"].as_str().unwrap().to_string();
    let m = r.call("meeting", json!([id]));
    assert_eq!(m["speakers"], json!(["Others", "Me"]));
    let out: Vec<String> = std::fs::read_dir(r.dir.path().join("out"))
        .unwrap()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|x| x == "md"))
        .map(|f| std::fs::read_to_string(f.path()).unwrap())
        .collect();
    assert!(
        out.len() == 1 && out[0].starts_with("# Meeting minutes\n\n**Date:** ") && out[0].contains("## Transcript\n")
    );
    let acts = r.call("actions", json!([]));
    let who = |i: usize| (acts[0]["actions"][i]["who"].clone(), acts[0]["actions"][i]["due"].clone());
    assert_eq!((who(0), who(1)), ((json!("Mark"), json!("Friday")), (json!("Julie"), json!(""))), "{acts}");

    // all that the model is asked for, and what goes wrong
    let label = |l: &str| r.call("about", json!([id, "", "", "", "", l]));
    label("Budget");
    for (name, args) in [
        ("question", json!([id, "How much?"])),
        ("question_all", json!(["How much?", ""])),
        ("compose", json!([id, "mail"])),
        ("compose", json!([id, "fr"])),
        ("chapters", json!([id])),
        ("prepare", json!(["Budget"])),
        ("prepare", json!(["No such folder"])),
        ("trial", json!([])),
        ("resume", json!(["no such meeting"])),
    ] {
        r.call(name, args);
        r.idle();
    }
    let word = r.call("export_word", json!([id, "Budget", "Tuesday", []]));
    assert_eq!(word["file"], "Minutes - Budget.docx");

    let said = r.said.lock().unwrap().clone();
    for s in [
        "Your browser is using your microphone",
        "Moment not marked",
        "Recording started",
        "Meeting AI is waiting for your answer",
        "Transcribing…",
        "The minutes are ready",
        "Follow-up e-mail",
        "Prepare the next meeting",
        "No minutes in this folder.",
        "Meeting not found",
    ] {
        assert!(said.iter().any(|x| x == s), "{s:?} not said: {said:#?}");
    }
    assert!(said.iter().any(|x| x.contains("(1.0 GB free of 16.0): writing the minutes may take")), "{said:#?}");
    assert!(said.iter().any(|x| x.contains("### Tasks still open\n- ")), "{said:#?}");
    assert_eq!(said.iter().filter(|s| french(s)).collect::<Vec<_>>(), Vec::<&String>::new());

    settings(&r);
}

/// The two languages are changed apart; what the user wrote stays.
fn settings(r: &Rig) {
    let save = |v: Value| r.call("save_settings", json!([v]));
    let get = || r.call("settings", json!([]));
    let ok = json!({"ok": true});
    for k in ["ui_language", "minutes_language"] {
        assert_eq!(save(json!({k: "de"})), json!({"ok": false, "error": k}));
    }
    // the interface alone
    assert_eq!(save(json!({"ui_language": "fr"})), ok);
    assert_eq!(r.call("state", json!([]))["status"]["text"], "Prêt");
    assert!(!lang::english() && lang::writes_english());
    assert_eq!((&get()["name_me"], get()["prompt"] == config::PROMPT_PRESETS[0].1), (&json!("Me"), false));
    assert!(get()["presets"][0]["text"].as_str().unwrap().starts_with("Analyse this meeting"));
    // the minutes: the names and the instruction follow
    assert_eq!(save(json!({"ui_language": "en", "minutes_language": "fr"})), ok);
    assert!(lang::english() && !lang::writes_english());
    let s = get();
    assert_eq!((&s["name_me"], &s["name_others"]), (&json!("Moi"), &json!("Autres")));
    assert_eq!(
        (&s["prompt"], &s["presets"][0]["text"]),
        (&json!(config::PROMPT_PRESETS[0].1), &json!(config::PROMPT_PRESETS[0].1))
    );
    // ... unless they are the user's own, now or before
    assert_eq!(save(json!({"name_me": "Zoé", "prompt": "Résume."})), ok);
    assert_eq!(save(json!({"minutes_language": "en", "name_others": "Autres"})), ok);
    let s = get();
    assert_eq!((&s["name_me"], &s["name_others"], &s["prompt"]), (&json!("Zoé"), &json!("Autres"), &json!("Résume.")));
    let file: Value = serde_json::from_slice(&std::fs::read(r.dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!((&file["ui_language"], &file["minutes_language"]), (&json!("en"), &json!("en")));
}

/// Every French text of the crates that speak to the user has its English
/// beside it: `tr("…", "…")`, `t!(…)` or `w(…)`.
#[test]
fn no_text_is_in_french_only() {
    // written on disk or read by the model, never shown as they are
    const KEPT: [&str; 12] = [
        "Réunions",
        "Réglages",
        "Chaîne ",
        "Manuel (",
        "Sortie de l'étape",
        "🪶",
        "Votre navigateur",
        "meetingai essai",
        "démarrage de la transcription anticipée", // the log only
        "modèle {}",
        "ordre illisible",
        "ce modèle n'a pas",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut bad = Vec::new();
    let mut seen = 0;
    for krate in ["core", "recorder", "transcribe", "whisper", "engine", "app"] {
        let mut dirs = vec![root.join(krate).join("src")];
        while let Some(d) = dirs.pop() {
            for f in std::fs::read_dir(d).unwrap().flatten().map(|f| f.path()) {
                if f.is_dir() {
                    dirs.push(f);
                    continue;
                }
                // the list of models has both languages, checked when read
                if f.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let s = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
                let s = s.split("\n#[cfg(test)]\nmod ").next().unwrap();
                // the instructions: their English is a table of its own
                let s = match s.split_once("pub const PROMPT_PRESETS") {
                    Some((a, b)) => format!("{a}{}", b.split_once("\n];\n").unwrap().1),
                    None => s.to_string(),
                };
                for (before, text) in literals(&s) {
                    if !text.chars().any(|c| "éèêàâçùûôîÉÀ«".contains(c)) || KEPT.iter().any(|k| text.starts_with(k))
                    {
                        continue;
                    }
                    seen += 1;
                    let b = before.trim_end();
                    if !["tr(", "t!(", "w("].iter().any(|p| b.ends_with(p)) {
                        bad.push(format!("{}: {text}", f.display()));
                    }
                }
            }
        }
    }
    assert!(seen > 80, "{seen} texts read");
    assert_eq!(bad, Vec::<String>::new());
}

/// The strings of a Rust file and what comes before each, comments left out.
fn literals(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (mut before, mut rest) = (String::new(), s);
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |i| &rest[i..]);
        } else if let Some(q) = ["'\"'", "'\\\"'"].into_iter().find(|q| rest.starts_with(q)) {
            rest = &rest[q.len()..];
        } else if rest.starts_with("r#\"") {
            let end = rest.find("\"#").unwrap();
            out.push((std::mem::take(&mut before), rest[3..end].to_string()));
            rest = &rest[end + 2..];
        } else if rest.starts_with("r\"") {
            // a raw string has no escapes
            let end = rest[2..].find('"').unwrap() + 2;
            out.push((std::mem::take(&mut before), rest[2..end].to_string()));
            rest = &rest[end + 1..];
        } else if c == '"' {
            let mut end = 1;
            while !rest[end..].starts_with('"') {
                assert!(end < rest.len(), "a string without an end: {}", &rest[..60]);
                let step = if rest[end..].starts_with('\\') { 2 } else { 1 };
                end += rest[end..].chars().take(step).map(char::len_utf8).sum::<usize>();
            }
            out.push((std::mem::take(&mut before), rest[1..end].to_string()));
            rest = &rest[end + 1..];
        } else {
            before.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}
