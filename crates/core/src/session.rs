//! Sessions: one folder and one manifest per recording.
//!
//! `state`  = last step DONE: recording, recorded, transcribed, summarized, empty.
//! `active` = unfinished work (rec, asr, llm) or null. A session with `active`
//!            set that nobody locks was interrupted: it is offered for resume.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::files::{now_unix, write_atomic};
use crate::lock::FileLock;

pub const MANIFEST: &str = "session.json";
pub const LOCK: &str = "session.lock";
pub const TRANSCRIPT: &str = "transcript.json";
pub const MINUTES: &str = "minutes.json";
pub const VERSION: i64 = 1;
/// Bytes: below this, no usable sound.
pub const MIN_AUDIO: u64 = 512;
pub const AUDIO_EXT: [&str; 9] = ["opus", "ogg", "mp3", "flac", "wav", "m4a", "aac", "mp4", "webm"];

/// Python truthiness of a JSON value (`if s.active:`).
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// First `YYYY-MM-DD_HH-MM-SS` in a folder name.
pub fn find_ts(name: &str) -> Option<&str> {
    const SHAPE: &[u8] = b"dddd-dd-dd_dd-dd-dd";
    let b = name.as_bytes();
    (0..=b.len().checked_sub(SHAPE.len())?)
        .find(|&i| {
            SHAPE.iter().zip(&b[i..]).all(|(s, c)| match s {
                b'd' => c.is_ascii_digit(),
                _ => s == c,
            })
        })
        .map(|i| &name[i..i + SHAPE.len()])
}

/// The two tracks of a meeting.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tracks {
    /// "Autres": the PC sound.
    pub spk: Option<PathBuf>,
    /// "Moi": the microphone.
    pub mic: Option<PathBuf>,
}

impl Tracks {
    pub fn any(&self) -> bool {
        self.spk.is_some() || self.mic.is_some()
    }
    pub fn get(&self, key: &str) -> Option<&PathBuf> {
        match key {
            "spk" => self.spk.as_ref(),
            "mic" => self.mic.as_ref(),
            _ => None,
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &PathBuf)> {
        [("spk", self.spk.as_ref()), ("mic", self.mic.as_ref())].into_iter().filter_map(|(k, p)| p.map(|p| (k, p)))
    }
}

#[derive(Debug)]
pub struct Session {
    pub folder: PathBuf,
    pub data: Map<String, Value>,
    /// The manifest was lost and rebuilt from the folder name.
    pub recovered: bool,
    lock: FileLock,
}

impl Session {
    fn new(folder: PathBuf, data: Map<String, Value>) -> Self {
        let lock = FileLock::new(folder.join(LOCK));
        Self { folder, data, recovered: false, lock }
    }

    // ------------------------------------------------------------ creation
    /// New session folder `<root>/<prefix>_<ts>[_n]`, locked, manifest written.
    pub fn create(root: &Path, prefix: &str, ts: &str) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let mut i = 1;
        let folder = loop {
            let name = if i > 1 { format!("{prefix}_{ts}_{i}") } else { format!("{prefix}_{ts}") };
            let f = root.join(name);
            match fs::create_dir(&f) {
                Ok(()) => break f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => i += 1,
                Err(e) => return Err(e),
            }
        };
        let data = json!({"version": VERSION, "ts": ts, "created": now_unix(),
                          "state": "recording", "active": "rec", "dismissed": false});
        let Value::Object(data) = data else { unreachable!() };
        let mut s = Self::new(folder, data);
        if !s.claim() {
            return Err(io::Error::other(format!("cannot lock {}", s.folder.display())));
        }
        if let Err(e) = write_atomic(&s.folder.join(MANIFEST), &s.data) {
            s.release();
            return Err(e);
        }
        Ok(s)
    }

