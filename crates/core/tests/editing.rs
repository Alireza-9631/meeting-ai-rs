//! Port of the Python test_editing.py (meeting page: listen, edit, rename).

mod common;

use std::fs;
use std::path::Path;

use common::{make, put, read_json, Make};
use meetingai_core::editing::{self as e, EditError, MeetingView};
use meetingai_core::library;
use meetingai_core::session::{MINUTES, TRANSCRIPT};
use meetingai_core::Session;
use serde_json::{json, Value};
use tempfile::TempDir;

const TEXT: &str = "[00:01] Moi: Bonjour\n[00:03] Autres: Salut\n[01:05] Moi: On commence\n";

fn segs() -> Value {
    json!([{"start": 1.0, "end": 2.5, "speaker": "Moi", "text": "Bonjour"},
           {"start": 3.0, "end": 4.0, "speaker": "Autres", "text": "Salut"},
           {"start": 65.0, "end": 66.0, "speaker": "Moi", "text": "On commence"}])
}

struct T {
    d: TempDir,
    s: Session,
    id: String,
}

impl T {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let mut s = make(
            d.path(),
            Make {
                kv: vec![("active", json!(null)), ("state", json!("summarized")), ("marks", json!([12.5]))],
                ..Default::default()
            },
        );
        assert!(s.save_transcript(TEXT, &segs()));
        s.update([("state", json!("summarized"))]);
        assert!(s.save_minutes("Compte-rendu\n", true));
        let id = s.id();
        Self { d, s, id }
    }
    fn root(&self) -> &Path {
        self.d.path()
    }
    fn m(&self) -> MeetingView {
        e::view(self.root(), &self.id).unwrap()
    }
    fn rev(&self) -> String {
        self.m().rev
    }
    fn stored(&self, name: &str) -> Value {
        read_json(&self.s.folder.join(name))
    }
    fn texts(&self, texts: &[&str], rev: &str) -> Result<MeetingView, EditError> {
        let texts: Vec<String> = texts.iter().map(|t| t.to_string()).collect();
        e::edit(self.root(), &self.id, |s| e::save_texts(s, &texts, rev))
    }
    fn minutes(&self, text: &str, rev: &str) -> Result<MeetingView, EditError> {
        e::edit(self.root(), &self.id, |s| e::save_minutes(s, text, rev))
    }
    fn speaker(&self, old: &str, new: &str, rev: &str) -> Result<MeetingView, EditError> {
        e::edit(self.root(), &self.id, |s| e::rename_speaker(s, old, new, rev))
    }
    fn title(&self, t: &str) -> Result<MeetingView, EditError> {
        e::edit(self.root(), &self.id, |s| e::set_title(s, t))
    }
}

fn page(m: &MeetingView) -> Value {
    serde_json::to_value(m).unwrap()
}

// ------------------------------------------------------------- the meeting
#[test]
fn meeting_has_everything_the_page_draws() {
    let t = T::new();
    let m = page(&t.m());
    assert_eq!(m["segments"], segs());
    assert_eq!(m["speakers"], json!(["Moi", "Autres"]));
    assert_eq!(m["moments"], json!([12.5]));
    assert_eq!(m["tracks"], json!({"spk": {"size": 600, "type": "audio/flac"}}));
    assert_eq!(m["rev"].as_str().unwrap().len(), 16);
    assert_eq!(m["status"], "summarized");
    assert_eq!(m["summary"], "Compte-rendu\n");
    assert_eq!(m["transcript"], TEXT);
    assert_eq!(m["id"], t.id.as_str());
}

#[test]
fn bad_segments_are_skipped_never_sent() {
    let mut t = T::new();
    let mut bad = segs().as_array().unwrap()[..1].to_vec();
    bad.extend([
        json!({"start": true, "speaker": "X", "text": "y"}),
        json!({"start": "1", "speaker": "X", "text": "y"}),
        json!("x"),
        json!(null),
        json!({"start": 2, "end": "inf", "speaker": "Y", "text": "z"}),
        json!({"start": -3, "end": 1, "speaker": "Z", "text": "w"}),
        json!({"start": 9, "end": 4, "speaker": "Z", "text": "v"}),
    ]);
    t.s.save_transcript(TEXT, &Value::Array(bad));
    let m = t.m();
    let who: Vec<_> = m.segments.iter().map(|g| g.speaker.as_str()).collect();
    assert_eq!(who, ["Moi", "Y", "Z", "Z"]);
    assert_eq!((m.segments[1].start, m.segments[1].end), (2.0, 2.0));
    assert_eq!((m.segments[2].start, m.segments[2].end), (0.0, 1.0));
    assert_eq!((m.segments[3].start, m.segments[3].end), (9.0, 9.0), "end never before start");
}

