//! Telling voices apart with a fake model: people are sounds of one level.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use audio::OpusWriter;
use meetingai_core::{config, Session};
use serde_json::json;
use transcribe::ahead::{serve, Ahead, Load};
use transcribe::session::Exports;
use transcribe::voices::{alone, book, turns, Block, Book, Group, Known, Listen, Voices, Work};
use transcribe::{
    transcribe_session, transcribe_voices, Asr, Cancelled, Control, Event, Options, Piece, Saved, Vad, RATE,
};

const STEP: usize = 1600;

/// Person 0 at level 0.1, 1 at 0.2, 2 at 0.3…; None: silence. Read with
/// some room, for sound that went through Opus.
fn person(c: &[f32]) -> Option<usize> {
    let rms = (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt() * std::f32::consts::SQRT_2;
    (rms > 0.05).then(|| ((rms * 10.0).round() as usize).max(1) - 1)
}

/// (start, end, person) by 0.1 s.
fn runs(pcm: &[f32]) -> Vec<(f64, f64, usize)> {
    let mut out: Vec<(f64, f64, usize)> = Vec::new();
    for (i, c) in pcm.chunks(STEP).enumerate() {
        let at = i as f64 / 10.0;
        let Some(p) = person(c) else { continue };
        match out.last_mut() {
            Some(l) if l.2 == p && at - l.1 < 0.05 => l.1 = at + 0.1,
            _ => out.push((at, at + 0.1, p)),
        }
    }
    out
}

/// Numbers the people of a block backwards, so that only the fingerprints
/// tell who is who from one block to the next.
#[derive(Default)]
struct Fake {
    opened: AtomicUsize,
    blocks: AtomicUsize,
    fail: AtomicBool,
    cancel: Mutex<Option<Arc<Control>>>,
}

struct Ear<'a>(&'a Fake);

/// The trait wants a box that owns all: the fake is leaked by the tests.
impl Voices for &'static Fake {
    fn open(&self) -> Result<Box<dyn Listen>> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Ear(self)))
    }
}

impl Listen for Ear<'static> {
    fn listen(&mut self, pcm: &[f32], _: &dyn Fn() -> bool) -> Result<Block> {
        self.0.blocks.fetch_add(1, Ordering::SeqCst);
        if self.0.fail.load(Ordering::SeqCst) {
            bail!("modèle cassé");
        }
        if let Some(c) = &*self.0.cancel.lock().unwrap() {
            c.cancel.store(true, Ordering::SeqCst);
        }
        let r = runs(pcm);
        let here: Vec<usize> = r.iter().map(|x| x.2).collect::<BTreeSet<_>>().into_iter().rev().collect();
        let group = |p: usize| here.iter().position(|x| *x == p).unwrap();
        let groups = here
            .iter()
            .map(|&p| Group {
                seconds: r.iter().filter(|x| x.2 == p).map(|x| (x.1 - x.0) as f32).sum(),
                print: (0..10).map(|i| f32::from(u8::from(i == p))).collect(),
            })
            .collect();
        Ok(Block { groups, turns: r.iter().map(|x| (x.0, x.1, group(x.2))).collect() })
    }
}

fn fake() -> &'static &'static Fake {
    let f: &'static Fake = Box::leak(Box::new(Fake::default()));
    Box::leak(Box::new(f))
}

/// One piece per person's run: « p0 ».
struct Text;

impl Asr for Text {
    fn name(&self) -> String {
        "text".into()
    }
    fn transcribe(&mut self, pcm: &[f32], _: &Options) -> Result<Vec<Piece>> {
        Ok(runs(pcm).iter().map(|r| Piece { start: r.0, end: r.1, text: format!("p{}", r.2) }).collect())
    }
}

struct Loud;

impl Vad for Loud {
    fn speech(&mut self, pcm: &[f32], _: &Options) -> Result<Vec<(f64, f64)>> {
        Ok(runs(pcm).iter().map(|r| (r.0, r.1)).collect())
    }
}

/// (person, seconds) one after the other; 9 is silence.
fn talk(parts: &[(usize, f64)]) -> Vec<f32> {
    let mut out = Vec::new();
    for &(p, s) in parts {
        let level = if p == 9 { 0.0 } else { (p + 1) as f32 / 10.0 };
        out.extend((0..(s * RATE) as usize).map(|i| level * (i as f32 * 0.3).sin()));
    }
    out
}

