//! The transcription rules with a fake engine: lines, both tracks, cancel,
//! pause, the meeting folder and the exports.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use meetingai_core::text::Segment;
use meetingai_core::Session;
use serde_json::{json, Value};
use transcribe::session::Exports;
use transcribe::{
    group, lines, merge, transcribe_session, transcribe_track, Asr, Cancelled, Control, Event, Options, Piece, Vad,
    RATE,
};

/// Says "uN" for the Nth utterance, over its whole length; can cancel or
/// pause the run after a given call.
struct Fake {
    calls: usize,
    seen: Vec<f64>,
    /// RMS level of the audio of each call.
    levels: Vec<f32>,
    ctl: Option<Arc<Control>>,
    cancel_after: Option<usize>,
    pause_after: Option<usize>,
    silent: bool,
    fail: bool,
}

impl Fake {
    fn new() -> Self {
        Self {
            calls: 0,
            seen: vec![],
            levels: vec![],
            ctl: None,
            cancel_after: None,
            pause_after: None,
            silent: false,
            fail: false,
        }
    }
}

impl Asr for Fake {
    fn name(&self) -> String {
        "fake".into()
    }
    fn transcribe(&mut self, pcm: &[f32], _: &Options) -> Result<Vec<Piece>> {
        self.calls += 1;
        let secs = pcm.len() as f64 / RATE;
        self.seen.push(secs);
        self.levels.push(rms(pcm));
        if let (Some(c), Some(n)) = (&self.ctl, self.cancel_after) {
            if self.calls == n {
                c.cancel.store(true, Ordering::SeqCst);
            }
        }
        if let (Some(c), Some(n)) = (&self.ctl, self.pause_after) {
            if self.calls == n {
                c.pause.store(true, Ordering::SeqCst);
            }
        }
        if self.fail {
            anyhow::bail!("panne du moteur");
        }
        if self.silent {
            return Ok(vec![Piece { start: 0.0, end: secs, text: "   ".into() }]);
        }
        Ok(vec![Piece { start: 0.0, end: secs + 5.0, text: format!(" u{} ", self.calls) }])
    }
}

/// Speech where the test says.
struct FakeVad(Vec<(f64, f64)>);

impl Vad for FakeVad {
    fn speech(&mut self, _: &[f32], _: &Options) -> Result<Vec<(f64, f64)>> {
        Ok(self.0.clone())
    }
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn opts() -> Options {
    Options { gap: 1.5, ..Options::default() }
}

fn seg(start: f64, end: f64, speaker: &str, text: &str) -> Segment {
    Segment { start, end, speaker: speaker.into(), text: text.into() }
}

fn silence(seconds: f64) -> Vec<f32> {
    vec![0.0; (seconds * RATE) as usize]
}

#[test]
fn group_joins_close_parts_and_cuts_long_ones() {
    assert_eq!(group(&[(0.0, 2.0), (3.0, 4.0), (6.0, 7.0)], 1.5, 28.0), vec![(0.0, 4.0), (6.0, 7.0)]);
    // joining would pass 28 s: a new utterance
    assert_eq!(group(&[(0.0, 20.0), (20.5, 30.0)], 1.5, 28.0), vec![(0.0, 20.0), (20.5, 30.0)]);
    // one part of 60 s: 28 + 28 + 4
    assert_eq!(group(&[(0.0, 60.0)], 1.5, 28.0), vec![(0.0, 28.0), (28.0, 56.0), (56.0, 60.0)]);
    assert!(group(&[], 1.5, 28.0).is_empty());
}

#[test]
fn a_pause_longer_than_gap_starts_a_new_line() {
    let p = |s: f64, e: f64, t: &str| Piece { start: s, end: e, text: t.into() };
    let out = lines(
        &[p(0.0, 2.0, " Bonjour"), p(3.5, 4.0, "à tous "), p(5.6, 6.0, "Merci"), p(7.0, 8.0, "  ")],
        1.5,
        "Autres",
    );
    assert_eq!(out, vec![seg(0.0, 4.0, "Autres", "Bonjour à tous"), seg(5.6, 6.0, "Autres", "Merci")]);
    assert!(lines(&[], 1.5, "x").is_empty());
}

#[test]
fn the_end_of_a_sentence_starts_a_new_line() {
    let p = |s: f64, e: f64, t: &str| Piece { start: s, end: e, text: t.into() };
    let out = lines(
        &[
            p(0.0, 2.0, "Bonjour à tous."),
            p(2.0, 3.0, "Vous allez bien ?"),
            p(3.0, 4.0, "Oui !"),
            p(4.0, 5.0, "Alors…"),
            p(5.0, 6.0, "on commence"),
            p(6.0, 7.0, "tout de suite"),
        ],
        1.5,
        "Autres",
    );
    let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["Bonjour à tous.", "Vous allez bien ?", "Oui !", "Alors…", "on commence tout de suite"]);
    assert_eq!((out[4].start, out[4].end), (5.0, 7.0));
}