#[test]
fn old_transcript_without_segments_is_read_from_its_text() {
    let mut t = T::new();
    t.s.save_transcript(TEXT, &json!("pas une liste"));
    let got: Vec<_> = t.m().segments.iter().map(|g| (g.start, g.speaker.clone(), g.text.clone())).collect();
    assert_eq!(
        got,
        [
            (1.0, "Moi".into(), "Bonjour".into()),
            (3.0, "Autres".into(), "Salut".into()),
            (65.0, "Moi".into(), "On commence".into())
        ]
    );
}

#[test]
fn meeting_without_text() {
    let t = T::new();
    let s = make(
        t.root(),
        Make {
            ts: "2026-02-02_10-00-00",
            kv: vec![("active", json!(null)), ("state", json!("recorded"))],
            ..Default::default()
        },
    );
    let m = e::view(t.root(), &s.id()).unwrap();
    assert!(m.segments.is_empty() && m.speakers.is_empty());
}

// ------------------------------------------------------------------- audio
#[test]
fn track_comes_back_byte_for_byte() {
    let t = T::new();
    let data: Vec<u8> = (0..e::CHUNK * 2 + 123).map(|i| (i * 7919 % 251) as u8).collect();
    fs::write(t.s.audio().spk.unwrap(), &data).unwrap();
    let (mut out, mut off) = (Vec::new(), 0u64);
    loop {
        let (chunk, info) = e::read_chunk(&t.s, "spk", off).unwrap();
        assert_eq!((info.size, info.mime), (data.len() as u64, "audio/flac"));
        if chunk.is_empty() {
            break;
        }
        off += chunk.len() as u64;
        out.extend(chunk);
    }
    assert_eq!(out, data);
}

#[test]
fn page_cannot_name_a_file() {
    let t = T::new();
    let manifest = t.s.folder.join("session.json");
    for track in ["mic", "../session.json", manifest.to_str().unwrap(), "", "SPK"] {
        assert!(e::read_chunk(&t.s, track, 0).is_none(), "{track}");
    }
    for bad in ["..", "", ".", &t.s.folder.to_string_lossy(), &format!("../{}", t.id)] {
        assert!(e::view(t.root(), bad).is_none(), "{bad}");
    }
}

#[test]
fn end_of_file_is_empty() {
    let t = T::new();
    assert!(e::read_chunk(&t.s, "spk", 1 << 30).unwrap().0.is_empty());
}

#[test]
fn unknown_types_are_not_offered() {
    let t = T::new();
    fs::rename(t.s.audio().spk.unwrap(), t.s.folder.join("meeting_x_speaker.webm")).unwrap();
    assert_eq!(page(&t.m())["tracks"]["spk"]["type"], "audio/webm");
    // a track the player cannot read is not a track at all
    let p = put(&t.s.folder, "z_mic.flac", &"S".repeat(600));
    assert!(e::read_chunk(&t.s, "mic", 0).is_some());
    fs::remove_file(p).unwrap();
    assert!(e::read_chunk(&t.s, "mic", 0).is_none());
}

// -------------------------------------------------------------- transcript
#[test]
fn edit_keeps_times_and_speakers() {
    let t = T::new();
    let m = t.texts(&["Bonjour à tous", "  Salut\n\tça va ", "x"], &t.rev()).unwrap();
    let texts: Vec<_> = m.segments.iter().map(|g| g.text.as_str()).collect();
    assert_eq!(texts, ["Bonjour à tous", "Salut ça va", "x"]);
    let before: Vec<_> = segs().as_array().unwrap().iter().map(|g| (g["start"].as_f64(), g["end"].as_f64())).collect();
    let after: Vec<_> = m.segments.iter().map(|g| (Some(g.start), Some(g.end))).collect();
    assert_eq!(before, after);
    assert_eq!(m.transcript, "[00:01] Moi: Bonjour à tous\n[00:03] Autres: Salut ça va\n[01:05] Moi: x\n");
    assert_eq!(t.stored(TRANSCRIPT)["edited"], true);
    assert_eq!(m.meeting.status, "summarized");
}

