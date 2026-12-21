//! Recording with fake devices and a hand-driven clock.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meetingai_core::session::{find_interrupted, MANIFEST};
use meetingai_core::{library, Session};
use recorder::device::{Fake, Tone};
use recorder::{import, Config, Event, ManualClock, Recorder, StartError, StopReason, Track, RATE};
use serde_json::{json, Value};

const STEP: f64 = 0.1;

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Rig {
    clock: Arc<ManualClock>,
    spk: Fake,
    mic: Fake,
    rec: Option<Recorder>,
    events: Receiver<Event>,
    seen: Vec<Event>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn start(cfg: Config) -> Self {
        Self::try_start(cfg, Fake::new("Haut-parleurs"), Fake::new("Micro")).unwrap()
    }

    fn try_start(cfg: Config, spk: Fake, mic: Fake) -> Result<Self, (StartError, tempfile::TempDir)> {
        Self::try_start_with(cfg, spk, mic, true)
    }

    /// `use_mic` false: the PC has no microphone, only "Autres" is recorded.
    fn try_start_with(
        cfg: Config,
        spk: Fake,
        mic: Fake,
        use_mic: bool,
    ) -> Result<Self, (StartError, tempfile::TempDir)> {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::default());
        let m = use_mic.then(|| Box::new(mic.clone()) as Box<dyn recorder::Device>);
        match Recorder::start(dir.path(), cfg, Box::new(spk.clone()), m, clock.clone()) {
            Ok((rec, events)) => Ok(Self { clock, spk, mic, rec: Some(rec), events, seen: Vec::new(), dir }),
            Err(e) => Err((e, dir)),
        }
    }

    fn rec(&self) -> &Recorder {
        self.rec.as_ref().unwrap()
    }

    /// `secs` of time: a 440 Hz tone of the given peak on the mic (Opus
    /// removes a constant offset, so it must be a real sound), the loopback silent
    /// (it sends nothing, like a quiet PC) unless `spk` is set.
    fn play(&mut self, secs: f64, mic: Option<f32>, spk: Option<f32>) {
        let n = (STEP * RATE as f64) as usize; // 44 whole periods: seamless
        let tone: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin()).collect();
        for _ in 0..(secs / STEP).round() as usize {
            for (dev, v) in [(&self.mic, mic), (&self.spk, spk)] {
                if let Some(v) = v {
                    dev.push(&tone.iter().map(|x| x * v).collect::<Vec<_>>());
                }
            }
            let rec = self.rec.as_ref().unwrap();
            wait_for("devices read", || rec.is_halted() || self.mic.pending() == 0 && self.spk.pending() == 0);
            self.clock.advance(Duration::from_secs_f64(STEP));
        }
        std::thread::sleep(Duration::from_millis(30));
    }

    fn events(&mut self) -> &[Event] {
        self.seen.extend(self.events.try_iter());
        &self.seen
    }

    fn wait_event(&mut self, e: Event) {
        let t = Instant::now();
        while !self.events().contains(&e) {
            assert!(t.elapsed() < Duration::from_secs(10), "no {e:?} in {:?}", self.seen);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stop(&mut self, next: Option<&str>, cancelled: bool) -> recorder::Outcome {
        self.rec.take().unwrap().stop(next, cancelled).unwrap()
    }

    fn manifest(&self, folder: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(folder.join(MANIFEST)).unwrap()).unwrap()
    }
}

fn seconds(p: &Path) -> f64 {
    audio::decode_16k_mono(p).map_or(0.0, |v| v.len() as f64 / RATE as f64)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.08
}

