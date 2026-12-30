//! The real page (`ui/`) in a browser, on the real engine and API with the
//! demo devices and models (no window, no Whisper, no Qwen):
//!
//!   cargo run -p engine --example page -- [port] [file to import]
//!
//! then open http://127.0.0.1:8765/. `bridge.js` is replaced by one that
//! posts each call to `/call`. Meetings go to a temporary folder.
//! With `MEETINGAI_DEMO_NO_MIC=1` the PC has no microphone. The models are
//! small fake files that this server sends slowly (`/model/<name>`), the
//! folder dialog answers a folder in the temporary folder, and with
//! `MEETINGAI_DEMO_MODELS=1` the models are installed at the start.

#[path = "../tests/support/mod.rs"]
mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::api::{Api, Host};
use engine::models::Models;
use engine::Engine;
use serde_json::{json, Value};

const BRIDGE: &str = r#""use strict";
(() => {
  window.pywebview = {
    api: new Proxy({}, {
      get: (_, name) => name === "then" ? undefined : async (...args) => {
        const r = await fetch("/call", { method: "POST", body: JSON.stringify({ name: String(name), args }) });
        const v = await r.json();
        if (!r.ok) throw new Error(v);
        return v;
      },
    }),
  };
  // http://127.0.0.1:8765/#settings opens that page
  addEventListener("load", () => setTimeout(() => {
    const b = document.querySelector(`[data-go="${location.hash.slice(1)}"]`);
    if (b) { b.click(); const c = document.querySelector('#sAhead'); if (c) c.scrollIntoView({ block: "center" }); }
  }, 500));
})();
"#;

struct Demo(Option<PathBuf>, PathBuf);

impl Host for Demo {
    fn open(&self, target: &str) -> bool {
        eprintln!("[page] opens {target}");
        true
    }
    /// MEETINGAI_DEMO_ADD: model files « on a USB drive », separated by `;`
    fn pick_models(&self) -> Vec<PathBuf> {
        let v = std::env::var("MEETINGAI_DEMO_ADD").unwrap_or_default();
        v.split(';').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
    }
    fn pick_calendar(&self) -> Option<PathBuf> {
        std::env::var_os("MEETINGAI_DEMO_ICS").map(PathBuf::from)
    }
    fn opens_with_windows(&self) -> Option<bool> {
        Some(false)
    }
    fn open_with_windows(&self, on: bool) -> bool {
        eprintln!("[page] opens with Windows: {on}");
        true
    }
    fn pick_audio(&self) -> Option<PathBuf> {
        self.0.clone()
    }
    fn close(&self) {
        eprintln!("[page] the window would close now");
    }
    fn pick_folder(&self, _start: &Path) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.1).ok()?;
        Some(self.1.clone())
    }
    fn save_pdf(&self, _start: &Path, name: &str) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.1).ok()?;
        Some(self.1.join(name))
    }
    fn print(&self, to: &Path) -> anyhow::Result<()> {
        eprintln!("[page] PDF in {}", to.display());
        Ok(std::fs::write(to, "%PDF")?)
    }
    fn save_word(&self, _start: &Path, name: &str) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.1).ok()?;
        eprintln!("[page] Word file in {}", self.1.display());
        Some(self.1.join(name))
    }
}

/// The bytes of a fake model of `size` bytes.
fn fake(size: u64) -> Vec<u8> {
    (0..size).map(|i| (i * 31 % 251) as u8).collect()
}

/// Sends a fake model from `from` on, 64 KB every 20 ms, so the progress
/// bar can be seen.
fn send_model(s: &mut TcpStream, size: u64, from: u64) {
    let body = fake(size);
    let from = from.min(size) as usize;
    let (code, range) = if from > 0 {
        ("206 Partial Content", format!("Content-Range: bytes {from}-{}/{size}\r\n", size - 1))
    } else {
        ("200 OK", String::new())
    };
    let head = format!(
        "HTTP/1.1 {code}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n{range}Connection: close\r\n\r\n",
        size as usize - from
    );
    if s.write_all(head.as_bytes()).is_err() {
        return;
    }
    for c in body[from..].chunks(64 * 1024) {
        if s.write_all(c).is_err() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn reply(s: &mut TcpStream, code: &str, kind: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body));
}