#[test]
fn presentation_without_times_is_kept() {
    let mut t = T::new();
    t.s.save_transcript("Moi: Bonjour\n", &json!([segs()[0]]));
    assert_eq!(t.texts(&["Hello"], &t.rev()).unwrap().transcript, "Moi: Hello\n");
}

#[test]
fn empty_line_removes_the_segment() {
    let t = T::new();
    let m = t.texts(&["a", " ", "c"], &t.rev()).unwrap();
    assert_eq!(m.segments.iter().map(|g| g.text.as_str()).collect::<Vec<_>>(), ["a", "c"]);
}

#[test]
fn original_is_kept_once() {
    let t = T::new();
    let rev = t.texts(&["1", "2", "3"], &t.rev()).unwrap().rev;
    t.texts(&["4", "5", "6"], &rev).unwrap();
    let orig = t.stored(e::TRANSCRIPT_ORIGINAL);
    assert_eq!(orig["segments"], segs());
    assert_eq!(orig["text"], TEXT);
}

#[test]
fn bad_input_changes_nothing() {
    let t = T::new();
    let rev = t.rev();
    let long = "x".repeat(100_000);
    for texts in [vec!["a", "b"], vec!["a", "b", "c", "d"], vec!["", " ", ""], vec!["a", "b", &long], vec![]] {
        assert_eq!(t.texts(&texts, &rev).unwrap_err(), EditError::Invalid, "{texts:?}");
    }
    assert_eq!(t.stored(TRANSCRIPT)["segments"], segs());
    assert!(!t.s.folder.join(e::TRANSCRIPT_ORIGINAL).exists());
}

#[test]
fn changes_made_meanwhile_are_not_overwritten() {
    let mut t = T::new();
    let rev = t.rev();
    t.s.save_transcript("Moi: nouveau\n", &json!([{"start": 1.0, "end": 2.5, "speaker": "Moi", "text": "new"}]));
    assert_eq!(t.texts(&["old"], &rev).unwrap_err(), EditError::Stale);
    assert_eq!(t.texts(&["a"], "").unwrap_err(), EditError::Stale);
    assert_eq!(t.stored(TRANSCRIPT)["segments"][0]["text"], "new");
}

#[test]
fn session_in_use_is_refused() {
    let mut t = T::new();
    let rev = t.rev();
    assert!(t.s.claim()); // the engine works on it
    assert_eq!(t.texts(&["a", "b", "c"], &rev).unwrap_err(), EditError::Busy);
    assert_eq!(t.minutes("x", &rev).unwrap_err(), EditError::Busy);
    assert_eq!(t.speaker("Moi", "Ali", &rev).unwrap_err(), EditError::Busy);
    assert_eq!(t.title("T").unwrap_err(), EditError::Busy);
    t.s.release();
    assert_eq!(t.stored(TRANSCRIPT)["segments"], segs());
}

#[test]
fn lock_is_given_back_after_every_edit() {
    let mut t = T::new();
    let rev = t.rev();
    t.title("T").unwrap();
    t.texts(&["a"], &rev).unwrap_err(); // refused
    t.texts(&["a", "b", "c"], &rev).unwrap();
    assert!(t.s.claim(), "nobody kept the lock");
    t.s.release();
}

#[test]
fn unknown_meeting() {
    let t = T::new();
    for id in ["../x", "", "nope"] {
        let r = e::edit(t.root(), id, |s| e::set_title(s, "t"));
        assert_eq!(r.unwrap_err(), EditError::Missing);
    }
    assert_eq!(EditError::Missing.code(), "missing");
}