fn meeting(dir: &Path, spk: Option<&[f32]>, mic: Option<&[f32]>) -> Session {
    let s = Session::create(dir, "meeting", "2026-12-22_10-00-00").unwrap();
    for (tag, pcm) in [("speaker", spk), ("mic", mic)] {
        if let Some(pcm) = pcm {
            let f = s.folder.join(format!("meeting_2026-12-22_10-00-00_{tag}.opus"));
            let mut w = OpusWriter::create(&f, 64_000).unwrap();
            w.write(pcm).unwrap();
            w.finish().unwrap();
        }
    }
    s
}

fn opts() -> Options {
    Options::from_config(&config::defaults())
}

fn go(s: &mut Session, f: &'static &'static Fake, x: Option<&Exports>, ctl: &Control) -> (Result<Saved>, Vec<Event>) {
    let mut ev = Vec::new();
    let w = Work { voices: f, known: &Known::new(), threads: 3, book: None };
    let r = transcribe_voices(s, &mut Text, Some(&mut Loud), Some(&w), &opts(), x, ctl, &mut |e| ev.push(e));
    (r, ev)
}

fn said(r: &Saved) -> Vec<String> {
    r.segments.iter().map(|g| format!("{}: {}", g.speaker, g.text)).collect()
}

#[test]
fn people_keep_their_number_over_all_blocks() {
    // one or two people in each block of a minute, not the same
    let pcm = talk(&[(1, 30.0), (0, 90.0), (2, 60.0), (1, 60.0), (0, 40.0)]);
    let f = fake();
    let w = Work { voices: f, known: &Known::new(), threads: 3, book: None };
    let t = turns(&w, &[&pcm], &|| false).unwrap().remove(0);
    assert_eq!(f.blocks.load(Ordering::SeqCst), 5);
    let v: Vec<usize> = t.iter().map(|t| t.voice).collect();
    // by who speaks most: person 0 130 s, person 1 90 s, person 2 60 s
    assert_eq!(v, [1, 0, 0, 2, 1, 0]);
    let at: Vec<f64> = t.iter().map(|t| t.start.round()).collect();
    assert_eq!(at, [0.0, 30.0, 60.0, 120.0, 180.0, 240.0]);
    assert!((t[5].end - 280.0).abs() < 0.2);
}

#[test]
fn several_voices_are_numbered_as_they_are_first_heard() {
    let dir = tempfile::tempdir().unwrap();
    // no pause between them: the line is cut where the voice changes
    let spk = talk(&[(2, 10.0), (0, 10.0), (2, 10.0), (9, 3.0), (0, 10.0)]);
    let mut s = meeting(dir.path(), Some(&spk), None);
    let (r, _) = go(&mut s, fake(), None, &Control::default());
    assert_eq!(said(&r.unwrap()), ["Intervenant 1: p2", "Intervenant 2: p0", "Intervenant 1: p2", "Intervenant 2: p0"]);
}

#[test]
fn a_track_with_one_voice_keeps_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let spk = talk(&[(2, 10.0), (0, 10.0), (9, 20.0)]);
    let mic = talk(&[(9, 25.0), (1, 12.0), (9, 3.0)]);
    let mut s = meeting(dir.path(), Some(&spk), Some(&mic));
    let (r, _) = go(&mut s, fake(), None, &Control::default());
    let r = r.unwrap();
    assert_eq!(said(&r)[..2], ["Intervenant 1: p2", "Intervenant 2: p0"]);
    assert!(r.segments[2..].iter().all(|g| g.speaker == "Moi"), "{:?}", r.segments);
}

#[test]
fn people_around_the_mic_come_after_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let room = talk(&[(9, 25.0), (1, 12.0), (3, 12.0)]);
    let far = talk(&[(2, 10.0), (0, 10.0), (9, 29.0)]);
    let mut s = meeting(dir.path(), Some(&far), Some(&room));
    let (r, _) = go(&mut s, fake(), None, &Control::default());
    let who: BTreeSet<String> = r.unwrap().segments.into_iter().map(|g| g.speaker).collect();
    let want = ["Intervenant 1", "Intervenant 2", "Intervenant 3 (salle)", "Intervenant 4 (salle)"];
    assert_eq!(who, want.map(String::from).into());
    // a meeting in the room only: no need to say so
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(9, 49.0)])), Some(&room));
    let (r, _) = go(&mut s, fake(), None, &Control::default());
    let who: BTreeSet<String> = r.unwrap().segments.into_iter().map(|g| g.speaker).collect();
    assert_eq!(who, ["Intervenant 1", "Intervenant 2"].map(String::from).into());
}