fn serve(mut s: TcpStream, api: &Api, ui: &Path) {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut first = String::new();
    if r.read_line(&mut first).is_err() {
        return;
    }
    let mut len = 0;
    let mut from = 0u64;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).is_err() || h.trim().is_empty() {
            break;
        }
        let low = h.to_ascii_lowercase();
        if let Some(v) = low.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = low.strip_prefix("range: bytes=") {
            from = v.trim().trim_end_matches('-').parse().unwrap_or(0);
        }
    }
    let mut parts = first.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    if method == "POST" && path == "/call" {
        let mut body = vec![0; len];
        let _ = r.read_exact(&mut body);
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let args = v["args"].as_array().cloned().unwrap_or_default();
        match api.call(v["name"].as_str().unwrap_or(""), &args) {
            Ok(v) => reply(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
            Err(e) => reply(&mut s, "400 Bad Request", "application/json", json!(e).to_string().as_bytes()),
        }
        return;
    }
    if let Some(m) = path.strip_prefix("/model/") {
        let size = MODEL_SIZES.iter().find(|x| x.0 == m).map(|x| x.1);
        return match size {
            Some(size) => send_model(&mut s, size, from),
            None => reply(&mut s, "404 Not Found", "text/plain", b"not found"),
        };
    }
    let name = match path {
        "/" => "index.html",
        p => p.trim_start_matches('/'),
    };
    if name == "bridge.js" {
        return reply(&mut s, "200 OK", "text/javascript", BRIDGE.as_bytes());
    }
    let kind = match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css",
        Some("js") => "text/javascript",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    };
    match (name.contains(".."), std::fs::read(ui.join(name))) {
        (false, Ok(b)) => reply(&mut s, "200 OK", kind, &b),
        _ => reply(&mut s, "404 Not Found", "text/plain", b"not found"),
    }
}

/// The fake models: Whisper, the voice detection, the summary model.
const MODEL_SIZES: [(&str, u64); 5] = [
    ("whisper-demo.bin", 6 << 20),
    ("ggml-silero-v5.1.2.bin", 200 << 10),
    ("qwen-demo.gguf", 12 << 20),
    ("whisper-large-demo.bin", 20 << 20),
    ("gemma-demo.gguf", 16 << 20),
];

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let port = a.first().map_or("8765", String::as_str);
    let import = a.get(1).map(PathBuf::from);
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    let dir = tempfile::tempdir().unwrap();
    // MEETINGAI_DEMO_LANG=en: a first launch on an English Windows
    let mut s = meetingai_core::config::first(&std::env::var("MEETINGAI_DEMO_LANG").unwrap_or("fr".into()));
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    let file = |i: usize| -> support::DemoFile {
        let (name, size) = MODEL_SIZES[i];
        (name, fake(size), format!("http://127.0.0.1:{port}/model/{name}"), true)
    };
    let list = support::list(
        1,
        &[
            support::entry("asr", "whisper-turbo", 2048, &[file(0), file(1)]),
            support::entry("asr", "whisper-large", 4600, &[file(3), file(1)]),
            support::entry("llm", "qwen", 6656, &[file(2)]),
            support::entry("llm", "gemma", 20_000, &[file(4)]),
        ],
    );
    let (whisper, llm) = (dir.path().join("models/whisper"), dir.path().join("models/llm"));
    let models = Models::with_list(&list, "0.0.1", whisper, llm, true).unwrap().with_card(|| Some(16 << 30));
    let models = Arc::new(models);
    // MEETINGAI_DEMO_CARD=3: a game leaves 3 GB of the graphics card
    let card_free = std::env::var("MEETINGAI_DEMO_CARD").ok().and_then(|v| v.parse().ok());
    let demo = support::Demo {
        card_free,
        word_ms: std::env::var("MEETINGAI_DEMO_WORD_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60),
        models: Some(models.clone()),
        bin: Some(dir.path().join("Corbeille")),
        ..Default::default()
    };
    demo.voices.store(true, std::sync::atomic::Ordering::SeqCst);
    // MEETINGAI_DEMO_NO_MIC=1: a PC without a microphone
    if std::env::var_os("MEETINGAI_DEMO_NO_MIC").is_some() {
        demo.has_mic.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    let engine = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    engine.refresh_devices();
    if std::env::var_os("MEETINGAI_DEMO_MODELS").is_some() {
        for key in ["asr", "llm"] {
            let m = &models.all(key)[0];
            std::fs::create_dir_all(&m.dir).unwrap();
            for f in &m.entry.files {
                std::fs::write(m.dir.join(&*f.name), fake(f.size)).unwrap();
            }
        }
    }
    let host = Demo(import, dir.path().join("Dossier choisi"));
    let api = Arc::new(Api::new(engine, Box::new(host), "0.0.0-demo").with_models(models));
    let l = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    eprintln!("[page] http://127.0.0.1:{port}/  (meetings in {})", dir.path().display());
    for s in l.incoming().flatten() {
        let (api, ui) = (api.clone(), ui.clone());
        std::thread::spawn(move || serve(s, &api, &ui));
    }
}