#[test]
fn a_line_stops_before_30_s() {
    let p = |s: f64, e: f64, t: &str| Piece { start: s, end: e, text: t.into() };
    // no full stop for 40 s: a new line where the next piece would pass 30 s
    let out = lines(&[p(0.0, 10.0, "a"), p(10.0, 20.0, "b"), p(20.0, 30.0, "c"), p(30.0, 40.0, "d")], 1.5, "Autres");
    let got: Vec<(f64, f64, &str)> = out.iter().map(|s| (s.start, s.end, s.text.as_str())).collect();
    assert_eq!(got, [(0.0, 30.0, "a b c"), (30.0, 40.0, "d")]);
}

#[test]
fn track_times_are_from_the_start_of_the_audio() {
    let mut asr = Fake::new();
    let mut vad = FakeVad(vec![(1.0, 3.0), (10.0, 12.0)]);
    let mut events = vec![];
    let ctl = Control::default();
    let pcm = silence(20.0);
    let out =
        transcribe_track(&mut asr, Some(&mut vad), &pcm, "Moi", &opts(), &ctl, &mut |e| events.push(e), 0.0, 20.0)
            .unwrap();
    // utterances only, at their place; the fake's +5 s end is cut at the utterance end
    assert_eq!(asr.seen, vec![2.0, 2.0]);
    assert_eq!(out, vec![seg(1.0, 3.0, "Moi", "u1"), seg(10.0, 12.0, "Moi", "u2")]);
    // each line sent once, in order, and progress grows to the end of the last utterance
    let sent: Vec<_> =
        events.iter().filter_map(|e| if let Event::Line(l) = e { Some(l.clone()) } else { None }).collect();
    assert_eq!(sent, out);
    let prog: Vec<f64> =
        events.iter().filter_map(|e| if let Event::Progress(p) = e { Some(*p) } else { None }).collect();
    assert_eq!(prog, vec![0.15, 0.6]);
    assert_eq!(events[0], Event::Track { speaker: "Moi".into(), seconds: 20.0 });
}

#[test]
fn without_vad_the_audio_goes_in_28_s_windows() {
    let mut asr = Fake::new();
    let o = Options { vad: false, ..opts() };
    let out =
        transcribe_track(&mut asr, None, &silence(60.0), "Autres", &o, &Control::default(), &mut |_| {}, 0.0, 0.0)
            .unwrap();
    assert_eq!(asr.seen, vec![28.0, 28.0, 4.0]);
    // windows touch each other, but a line stops before 30 s
    assert_eq!(
        out,
        vec![seg(0.0, 28.0, "Autres", "u1"), seg(28.0, 56.0, "Autres", "u2"), seg(56.0, 60.0, "Autres", "u3")]
    );
    // the setting wins over a VAD that is there
    let mut asr = Fake::new();
    let mut vad = FakeVad(vec![(1.0, 2.0)]);
    transcribe_track(&mut asr, Some(&mut vad), &silence(30.0), "A", &o, &Control::default(), &mut |_| {}, 0.0, 0.0)
        .unwrap();
    assert_eq!(asr.seen, vec![28.0, 2.0]);
}

