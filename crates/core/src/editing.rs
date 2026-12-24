//! Editing a finished meeting: text, minutes, names, listening.
//!
//! Everything is checked here, never by the page. The caller holds the
//! session lock during an edit, so the engine cannot rewrite the same files
//! at the same time.
//!
//! Before the first edit the original is copied next to it
//! (`transcript.original.json`, `minutes.original.json`) and never touched
//! again: a typing mistake loses nothing.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Map;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::files::write_atomic;
use crate::library::{self, Meeting};
use crate::session::{Session, MINUTES, TRANSCRIPT};
use crate::text::{parse_transcript, render_segments, Segment};

pub const TRANSCRIPT_ORIGINAL: &str = "transcript.original.json";
pub const MINUTES_ORIGINAL: &str = "minutes.original.json";
/// Audio bytes per call from the page.
pub const CHUNK: usize = 512 * 1024;
/// Beyond this the page would run out of memory.
pub const MAX_PLAY: u64 = 400 * 1024 * 1024;
pub const MAX_TITLE: usize = 120;
pub const MAX_SPEAKER: usize = 40;
/// Participants of a meeting, and its list of names and words.
pub const MAX_ABOUT: usize = 1000;
/// What is typed during the recording.
pub const MAX_NOTES: usize = 4000;
pub const MAX_LABEL: usize = 40;
pub const MAX_SEGMENT: usize = 20_000;
pub const MAX_MINUTES: usize = 200_000;

/// Error code given to the page as is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    /// No such meeting.
    Missing,
    /// The engine or another window holds the session.
    Busy,
    Invalid,
    Stale,
    Io,
}

impl EditError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Busy => "busy",
            Self::Invalid => "invalid",
            Self::Stale => "stale",
            Self::Io => "io",
        }
    }
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for EditError {}

pub type Result<T> = std::result::Result<T, EditError>;

pub fn mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    Some(match ext.as_str() {
        "opus" | "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "m4a" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "webm" => "audio/webm",
        _ => return None,
    })
}

// ------------------------------------------------------------------ reading
fn number(v: Option<&Value>) -> Option<f64> {
    v.filter(|v| v.is_number()).and_then(Value::as_f64).filter(|f| f.is_finite())
}

/// Valid transcript segments, in order; empty if none. A transcript without
/// usable segments (old format, file edited by hand) is read from its text.
pub fn segments(s: &Session) -> Vec<Segment> {
    let Some((text, raw)) = s.transcript() else { return Vec::new() };
    let mut out = Vec::new();
    for g in raw.as_array().into_iter().flatten() {
        let (Some(st), Some(sp), Some(t)) =
            (number(g.get("start")), g.get("speaker").and_then(Value::as_str), g.get("text").and_then(Value::as_str))
        else {
            continue;
        };
        let st = st.max(0.0);
        let end = number(g.get("end")).map_or(st, |e| e.max(st));
        out.push(Segment { start: st, end, speaker: sp.into(), text: t.into() });
    }
    if out.is_empty() {
        parse_transcript(&text, "Inconnu")
    } else {
        out
    }
}

/// Speakers, in order of first appearance.
pub fn speakers(segs: &[Segment]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in segs {
        if !out.contains(&g.speaker) {
            out.push(g.speaker.clone());
        }
    }
    out
}

/// Moments marked during the recording (seconds).
pub fn marks(s: &Session) -> Vec<f64> {
    s.data
        .get("marks")
        .and_then(Value::as_array)
        .map(|m| m.iter().filter_map(|x| number(Some(x))).filter(|&x| x >= 0.0).collect())
        .unwrap_or_default()
}

