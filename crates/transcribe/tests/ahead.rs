//! Transcribing during the recording: the real helper loop and the real
//! client joined by pipes, on files written like a recording, with a fake
//! Whisper and a VAD that hears loud parts.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use audio::OpusWriter;
use meetingai_core::{config, Session};
use serde_json::{json, Value};
use transcribe::ahead::{key, serve, Ahead, Heard, Load, Recall};
use transcribe::{transcribe_session, Asr, Control, Options, Piece, Vad, RATE};

#[derive(Default)]
struct Knobs {
    calls: AtomicUsize,
    vads: AtomicUsize,
    asrs: AtomicUsize,
    no_gpu: AtomicBool,
    /// Another program fills the graphics card.
    full: AtomicBool,
    /// Whisper takes ten seconds and hears nothing of a stop.
    deaf: AtomicBool,
}

/// Its text says exactly which sound it got.
struct Fake(Arc<Knobs>, &'static str);

impl Asr for Fake {
    fn name(&self) -> String {
        self.1.into()
    }
    fn transcribe(&mut self, pcm: &[f32], o: &Options) -> Result<Vec<Piece>> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        if self.0.deaf.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(10));
        }
        let end = pcm.len() as f64 / RATE;
        Ok(vec![Piece { start: 0.1, end, text: format!("« {} »\n.", key(pcm, o)) }])
    }
}

/// Loud parts, by 0.1 s, joined when less than 0.5 s apart.
struct Loud;

impl Vad for Loud {
    fn speech(&mut self, pcm: &[f32], _: &Options) -> Result<Vec<(f64, f64)>> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for (i, c) in pcm.chunks(1600).enumerate() {
            let at = i as f64 / 10.0;
            if c.iter().any(|x| x.abs() > 0.1) {
                match out.last_mut() {
                    Some(l) if at - l.1 < 0.5 => l.1 = at + 0.1,
                    _ => out.push((at, at + 0.1)),
                }
            }
        }
        Ok(out)
    }
}

/// `seconds` of silence with a 2 s tone every 5 s, from `first`.
fn talk(seconds: f64, first: f64, hz: f64) -> Vec<f32> {
    (0..(seconds * RATE) as usize)
        .map(|i| {
            let t = i as f64 / RATE;
            let on = t >= first && (t - first) % 5.0 < 2.0;
            // the pitch moves: no two parts alike
            if on {
                0.4 * (t * (hz + t) * std::f64::consts::TAU).sin() as f32
            } else {
                0.0
            }
        })
        .collect()
}

fn session(dir: &Path) -> Session {
    Session::create(dir, "meeting", "2026-12-22_10-00-00").unwrap()
}

fn writer(s: &Session, tag: &str) -> OpusWriter {
    OpusWriter::create(&s.folder.join(format!("meeting_2026-12-22_10-00-00_{tag}.opus")), 24_000).unwrap()
}

/// The helper in a thread. `every` in seconds.
fn helper(folder: PathBuf, every: f64, k: &Arc<Knobs>) -> (Ahead, JoinHandle<Result<()>>) {
    let (from_app, to_helper) = std::io::pipe().unwrap();
    let (from_helper, to_app) = std::io::pipe().unwrap();
    let k = k.clone();
    let h = std::thread::spawn(move || {
        serve(
            from_app,
            to_app,
            Load {
                voices: None,
                room: &mut || !k.full.load(Ordering::SeqCst),
                vad: &mut || {
                    k.vads.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(Box::new(Loud) as Box<dyn Vad>))
                },
                asr: &mut || {
                    k.asrs.fetch_add(1, Ordering::SeqCst);
                    Ok((!k.no_gpu.load(Ordering::SeqCst)).then(|| Box::new(Fake(k.clone(), "fake")) as Box<dyn Asr>))
                },
            },
        )
    });
    let order = json!({"folder": folder, "settings": config::defaults(), "every": every, "grow": 0.0});
    (Ahead::connect(Box::new(to_helper), Box::new(from_helper), &order).unwrap(), h)
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn opts() -> Options {
    Options::from_config(&config::defaults())
}