#[test]
fn cancel_stops_between_utterances() {
    let ctl = Arc::new(Control::default());
    let mut asr = Fake { ctl: Some(ctl.clone()), cancel_after: Some(2), ..Fake::new() };
    let mut vad = FakeVad(vec![(0.0, 1.0), (5.0, 6.0), (10.0, 11.0), (15.0, 16.0)]);
    let r = transcribe_track(&mut asr, Some(&mut vad), &silence(20.0), "A", &opts(), &ctl, &mut |_| {}, 0.0, 0.0);
    assert!(r.unwrap_err().is::<Cancelled>());
    assert_eq!(asr.calls, 2);
    // cancelled before the start: no call at all
    let ctl = Control::default();
    ctl.cancel.store(true, Ordering::SeqCst);
    let mut asr = Fake::new();
    let r = transcribe_track(&mut asr, None, &silence(5.0), "A", &opts(), &ctl, &mut |_| {}, 0.0, 0.0);
    assert!(r.unwrap_err().is::<Cancelled>());
    assert_eq!(asr.calls, 0);
}

#[test]
fn pause_waits_and_resume_goes_on() {
    let ctl = Arc::new(Control::default());
    let mut asr = Fake { ctl: Some(ctl.clone()), pause_after: Some(1), ..Fake::new() };
    let mut vad = FakeVad(vec![(0.0, 1.0), (5.0, 6.0)]);
    let c2 = ctl.clone();
    let un = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        c2.pause.store(false, Ordering::SeqCst);
    });
    let mut events = vec![];
    let t = std::time::Instant::now();
    let out = transcribe_track(
        &mut asr,
        Some(&mut vad),
        &silence(10.0),
        "A",
        &opts(),
        &ctl,
        &mut |e| events.push(e),
        0.0,
        0.0,
    )
    .unwrap();
    un.join().unwrap();
    assert!(t.elapsed() >= Duration::from_millis(140));
    assert_eq!(out.len(), 2);
    let i = events.iter().position(|e| *e == Event::Paused).unwrap();
    assert_eq!(events[i + 1], Event::Resumed);
    // cancel while paused: stops without waiting for resume
    let ctl = Arc::new(Control::default());
    let mut asr = Fake { ctl: Some(ctl.clone()), pause_after: Some(1), ..Fake::new() };
    let c2 = ctl.clone();
    let k = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        c2.cancel.store(true, Ordering::SeqCst);
    });
    let mut vad = FakeVad(vec![(0.0, 1.0), (5.0, 6.0)]);
    let r = transcribe_track(&mut asr, Some(&mut vad), &silence(10.0), "A", &opts(), &ctl, &mut |_| {}, 0.0, 0.0);
    k.join().unwrap();
    assert!(r.unwrap_err().is::<Cancelled>());
    assert_eq!(asr.calls, 1);
}

#[test]
fn tracks_merge_by_time_others_first_on_a_tie() {
    let spk = vec![seg(0.0, 1.0, "Autres", "a"), seg(5.0, 6.0, "Autres", "c")];
    let mic = vec![seg(0.0, 1.0, "Moi", "b"), seg(3.0, 4.0, "Moi", "d")];
    let m = merge(spk, mic);
    let order: Vec<&str> = m.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(order, vec!["a", "b", "d", "c"]);
}

#[test]
fn options_come_from_the_python_settings() {
    let o = Options::default();
    assert_eq!(o.language.as_deref(), Some("fr"));
    assert_eq!((o.beam, o.gap, o.vad, o.timestamps), (1, 1.5, true, true));
    assert_eq!((o.no_speech, o.log_prob, o.compression_ratio), (0.6, -1.0, 2.4));
    assert_eq!((o.name_others.as_str(), o.name_me.as_str()), ("Autres", "Moi"));
    let mut c = meetingai_core::config::defaults();
    c.insert("language".into(), json!("auto"));
    c.insert("name_me".into(), json!("  "));
    c.insert("name_others".into(), json!("Client"));
    c.insert("beam_size".into(), json!(5));
    c.insert("initial_prompt".into(), json!("  Nicolas, Joséphine "));
    let o = Options::from_config(&c);
    assert_eq!(o.language, None);
    assert_eq!((o.name_others.as_str(), o.name_me.as_str()), ("Client", "Moi"));
    assert_eq!(o.beam, 1);
    assert_eq!(o.initial_prompt, "", "names would damage the transcript");
}

