//! Test helpers, as in the Python tests (`make`, `put`).
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use meetingai_core::Session;
use serde_json::Value;

pub const TS: &str = "2026-01-02_03-04-05";

pub fn put(folder: &Path, name: &str, content: &str) -> PathBuf {
    let p = folder.join(name);
    fs::write(&p, content).unwrap();
    p
}

pub struct Make<'a> {
    pub ts: &'a str,
    pub audio: bool,
    pub release: bool,
    pub kv: Vec<(&'a str, Value)>,
}

impl Default for Make<'_> {
    fn default() -> Self {
        Self { ts: TS, audio: true, release: true, kv: Vec::new() }
    }
}

/// A session in `root`: a 600-byte "Autres" track, extra manifest values,
/// lock given back unless `release` is false.
pub fn make(root: &Path, m: Make) -> Session {
    let mut s = Session::create(root, "meeting", m.ts).unwrap();
    if m.audio {
        put(&s.folder, &format!("meeting_{}_speaker.flac", m.ts), &"S".repeat(600));
    }
    if !m.kv.is_empty() {
        assert!(s.update(m.kv));
    }
    if m.release {
        s.release();
    }
    s
}

pub fn read_json(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap()).unwrap()
}