#[test]
fn each_person_gets_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 10.0), (0, 10.0), (2, 10.0)])), None);
    let x = Exports { dir: dir.path().join("out"), prefix: "m".into(), speaker_txt: true, ..Exports::default() };
    let r = go(&mut s, fake(), Some(&x), &Control::default()).0.unwrap();
    let names: Vec<String> = r.exports.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["m_2026-12-22_10-00-00_Intervenant 1.txt", "m_2026-12-22_10-00-00_Intervenant 2.txt"]);
    let t = std::fs::read_to_string(&r.exports[0]).unwrap();
    assert_eq!(t, "[00:00] Intervenant 1: p2\n[00:20] Intervenant 1: p2\n");
}

#[test]
fn a_broken_model_costs_only_the_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 10.0), (0, 10.0)])), None);
    let f = fake();
    f.fail.store(true, Ordering::SeqCst);
    let r = go(&mut s, f, None, &Control::default()).0.unwrap();
    assert_eq!(said(&r), ["Autres: p2 p0"]);
}

#[test]
fn cancel_stops_the_voices_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 700.0)])), None);
    let f = fake();
    let ctl = Arc::new(Control::default());
    *f.cancel.lock().unwrap() = Some(ctl.clone());
    let e = go(&mut s, f, None, &ctl).0.unwrap_err();
    assert!(e.is::<Cancelled>(), "{e:#}");
    assert!(f.blocks.load(Ordering::SeqCst) <= 3, "one for each thread at most");
    assert!(s.transcript().is_none());
}

fn person_print(p: usize) -> Group {
    Group { seconds: 20.0, print: (0..10).map(|i| f32::from(u8::from(i == p))).collect() }
}

fn with_book(s: &mut Session, book: Option<&Book>) -> Saved {
    let w = Work { voices: fake(), known: &Known::new(), threads: 3, book };
    transcribe_voices(s, &mut Text, Some(&mut Loud), Some(&w), &opts(), None, &Control::default(), &mut |_| {}).unwrap()
}

#[test]
fn people_already_known_have_their_name() {
    let mut b = Book::default();
    b.learn("Nicolas", false, "before", &person_print(0));
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 10.0), (0, 10.0), (3, 10.0)])), None);
    let r = with_book(&mut s, Some(&b));
    // the others are numbered without a gap
    assert_eq!(said(&r), ["Intervenant 1: p2", "Nicolas: p0", "Intervenant 2: p3"]);
    let kept = book::heard(&s.folder);
    assert_eq!(kept.keys().collect::<Vec<_>>(), ["Intervenant 1", "Intervenant 2", "Nicolas"]);
    assert!((kept["Nicolas"].seconds - 10.0).abs() < 0.5 && kept["Nicolas"].print[0] > 0.99);
    // no book: nobody is named, and the fingerprints go
    let r = with_book(&mut s, None);
    assert_eq!(said(&r), ["Intervenant 1: p2", "Intervenant 2: p0", "Intervenant 3: p3"]);
    assert!(!s.folder.join(book::FILE).exists());
}

#[test]
fn alone_on_the_call_someone_known_has_their_name() {
    // the names only: the echo removal changes the level of these tones
    let names = |r: &Saved| r.segments.iter().map(|g| g.speaker.clone()).collect::<BTreeSet<_>>();
    let want = |n: &[&str]| n.iter().map(|x| x.to_string()).collect::<BTreeSet<_>>();
    let mut b = Book::default();
    b.learn("Nicolas", false, "before", &person_print(0));
    b.learn("Marc", false, "before", &person_print(1));
    b.learn("Moi", true, "", &person_print(2));
    let dir = tempfile::tempdir().unwrap();
    // alone at the microphone is the user, even if they sound like Marc
    let (far, near) = (talk(&[(0, 12.0), (9, 14.0)]), talk(&[(9, 13.0), (1, 12.0), (9, 1.0)]));
    let mut s = meeting(dir.path(), Some(&far), Some(&near));
    assert_eq!(names(&with_book(&mut s, Some(&b))), want(&["Nicolas", "Moi"]));
    // so nobody on the call is the user
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 12.0), (9, 14.0)])), Some(&near));
    assert_eq!(names(&with_book(&mut s, Some(&b))), want(&["Autres", "Moi"]));
    // several around the microphone: the user is one of them
    let dir = tempfile::tempdir().unwrap();
    let room = talk(&[(9, 13.0), (2, 12.0), (3, 12.0)]);
    let mut s = meeting(dir.path(), Some(&talk(&[(0, 12.0), (9, 25.0)])), Some(&room));
    assert_eq!(names(&with_book(&mut s, Some(&b))), want(&["Nicolas", "Moi", "Intervenant 1 (salle)"]));
}