/// Fingerprint of the texts: an edit made meanwhile (new transcription,
/// other minutes) is refused instead of overwritten.
pub fn revision(s: &Session) -> String {
    let mut h = Sha256::new();
    for name in [TRANSCRIPT, MINUTES] {
        if let Ok(b) = fs::read(s.folder.join(name)) {
            h.update(&b);
        }
        h.update([0u8]);
    }
    h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrackInfo {
    pub size: u64,
    #[serde(rename = "type")]
    pub mime: &'static str,
}

/// Tracks the page can play, by key ("spk", "mic").
pub fn tracks(s: &Session) -> Vec<(&'static str, TrackInfo)> {
    s.playback()
        .iter()
        .filter_map(|(k, p)| {
            let mime = mime(p)?;
            let size = fs::metadata(p).ok()?.len();
            (size <= MAX_PLAY).then_some((k, TrackInfo { size, mime }))
        })
        .collect()
}

/// A piece of a track. The page never gives a path: only "spk" or "mic"
/// and a position. Empty at the end of the file.
pub fn read_chunk(s: &Session, track: &str, offset: u64) -> Option<(Vec<u8>, TrackInfo)> {
    let (_, info) = tracks(s).into_iter().find(|(k, _)| *k == track)?;
    let mut f = fs::File::open(s.playback().get(track)?).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::with_capacity(CHUNK);
    f.take(CHUNK as u64).read_to_end(&mut buf).ok()?;
    Some((buf, info))
}

// ---------------------------------------------------------------- checking
/// Python's `str.isprintable()`, near enough: controls, separators other
/// than the space, invisible format marks and private-use characters are not.
fn printable(c: char) -> bool {
    !(c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..))
}

/// Text on one line, spaces normalized, control characters removed.
pub fn one_line(v: &str, limit: usize) -> Result<String> {
    if v.chars().count() > limit * 4 {
        return Err(EditError::Invalid);
    }
    let cleaned: String = v.chars().map(|c| if printable(c) { c } else { ' ' }).collect();
    let out = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.chars().count() > limit {
        return Err(EditError::Invalid);
    }
    Ok(out)
}

fn check(s: &Session, rev: &str) -> Result<()> {
    if rev != revision(s) {
        return Err(EditError::Stale);
    }
    Ok(())
}

fn keep_original(s: &Session, name: &str, original: &str) -> Result<()> {
    let (src, dst) = (s.folder.join(name), s.folder.join(original));
    if src.exists() && !dst.exists() {
        fs::copy(&src, &dst).map_err(|_| EditError::Io)?;
    }
    Ok(())
}

fn write_transcript(s: &Session, segs: &[Segment]) -> Result<()> {
    // keep the layout chosen at transcription (with or without times)
    let stamped = s.transcript().is_some_and(|(t, _)| t.trim_start().starts_with('['));
    keep_original(s, TRANSCRIPT, TRANSCRIPT_ORIGINAL)?;
    let doc = json!({"text": render_segments(segs, stamped), "segments": segs, "edited": true});
    write_atomic(&s.folder.join(TRANSCRIPT), &doc).map_err(|_| EditError::Io)
}

// ------------------------------------------------------------------ edits
/// New text of each segment, in order. An empty text removes the segment;
/// times and speakers do not change.
pub fn save_texts(s: &Session, texts: &[String], rev: &str) -> Result<()> {
    check(s, rev)?;
    let segs = segments(s);
    if segs.is_empty() || texts.len() != segs.len() {
        return Err(EditError::Invalid);
    }
    let mut out = Vec::new();
    for (g, t) in segs.iter().zip(texts) {
        let t = one_line(t, MAX_SEGMENT)?;
        if !t.is_empty() {
            out.push(Segment { text: t, ..g.clone() });
        }
    }
    if out.is_empty() {
        return Err(EditError::Invalid); // an empty transcript would be lost
    }
    write_transcript(s, &out)
}

/// Renames a speaker everywhere; to an existing name, merges them.
pub fn rename_speaker(s: &Session, old: &str, new: &str, rev: &str) -> Result<()> {
    check(s, rev)?;
    let new = one_line(new, MAX_SPEAKER)?;
    let segs = segments(s);
    // "name: text" is read back by parse_transcript: no colon
    if new.is_empty() || new.contains(':') || new.starts_with('[') || !speakers(&segs).iter().any(|x| x == old) {
        return Err(EditError::Invalid);
    }
    if new != old {
        let out: Vec<Segment> = segs
            .into_iter()
            .map(|g| if g.speaker == old { Segment { speaker: new.clone(), ..g } } else { g })
            .collect();
        write_transcript(s, &out)?;
    }
    Ok(())
}

