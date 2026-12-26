//! Recording a meeting: "Autres" (what the PC plays) and "Moi" (the mic),
//! each in its own thread, straight to Opus inside a session folder.
//!
//! Rules (same as the Python app, a few made stronger):
//! - One timeline: both tracks are padded with silence to the clock, so they
//!   stay aligned even when the PC is silent (loopback sends nothing) or a
//!   device is gone. Pauses are cut out of the timeline.
//! - A lost device never stops the other track. It is reopened as soon as it
//!   comes back (the Python app needed a restart).
//! - The Opus files are flushed about every second: a crash or a power cut
//!   loses at most that, and the session stays `active: "rec"` so it is
//!   offered for resumption.
//! - A watchdog keeps the PC awake, stops cleanly before the disk is full,
//!   and stops after `autostop_min` minutes if set.

use meetingai_core::t;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{anyhow, Result};
use audio::OpusWriter;
use meetingai_core::disk::{self, Verdict};
use meetingai_core::files::now_ts;
use meetingai_core::Session;
use serde_json::{json, Value};

pub mod clock;
pub mod device;
mod import;
pub mod power;
#[cfg(windows)]
pub mod wasapi;

pub use clock::{Clock, ManualClock, RealClock};
pub use device::{same_headset, Device, Stream};
pub use import::import;

/// Samples per second of every track (what Whisper wants).
pub const RATE: u32 = 16_000;
/// A track this long without a heartbeat is reported lost (hung driver).
const HEARTBEAT_LIMIT: Duration = Duration::from_secs(15);
/// Digital silence this long is reported once (muted mic, wrong device).
const SILENT_REPORT: u64 = 10 * RATE as u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Track {
    /// "Autres": what the PC plays (loopback).
    Spk,
    /// "Moi": the microphone.
    Mic,
}

impl Track {
    pub const ALL: [Track; 2] = [Track::Spk, Track::Mic];
    pub fn key(self) -> &'static str {
        match self {
            Track::Spk => "spk",
            Track::Mic => "mic",
        }
    }
    fn index(self) -> usize {
        self as usize
    }
    fn file_tag(self) -> &'static str {
        match self {
            Track::Spk => "speaker",
            Track::Mic => "mic",
        }
    }
}

/// What happens during a recording, for the page and the log.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    TrackLost(Track),
    TrackBack(Track),
    /// Ten seconds of digital silence (reported once until sound comes back).
    Silent(Track),
    /// Free bytes left: the disk is getting full.
    DiskLow(u64),
    /// The recorder stopped itself; call [`Recorder::stop`] to finish.
    Stopping(StopReason),
    /// The system refused to keep the PC awake: the user must keep it active.
    SleepNotBlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    DiskFull,
    AutoStop,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// File name prefix (`file_prefix` setting).
    pub prefix: String,
    /// Opus bits per second.
    pub bitrate: i32,
    pub gain_spk: f32,
    pub gain_mic: f32,
    /// A track behind the clock by more than this is padded (`drift_pad_sec`).
    pub drift_pad: f64,
    /// Stop after this many minutes; 0 = never (`autostop_min`).
    pub autostop_min: u64,
    /// Written in the manifest from the start (participants…).
    pub fields: Vec<(&'static str, Value)>,
    /// Free space source, replaceable in tests.
    pub free_space: fn(&Path) -> Option<u64>,
    /// Watchdog period.
    pub check_every: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            prefix: "meeting".into(),
            bitrate: 20_000,
            gain_spk: 1.0,
            gain_mic: 1.0,
            drift_pad: 0.10,
            autostop_min: 0,
            fields: Vec::new(),
            free_space: disk::free_bytes,
            check_every: Duration::from_secs(1),
        }
    }
}

impl Config {
    /// From the shared settings (same keys as the Python app).
    pub fn from_settings(s: &serde_json::Map<String, Value>) -> Self {
        use meetingai_core::config::Get;
        let d = Self::default();
        let prefix = s.str("file_prefix").trim();
        Self {
            prefix: if prefix.is_empty() { d.prefix.clone() } else { prefix.to_string() },
            gain_spk: s.f64("gain_spk") as f32,
            gain_mic: s.f64("gain_mic") as f32,
            drift_pad: s.f64("drift_pad_sec").clamp(0.02, 2.0),
            autostop_min: s.i64("autostop_min").max(0) as u64,
            ..d
        }
    }