#[test]
fn both_tracks_aligned_and_session_ready_for_transcription() {
    let mut r = Rig::start(Config::default());
    r.play(2.0, Some(0.3), None);
    r.play(1.0, Some(0.3), Some(0.2));
    assert!(near(r.rec().elapsed(), 3.0));
    let id = r.rec().session_id();
    let out = r.stop(Some("asr"), false);
    assert!(out.ok && out.bytes > 1000);
    for t in &out.tracks {
        assert!(t.error.is_none(), "{t:?}");
        assert!(near(t.seconds, 3.0), "{t:?}");
        assert!(near(seconds(&t.file), 3.0), "{}: {}", t.file.display(), seconds(&t.file));
    }
    // the loopback sent nothing for 2 s: padded THERE, so its sound stays at 2-3 s
    assert!(out.tracks[0].padded_seconds > 1.8, "{:?}", out.tracks[0]);
    let spk = audio::decode_16k_mono(&out.tracks[0].file).unwrap();
    let rms = |a: f64, b: f64| {
        let w = &spk[(a * RATE as f64) as usize..(b * RATE as f64) as usize];
        (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt()
    };
    assert!(rms(0.1, 1.8) < 0.01 && rms(2.2, 2.9) > 0.1, "{} {}", rms(0.1, 1.8), rms(2.2, 2.9));
    let m = r.manifest(&out.folder);
    assert_eq!((m["state"].as_str(), m["active"].as_str()), (Some("recorded"), Some("asr")));
    assert_eq!(out.id, id);
    // the Python app's file names, and the session lock is given back
    let names: Vec<String> =
        out.tracks.iter().map(|t| t.file.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert!(names[0].starts_with("meeting_") && names[0].ends_with("_speaker.opus"), "{names:?}");
    assert!(names[1].ends_with("_mic.opus"));
    assert!(Session::load(&out.folder).unwrap().is_free());
    // transcription due and nobody on it: the list offers to resume it
    assert_eq!(library::meetings(r.dir.path())[0].status, "interrupted");
}

#[test]
fn pauses_are_cut_out_and_marks_are_positions_in_the_audio() {
    let mut r = Rig::start(Config::default());
    r.play(2.0, Some(0.3), Some(0.3));
    assert_eq!(r.rec().mark(), Some(2.0));
    r.rec().pause();
    assert!(r.rec().is_paused());
    r.play(5.0, Some(0.9), Some(0.9)); // spoken during the pause: dropped
    assert!(near(r.rec().elapsed(), 2.0));
    assert_eq!(r.rec().mark(), Some(2.0));
    r.rec().resume();
    r.play(1.0, Some(0.3), Some(0.3));
    assert_eq!(r.rec().mark(), Some(3.0));
    let out = r.stop(None, false);
    for t in &out.tracks {
        assert!(near(seconds(&t.file), 3.0), "{t:?}");
        let loud = audio::decode_16k_mono(&t.file).unwrap().iter().filter(|x| x.abs() > 0.6).count();
        assert!(loud < RATE as usize / 10, "audio from the pause got in: {loud}");
    }
    let m = r.manifest(&out.folder);
    assert_eq!(m["marks"], json!([2.0, 2.0, 3.0]));
    assert_eq!(m["active"], Value::Null, "manual mode: nothing due");
}

#[test]
fn a_lost_device_never_stops_the_other_and_comes_back() {
    let mut r = Rig::start(Config::default());
    r.play(1.0, Some(0.3), Some(0.3));
    r.mic.unplug();
    r.wait_event(Event::TrackLost(Track::Mic));
    assert_eq!(r.rec().lost(), [Track::Mic]);
    r.play(2.0, None, Some(0.3));
    r.mic.plug();
    r.play(1.5, None, Some(0.3)); // retried after a second
    r.wait_event(Event::TrackBack(Track::Mic));
    r.play(1.0, Some(0.3), Some(0.3));
    let out = r.stop(None, false);
    assert!(out.tracks[1].reconnections >= 1, "{:?}", out.tracks[1]);
    for t in &out.tracks {
        assert!(near(seconds(&t.file), 5.5), "{t:?}");
    }
    assert!(r.rec.is_none());
}

#[test]
fn one_missing_device_at_start_still_records_the_other() {
    let mic = Fake::new("Micro");
    mic.unplug();
    let mut r = Rig::try_start(Config::default(), Fake::new("HP"), mic).map_err(|e| e.0).unwrap();
    r.wait_event(Event::TrackLost(Track::Mic));
    r.play(1.0, None, Some(0.3));
    let out = r.stop(None, false);
    assert!(out.ok);
    assert!(near(seconds(&out.tracks[0].file), 1.0));
}

#[test]
fn without_a_mic_only_the_pc_sound_is_recorded() {
    let t = Instant::now();
    let mut r =
        Rig::try_start_with(Config::default(), Fake::new("HP"), Fake::new("Micro"), false).map_err(|e| e.0).unwrap();
    assert!(t.elapsed() < Duration::from_secs(3), "waited for a mic that is not there");
    r.play(1.0, None, Some(0.3));
    assert_eq!(r.rec().mark(), Some(1.0));
    r.rec().pause();
    r.play(2.0, None, Some(0.9));
    r.rec().resume();
    r.play(1.0, None, Some(0.3));
    assert!(r.rec().lost().is_empty(), "no mic is not a lost track");
    assert_eq!(r.rec().levels()[1], 0.0);
    let out = r.stop(Some("asr"), false);
    assert!(out.ok);
    assert_eq!(out.tracks.len(), 1, "{:?}", out.tracks);
    assert!(near(seconds(&out.tracks[0].file), 2.0), "{:?}", out.tracks[0]);
    let files: Vec<String> = std::fs::read_dir(&out.folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".opus"))
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].ends_with("_speaker.opus"), "{files:?}");
    let m = r.manifest(&out.folder);
    assert_eq!((m["state"].as_str(), m["active"].as_str()), (Some("recorded"), Some("asr")));
    assert_eq!(m["marks"], json!([1.0]));
    assert!(!r.events().iter().any(|e| matches!(e, Event::TrackLost(_) | Event::Silent(Track::Mic))));
}