    /// The folder's session, or None if it is not one.
    pub fn load(folder: &Path) -> Option<Self> {
        let parsed = fs::read(folder.join(MANIFEST)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        match parsed {
            Some(Value::Object(d)) if d.get("ts").is_some_and(Value::is_string) => {
                let v = d.get("version").and_then(Value::as_f64).unwrap_or(0.0);
                if v > VERSION as f64 {
                    return None; // made by a newer version
                }
                Some(Self::new(folder.to_path_buf(), d))
            }
            _ => {
                // manifest lost or unreadable: the audio can still be saved
                let name = folder.file_name()?.to_str()?;
                let ts = find_ts(name)?;
                if !folder.join(LOCK).exists() {
                    return None;
                }
                let Value::Object(d) = json!({"version": VERSION, "ts": ts, "created": null,
                    "state": "recording", "active": "rec", "dismissed": false})
                else {
                    unreachable!()
                };
                let mut s = Self::new(folder.to_path_buf(), d);
                s.recovered = true;
                Some(s)
            }
        }
    }

    // ---------------------------------------------------------------- lock
    pub fn claim(&mut self) -> bool {
        self.lock.acquire()
    }
    pub fn release(&mut self) {
        self.lock.release()
    }
    pub fn held(&self) -> bool {
        self.lock.held()
    }
    /// True if nobody else holds the lock right now (tries and gives back).
    pub fn is_free(&mut self) -> bool {
        if self.lock.held() {
            return false;
        }
        let free = self.claim();
        self.release();
        free
    }

    // --------------------------------------------------------------- state
    /// Updates the manifest. Never fails loudly: false if it could not be written.
    pub fn update<I, K>(&mut self, kv: I) -> bool
    where
        I: IntoIterator<Item = (K, Value)>,
        K: Into<String>,
    {
        for (k, v) in kv {
            self.data.insert(k.into(), v);
        }
        write_atomic(&self.folder.join(MANIFEST), &self.data).is_ok()
    }

    pub fn id(&self) -> String {
        self.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
    pub fn ts(&self) -> &str {
        self.data.get("ts").and_then(Value::as_str).unwrap_or("")
    }
    pub fn state(&self) -> &str {
        self.data.get("state").and_then(Value::as_str).unwrap_or("")
    }
    pub fn active(&self) -> Option<&Value> {
        self.data.get("active").filter(|v| truthy(Some(v)))
    }
    pub fn dismissed(&self) -> bool {
        truthy(self.data.get("dismissed"))
    }
    pub fn created(&self) -> Option<f64> {
        self.data.get("created").filter(|v| v.is_number()).and_then(Value::as_f64)
    }
    pub fn title(&self) -> &str {
        self.data.get("title").and_then(Value::as_str).unwrap_or("")
    }

    /// Who was there, with their roles (typed by the user).
    pub fn participants(&self) -> &str {
        self.data.get("participants").and_then(Value::as_str).unwrap_or("")
    }
    /// Names and words to spell right in this meeting (typed by the user).
    pub fn words(&self) -> &str {
        self.data.get("words").and_then(Value::as_str).unwrap_or("")
    }

    /// Typed during the recording, or after.
    pub fn notes(&self) -> &str {
        self.data.get("notes").and_then(Value::as_str).unwrap_or("")
    }
    /// Its chapters: start (seconds) and title.
    pub fn chapters(&self) -> Vec<(f64, String)> {
        let read = |c: &Value| Some((c.get("start")?.as_f64()?, c.get("title")?.as_str()?.to_string()));
        self.data.get("chapters").and_then(Value::as_array).into_iter().flatten().filter_map(read).collect()
    }
    /// The folder or project it is sorted under.
    pub fn label(&self) -> &str {
        self.data.get("label").and_then(Value::as_str).unwrap_or("")
    }
    /// The template of its minutes: name and text (empty: the usual one).
    /// The text is kept too, so changing the template changes no old meeting.
    pub fn template(&self) -> (&str, &str) {
        let get = |k: &str| self.data.get(k).and_then(Value::as_str).unwrap_or("");
        (get("template"), get("template_text"))
    }

    pub fn save_transcript(&mut self, text: &str, segments: &Value) -> bool {
        let doc = json!({"text": text, "segments": segments});
        if write_atomic(&self.folder.join(TRANSCRIPT), &doc).is_err() {
            return false;
        }
        self.update([("state", json!("transcribed"))])
    }

    /// (text, segments) or None when there is no usable text.
    pub fn transcript(&self) -> Option<(String, Value)> {
        let b = fs::read(self.folder.join(TRANSCRIPT)).ok()?;
        let Value::Object(mut d) = serde_json::from_slice::<Value>(&b).ok()? else { return None };
        let text = d.get("text")?.as_str()?.to_string();
        let segs = d.remove("segments")?;
        (!text.trim().is_empty()).then_some((text, segs))
    }

    pub fn save_minutes(&self, text: &str, truncated: bool) -> bool {
        write_atomic(&self.folder.join(MINUTES), &json!({"text": text, "truncated": truncated})).is_ok()
    }

    pub fn minutes_text(&self) -> Option<String> {
        let b = fs::read(self.folder.join(MINUTES)).ok()?;
        let v: Value = serde_json::from_slice(&b).ok()?;
        let t = v.as_object()?.get("text")?.as_str()?;
        (!t.trim().is_empty()).then(|| t.to_string())
    }

    // --------------------------------------------------------------- audio
    /// Usable tracks. `x_speaker_compressed.opus` is a copy, not a track.
    pub fn audio(&self) -> Tracks {
        let mut out = Tracks::default();
        let Ok(rd) = fs::read_dir(&self.folder) else { return out };
        let mut names: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        names.sort();
        for n in names {
            let p = self.folder.join(&n);
            let (Some(stem), Some(ext)) = (p.file_stem().and_then(|s| s.to_str()), p.extension()) else {
                continue;
            };
            let ext = ext.to_string_lossy().to_lowercase();
            if !AUDIO_EXT.contains(&ext.as_str()) {
                continue;
            }
            let big = || fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() > MIN_AUDIO);
            if stem.ends_with("_speaker") && big() {
                out.spk = Some(p.clone());
            } else if stem.ends_with("_mic") && big() {
                out.mic = Some(p.clone());
            }
        }
        out
    }

    /// The mic track without the others' echo, made with the transcript when
    /// the meeting was held on speakers. For playback only: the name does
    /// not end like a track, so neither app transcribes it.
    pub fn clean_mic(mic: &Path) -> PathBuf {
        let stem = mic.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        mic.with_file_name(format!("{stem}_clean.opus"))
    }

    /// What the player reads: the tracks, the mic one without echo if there
    /// is such a copy.
    pub fn playback(&self) -> Tracks {
        let mut t = self.audio();
        if let Some(c) = t.mic.as_deref().map(Self::clean_mic) {
            if fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > MIN_AUDIO) {
                t.mic = Some(c);
            }
        }
        t
    }