// ------------------------------------------------------------ meeting folder

/// 16 kHz mono 16-bit WAV, `seconds` long.
fn wav(path: &Path, seconds: f64) {
    let n = (seconds * RATE) as u32;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n * 2).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&16_000u32.to_le_bytes());
    b.extend_from_slice(&32_000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        b.extend_from_slice(&(((i as f32 * 0.05).sin() * 3000.0) as i16).to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

/// 16 kHz mono 16-bit WAV of these samples.
fn wav_of(path: &Path, x: &[f32]) {
    let n = x.len() as u32;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n * 2).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32.to_le_bytes(), [1, 0, 1, 0], 16_000u32.to_le_bytes(), 32_000u32.to_le_bytes(), [2, 0, 16, 0]] {
        b.extend_from_slice(&v);
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(n * 2).to_le_bytes());
    for v in x {
        b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

/// The others (noise bursts, as speech) on the PC track; the mic hears
/// them 100 ms later, quieter: a meeting on speakers.
fn echoing(seconds: usize) -> (Vec<f32>, Vec<f32>) {
    let mut s = 3u64;
    let pc: Vec<f32> = (0..seconds * 16_000)
        .map(|i| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let v = ((s >> 33) as f32 / (1u64 << 31) as f32) - 0.5;
            if (i / 8000) % 3 != 2 {
                v * 0.8
            } else {
                0.0
            }
        })
        .collect();
    let mic = (0..pc.len()).map(|i| if i >= 1600 { 0.3 * pc[i - 1600] } else { 0.0 }).collect();
    (pc, mic)
}

fn meeting(root: &Path, spk: Option<f64>, mic: Option<f64>) -> Session {
    let mut s = Session::create(root, "meeting", "2026-12-20_10-00-00").unwrap();
    if let Some(sec) = spk {
        wav(&s.folder.join("meeting_2026-12-20_10-00-00_speaker.wav"), sec);
    }
    if let Some(sec) = mic {
        wav(&s.folder.join("meeting_2026-12-20_10-00-00_mic.wav"), sec);
    }
    s.update([("state", json!("recorded")), ("active", Value::Null)]);
    assert!(s.claim());
    s
}

fn all_exports(dir: &Path) -> Exports {
    Exports {
        dir: dir.to_path_buf(),
        prefix: "meeting".into(),
        merged_txt: true,
        speaker_txt: true,
        json: true,
        srt: true,
    }
}

#[test]
fn a_meeting_gets_its_transcript_and_the_python_exports() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(8.0), Some(6.0));
    let out = tmp.path().join("out");
    let mut asr = Fake::new();
    let mut vad = FakeVad(vec![(0.5, 2.0), (4.0, 5.0)]);
    let mut events = vec![];
    let saved = transcribe_session(
        &mut s,
        &mut asr,
        Some(&mut vad),
        &opts(),
        Some(&all_exports(&out)),
        &Control::default(),
        &mut |e| events.push(e),
    )
    .unwrap();
    // Autres: u1, u2; Moi: u3, u4; merged by time
    assert_eq!(saved.counts, (2, 2));
    assert_eq!(saved.text, "[00:00] Autres: u1\n[00:00] Moi: u3\n[00:04] Autres: u2\n[00:04] Moi: u4\n");
    // progress over both tracks (14 s): 2/14, 5/14, (8+2)/14, (8+5)/14
    let prog: Vec<f64> =
        events.iter().filter_map(|e| if let Event::Progress(p) = e { Some(*p) } else { None }).collect();
    let want = [2.0 / 14.0, 5.0 / 14.0, 10.0 / 14.0, 13.0 / 14.0];
    assert!(prog.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9), "{prog:?}");

    // the folder, as the Python app reads it
    let back = Session::load(&s.folder).unwrap();
    assert_eq!(back.state(), "transcribed");
    assert_eq!(back.active(), None);
    let (text, segs) = back.transcript().unwrap();
    assert_eq!(text, saved.text);
    assert_eq!(segs[0], json!({"start": 0.5, "end": 2.0, "speaker": "Autres", "text": "u1"}));

    let mut names: Vec<String> =
        std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "meeting_2026-12-20_10-00-00.srt",
            "meeting_2026-12-20_10-00-00_Autres.txt",
            "meeting_2026-12-20_10-00-00_Moi.txt",
            "meeting_2026-12-20_10-00-00_segments.json",
            "meeting_2026-12-20_10-00-00_transcript.txt",
        ]
    );
    assert_eq!(saved.exports.len(), 5);
    let read = |n: &str| std::fs::read_to_string(out.join(format!("meeting_2026-12-20_10-00-00{n}"))).unwrap();
    assert_eq!(read("_Moi.txt"), "[00:00] Moi: u3\n[00:04] Moi: u4\n");
    assert!(read(".srt").starts_with("1\n00:00:00,500 --> 00:00:02,000\nAutres: u1\n\n2\n"));
    let j: Value = serde_json::from_str(&read("_segments.json")).unwrap();
    assert_eq!(j["session"], "2026-12-20_10-00-00");
    assert_eq!(j["segments"].as_array().unwrap().len(), 4);
}