#[test]
fn without_a_mic_a_missing_pc_sound_is_no_device() {
    let spk = Fake::new("HP");
    spk.unplug();
    let Err((e, _dir)) = Rig::try_start_with(Config::default(), spk, Fake::new("Micro"), false) else {
        panic!("started")
    };
    assert!(matches!(e, StartError::NoDevice(..)), "{e:?}");
    assert!(e.to_string().contains("aucun micro"), "{e}");
}

#[test]
fn no_device_at_all_leaves_an_empty_unlocked_session() {
    let (spk, mic) = (Fake::new("HP"), Fake::new("Micro"));
    spk.unplug();
    mic.unplug();
    let Err((e, dir)) = Rig::try_start(Config::default(), spk, mic) else { panic!("started") };
    assert!(matches!(e, StartError::NoDevice(..)), "{e:?}");
    assert!(e.to_string().contains("device not found"));
    assert!(library::meetings(dir.path()).is_empty());
    assert!(find_interrupted(dir.path()).is_empty());
}

static NO_SPACE: fn(&Path) -> Option<u64> = |_| Some(150_000_000);

#[test]
fn full_disk_refuses_to_start() {
    let cfg = Config { free_space: NO_SPACE, ..Default::default() };
    let Err((e, dir)) = Rig::try_start(cfg, Fake::new("HP"), Fake::new("Micro")) else { panic!("started") };
    assert!(matches!(e, StartError::DiskFull(Some(150_000_000))));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "no folder made");
}

static FREE: AtomicU64 = AtomicU64::new(10_000_000_000);

#[test]
fn disk_filling_up_warns_then_stops_and_keeps_the_audio() {
    let cfg = Config {
        free_space: |_| Some(FREE.load(Ordering::SeqCst)),
        check_every: Duration::from_millis(20),
        ..Default::default()
    };
    let mut r = Rig::start(cfg);
    r.play(1.0, Some(0.3), Some(0.3));
    FREE.store(400_000_000, Ordering::SeqCst);
    r.wait_event(Event::DiskLow(400_000_000));
    std::thread::sleep(Duration::from_millis(150)); // several checks while low
    FREE.store(90_000_000, Ordering::SeqCst);
    r.wait_event(Event::Stopping(StopReason::DiskFull));
    assert!(r.rec().is_halted());
    let low = r.events().iter().filter(|e| matches!(e, Event::DiskLow(_))).count();
    assert_eq!(low, 1, "warned once");
    let out = r.stop(Some("asr"), false);
    assert!(out.ok);
    assert!(near(seconds(&out.tracks[1].file), 1.0));
    assert_eq!(r.manifest(&out.folder)["state"], "recorded");
}