/// The usual transcription: its lines, and (from memory, asked).
fn after(s: &mut Session, name: &'static str, heard: Heard) -> (Value, usize, usize, usize) {
    let k = Arc::new(Knobs::default());
    let mut fake = Fake(k.clone(), name);
    let mut asr = Recall::new(&mut fake, heard);
    let r = transcribe_session(s, &mut asr, Some(&mut Loud), &opts(), None, &Control::default(), &mut |_| {}).unwrap();
    let (reused, asked) = (asr.reused, asr.asked);
    (serde_json::to_value(&r.segments).unwrap(), reused, asked, k.calls.load(Ordering::SeqCst))
}

#[test]
fn the_transcript_is_the_same_and_most_of_it_is_already_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path());
    let (pc, me) = (talk(60.0, 0.5, 300.0), talk(60.0, 3.0, 420.0));
    let (mut a, mut b) = (writer(&s, "speaker"), writer(&s, "mic"));
    let k = Arc::new(Knobs::default());
    // recorded in three parts, the mic a little behind; a look after each
    let (ahead, h) = helper(s.folder.clone(), 0.2, &k);
    let mut at = 0;
    for (i, to) in [20.0, 35.0, 50.0].map(|t| (t * RATE) as usize).into_iter().enumerate() {
        a.write(&pc[at..to]).unwrap();
        b.write(&me[at.saturating_sub(4000)..to - 4000]).unwrap();
        at = to;
        let n = [5, 11, 17][i];
        until("a look", || k.calls.load(Ordering::SeqCst) >= n);
    }
    let heard = ahead.finish();
    h.join().unwrap().unwrap();
    a.write(&pc[at..]).unwrap();
    b.write(&me[at - 4000..]).unwrap();
    a.finish().unwrap();
    b.finish().unwrap();
    let calls = k.calls.load(Ordering::SeqCst);
    assert_eq!(heard.pieces.len(), calls, "each utterance once");
    let (with, reused, asked, new) = after(&mut s, "fake", heard);
    let (without, none, all, _) = after(&mut s, "fake", Heard::default());
    assert_eq!(with, without);
    assert_eq!((reused, new), (calls, asked - calls), "all that was heard serves");
    assert_eq!((none, all), (0, asked));
    assert!(asked >= 24 && reused >= 17, "{reused} of {asked}");
    // the texts survive the trip (quotes, new line, accents)
    assert!(with[0]["text"].as_str().unwrap().starts_with("« "), "{}", with[0]);
}

#[test]
fn the_last_seconds_wait() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path());
    // tones at 0-2, 5-7, 10-12, 15-17 of 20 s: the last one ends too late
    writer(&s, "speaker").finish().unwrap();
    let mut w = writer(&s, "speaker");
    w.write(&talk(20.0, 0.0, 300.0)).unwrap();
    let k = Arc::new(Knobs::default());
    let (ahead, h) = helper(s.folder.clone(), 0.1, &k);
    until("the look", || k.calls.load(Ordering::SeqCst) == 3);
    // nothing new is recorded (pause): no other look
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((k.calls.load(Ordering::SeqCst), k.vads.load(Ordering::SeqCst)), (3, 1));
    // a little more, nothing settled: Whisper is not loaded for it
    w.write(&vec![0.0; 16_000]).unwrap();
    until("the second look", || k.vads.load(Ordering::SeqCst) == 2);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(ahead.finish().pieces.len(), 3);
    h.join().unwrap().unwrap();
    assert_eq!(k.asrs.load(Ordering::SeqCst), 1);
}