    pub fn size(&self) -> u64 {
        self.audio().iter().filter_map(|(_, p)| fs::metadata(p).ok()).map(|m| m.len()).sum()
    }

    /// Approximate length in minutes (last write - creation), or None.
    pub fn minutes(&self) -> Option<f64> {
        let created = self.created()?;
        let last = self
            .audio()
            .iter()
            .filter_map(|(_, p)| fs::metadata(p).ok()?.modified().ok())
            .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))))?;
        Some(((last - created) / 60.0).max(0.0))
    }

    /// 3 if a text is there, 2 if audio remains, else None.
    pub fn next_stage(&self) -> Option<u8> {
        // also minutes written again that did not end (Rust only)
        let minutes_due = self.state() == "transcribed" || self.active() == Some(&json!("llm"));
        if minutes_due && self.transcript().is_some() {
            return Some(3);
        }
        self.audio().any().then_some(2)
    }
}

/// Folders of `root` that are sessions (any state).
pub fn sessions(root: &Path) -> Vec<Session> {
    let Ok(rd) = fs::read_dir(root) else { return Vec::new() };
    rd.filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Session::load(&e.path()))
        .collect()
}

/// Interrupted sessions of `root`, newest first.
pub fn find_interrupted(root: &Path) -> Vec<Session> {
    let mut out: Vec<Session> = sessions(root)
        .into_iter()
        .filter(|s| s.active().is_some() && !s.dismissed() && s.next_stage().is_some())
        .filter_map(|mut s| s.is_free().then_some(s)) // locked = in use elsewhere
        .collect();
    out.sort_by(|a, b| b.ts().cmp(a.ts()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_is_found_anywhere_in_the_name() {
        assert_eq!(find_ts("meeting_2026-01-02_03-04-05_2"), Some("2026-01-02_03-04-05"));
        assert_eq!(find_ts("2026-01-02_03-04-05"), Some("2026-01-02_03-04-05"));
        assert_eq!(find_ts("holiday_2026-01-02"), None);
        assert_eq!(find_ts("é"), None);
    }

    #[test]
    fn truthiness_matches_python() {
        assert!(!truthy(None));
        assert!(!truthy(Some(&json!(null))));
        assert!(!truthy(Some(&json!(""))));
        assert!(!truthy(Some(&json!(0))));
        assert!(truthy(Some(&json!("rec"))));
        assert!(truthy(Some(&json!(true))));
    }
}
