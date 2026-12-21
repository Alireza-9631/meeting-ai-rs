//! The real page (`ui/`) in a browser, on the real engine and API with the
//! demo devices and models (no window, no Whisper, no Qwen):
//!
//!   cargo run -p engine --example page -- [port] [file to import]
//!
//! then open http://127.0.0.1:8765/. `bridge.js` is replaced by one that
//! posts each call to `/call`. Meetings go to a temporary folder.
//! With `MEETINGAI_DEMO_NO_MIC=1` the PC has no microphone.

#[path = "../tests/support/mod.rs"]
mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::api::{Api, Host};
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
})();
"#;

struct Demo(Option<PathBuf>);

impl Host for Demo {
    fn pick_audio(&self) -> Option<PathBuf> {
        self.0.clone()
    }
    fn close(&self) {
        eprintln!("[page] the window would close now");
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
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).is_err() || h.trim().is_empty() {
            break;
        }
        if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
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
        _ => "application/octet-stream",
    };
    match (name.contains(".."), std::fs::read(ui.join(name))) {
        (false, Ok(b)) => reply(&mut s, "200 OK", kind, &b),
        _ => reply(&mut s, "404 Not Found", "text/plain", b"not found"),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let port = a.first().map_or("8765", String::as_str);
    let import = a.get(1).map(PathBuf::from);
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    let dir = tempfile::tempdir().unwrap();
    let mut s = meetingai_core::config::defaults();
    s.insert("record_dir".into(), json!(dir.path().join("rec").to_string_lossy()));
    s.insert("output_dir".into(), json!(dir.path().join("out").to_string_lossy()));
    let demo = support::Demo { word_ms: 60, ..Default::default() };
    // MEETINGAI_DEMO_NO_MIC=1: a PC without a microphone
    if std::env::var_os("MEETINGAI_DEMO_NO_MIC").is_some() {
        demo.has_mic.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    let engine = Engine::new(Box::new(demo), s, Some(dir.path().join("config.json")));
    engine.refresh_devices();
    let api = Arc::new(Api::new(engine, Box::new(Demo(import)), "0.0.0-demo"));
    let l = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    eprintln!("[page] http://127.0.0.1:{port}/  (meetings in {})", dir.path().display());
    for s in l.incoming().flatten() {
        let (api, ui) = (api.clone(), ui.clone());
        std::thread::spawn(move || serve(s, &api, &ui));
    }
}