#[test]
fn the_user_records_their_voice_alone() {
    let take = |mic: Option<&[f32]>| {
        let dir = tempfile::tempdir().unwrap();
        let s = meeting(dir.path(), Some(&talk(&[(9, 16.0)])), mic);
        let w = Work { voices: fake(), known: &Known::new(), threads: 2, book: None };
        alone(&w, &s, &Control::default()).unwrap()
    };
    let v = take(Some(&talk(&[(1, 14.0), (9, 2.0)]))).unwrap();
    assert!(v.print[1] > 0.99 && v.seconds > 13.0);
    assert_eq!(take(Some(&talk(&[(1, 3.0), (9, 13.0)]))), None, "hardly spoke");
    assert_eq!(take(Some(&talk(&[(1, 9.0), (3, 7.0)]))), None, "two people");
    assert_eq!(take(None), None);
}

/// Whisper fails: no need to listen to the rest.
#[test]
fn whisper_failing_ends_the_voices() {
    struct Broken(&'static Fake);
    impl Asr for Broken {
        fn name(&self) -> String {
            "broken".into()
        }
        fn transcribe(&mut self, _: &[f32], _: &Options) -> Result<Vec<Piece>> {
            while self.0.blocks.load(Ordering::SeqCst) == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            bail!("panne")
        }
    }
    struct Slow(&'static Fake);
    impl Voices for Slow {
        fn open(&self) -> Result<Box<dyn Listen>> {
            Ok(Box::new(SlowEar(self.0)))
        }
    }
    struct SlowEar(&'static Fake);
    impl Listen for SlowEar {
        fn listen(&mut self, _: &[f32], _: &dyn Fn() -> bool) -> Result<Block> {
            self.0.blocks.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            Ok(Block::default())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 1200.0)])), None);
    let f = fake();
    let w = Work { voices: &Slow(f), known: &Known::new(), threads: 1, book: None };
    let ctl = Control::default();
    let r = transcribe_voices(&mut s, &mut Broken(f), None, Some(&w), &opts(), None, &ctl, &mut |_| {});
    assert_eq!(r.unwrap_err().to_string(), "panne");
    assert!(f.blocks.load(Ordering::SeqCst) <= 2, "{:?}", f.blocks);
}

#[test]
fn without_the_models_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = meeting(dir.path(), Some(&talk(&[(2, 10.0), (0, 10.0)])), None);
    let r = transcribe_session(&mut s, &mut Text, Some(&mut Loud), &opts(), None, &Control::default(), &mut |_| {});
    assert_eq!(said(&r.unwrap()), ["Autres: p2 p0"]);
}