// ---------------------------------------------------------------- speakers
#[test]
fn rename_everywhere() {
    let t = T::new();
    let m = t.speaker("Moi", "  Alireza ", &t.rev()).unwrap();
    assert_eq!(m.speakers, ["Alireza", "Autres"]);
    assert_eq!(m.transcript.matches("Alireza: ").count(), 2);
    assert!(!m.transcript.contains("Moi:"));
}

#[test]
fn same_name_merges() {
    let t = T::new();
    assert_eq!(t.speaker("Autres", "Moi", &t.rev()).unwrap().speakers, ["Moi"]);
}

#[test]
fn names_that_would_break_the_text_are_refused() {
    let t = T::new();
    let rev = t.rev();
    let long = "x".repeat(41);
    for (old, new) in
        [("Moi", ""), ("Moi", "  "), ("Moi", "A: B"), ("Moi", "[00:01] X"), ("Moi", &long), ("Inconnu", "X")]
    {
        assert_eq!(t.speaker(old, new, &rev).unwrap_err(), EditError::Invalid, "{old} -> {new}");
    }
    assert_eq!(t.stored(TRANSCRIPT)["segments"], segs());
}

// -------------------------------------------------------- minutes and title
#[test]
fn edit_minutes() {
    let t = T::new();
    let m = t.minutes("  Points clés\r\n- un  \r\n\n", &t.rev()).unwrap();
    assert_eq!(m.summary, "Points clés\n- un\n");
    let d = t.stored(MINUTES);
    assert_eq!((d["truncated"].as_bool(), d["edited"].as_bool()), (Some(true), Some(true)));
    assert_eq!(t.stored(e::MINUTES_ORIGINAL)["text"], "Compte-rendu\n");
}

#[test]
fn minutes_cannot_be_emptied() {
    let t = T::new();
    let rev = t.rev();
    for bad in ["", " \n ", &"x".repeat(300_000)] {
        assert_eq!(t.minutes(bad, &rev).unwrap_err(), EditError::Invalid);
    }
    assert_eq!(t.m().summary, "Compte-rendu\n");
}

#[test]
fn edited_text_changes_the_revision() {
    let t = T::new();
    let rev = t.rev();
    assert_ne!(t.minutes("Autre", &rev).unwrap().rev, rev);
    assert_eq!(t.minutes("Encore", &rev).unwrap_err(), EditError::Stale);
}

#[test]
fn rename_meeting() {
    let t = T::new();
    assert_eq!(t.title("  Point\nhebdo\u{0} ").unwrap().meeting.title, "Point hebdo");
    assert_eq!(library::meetings(t.root())[0].title, "Point hebdo");
    assert_eq!(t.title("").unwrap().meeting.title, "");
    assert_eq!(t.title(&"x".repeat(121)).unwrap_err(), EditError::Invalid);
    // renaming does not make the text "stale"
    assert_eq!(t.title("A").unwrap().rev, t.rev());
}

#[test]
fn invisible_characters_are_cleaned() {
    assert_eq!(e::one_line("a\u{200b}b\u{a0}c\u{2028}d\u{7}e", 40).unwrap(), "a b c d e");
    assert_eq!(e::one_line("é ü 日本", 40).unwrap(), "é ü 日本");
}

#[test]
fn a_list_is_one_line_of_entries() {
    use meetingai_core::editing::list;
    assert_eq!(list(" Marc \r\n\n  Julie,\tDRH \n", 100).unwrap(), "Marc ; Julie, DRH");
    assert_eq!(list("", 100).unwrap(), "");
    assert_eq!(list("ab\ncd", 7).unwrap(), "ab ; cd");
    assert_eq!(list("ab\ncde", 7), Err(EditError::Invalid));
}

#[test]
fn unfinished_minutes_resume_with_the_minutes() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Session::create(d.path(), "meeting", "2026-01-02_03-04-05").unwrap();
    s.save_transcript("Moi: Bonjour\n", &json!([]));
    s.update([("state", json!("summarized")), ("active", json!("llm"))]);
    assert_eq!(s.next_stage(), Some(3));
    s.update([("active", json!("asr"))]);
    assert_eq!(s.next_stage(), None, "no audio to transcribe");
    std::fs::remove_file(s.folder.join("transcript.json")).unwrap();
    s.update([("active", json!("llm"))]);
    assert_eq!(s.next_stage(), None);
}