#[test]
fn exports_follow_the_settings_and_never_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let x = Exports { merged_txt: true, ..all_exports(&out) };
    let x = Exports { speaker_txt: false, json: false, srt: false, ..x };
    for _ in 0..2 {
        let mut s = meeting(tmp.path(), Some(3.0), None);
        let mut vad = FakeVad(vec![(0.0, 1.0)]);
        transcribe_session(
            &mut s,
            &mut Fake::new(),
            Some(&mut vad),
            &opts(),
            Some(&x),
            &Control::default(),
            &mut |_| {},
        )
        .unwrap();
        s.release();
        // same folder name: the second meeting reuses it, as a re-transcription would
        std::fs::remove_dir_all(&s.folder).unwrap();
    }
    let mut names: Vec<String> =
        std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["meeting_2026-12-20_10-00-00_transcript.txt", "meeting_2026-12-20_10-00-00_transcript_2.txt"]);
}

#[test]
fn no_timestamps_when_the_setting_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(3.0), None);
    let o = Options { timestamps: false, ..opts() };
    let mut vad = FakeVad(vec![(0.0, 1.0)]);
    let saved =
        transcribe_session(&mut s, &mut Fake::new(), Some(&mut vad), &o, None, &Control::default(), &mut |_| {})
            .unwrap();
    assert_eq!(saved.text, "Autres: u1\n");
    assert!(saved.exports.is_empty());
}

#[test]
fn no_speech_is_an_error_and_the_meeting_stays_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(3.0), Some(3.0));
    let mut asr = Fake { silent: true, ..Fake::new() };
    let mut vad = FakeVad(vec![(0.0, 1.0)]);
    let e = transcribe_session(&mut s, &mut asr, Some(&mut vad), &opts(), None, &Control::default(), &mut |_| {})
        .unwrap_err();
    assert_eq!(e.to_string(), "Aucune parole détectée dans les fichiers.");
    assert!(e.is::<transcribe::NoSpeech>());
    let back = Session::load(&s.folder).unwrap();
    assert_eq!(back.active(), Some(&json!("asr")));
    assert_eq!(back.state(), "recorded");
    assert!(back.transcript().is_none());
}