    /// MB per hour for both tracks, for the disk-space check.
    pub fn mb_per_hour(&self) -> f64 {
        2.0 * self.bitrate as f64 * 3600.0 / 8.0 / 1e6 * 1.1 // + Ogg overhead
    }
}

#[derive(Debug)]
pub enum StartError {
    /// Free bytes: not enough to start.
    DiskFull(Option<u64>),
    /// Neither device could be opened: (Autres error, Moi error).
    NoDevice(String, String),
    Io(anyhow::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DiskFull(_) => write!(f, "espace disque insuffisant"),
            Self::NoDevice(a, b) => write!(
                f,
                "{}",
                t!(
                    "aucun périphérique ne s'ouvre (Autres : {a} ; Moi : {b})",
                    "no device opens (Others: {a}; Me: {b})"
                )
            ),
            Self::Io(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for StartError {}

#[derive(Default)]
struct TrackState {
    level: AtomicU32,
    lost: AtomicBool,
    beat_us: AtomicU64,
}

struct Shared {
    clock: Arc<dyn Clock>,
    t0: Duration,
    halt: AtomicBool,
    pause: Mutex<(Option<Duration>, Duration)>, // (paused since, total paused)
    tracks: [TrackState; 2],
    events: Mutex<Sender<Event>>,
}

impl Shared {
    fn emit(&self, e: Event) {
        log::info!("recording: {e:?}");
        if let Ok(tx) = self.events.lock() {
            let _ = tx.send(e);
        }
    }

    /// Seconds recorded, pauses excluded (= position in the audio).
    fn elapsed(&self) -> Duration {
        let (since, total) = *self.pause.lock().unwrap();
        let now = since.unwrap_or_else(|| self.clock.now());
        now.saturating_sub(self.t0).saturating_sub(total)
    }

    fn paused(&self) -> bool {
        self.pause.lock().unwrap().0.is_some()
    }

    fn beat(&self, t: Track) {
        self.tracks[t.index()].beat_us.store(self.clock.now().as_micros() as u64, Ordering::Relaxed);
    }

    fn set_lost(&self, t: Track, lost: bool) {
        if self.tracks[t.index()].lost.swap(lost, Ordering::SeqCst) != lost {
            self.emit(if lost { Event::TrackLost(t) } else { Event::TrackBack(t) });
        }
    }
}

/// What a track thread did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackReport {
    pub file: PathBuf,
    pub seconds: f64,
    /// Silence added to stay on the clock (quiet loopback, lost device).
    pub padded_seconds: f64,
    pub reconnections: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub id: String,
    pub folder: PathBuf,
    /// At least one track has usable audio.
    pub ok: bool,
    pub bytes: u64,
    pub tracks: Vec<TrackReport>,
}

pub struct Recorder {
    shared: Arc<Shared>,
    session: Arc<Mutex<Session>>,
    workers: Vec<JoinHandle<TrackReport>>,
    watchdog: Option<JoinHandle<()>>,
    started_at: f64,
}

impl Recorder {
    /// Creates the session and starts both tracks (only "Autres" without a
    /// mic: no `*_mic.*` file then). Events arrive on the returned receiver.
    pub fn start(
        root: &Path,
        cfg: Config,
        spk: Box<dyn Device>,
        mic: Option<Box<dyn Device>>,
        clock: Arc<dyn Clock>,
    ) -> std::result::Result<(Self, Receiver<Event>), StartError> {
        let (tx, rx) = mpsc::channel();
        std::fs::create_dir_all(root).map_err(|e| StartError::Io(e.into()))?;
        let free = (cfg.free_space)(root);
        let low = match disk::verdict(free, cfg.mb_per_hour(), false) {
            Verdict::Stop => return Err(StartError::DiskFull(free)),
            v => v == Verdict::Warn,
        };
        let ts = now_ts();
        let mut session = Session::create(root, &cfg.prefix, &ts).map_err(|e| StartError::Io(e.into()))?;
        if !cfg.fields.is_empty() {
            session.update(cfg.fields.clone());
        }
        let shared = Arc::new(Shared {
            t0: clock.now(),
            clock,
            halt: AtomicBool::new(false),
            pause: Mutex::new((None, Duration::ZERO)),
            tracks: Default::default(),
            events: Mutex::new(tx),
        });
        if low {
            shared.emit(Event::DiskLow(free.unwrap_or(0)));
        }
        let mut r = Self {
            shared: shared.clone(),
            session: Arc::new(Mutex::new(session)),
            workers: Vec::new(),
            watchdog: None,
            started_at: meetingai_core::files::now_unix(),
        };

        // each track opens its device in its own thread and says how it went
        let (opened_tx, opened_rx) = mpsc::channel();
        let mut tracks = vec![(Track::Spk, spk, cfg.gain_spk)];
        if let Some(mic) = mic {
            tracks.push((Track::Mic, mic, cfg.gain_mic));
        }
        let count = tracks.len();
        for (track, dev, gain) in tracks {
            let folder = r.session.lock().unwrap().folder.clone();
            let path = folder.join(format!("{}_{}_{}.opus", cfg.prefix, ts, track.file_tag()));
            let writer = match OpusWriter::create(&path, cfg.bitrate) {
                Ok(w) => w,
                Err(e) => {
                    r.abort();
                    return Err(StartError::Io(e));
                }
            };
            let w = Worker {
                track,
                dev,
                writer,
                path,
                gain,
                pad_after: (cfg.drift_pad * RATE as f64) as u64,
                shared: shared.clone(),
                opened: Some(opened_tx.clone()),
            };
            let h = thread::Builder::new()
                .name(format!("rec-{}", track.key()))
                .spawn(move || w.run())
                .map_err(|e| StartError::Io(e.into()))?;
            r.workers.push(h);
        }
        let mut errors = [String::new(), "aucun micro".to_string()];
        let mut ok = 0;
        for _ in 0..count {
            match opened_rx.recv_timeout(Duration::from_secs(10)) {
                Ok((_, Ok(()))) => ok += 1,
                Ok((t, Err(e))) => errors[t.index()] = e,
                Err(_) => {}
            }
        }
        if ok == 0 {
            let [a, b] = errors;
            r.abort();
            return Err(StartError::NoDevice(a, b));
        }

        let (sh, root, cfg2) = (shared.clone(), root.to_path_buf(), cfg.clone());
        r.watchdog = Some(
            thread::Builder::new()
                .name("rec-watchdog".into())
                .spawn(move || watchdog(sh, root, cfg2, low))
                .map_err(|e| StartError::Io(e.into()))?,
        );
        Ok((r, rx))
    }

    /// Nothing usable was started: finish the files, mark the session empty.
    fn abort(&mut self) {
        self.halt_and_join();
        let mut s = self.session.lock().unwrap();
        s.update([("state", json!("empty")), ("active", Value::Null)]);
        s.release();
    }

    fn halt_and_join(&mut self) -> Vec<TrackReport> {
        self.shared.halt.store(true, Ordering::SeqCst);
        let reports = self.workers.drain(..).map(|h| h.join().unwrap_or_default()).collect();
        if let Some(w) = self.watchdog.take() {
            let _ = w.join();
        }
        reports
    }

    pub fn session_id(&self) -> String {
        self.session.lock().unwrap().id()
    }

    pub fn folder(&self) -> PathBuf {
        self.session.lock().unwrap().folder.clone()
    }

    /// Seconds recorded, pauses excluded.
    pub fn elapsed(&self) -> f64 {
        self.shared.elapsed().as_secs_f64()
    }

    pub fn pause(&self) {
        let mut p = self.shared.pause.lock().unwrap();
        if p.0.is_none() {
            p.0 = Some(self.shared.clock.now());
        }
    }

    pub fn resume(&self) {
        let mut p = self.shared.pause.lock().unwrap();
        if let Some(since) = p.0.take() {
            p.1 += self.shared.clock.now().saturating_sub(since);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused()
    }

    /// The watchdog asked to stop (disk full, auto-stop).
    pub fn is_halted(&self) -> bool {
        self.shared.halt.load(Ordering::SeqCst)
    }

    /// Notes the current position in the session; returns it, or None if
    /// the manifest could not be written.
    pub fn mark(&self) -> Option<f64> {
        let at = (self.elapsed() * 10.0).round() / 10.0;
        let mut s = self.session.lock().unwrap();
        let mut marks: Vec<Value> = s.data.get("marks").and_then(Value::as_array).cloned().unwrap_or_default();
        marks.push(json!(at));
        s.update([("marks", Value::Array(marks))]).then_some(at)
    }

    /// Keeps the user's notes in the meeting, at once: a crash loses nothing.
    pub fn note(&self, text: &str) -> bool {
        self.session.lock().unwrap().update([("notes", json!(text))])
    }

    pub fn notes(&self) -> String {
        self.session.lock().unwrap().notes().to_string()
    }

    /// Peak level of each track since the last call, 0..1.
    pub fn levels(&self) -> [f32; 2] {
        Track::ALL.map(|t| f32::from_bits(self.shared.tracks[t.index()].level.swap(0, Ordering::Relaxed)))
    }

    pub fn lost(&self) -> Vec<Track> {
        Track::ALL.into_iter().filter(|t| self.shared.tracks[t.index()].lost.load(Ordering::Relaxed)).collect()
    }

    /// Wall-clock seconds since start (pauses included), as `time.time()`.
    pub fn started_at(&self) -> f64 {
        self.started_at
    }

    /// Ends the recording: files finished, both tracks the same length.
    /// `next`: the step now due (`Some("asr")` when the chain goes on to the
    /// transcription), or None to stop here. A cancelled recording keeps
    /// its audio and is never chained.
    pub fn stop(mut self, next: Option<&str>, cancelled: bool) -> Result<Outcome> {
        let reports = self.halt_and_join();
        let mut s = self.session.lock().map_err(|_| anyhow!("session poisoned"))?;
        let audio = s.audio();
        let ok = audio.any();
        let bytes = s.size();
        let due = if ok && !cancelled { next.map(|n| json!(n)).unwrap_or(Value::Null) } else { Value::Null };
        let state = if ok { "recorded" } else { "empty" };
        if !s.update([("state", json!(state)), ("active", due)]) {
            log::warn!("manifest not written after recording");
        }
        s.release();
        Ok(Outcome { id: s.id(), folder: s.folder.clone(), ok, bytes, tracks: reports })
    }
}

impl Drop for Recorder {
    /// Dropped without `stop` (error, panic): the files are finished, the
    /// session stays active and will be offered for resumption.
    fn drop(&mut self) {
        if !self.workers.is_empty() || self.watchdog.is_some() {
            self.halt_and_join();
        }
    }
}

// ------------------------------------------------------------------ tracks

struct Worker {
    track: Track,
    dev: Box<dyn Device>,
    writer: OpusWriter,
    path: PathBuf,
    gain: f32,
    pad_after: u64,
    shared: Arc<Shared>,
    opened: Option<Sender<(Track, std::result::Result<(), String>)>>,
}

impl Worker {
    fn run(mut self) -> TrackReport {
        #[cfg(windows)]
        let _com = wasapi::com_init();
        let t = self.track;
        let sh = self.shared.clone();
        let mut stream = match self.dev.open() {
            Ok(s) => {
                self.say_opened(Ok(()));
                Some(s)
            }
            Err(e) => {
                self.say_opened(Err(format!("{e:#}")));
                sh.set_lost(t, true);
                None
            }
        };
        let mut report = TrackReport { file: self.path.clone(), ..Default::default() };
        let (mut written, mut padded, mut silent_run) = (0u64, 0u64, 0u64);
        let mut silent_said = false;
        let mut last_try = sh.clock.now();
        let mut buf: Vec<f32> = Vec::with_capacity(RATE as usize);
        let fail = |report: &mut TrackReport, e: anyhow::Error| {
            report.error = Some(format!("{e:#}"));
        };

        while !sh.halt.load(Ordering::SeqCst) {
            sh.beat(t);
            buf.clear();
            match stream.as_mut() {
                Some(s) => {
                    if let Err(e) = s.read(&mut buf) {
                        log::warn!("{}: device lost: {e:#}", t.key());
                        stream = None;
                        buf.clear();
                        sh.set_lost(t, true);
                        last_try = sh.clock.now();
                    }
                }
                None => {
                    if sh.clock.now().saturating_sub(last_try) >= Duration::from_secs(1) {
                        last_try = sh.clock.now();
                        if let Ok(s) = self.dev.open() {
                            stream = Some(s);
                            report.reconnections += 1;
                            sh.set_lost(t, false);
                        }
                    }
                }
            }
            if sh.paused() {
                // keep reading so the device stays alive; the audio is dropped
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            let mut peak = 0f32;
            for x in buf.iter_mut() {
                *x = (*x * self.gain).clamp(-1.0, 1.0);
                peak = peak.max(x.abs());
            }
            sh.tracks[t.index()].level.fetch_max(peak.to_bits(), Ordering::Relaxed);
            if !buf.is_empty() {
                if peak < 1e-6 {
                    silent_run += buf.len() as u64;
                    if silent_run >= SILENT_REPORT && !silent_said {
                        silent_said = true;
                        sh.emit(Event::Silent(t));
                    }
                } else {
                    silent_run = 0;
                    silent_said = false;
                }
            }
            // stay on the clock: pad what the device did not deliver
            let expected = (sh.elapsed().as_secs_f64() * RATE as f64) as u64;
            let after = written + buf.len() as u64;
            if expected > after + self.pad_after {
                let n = expected - after;
                if let Err(e) = self.writer.write(&vec![0.0; n as usize]) {
                    fail(&mut report, e);
                    break;
                }
                written += n;
                padded += n;
            }
            if !buf.is_empty() {
                if let Err(e) = self.writer.write(&buf) {
                    fail(&mut report, e);
                    break;
                }
                written += buf.len() as u64;
            } else {
                thread::sleep(Duration::from_millis(10));
            }
        }
        // both tracks end at the same point of the timeline
        let expected = (sh.elapsed().as_secs_f64() * RATE as f64) as u64;
        if expected > written && report.error.is_none() {
            let n = expected - written;
            if self.writer.write(&vec![0.0; n as usize]).is_ok() {
                written += n;
                padded += n;
            }
        }
        sh.tracks[t.index()].level.store(0, Ordering::Relaxed);
        report.seconds = written as f64 / RATE as f64;
        report.padded_seconds = padded as f64 / RATE as f64;
        if let Err(e) = self.writer.finish() {
            fail(&mut report, e);
        }
        if let Some(err) = &report.error {
            log::error!("{}: {err}", t.key());
        }
        report
    }

    fn say_opened(&mut self, r: std::result::Result<(), String>) {
        if let Some(tx) = self.opened.take() {
            let _ = tx.send((self.track, r));
        }
    }
}

// ---------------------------------------------------------------- watchdog

fn watchdog(sh: Arc<Shared>, root: PathBuf, cfg: Config, mut warned: bool) {
    let awake = power::KeepAwake::new();
    if !awake.granted && cfg!(windows) {
        sh.emit(Event::SleepNotBlocked);
    }
    let started = sh.clock.now();
    loop {
        // short sleeps so a stop is never delayed by the period
        let mut waited = Duration::ZERO;
        while waited < cfg.check_every {
            if sh.halt.load(Ordering::SeqCst) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
            waited += Duration::from_millis(5);
        }
        let now = sh.clock.now();
        // a thread that stopped calling in is stuck in the driver
        for t in Track::ALL {
            let beat = Duration::from_micros(sh.tracks[t.index()].beat_us.load(Ordering::Relaxed));
            if beat > Duration::ZERO && now.saturating_sub(beat) > HEARTBEAT_LIMIT {
                sh.set_lost(t, true);
            }
        }
        let free = (cfg.free_space)(&root);
        match disk::verdict(free, 0.0, true) {
            Verdict::Stop => return halt(&sh, StopReason::DiskFull),
            Verdict::Warn if !warned => {
                warned = true;
                sh.emit(Event::DiskLow(free.unwrap_or(0)));
            }
            _ => {}
        }
        if cfg.autostop_min > 0 && now.saturating_sub(started) >= Duration::from_secs(cfg.autostop_min * 60) {
            return halt(&sh, StopReason::AutoStop);
        }
    }
}

fn halt(sh: &Shared, why: StopReason) {
    // the tracks finish their files at once; the owner calls stop() after
    sh.halt.store(true, Ordering::SeqCst);
    sh.emit(Event::Stopping(why));
}