#[test]
fn only_the_very_same_sound_settings_and_engine_are_recalled() {
    let pcm = talk(3.0, 0.0, 300.0);
    let mut other = pcm.clone();
    other[40_000] += 1e-6;
    let o = opts();
    let english = Options { language: Some("en".into()), ..o.clone() };
    let piece = vec![Piece { start: 0.0, end: 3.0, text: "mémoire".into() }];
    let heard =
        Heard { asr: "fake".into(), pieces: [(key(&pcm, &o), piece.clone())].into(), voices: Default::default() };
    let k = Arc::new(Knobs::default());
    let mut fake = Fake(k.clone(), "fake");
    let mut r = Recall::new(&mut fake, heard.clone());
    assert_eq!(r.transcribe(&pcm, &o).unwrap(), piece);
    assert_ne!(r.transcribe(&other, &o).unwrap(), piece);
    assert_ne!(r.transcribe(&pcm, &english).unwrap(), piece);
    assert_ne!(r.transcribe(&pcm[..47_999], &o).unwrap(), piece);
    assert_eq!((r.reused, r.asked), (1, 4));
    let mut cpu = Fake(k, "fake (CPU)");
    assert_ne!(Recall::new(&mut cpu, heard).transcribe(&pcm, &o).unwrap(), piece, "another engine");
}

#[test]
fn without_a_graphics_card_the_helper_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path());
    let mut w = writer(&s, "speaker");
    w.write(&talk(20.0, 0.0, 300.0)).unwrap();
    let k = Arc::new(Knobs::default());
    k.no_gpu.store(true, Ordering::SeqCst);
    let (ahead, h) = helper(s.folder.clone(), 0.1, &k);
    h.join().unwrap().unwrap(); // by itself
    assert_eq!(ahead.finish(), Heard::default());
}

#[test]
fn stop_is_heard_at_once_and_a_stuck_whisper_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path());
    let k = Arc::new(Knobs::default());
    // waiting for its next look
    let (ahead, h) = helper(s.folder.clone(), 60.0, &k);
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    ahead.finish();
    h.join().unwrap().unwrap();
    assert!(t.elapsed() < Duration::from_millis(800), "{:?}", t.elapsed());
    // the app closes: dropped without finish
    let (ahead, h) = helper(s.folder.clone(), 60.0, &k);
    drop(ahead);
    h.join().unwrap().unwrap();
    // busy for ten seconds
    let mut w = writer(&s, "speaker");
    w.write(&talk(20.0, 0.0, 300.0)).unwrap();
    k.deaf.store(true, Ordering::SeqCst);
    let (ahead, _h) = helper(s.folder.clone(), 0.1, &k);
    until("Whisper at work", || k.calls.load(Ordering::SeqCst) == 1);
    let t = Instant::now();
    assert!(ahead.finish().pieces.is_empty());
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
}

#[test]
fn unreadable_files_are_given_up_after_three_tries() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path());
    let p = s.folder.join("meeting_2026-12-22_10-00-00_speaker.opus");
    let k = Arc::new(Knobs::default());
    std::fs::write(&p, vec![7u8; 9000]).unwrap();
    let (ahead, h) = helper(s.folder.clone(), 0.05, &k);
    let t = Instant::now();
    let mut n = 9000;
    while !h.is_finished() {
        assert!(t.elapsed() < Duration::from_secs(20), "still trying");
        n += 1000;
        std::fs::write(&p, vec![7u8; n]).ok();
        std::thread::sleep(Duration::from_millis(20));
    }
    h.join().unwrap().unwrap();
    assert_eq!(ahead.finish(), Heard::default());
}

#[test]
fn a_full_card_puts_the_look_off() {
    let dir = tempfile::tempdir().unwrap();
    let s = session(dir.path());
    writer(&s, "speaker").write(&talk(20.0, 0.0, 300.0)).unwrap();
    let k = Arc::new(Knobs::default());
    k.full.store(true, Ordering::SeqCst);
    let (ahead, h) = helper(s.folder.clone(), 0.05, &k);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!((k.vads.load(Ordering::SeqCst), h.is_finished()), (0, false));
    // the game is closed: the same sound, nothing new recorded
    k.full.store(false, Ordering::SeqCst);
    until("the look", || k.calls.load(Ordering::SeqCst) == 3);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(ahead.finish().pieces.len(), 3);
    h.join().unwrap().unwrap();
}