#[test]
fn on_speakers_whisper_hears_the_mic_without_the_echo() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), None, None);
    let (pc, mic) = echoing(20);
    wav_of(&s.folder.join("meeting_2026-12-20_10-00-00_speaker.wav"), &pc);
    wav_of(&s.folder.join("meeting_2026-12-20_10-00-00_mic.wav"), &mic);
    let before = std::fs::read(s.folder.join("meeting_2026-12-20_10-00-00_mic.wav")).unwrap();
    let mut asr = Fake::new();
    let mut events = Vec::new();
    transcribe_session(&mut s, &mut asr, None, &opts(), None, &Control::default(), &mut |e| events.push(e)).unwrap();
    // the PC track first, as it is; then the mic, its echo gone
    assert_eq!(asr.levels.len(), 2);
    let db = |a: f32, b: f32| 20.0 * (a.max(1e-9) / b).log10();
    assert!(db(asr.levels[0], rms(&pc)).abs() < 0.5, "{:?}", asr.levels);
    assert!(db(asr.levels[1], rms(&mic)) < -20.0, "{:?} vs {}", asr.levels, rms(&mic));
    // the page hears it, before the transcription starts
    let at = |f: &dyn Fn(&Event) -> bool| events.iter().position(f).unwrap();
    let removing = at(&|e| *e == Event::RemovingEcho);
    let removed = at(&|e| matches!(e, Event::EchoRemoved { .. }));
    assert!(removing < removed && removed < at(&|e| matches!(e, Event::Track { .. })), "{events:?}");
    let Event::EchoRemoved { before_db, after_db } = events[removed] else { unreachable!() };
    assert!(after_db < before_db - 20.0, "{before_db} {after_db}");
    // the recording itself is kept as it was
    assert_eq!(std::fs::read(s.folder.join("meeting_2026-12-20_10-00-00_mic.wav")).unwrap(), before);
}

#[test]
fn one_track_is_transcribed_as_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, mic) = echoing(6);
    for track in ["speaker", "mic"] {
        let mut s = meeting(&tmp.path().join(track), None, None);
        wav_of(&s.folder.join(format!("meeting_2026-12-20_10-00-00_{track}.wav")), &mic);
        let mut asr = Fake::new();
        let mut events = Vec::new();
        transcribe_session(&mut s, &mut asr, None, &opts(), None, &Control::default(), &mut |e| events.push(e))
            .unwrap();
        assert!((asr.levels[0] - rms(&mic)).abs() < 1e-3, "{track}: {:?}", asr.levels);
        assert!(!events.contains(&Event::RemovingEcho), "{track}");
    }
}

#[test]
fn cancel_while_the_echo_is_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), None, None);
    let (pc, mic) = echoing(6);
    wav_of(&s.folder.join("meeting_2026-12-20_10-00-00_speaker.wav"), &pc);
    wav_of(&s.folder.join("meeting_2026-12-20_10-00-00_mic.wav"), &mic);
    let ctl = Control::default();
    let mut asr = Fake::new();
    let e = transcribe_session(&mut s, &mut asr, None, &opts(), None, &ctl, &mut |e| {
        if e == Event::RemovingEcho {
            ctl.cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap_err();
    assert!(e.is::<Cancelled>(), "{e}");
    assert_eq!(asr.calls, 0, "nothing transcribed");
    assert_eq!(Session::load(&s.folder).unwrap().active(), None);
}

#[test]
fn a_meeting_without_audio_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), None, None);
    let e = transcribe_session(&mut s, &mut Fake::new(), None, &opts(), None, &Control::default(), &mut |_| {})
        .unwrap_err();
    assert!(e.to_string().contains("Aucun enregistrement"));
    assert_eq!(Session::load(&s.folder).unwrap().active(), None);
}

#[test]
fn cancel_leaves_the_old_transcript_and_nothing_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(10.0), None);
    let old = json!([{"start": 0.0, "end": 1.0, "speaker": "Autres", "text": "ancien"}]);
    assert!(s.save_transcript("[00:00] Autres: ancien\n", &old));
    let ctl = Arc::new(Control::default());
    let mut asr = Fake { ctl: Some(ctl.clone()), cancel_after: Some(1), ..Fake::new() };
    let mut vad = FakeVad(vec![(0.0, 1.0), (5.0, 6.0)]);
    let e = transcribe_session(&mut s, &mut asr, Some(&mut vad), &opts(), None, &ctl, &mut |_| {}).unwrap_err();
    assert!(e.is::<Cancelled>());
    let back = Session::load(&s.folder).unwrap();
    assert_eq!(back.active(), None);
    assert_eq!(back.transcript().unwrap().0, "[00:00] Autres: ancien\n");
}