pub fn save_minutes(s: &Session, text: &str, rev: &str) -> Result<()> {
    check(s, rev)?;
    if text.chars().count() > MAX_MINUTES {
        return Err(EditError::Invalid);
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.split('\n').map(str::trim_end).collect::<Vec<_>>().join("\n");
    let text = text.trim();
    if text.is_empty() {
        return Err(EditError::Invalid);
    }
    let truncated = fs::read(s.folder.join(MINUTES))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("truncated").map(|t| crate::session::truthy(Some(t))))
        .unwrap_or(false);
    keep_original(s, MINUTES, MINUTES_ORIGINAL)?;
    let doc = json!({"text": format!("{text}\n"), "truncated": truncated, "edited": true});
    write_atomic(&s.folder.join(MINUTES), &doc).map_err(|_| EditError::Io)
}

/// A short list typed by the user, one entry per line or not: one line,
/// entries separated by « ; ».
pub fn list(v: &str, limit: usize) -> Result<String> {
    let mut out = Vec::new();
    for l in v.lines() {
        let l = one_line(l, limit)?;
        if !l.is_empty() {
            out.push(l);
        }
    }
    let out = out.join(" ; ");
    if out.chars().count() > limit {
        return Err(EditError::Invalid);
    }
    Ok(out)
}

/// Title shown in the list; empty = back to the date.
/// Notes as typed: the lines stay, what cannot be shown goes.
pub fn notes(v: &str) -> Result<String> {
    if v.chars().count() > MAX_NOTES * 4 {
        return Err(EditError::Invalid);
    }
    let v = v.replace("\r\n", "\n");
    let v: String = v.chars().map(|c| if c == '\n' || printable(c) { c } else { ' ' }).collect();
    let v = v.trim();
    if v.chars().count() > MAX_NOTES {
        return Err(EditError::Invalid);
    }
    Ok(v.to_string())
}

pub fn set_title(s: &mut Session, title: &str) -> Result<()> {
    let title = one_line(title, MAX_TITLE)?;
    if !s.update([("title", json!(title))]) {
        return Err(EditError::Io);
    }
    Ok(())
}

// --------------------------------------------------------------- the page
/// Everything the meeting page draws.
#[derive(Debug, Clone, Serialize)]
pub struct MeetingView {
    #[serde(flatten)]
    pub meeting: Meeting,
    pub transcript: String,
    pub summary: String,
    pub segments: Vec<Segment>,
    pub speakers: Vec<String>,
    /// Seconds spoken by each, the longest first.
    pub speaking: Vec<(String, f64)>,
    pub participants: String,
    pub words: String,
    pub notes: String,
    /// The name of its template of minutes; empty: the usual one.
    pub template: String,
    pub moments: Vec<f64>,
    pub chapters: Vec<(f64, String)>,
    pub tracks: Map<String, Value>,
    pub rev: String,
}

/// How long each person spoke, the longest first.
fn speaking(segs: &[Segment]) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    for g in segs {
        let secs = (g.end - g.start).max(0.0);
        match out.iter_mut().find(|x| x.0 == g.speaker) {
            Some(x) => x.1 += secs,
            None => out.push((g.speaker.clone(), secs)),
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

pub fn view(root: &Path, id: &str) -> Option<MeetingView> {
    let mut s = library::find(root, id)?;
    let segs = segments(&s);
    let tracks =
        tracks(&s).into_iter().map(|(k, t)| (k.to_string(), serde_json::to_value(t).unwrap_or_default())).collect();
    Some(MeetingView {
        meeting: library::describe(&mut s),
        transcript: s.transcript().map(|(t, _)| t).unwrap_or_default(),
        summary: s.minutes_text().unwrap_or_default(),
        speakers: speakers(&segs),
        speaking: speaking(&segs),
        segments: segs,
        participants: s.participants().into(),
        words: s.words().into(),
        notes: s.notes().into(),
        template: s.template().0.into(),
        chapters: s.chapters(),
        moments: marks(&s),
        tracks,
        rev: revision(&s),
    })
}

/// Applies `change` under the session lock, then returns the updated page
/// data. The lock is given back whatever happens.
pub fn edit<F>(root: &Path, id: &str, change: F) -> Result<MeetingView>
where
    F: FnOnce(&mut Session) -> Result<()>,
{
    let mut s = library::find(root, id).ok_or(EditError::Missing)?;
    if !s.claim() {
        return Err(EditError::Busy);
    }
    let r = change(&mut s);
    s.release();
    r?;
    view(root, id).ok_or(EditError::Missing)
}