#[test]
fn auto_stop_after_the_chosen_minutes() {
    let cfg = Config { autostop_min: 1, check_every: Duration::from_millis(20), ..Default::default() };
    let mut r = Rig::start(cfg);
    r.play(59.0, Some(0.3), None);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!r.events().contains(&Event::Stopping(StopReason::AutoStop)));
    r.play(1.5, Some(0.3), None);
    r.wait_event(Event::Stopping(StopReason::AutoStop));
    let out = r.stop(None, false);
    assert!((60.0..61.0).contains(&out.tracks[1].seconds), "{:?}", out.tracks[1]);
}

#[test]
fn cancelled_keeps_the_audio_but_chains_nothing() {
    let mut r = Rig::start(Config::default());
    r.play(1.0, Some(0.3), Some(0.3));
    let out = r.stop(Some("asr"), true);
    let m = r.manifest(&out.folder);
    assert_eq!((m["state"].as_str(), &m["active"]), (Some("recorded"), &Value::Null));
    assert!(out.tracks.iter().all(|t| t.file.exists()));
}

#[test]
fn nothing_recorded_is_marked_empty_and_hidden() {
    let mut r = Rig::start(Config::default());
    let out = r.stop(Some("asr"), false);
    assert!(!out.ok);
    assert_eq!(r.manifest(&out.folder)["state"], "empty");
    assert!(library::meetings(r.dir.path()).is_empty());
}

#[test]
fn gain_clips_and_levels_are_reported() {
    let mut r = Rig::start(Config { gain_mic: 4.0, ..Default::default() });
    r.play(0.5, Some(0.5), Some(0.1));
    let [spk, mic] = r.rec().levels();
    assert_eq!(mic, 1.0);
    assert!((spk - 0.1).abs() < 1e-3, "{spk}");
    assert_eq!(r.rec().levels(), [0.0, 0.0], "peak since the last call");
    r.stop(None, false);
}

#[test]
fn long_digital_silence_is_reported_once() {
    let mut r = Rig::start(Config::default());
    r.play(10.5, Some(0.0), Some(0.2));
    r.wait_event(Event::Silent(Track::Mic));
    r.play(2.0, Some(0.0), Some(0.2));
    assert_eq!(r.events().iter().filter(|e| **e == Event::Silent(Track::Mic)).count(), 1);
    assert!(!r.events().contains(&Event::Silent(Track::Spk)));
    r.stop(None, false);
}

#[test]
fn dropped_without_stop_is_offered_for_resumption() {
    let mut r = Rig::start(Config::default());
    r.play(1.0, Some(0.3), Some(0.3));
    let folder = r.rec().folder();
    drop(r.rec.take());
    let found = find_interrupted(r.dir.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].folder, folder);
    assert_eq!(found[0].next_stage(), Some(2));
}

#[test]
fn settings_are_read_like_the_python_app() {
    let (mut s, _) = meetingai_core::config::load(Path::new("/no/such/config.json"));
    s.insert("gain_mic".into(), json!(1.5));
    s.insert("autostop_min".into(), json!(90));
    s.insert("file_prefix".into(), json!("  "));
    let c = Config::from_settings(&s);
    assert_eq!((c.gain_mic, c.gain_spk, c.autostop_min, c.prefix.as_str()), (1.5, 1.0, 90, "meeting"));
    assert!((c.drift_pad - 0.1).abs() < 1e-9);
}

// ---------------------------------------------------------- a real crash
// The test runs itself again as a child that records in real time, kills
// it with SIGKILL / TerminateProcess, then checks what is on disk.