#[test]
fn a_hand_edited_transcript_is_kept_before_it_is_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(3.0), None);
    let edited = json!({"text": "corrigé à la main\n", "segments": [], "edited": true});
    std::fs::write(s.folder.join("transcript.json"), serde_json::to_vec(&edited).unwrap()).unwrap();
    let mut vad = FakeVad(vec![(0.0, 1.0)]);
    let saved =
        transcribe_session(&mut s, &mut Fake::new(), Some(&mut vad), &opts(), None, &Control::default(), &mut |_| {})
            .unwrap();
    let kept = saved.kept_edit.unwrap();
    assert_eq!(kept.file_name().unwrap(), "transcript.edited.json");
    let k: Value = serde_json::from_slice(&std::fs::read(kept).unwrap()).unwrap();
    assert_eq!(k["text"], "corrigé à la main\n");
    // a machine transcript is simply replaced
    let mut vad = FakeVad(vec![(0.0, 1.0)]);
    let again =
        transcribe_session(&mut s, &mut Fake::new(), Some(&mut vad), &opts(), None, &Control::default(), &mut |_| {})
            .unwrap();
    assert!(again.kept_edit.is_none());
}

#[test]
fn an_engine_failure_leaves_the_meeting_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(3.0), None);
    let mut asr = Fake { fail: true, ..Fake::new() };
    let mut vad = FakeVad(vec![(0.0, 1.0)]);
    let e = transcribe_session(&mut s, &mut asr, Some(&mut vad), &opts(), None, &Control::default(), &mut |_| {})
        .unwrap_err();
    assert_eq!(e.to_string(), "panne du moteur");
    assert_eq!(Session::load(&s.folder).unwrap().active(), Some(&json!("asr")));
}

#[test]
fn only_the_exports_asked_are_written_and_short_lines_last_1_s_in_srt() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let x = Exports { merged_txt: false, speaker_txt: false, json: false, ..all_exports(&out) };
    let mut s = meeting(tmp.path(), Some(3.0), None);
    // a 0.3 s utterance
    let mut vad = FakeVad(vec![(1.0, 1.3)]);
    transcribe_session(&mut s, &mut Fake::new(), Some(&mut vad), &opts(), Some(&x), &Control::default(), &mut |_| {})
        .unwrap();
    let names: Vec<String> =
        std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["meeting_2026-12-20_10-00-00.srt"]);
    let srt = std::fs::read_to_string(out.join("meeting_2026-12-20_10-00-00.srt")).unwrap();
    assert_eq!(srt, "1\n00:00:01,000 --> 00:00:02,000\nAutres: u1\n\n");
}

#[test]
fn exports_come_from_the_python_settings() {
    let mut c = meetingai_core::config::defaults();
    // absolute on every OS ("/abs/out" is not absolute on Windows)
    let out = std::env::temp_dir().join("meetingai-out");
    c.insert("output_dir".into(), json!(out.to_string_lossy()));
    c.insert("file_prefix".into(), json!(" "));
    c.insert("save_srt".into(), json!(true));
    let x = Exports::from_config(&c);
    assert_eq!(x.dir, out);
    assert_eq!(x.prefix, "meeting");
    assert_eq!((x.merged_txt, x.speaker_txt, x.json, x.srt), (true, true, false, true));
}