/// The helper listens to whole blocks during the recording; the app then
/// only has the end to do, with the same result.
fn during_the_recording(wanted: bool) {
    let dir = tempfile::tempdir().unwrap();
    let pcm = talk(&[(1, 30.0), (0, 90.0), (2, 60.0), (1, 60.0), (0, 65.0)]);
    let mut s = meeting(dir.path(), Some(&pcm), None);
    let f = fake();
    let (from_app, to_helper) = std::io::pipe().unwrap();
    let (from_helper, to_app) = std::io::pipe().unwrap();
    let h = std::thread::spawn(move || {
        let load = Load {
            room: &mut || true,
            vad: &mut || Ok(Some(Box::new(Loud) as Box<dyn Vad>)),
            asr: &mut || Ok(Some(Box::new(Text) as Box<dyn Asr>)),
            voices: Some(f),
        };
        serve(from_app, to_app, load)
    });
    let mut set = config::defaults();
    set.insert("separate_voices".into(), json!(wanted));
    let order = json!({"folder": s.folder, "settings": set, "every": 0.05, "grow": 0.0});
    let ahead = Ahead::connect(Box::new(to_helper), Box::new(from_helper), &order).unwrap();
    let t = Instant::now();
    let n = if wanted { 4 } else { 0 };
    while t.elapsed() < Duration::from_secs(if wanted { 60 } else { 3 }) && f.blocks.load(Ordering::SeqCst) <= n {
        std::thread::sleep(Duration::from_millis(20));
        if wanted && f.blocks.load(Ordering::SeqCst) == n && t.elapsed() > Duration::from_secs(4) {
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    let heard = ahead.finish();
    h.join().unwrap().unwrap();
    assert_eq!(f.blocks.load(Ordering::SeqCst), n, "the last block may still change");
    assert_eq!(heard.voices.len(), n);
    let g = fake();
    let w = Work { voices: g, known: &heard.voices, threads: 3, book: None };
    let ctl = Control::default();
    let with = transcribe_voices(&mut s, &mut Text, Some(&mut Loud), Some(&w), &opts(), None, &ctl, &mut |_| {});
    assert_eq!(g.blocks.load(Ordering::SeqCst), 5 - n);
    let without = go(&mut s, fake(), None, &ctl).0.unwrap();
    assert_eq!(with.unwrap().segments, without.segments);
    let who: BTreeSet<String> = without.segments.into_iter().map(|g| g.speaker).collect();
    assert_eq!(who.len(), 3);
}

#[test]
fn most_of_it_is_done_during_the_recording() {
    during_the_recording(true);
}

#[test]
fn the_helper_leaves_voices_alone_when_not_wanted() {
    during_the_recording(false);
}

// ------------------------------------------------- the program of the models

/// This test program started again as `meetingai-voices`.
fn program(how: &str) -> transcribe::voices::remote::Remote {
    let me = std::env::current_exe().unwrap();
    let args = ["--exact", "plays_the_program", "--nocapture", "--include-ignored", "--skip", how];
    transcribe::voices::remote::Remote::new(&me, &args.map(Into::into))
}

/// Not a test: see [`program`].
#[test]
#[ignore]
fn plays_the_program() {
    let how = std::env::args().next_back().unwrap();
    let f = fake();
    match how.as_str() {
        "stops" => std::process::exit(3),
        "sleeps" => std::thread::sleep(Duration::from_secs(60)),
        "fails" => f.fail.store(true, Ordering::SeqCst),
        _ => println!("noise of a library\n{{\"warn\":\"for the log\"}}"),
    }
    println!(); // the test harness wrote the start of a line
    transcribe::voices::remote::serve(std::io::stdin().lock(), std::io::stdout(), f).unwrap();
}

#[test]
fn the_program_answers_like_the_models() {
    let pcm = talk(&[(1, 30.0), (0, 90.0), (2, 60.0), (1, 60.0), (0, 40.0), (2, 200.0)]);
    let known = Known::new();
    let far =
        turns(&Work { voices: &program("works"), known: &known, threads: 2, book: None }, &[&pcm], &|| false).unwrap();
    let near = turns(&Work { voices: fake(), known: &known, threads: 2, book: None }, &[&pcm], &|| false).unwrap();
    assert_eq!(far, near);
    assert_eq!(near[0].len(), 6 + 4, "cut where a block ends");
}

#[test]
fn a_program_that_fails_says_so() {
    let pcm = talk(&[(1, 5.0)]);
    let go = |how| {
        let w = Work { voices: &program(how), known: &Known::new(), threads: 1, book: None };
        turns(&w, &[&pcm], &|| false).unwrap_err().to_string()
    };
    assert_eq!(go("fails"), "modèle cassé");
    let me = std::env::current_exe().unwrap();
    assert_eq!(go("stops"), format!("{} s'est arrêté", me.file_stem().unwrap().to_string_lossy()), "which program");
}

#[test]
fn cancel_does_not_wait_for_the_program() {
    let pcm = talk(&[(1, 5.0)]);
    let t = Instant::now();
    let w = Work { voices: &program("sleeps"), known: &Known::new(), threads: 1, book: None };
    let e = turns(&w, &[&pcm], &|| t.elapsed() > Duration::from_millis(500)).unwrap_err();
    assert!(e.is::<Cancelled>(), "{e:#}");
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_program_and_both_models_must_be_there() {
    use transcribe::voices::remote::{Remote, DIR, FINGERPRINT, PROGRAM, SEGMENTATION};
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(DIR)).unwrap();
    for f in [PROGRAM.to_string(), format!("{DIR}/{SEGMENTATION}"), format!("{DIR}/{FINGERPRINT}")] {
        assert!(Remote::in_app(dir.path()).is_none());
        std::fs::write(dir.path().join(f), "x").unwrap();
    }
    assert!(Remote::in_app(dir.path()).is_some());
}