#[test]
fn killed_mid_recording_loses_at_most_a_couple_of_seconds() {
    if let Ok(root) = std::env::var("RECORDER_CRASH_CHILD") {
        let clock: Arc<dyn recorder::Clock> = Arc::new(recorder::RealClock::default());
        let tone = |hz| Box::new(Tone { hz, amp: 0.3, clock: clock.clone() });
        let (rec, _ev) =
            Recorder::start(Path::new(&root), Config::default(), tone(440.0), Some(tone(220.0)), clock.clone())
                .map_err(|e| e.to_string())
                .unwrap();
        println!("RECORDING {}", rec.session_id());
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "killed_mid_recording_loses_at_most_a_couple_of_seconds", "--nocapture"])
        .env("RECORDER_CRASH_CHILD", dir.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    wait_for("child session", || std::fs::read_dir(dir.path()).is_ok_and(|mut d| d.next().is_some()));
    std::thread::sleep(Duration::from_secs(4));
    let lived = t0.elapsed().as_secs_f64();
    child.kill().unwrap();
    child.wait().unwrap();

    let found = find_interrupted(dir.path());
    assert_eq!(found.len(), 1, "offered for resumption");
    let tracks = found[0].audio();
    for p in [tracks.spk.unwrap(), tracks.mic.unwrap()] {
        let got = seconds(&p);
        assert!(got > lived - 2.5 && got <= lived, "{}: {got:.2}s kept of {lived:.2}s", p.display());
    }
}

// ------------------------------------------------------------------ import

fn opus_file(dir: &Path, name: &str, secs: f32) -> std::path::PathBuf {
    let p = dir.join(name);
    let mut w = audio::OpusWriter::create(&p, 24_000).unwrap();
    w.write(&(0..(secs * RATE as f32) as usize).map(|i| (i as f32 * 0.05).sin() * 0.3).collect::<Vec<_>>()).unwrap();
    w.finish().unwrap();
    p
}

#[test]
fn import_copies_the_file_into_a_new_meeting() {
    let src_dir = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let src = opus_file(src_dir.path(), "Point hebdo.OPUS", 2.0);
    let mut s = import(root.path(), "meeting", &src, &AtomicBool::new(false)).unwrap();
    assert!(s.held(), "left locked for the transcription that follows");
    assert_eq!((s.state(), s.title()), ("recorded", "Point hebdo"));
    assert_eq!(s.data["active"], "asr");
    assert_eq!(s.data["imported"], true);
    let copy = s.audio().spk.unwrap();
    assert!(copy.to_string_lossy().ends_with("_speaker.opus"));
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&src).unwrap());
    s.release();
    assert_eq!(find_interrupted(root.path()).len(), 1);
}

#[test]
fn import_refuses_what_is_not_audio_and_never_touches_the_original() {
    let src_dir = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    for (name, body) in [("notes.txt", "hello"), ("fake.mp3", "S")] {
        let p = src_dir.path().join(name);
        std::fs::write(&p, body.repeat(700)).unwrap();
        let e = import(root.path(), "meeting", &p, &AtomicBool::new(false)).unwrap_err().to_string();
        assert!(e.contains("non pris en charge") || e.contains("pas d'audio"), "{e}");
        assert!(p.exists());
    }
    assert_eq!(std::fs::read_dir(root.path()).map_or(0, |d| d.count()), 0, "no session made");

    let src = opus_file(src_dir.path(), "r.opus", 1.0);
    let before = std::fs::read(&src).unwrap();
    let e = import(root.path(), "meeting", &src, &AtomicBool::new(true)).unwrap_err();
    assert!(e.to_string().contains("annulé"));
    assert_eq!(std::fs::read(&src).unwrap(), before);
    assert!(library::meetings(root.path()).is_empty(), "cancelled import leaves nothing to show");
    let folder = std::fs::read_dir(root.path()).unwrap().next().unwrap().unwrap().path();
    let files: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(!files.iter().any(|n| n.to_string_lossy().contains("_speaker")), "partial copy removed: {files:?}");
    let m: Value = serde_json::from_slice(&std::fs::read(folder.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!((m["state"].as_str(), &m["active"]), (Some("empty"), &Value::Null));
    assert!(find_interrupted(root.path()).is_empty());
}