/// Says the given pieces, one second each, a list per utterance.
struct Says(Vec<Vec<&'static str>>);

impl Asr for Says {
    fn name(&self) -> String {
        "says".into()
    }
    fn transcribe(&mut self, _: &[f32], _: &Options) -> Result<Vec<Piece>> {
        let t = self.0.remove(0);
        Ok((0..).zip(t).map(|(i, t)| Piece { start: i as f64, end: i as f64 + 1.0, text: t.into() }).collect())
    }
}

#[test]
fn what_whisper_invents_is_left_out_and_counted() {
    let mut asr = Says(vec![
        vec!["Bonjour.", "..."],
        vec!["Sous-titrage Société Radio-Canada"],
        vec!["On y va.", "On y va.", "On y va.", "On y va."],
        vec!["Merci."],
    ]);
    let mut vad = FakeVad(vec![(0.0, 4.0), (10.0, 14.0), (20.0, 24.0), (30.0, 34.0)]);
    let mut events = Vec::new();
    let out = transcribe_track(
        &mut asr,
        Some(&mut vad),
        &silence(40.0),
        "Autres",
        &opts(),
        &Control::default(),
        &mut |e| events.push(e),
        0.0,
        40.0,
    )
    .unwrap();
    let want = vec![
        seg(0.0, 1.0, "Autres", "Bonjour."),
        seg(20.0, 21.0, "Autres", "On y va."),
        seg(30.0, 31.0, "Autres", "Merci."),
    ];
    assert_eq!(out, want);
    // the page got the same lines, and the count came once
    let shown: Vec<Segment> =
        events.iter().filter_map(|e| if let Event::Line(l) = e { Some(l.clone()) } else { None }).collect();
    assert_eq!(shown, want);
    let counts: Vec<_> = events.iter().filter(|e| matches!(e, Event::Removed { .. })).collect();
    let removed = transcribe::clean::Removed { invented: 2, repeats: 3 };
    assert_eq!(counts, [&Event::Removed { speaker: "Autres".into(), removed }]);
}

#[test]
fn the_same_answer_through_the_meeting_is_not_a_loop() {
    let mut asr = Says(vec![vec!["Oui."]; 5]);
    let mut vad = FakeVad((0..5).map(|i| (i as f64 * 10.0, i as f64 * 10.0 + 2.0)).collect());
    let mut events = Vec::new();
    let ctl = Control::default();
    let pcm = silence(50.0);
    let out =
        transcribe_track(&mut asr, Some(&mut vad), &pcm, "Moi", &opts(), &ctl, &mut |e| events.push(e), 0.0, 50.0)
            .unwrap();
    assert_eq!(out.len(), 5);
    assert!(!events.iter().any(|e| matches!(e, Event::Removed { .. })));
}

#[test]
fn a_track_of_invented_phrases_only_is_no_speech() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), Some(3.0), None);
    let mut asr = Says(vec![vec!["Sous-titrage ST' 501"]]);
    let mut vad = FakeVad(vec![(0.0, 1.0)]);
    let e = transcribe_session(&mut s, &mut asr, Some(&mut vad), &opts(), None, &Control::default(), &mut |_| {})
        .unwrap_err();
    assert!(e.is::<transcribe::NoSpeech>());
}

#[test]
fn a_copy_without_the_echo_is_kept_for_the_player() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = meeting(tmp.path(), None, None);
    let (pc, mic) = echoing(20);
    let at = |n: &str| s.folder.join(format!("meeting_2026-12-20_10-00-00_{n}"));
    let (mic_wav, clean) = (at("mic.wav"), at("mic_clean.opus"));
    wav_of(&at("speaker.wav"), &pc);
    wav_of(&mic_wav, &mic);
    let run = |s: &mut Session| {
        transcribe_session(s, &mut Fake::new(), None, &opts(), None, &Control::default(), &mut |_| {}).unwrap();
    };
    run(&mut s);
    assert_eq!(s.playback().mic.as_ref(), Some(&clean));
    assert_eq!(s.audio().mic.as_ref(), Some(&mic_wav), "the recording is still the track");
    let heard = audio::decode_16k_mono(&clean).unwrap();
    assert!((heard.len() as i64 - mic.len() as i64).abs() < 400, "{} {}", heard.len(), mic.len());
    assert!(rms(&heard) < rms(&mic) / 10.0);
    let names: Vec<_> = std::fs::read_dir(&s.folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(!names.iter().any(|n| n.to_string_lossy().ends_with(".part")), "{names:?}");
    // the same meeting with a headset: no copy, and the old one goes
    let voice: Vec<f32> = mic.iter().map(|x| -x * 0.5).rev().collect();
    let quiet = vec![0.0; pc.len()];
    wav_of(&mic_wav, &voice);
    wav_of(&s.folder.join("meeting_2026-12-20_10-00-00_speaker.wav"), &quiet);
    run(&mut s);
    assert!(!clean.exists());
    assert_eq!(s.playback().mic.as_ref(), Some(&mic_wav));
}
