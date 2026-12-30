//! The app's engine: all the work, no window (the Python app's
//! `pipeline/engine.py` + `orchestrator.py` + `recovery.py`).
//!
//! The page calls commands and polls for events; the engine never calls the
//! page, so no work thread ever waits on the display.
//!
//! Phases: idle → starting → recording → finishing → (busy) → idle. A command
//! is accepted only in the right phase: the engine guards against double
//! starts, not greyed-out buttons.
//!
//! Models and devices come from [`Backends`], so everything here is tested
//! with fake devices and fake models.

use meetingai_core::lang::{self, tr};
use meetingai_core::t;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use meetingai_core::card::Memory;
use meetingai_core::config::Get;
use meetingai_core::editing::EditError;
use meetingai_core::text::human_size;
use meetingai_core::{config, library, paths, Session};
use recorder::power::KeepAwake;
use recorder::{same_headset, Clock, Device, RealClock, Recorder, StartError, StopReason, Track};
use serde_json::{json, Map, Value};
use summary::Llm;
use transcribe::ahead::{Ahead, Heard, Recall};
use transcribe::voices::{self, Book, Voices};
use transcribe::{Asr, Control, Vad};

pub mod adding;
mod agenda;
pub mod api;
pub mod catalog;
pub mod desk;
pub mod devices;
pub mod models;
mod word;

pub type Settings = Map<String, Value>;

/// Whisper and, if there is one, the VAD for one transcription.
pub type AsrPair = (Box<dyn Asr>, Option<Box<dyn Vad>>);

/// The page's names for the run modes, and their values in `config.json`
/// (the Python app's `RUN_MODES`).
pub const MODES: [(&str, &str); 3] =
    [("manual", "Manuel (étape par étape)"), ("ask", "Chaîne avec confirmation"), ("auto", "Chaîne automatique")];

/// Languages offered on the page (the Python app's list).
pub const LANGUAGES: [&str; 14] =
    ["auto", "fr", "en", "es", "de", "it", "pt", "nl", "ar", "fa", "zh", "ja", "ru", "tr"];

/// How long a new recording waits for the work in progress to stop.
const HANDOVER: Duration = Duration::from_secs(20);

/// Meetings this long (seconds) are cut into chapters with their minutes.
const CHAPTERS_FROM: f64 = 600.0;

/// Events kept for the page between two polls.
const QUEUE: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Starting,
    Recording,
    Finishing,
    Busy,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Starting => "starting",
            Phase::Recording => "recording",
            Phase::Finishing => "finishing",
            Phase::Busy => "busy",
        }
    }
}

/// An audio device as the page shows it. `label` is the key saved in
/// `speaker_label` / `mic_label` (the same text as the Python app's).
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub label: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceList {
    pub outputs: Vec<DeviceInfo>,
    pub mics: Vec<DeviceInfo>,
    /// Labels of the system's default devices.
    pub default_output: Option<String>,
    pub default_mic: Option<String>,
}

/// Choices for `audio_days`: how long the audio of a finished meeting is
/// kept (0: always).
pub const AUDIO_DAYS: [i64; 5] = [0, 30, 90, 180, 365];

/// What the engine needs from the machine: devices and models.
pub trait Backends: Send + Sync + 'static {
    fn devices(&self) -> Result<DeviceList>;
    /// The devices behind the labels (PC sound, microphone if there is one).
    fn open(&self, output: &str, mic: Option<&str>) -> (Box<dyn Device>, Option<Box<dyn Device>>);
    fn clock(&self) -> Arc<dyn Clock> {
        Arc::new(RealClock::default())
    }
    /// Loads Whisper (and the VAD) for one transcription. `warn` takes
    /// messages for the user (GPU fallback).
    fn load_asr(&self, settings: &Settings, warn: &mut dyn FnMut(String)) -> Result<AsrPair>;
    /// The graphics card's memory (None: no card, or not used).
    fn card(&self) -> Option<Memory> {
        None
    }
    /// Starts transcribing a meeting while it is recorded, if this PC can
    /// (None: it is all done after the recording).
    fn ahead(&self, _folder: &Path, _settings: &Settings) -> Option<Ahead> {
        None
    }
    /// The models that tell voices apart (None: not there, or not wanted).
    fn voices(&self) -> Option<Box<dyn Voices>> {
        None
    }
    /// Moves files or folders to the Recycle Bin. No default: a test must
    /// never reach the real one.
    fn recycle(&self, paths: &[PathBuf]) -> std::io::Result<()>;
    /// Loads the summary model for one set of minutes.
    fn load_llm(&self, settings: &Settings) -> Result<Box<dyn Llm>>;
    /// The summary model is there (the page shows a warning otherwise).
    fn llm_ready(&self, settings: &Settings) -> bool;
    /// Graphics memory (bytes) of the model in use for `asr` or `llm`.
    fn needs(&self, _settings: &Settings, task: &str) -> u64 {
        models::usual_needs(task)
    }
    /// Loads a model file added by the user, to see that it works.
    fn check_model(&self, _task: &str, _file: &Path) -> Result<()> {
        Ok(())
    }
}

/// The user stopped the work.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("Annulé.", "Cancelled."))
    }
}

impl std::error::Error for Cancelled {}

struct State {
    settings: Settings,
    phase: Phase,
    closing: bool,
    status: Value,
    gate: Option<String>,
    paused: bool,
    stages: Map<String, Value>,
    devices: DeviceList,
    recorder: Option<Recorder>,
    /// Said while other programs fill the graphics card.
    card: Option<String>,
    /// Transcribes what is already recorded (see `transcribe::ahead`).
    ahead: Option<Ahead>,
    marks: usize,
    /// The work in progress stops for a new recording, and is kept for later.
    yielding: bool,
    /// ... and [`Engine::take_over`] still waits for the phase.
    heir: bool,
    /// A question to the user was on screen when that was asked.
    unanswered: bool,
    /// The device test, or the user's own voice: a few seconds, not interrupted.
    trying: bool,
    /// A file is being copied in: not stopped halfway.
    importing: bool,
    /// Meetings to go on with once nothing runs: id, stage.
    postponed: VecDeque<(String, u8)>,
}

struct Inner {
    back: Box<dyn Backends>,
    config_path: Option<PathBuf>,
    st: Mutex<State>,
    queue: Mutex<VecDeque<Value>>,
    /// Cancel and pause of the current work (also read by the transcription).
    ctl: Control,
    answer: Mutex<Option<bool>>,
    answered: Condvar,
    /// One change of the voice book at a time.
    book: Mutex<()>,
    /// See `desk`: who shows the notices, the shortcuts in place, the calls
    /// in progress.
    notices: OnceLock<desk::Sink>,
    keys: Mutex<desk::Held>,
    calls: Mutex<desk::Calls>,
    /// The last recording ended by a shortcut.
    ended: Mutex<Option<Instant>>,
}

/// The engine; clones share it.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

fn text<'a>(s: &'a Settings, key: &str) -> &'a str {
    s.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(s: &Settings, key: &str) -> bool {
    s.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn mode_key(s: &Settings) -> &'static str {
    MODES.iter().find(|m| m.1 == text(s, "run_mode")).map_or("ask", |m| m.0)
}

impl Engine {
    /// `settings` are the shared `config.json` values; `config_path` is
    /// where they are saved (None: never saved, for tests).
    pub fn new(back: Box<dyn Backends>, settings: Settings, config_path: Option<PathBuf>) -> Self {
        lang::set(text(&settings, "ui_language"), text(&settings, "minutes_language"));
        let stages = ["rec", "asr", "llm"].iter().map(|k| (k.to_string(), json!("idle"))).collect();
        Engine(Arc::new(Inner {
            back,
            config_path,
            st: Mutex::new(State {
                settings,
                phase: Phase::Idle,
                closing: false,
                status: json!({"text": tr("Prêt", "Ready"), "kind": "ok", "pulse": false}),
                gate: None,
                paused: false,
                stages,
                devices: DeviceList::default(),
                recorder: None,
                card: None,
                ahead: None,
                marks: 0,
                yielding: false,
                heir: false,
                unanswered: false,
                trying: false,
                importing: false,
                postponed: VecDeque::new(),
            }),
            queue: Mutex::new(VecDeque::new()),
            ctl: Control::default(),
            answer: Mutex::new(None),
            answered: Condvar::new(),
            book: Mutex::new(()),
            notices: OnceLock::new(),
            // the usual ones until the window has asked Windows
            keys: Mutex::new(desk::KEYS.map(|k| Some(k.1[0]))),
            calls: Mutex::default(),
            ended: Mutex::default(),
        }))
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.0.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------------------------------------------------------- events

    /// Queues an event for the page (the window's own events, like the
    /// close confirmation, go through here too).
    pub fn emit(&self, name: &str, data: Value) {
        let mut q = self.0.queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() >= QUEUE {
            q.pop_front();
        }
        q.push_back(json!({"name": name, "data": data}));
    }

    fn status(&self, text: &str, kind: &str, pulse: bool) {
        let v = json!({"text": text, "kind": kind, "pulse": pulse});
        self.st().status = v.clone();
        self.emit("status", v);
    }

    fn toast(&self, msg: &str, kind: &str) {
        log::info!("toast ({kind}): {msg}");
        self.emit("toast", json!({"msg": msg, "kind": kind}));
        // a refused start is said by whoever asked for it
        if kind == "err" && self.phase() != Phase::Starting {
            self.notice(tr("Meeting AI a rencontré un problème", "Meeting AI ran into a problem"), msg, None);
        }
    }

    /// Something goes wrong with the recording: the window may be hidden.
    fn warn_recording(&self, msg: &str) {
        self.toast(msg, "warn");
        self.notice(tr("Enregistrement en cours", "Recording"), msg, None);
    }

    /// Before loading a model that needs `need` bytes of the card: says if
    /// other programs hold them. `what` is slow then.
    fn check_card(&self, task: &str, what: &str) {
        let need = self.0.back.needs(&self.settings(), task);
        let m = self.0.back.card();
        if let Some(m) = m {
            log::info!("graphics card: {:.1} GB free of {:.1}", m.free_gb(), m.total_gb());
        }
        self.say_card(m.filter(|m| m.taken(need)).map(|m| {
            let go = |b: f64| format!("{b:.1}").replace('.', tr(",", "."));
            t!(
                "Un autre programme occupe la carte graphique ({} Go libres sur {}) : {what} peut être beaucoup \
                 plus long. Fermez les jeux et les logiciels 3D : le traitement reprendra sa vitesse, sans rien perdre.", "Another program is using the graphics card ({} GB free of {}): {what} may take much longer. Close games and 3D software: the work will speed up again, and nothing is lost.",
                go(m.free_gb()),
                go(m.total_gb())
            )
        }));
    }

    fn say_card(&self, text: Option<String>) {
        if self.st().card != text {
            self.st().card = text.clone();
            self.emit("card", json!({"text": text}));
        }
    }

    fn set_stage(&self, stage: &str, state: &str) {
        self.st().stages.insert(stage.into(), json!(state));
        self.emit("stage", json!({"stage": stage, "state": state}));
    }

    fn set_paused(&self, paused: bool) {
        self.st().paused = paused;
        self.emit("paused", json!({"paused": paused}));
    }

    /// Moves to `phase` if the current one is in `allowed` (any if empty).
    fn enter(&self, phase: Phase, allowed: &[Phase], cancellable: bool) -> bool {
        {
            let mut st = self.st();
            if !allowed.is_empty() && !allowed.contains(&st.phase) {
                return false;
            }
            st.phase = phase;
        }
        self.emit("phase", json!({"phase": phase.as_str(), "cancellable": cancellable}));
        true
    }

    /// The end of any work: the phase goes to the recording that waits for
    /// it, else to idle, then to the next postponed meeting.
    fn idle(&self) {
        self.say_card(None);
        let (heir, next) = {
            let mut st = self.st();
            st.yielding = false;
            st.trying = false;
            let heir = std::mem::take(&mut st.heir) && !st.closing;
            st.phase = if heir { Phase::Starting } else { Phase::Idle };
            (heir, !heir && !st.closing && !st.postponed.is_empty())
        };
        let phase = if heir { Phase::Starting } else { Phase::Idle };
        self.emit("phase", json!({"phase": phase.as_str(), "cancellable": true}));
        if next {
            let me = self.clone();
            std::thread::spawn(move || me.go_on());
        }
    }

    /// Goes on with the meeting postponed first. If something else has begun
    /// meanwhile, it waits for the end of that.
    fn go_on(&self) {
        let (id, stage) = {
            let mut st = self.st();
            if st.closing || st.phase != Phase::Idle {
                return;
            }
            let Some(next) = st.postponed.pop_front() else { return };
            st.phase = Phase::Busy;
            next
        };
        self.emit("phase", json!({"phase": "busy", "cancellable": true}));
        // deleted, or taken by another window: nothing to do
        let s = self.find(&id).filter(|s| s.audio().any() || stage == 3);
        match s.and_then(|mut s| s.claim().then_some(s)) {
            Some(mut s) => {
                s.recovered = true;
                log::info!("going on with {id} at stage {stage}");
                self.begin(s, stage);
            }
            None => {
                log::warn!("postponed meeting {id} is not available");
                self.idle();
            }
        }
    }

    /// Before a work starts: nothing cancelled nor paused, unless a
    /// recording already waits for its end.
    fn arm(&self) {
        let yielding = self.st().yielding;
        self.0.ctl.cancel.store(yielding, Ordering::SeqCst);
        self.0.ctl.pause.store(false, Ordering::SeqCst);
    }

    /// Stops the work in progress for a new recording: true once the phase
    /// is Starting. The meeting is kept, and goes on afterwards.
    fn take_over(&self) -> bool {
        {
            let mut st = self.st();
            if st.closing || st.yielding || st.trying || !matches!(st.phase, Phase::Busy | Phase::Finishing) {
                drop(st);
                self.toast(tr("Un traitement est déjà en cours", "Work is already in progress"), "warn");
                return false;
            }
            st.yielding = true;
            st.heir = true;
            if !st.importing {
                self.0.ctl.cancel.store(true, Ordering::SeqCst);
            }
        }
        self.0.ctl.pause.store(false, Ordering::SeqCst);
        self.status(tr("Mise en attente du traitement…", "Putting the work on hold…"), "warn", true);
        let t = Instant::now();
        loop {
            {
                let mut st = self.st();
                if !st.heir {
                    return st.phase == Phase::Starting;
                }
                if t.elapsed() > HANDOVER {
                    // it still ends, and is still kept for later
                    st.heir = false;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.toast(
            tr(
                "Le traitement en cours n'a pas pu s'arrêter à temps : réessayez",
                "The work in progress could not stop in time: try again",
            ),
            "err",
        );
        false
    }

    /// Takes `phase` from idle, or says why not.
    fn claim(&self, phase: Phase) -> bool {
        if self.st().closing || !self.enter(phase, &[Phase::Idle], true) {
            self.toast(tr("Un traitement est déjà en cours", "Work is already in progress"), "warn");
            return false;
        }
        true
    }

    // ---------------------------------------------------- voices known

    /// The people whose voice is known (`transcribe::voices::book`).
    pub fn voice_book(&self) -> Book {
        self.0.config_path.as_deref().map_or_else(Book::default, |c| Book::load(&voices::book::beside(c)))
    }

    /// Changes the voice book; None if it could not be saved.
    pub fn change_voices<T>(&self, change: impl FnOnce(&mut Book) -> T) -> Option<T> {
        let path = voices::book::beside(self.0.config_path.as_deref()?);
        let _one = self.0.book.lock().unwrap_or_else(|e| e.into_inner());
        let mut b = Book::load(&path);
        let before = b.clone();
        let r = change(&mut b);
        if b == before {
            return Some(r);
        }
        match b.save(&path) {
            Ok(()) => Some(r),
            Err(e) => {
                log::error!("voice book not saved: {e}");
                None
            }
        }
    }

    /// Voices are recognised from one meeting to the next.
    pub fn remembers(&self) -> bool {
        let st = self.st();
        flag(&st.settings, "separate_voices") && flag(&st.settings, "remember_voices")
    }

    // --------------------------------------------------------- reading

    /// The summary model and its helper are installed.
    pub fn llm_ready(&self) -> bool {
        self.0.back.llm_ready(&self.settings())
    }

    /// Loads a model file added by the user, to see that it works.
    pub fn check_model(&self, task: &str, file: &Path) -> Result<()> {
        self.0.back.check_model(task, file)
    }

    pub fn phase(&self) -> Phase {
        self.st().phase
    }

    pub fn paused(&self) -> bool {
        self.st().paused
    }

    pub fn settings(&self) -> Settings {
        self.st().settings.clone()
    }

    /// The meetings folder (`record_dir`).
    pub fn root(&self) -> PathBuf {
        paths::record_dir(text(&self.st().settings, "record_dir"))
    }

    /// Everything the page needs to draw itself from scratch.
    pub fn state(&self) -> Value {
        self.0.queue.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let llm = self.llm_ready();
        let conflict = self.conflict_quiet();
        let st = self.st();
        let labels = |v: &[DeviceInfo]| v.iter().map(|d| d.label.clone()).collect::<Vec<_>>();
        let recording = st.phase == Phase::Recording;
        let lost: Vec<&str> = match (&st.recorder, recording) {
            (Some(r), true) => r.lost().into_iter().map(Track::key).collect(),
            _ => Vec::new(),
        };
        json!({
            "card": st.card, "status": st.status, "gate": st.gate, "paused": st.paused, "llm": llm,
            "phase": st.phase.as_str(), "stages": st.stages,
            "speakers": labels(&st.devices.outputs), "mics": labels(&st.devices.mics),
            "speaker": text(&st.settings, "speaker_label"), "mic": text(&st.settings, "mic_label"),
            "mode": mode_key(&st.settings), "language": text(&st.settings, "language"),
            "languages": LANGUAGES, "ui_language": text(&st.settings, "ui_language"),
            "minutes_language": text(&st.settings, "minutes_language"), "conflict": conflict,
            "marks": if recording { st.marks } else { 0 }, "lost": lost,
            "notes": st.recorder.as_ref().filter(|_| recording).map(|r| r.notes()).unwrap_or_default(),
        })
    }

    /// The events since the last poll, the levels and the recording time.
    pub fn poll(&self) -> Value {
        let events: Vec<Value> = self.0.queue.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        let st = self.st();
        let (levels, elapsed) = match (&st.recorder, st.phase) {
            (Some(r), Phase::Recording) => {
                let [spk, mic] = r.levels();
                let round = |x: f32| (x as f64 * 10_000.0).round() / 10_000.0;
                (json!({"spk": round(spk), "mic": round(mic)}), r.elapsed() as u64)
            }
            _ => (json!({}), 0),
        };
        json!({"events": events, "levels": levels, "elapsed": elapsed, "phase": st.phase.as_str()})
    }

    /// Waits until the engine is idle (tests, closing). False on timeout.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let t = Instant::now();
        while self.phase() != Phase::Idle {
            if t.elapsed() > timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    // -------------------------------------------------------- settings

    fn save_config(&self) {
        let Some(path) = &self.0.config_path else { return };
        // two changes at once: one file after the other, the latest settings last
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let settings = self.settings();
        if let Err(e) = config::save(path, &settings) {
            log::error!("settings not saved: {e}");
            self.toast(
                tr(
                    "Réglages non enregistrés (disque plein ou protégé ?)",
                    "Settings not saved (disk full or protected?)",
                ),
                "err",
            );
        }
    }

    /// The settings the page can change, values checked.
    pub fn set_option(&self, key: &str, value: &str) -> bool {
        let ok = {
            let st = self.st();
            let has = |v: &[DeviceInfo]| v.iter().any(|d| d.label == value);
            match key {
                "speaker" => has(&st.devices.outputs),
                "mic" => has(&st.devices.mics),
                "mode" => MODES.iter().any(|m| m.0 == value),
                "language" => LANGUAGES.contains(&value),
                _ => false,
            }
        };
        if !ok {
            return false;
        }
        let (name, v) = match key {
            "speaker" => ("speaker_label", value),
            "mic" => ("mic_label", value),
            "mode" => ("run_mode", MODES.iter().find(|m| m.0 == value).map_or(value, |m| m.1)),
            _ => ("language", value),
        };
        self.st().settings.insert(name.into(), json!(v));
        self.save_config();
        if key == "speaker" || key == "mic" {
            self.check_conflict();
        }
        true
    }

    /// Changes settings already checked by the caller, and saves them.
    /// Refused (false) unless idle: a recording or a step in progress keeps
    /// the settings it started with.
    pub fn update_settings(&self, changes: Vec<(&str, Value)>) -> bool {
        let spoken = |k: &str| ["ui_language", "minutes_language"].contains(&k);
        let said = changes.iter().any(|c| spoken(c.0));
        {
            let mut st = self.st();
            if st.phase != Phase::Idle {
                return false;
            }
            for (k, v) in changes {
                st.settings.insert(k.into(), v);
            }
            lang::set(text(&st.settings, "ui_language"), text(&st.settings, "minutes_language"));
        }
        if said {
            // what is on screen was said in the other language
            self.status(tr("Prêt", "Ready"), "ok", false);
        }
        self.save_config();
        true
    }

    // --------------------------------------------------------- devices

    /// Lists the devices again; a saved device that is gone is replaced by
    /// the system's default.
    pub fn refresh_devices(&self) {
        let list = match self.0.back.devices() {
            Ok(l) => l,
            Err(e) => {
                log::error!("devices: {e:#}");
                self.toast(tr("Impossible de lister les périphériques audio", "Cannot list the audio devices"), "err");
                return;
            }
        };
        let payload = {
            let mut st = self.st();
            for (key, devs, default) in
                [("speaker_label", &list.outputs, &list.default_output), ("mic_label", &list.mics, &list.default_mic)]
            {
                let cur = text(&st.settings, key).to_string();
                if devs.iter().any(|d| d.label == cur) {
                    continue;
                }
                let pick = default
                    .clone()
                    .filter(|d| devs.iter().any(|x| &x.label == d))
                    .or_else(|| devs.first().map(|d| d.label.clone()));
                if let Some(p) = pick {
                    st.settings.insert(key.into(), json!(p));
                }
            }
            st.devices = list;
            let labels = |v: &[DeviceInfo]| v.iter().map(|d| d.label.clone()).collect::<Vec<_>>();
            json!({
                "speakers": labels(&st.devices.outputs), "mics": labels(&st.devices.mics),
                "speaker": text(&st.settings, "speaker_label"), "mic": text(&st.settings, "mic_label"),
            })
        };
        log::info!("devices: {payload}");
        self.emit("devices", payload);
        self.check_conflict();
    }

    fn conflict_quiet(&self) -> bool {
        let st = self.st();
        let name =
            |v: &[DeviceInfo], key: &str| v.iter().find(|d| d.label == text(&st.settings, key)).map(|d| d.name.clone());
        match (name(&st.devices.outputs, "speaker_label"), name(&st.devices.mics, "mic_label")) {
            (Some(o), Some(m)) => same_headset(&o, &m),
            _ => false,
        }
    }

    /// True if the PC sound and the mic are the same headset (its mic then
    /// records the meeting's voices from the earphones too).
    pub fn check_conflict(&self) -> bool {
        let same = self.conflict_quiet();
        self.emit("conflict", json!({"same": same}));
        same
    }

    // ------------------------------------------------------- recording

    /// Starts a recording; false (with a message) if it cannot.
    pub fn start(&self) -> bool {
        self.start_with("", "")
    }

    /// Starts a recording of a meeting whose participants, and names to
    /// spell right, are already known (both already checked).
    pub fn start_with(&self, participants: &str, words: &str) -> bool {
        self.start_about(&[("participants", participants), ("words", words)])
    }

    /// The same with any field of the meeting; the empty ones are left out.
    pub fn start_about(&self, fields: &[(&'static str, &str)]) -> bool {
        // a meeting being processed waits: this one is happening now
        let ready = match self.phase() {
            Phase::Busy | Phase::Finishing => self.take_over(),
            _ => self.claim(Phase::Starting),
        };
        if !ready {
            return false;
        }
        let fields = fields.iter().filter(|f| !f.1.is_empty()).map(|(k, v)| (*k, json!(v))).collect();
        let ok = self.start_inner(fields);
        if !ok {
            self.idle();
        }
        ok
    }

    /// The chosen devices, checked (else a toast and None): the PC sound,
    /// the mic if the PC has one, and the settings.
    fn chosen_devices(&self) -> Option<(String, Option<String>, Settings)> {
        self.refresh_devices();
        let (spk, mic, settings) = {
            let st = self.st();
            let s = text(&st.settings, "speaker_label").to_string();
            let m = text(&st.settings, "mic_label").to_string();
            // no mic at all on the PC: only the PC sound is recorded
            let mics = &st.devices.mics;
            let m = (!mics.is_empty()).then_some(m);
            let valid = st.devices.outputs.iter().any(|d| d.label == s)
                && m.as_ref().is_none_or(|m| mics.iter().any(|d| &d.label == m));
            if !valid {
                drop(st);
                self.toast(tr("Périphériques invalides", "Invalid devices"), "err");
                return None;
            }
            (s, m, st.settings.clone())
        };
        if mic.is_none() {
            log::info!("no microphone: recording the PC sound only");
        }
        if flag(&settings, "warn_same_device") && self.check_conflict() {
            log::warn!("refused: the same headset for the PC sound and the mic");
            self.emit("device_refused", json!({}));
            self.toast(tr("Choisissez le micro interne", "Choose the built-in microphone"), "warn");
            return None;
        }
        Some((spk, mic, settings))
    }

    fn start_inner(&self, fields: Vec<(&'static str, Value)>) -> bool {
        let Some((spk, mic, settings)) = self.chosen_devices() else { return false };
        self.save_config();
        self.arm();
        let (out, inp) = self.0.back.open(&spk, mic.as_deref());
        let cfg = recorder::Config { fields, ..recorder::Config::from_settings(&settings) };
        let root = paths::record_dir(text(&settings, "record_dir"));
        let (rec, events) = match Recorder::start(&root, cfg, out, inp, self.0.back.clock()) {
            Ok(r) => r,
            Err(e) => {
                log::error!("recording not started: {e}");
                match e {
                    StartError::DiskFull(_) => {
                        self.status(tr("Disque plein", "Disk full"), "err", false);
                        self.toast(tr("Espace disque insuffisant", "Not enough disk space"), "err");
                    }
                    other => {
                        self.status(tr("Échec de capture", "Capture failed"), "err", false);
                        self.toast(&t!("Enregistrement impossible : {other}", "Cannot record: {other}"), "err");
                    }
                }
                return false;
            }
        };
        log::info!("recording {}", rec.session_id());
        // of no use in manual mode, where nothing follows the recording
        let wanted = flag(&settings, "transcribe_ahead") && mode_key(&settings) != "manual";
        let ahead = wanted.then(|| self.0.back.ahead(&rec.folder(), &settings)).flatten();
        {
            let mut st = self.st();
            st.recorder = Some(rec);
            st.ahead = ahead;
            st.marks = 0;
        }
        self.enter(Phase::Recording, &[], true);
        self.set_stage("rec", "running");
        self.set_stage("asr", "idle");
        self.set_stage("llm", "idle");
        self.status(tr("Enregistrement en cours", "Recording"), "err", true);
        self.emit("recording_started", json!({}));
        let me = self.clone();
        std::thread::spawn(move || me.forward(events, settings));
        true
    }

    /// The recorder's events, for as long as it runs.
    fn forward(&self, events: Receiver<recorder::Event>, settings: Settings) {
        let name = |t: Track| match t {
            Track::Spk => text(&settings, "name_others").to_string(),
            Track::Mic => text(&settings, "name_me").to_string(),
        };
        for e in events {
            match e {
                recorder::Event::TrackLost(t) => {
                    self.emit("track_lost", json!({"track": t.key()}));
                    self.notice(
                        tr("Enregistrement en cours", "Recording"),
                        &t!("La piste « {} » est perdue", "The “{}” track is lost", name(t)),
                        None,
                    );
                }
                recorder::Event::TrackBack(t) => self.emit("track_back", json!({"track": t.key()})),
                recorder::Event::Silent(t) => self.warn_recording(&t!(
                    "Aucun son sur la piste « {} » depuis 10 s",
                    "No sound on the “{}” track for 10 s",
                    name(t)
                )),
                recorder::Event::DiskLow(free) => self.warn_recording(&t!(
                    "Espace disque faible : {} libres",
                    "Low disk space: {} free",
                    human_size(Some(free))
                )),
                recorder::Event::Stopping(why) => {
                    let why = match why {
                        StopReason::DiskFull => {
                            tr("Disque presque plein : enregistrement arrêté", "Disk almost full: recording stopped")
                        }
                        StopReason::AutoStop => {
                            tr("Arrêt automatique de l'enregistrement", "Automatic stop of the recording")
                        }
                    };
                    self.toast(why, "warn");
                    self.notice(tr("Enregistrement arrêté", "Recording stopped"), why, None);
                    self.end_capture(false);
                }
                recorder::Event::SleepNotBlocked => self.toast(
                    tr(
                        "Windows refuse de garder le PC éveillé : gardez-le actif",
                        "Windows refuses to keep the PC awake: keep it active",
                    ),
                    "warn",
                ),
            }
        }
    }

    // ------------------------------------------------------------ trial

    /// A short test of the devices (the first-launch assistant): records
    /// `length` into a folder made in `tmp` (the system's temporary folder), transcribes each track, then
    /// deletes it all; nothing goes into the library. Events: `trial_level`
    /// (the peaks, about 10 a second), then `trial_done`. False if it could
    /// not start (busy, devices).
    pub fn trial(&self, length: Duration, tmp: &Path) -> bool {
        if !self.claim(Phase::Busy) {
            return false;
        }
        self.st().trying = true;
        let Some((spk, mic, settings)) = self.chosen_devices() else {
            self.idle();
            return false;
        };
        self.arm();
        self.status(tr("Essai des périphériques…", "Testing the devices…"), "accent", true);
        let (me, tmp) = (self.clone(), tmp.to_path_buf());
        std::thread::spawn(move || {
            let dir = tmp.join(format!("meetingai-essai-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let done = match me.trial_run(&dir, &spk, mic.as_deref(), &settings, length) {
                Ok(v) => v,
                Err(e) if me.is_cancel(&e) => json!({"ok": false, "cancelled": true}),
                Err(e) => {
                    log::error!("device trial: {e:#}");
                    json!({"ok": false, "error": format!("{e:#}")})
                }
            };
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("trial folder not removed: {e}");
                }
            }
            log::info!("device trial: {done}");
            me.emit("trial_done", done);
            me.status(tr("Prêt", "Ready"), "ok", false);
            me.idle();
        });
        true
    }

    /// Records the user alone for `length` in a folder made in `tmp`, takes
    /// the fingerprint of their voice for the voice book, then deletes the
    /// recording. Events: `me_level`, then `me_done`. False if it could not
    /// start.
    pub fn learn_me(&self, length: Duration, tmp: &Path) -> bool {
        if !self.remembers() || !self.claim(Phase::Busy) {
            return false;
        }
        let Some((spk, mic, settings)) = self.chosen_devices() else {
            self.idle();
            return false;
        };
        self.arm();
        self.status(tr("Enregistrement de votre voix…", "Recording your voice…"), "accent", true);
        let (me, tmp) = (self.clone(), tmp.to_path_buf());
        std::thread::spawn(move || {
            let dir = tmp.join(format!("meetingai-voix-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let done = match me.learn_me_run(&dir, &spk, mic.as_deref(), &settings, length) {
                Ok(()) => json!({"ok": true}),
                Err(e) if me.is_cancel(&e) => json!({"ok": false, "cancelled": true}),
                Err(e) => {
                    log::error!("own voice: {e:#}");
                    json!({"ok": false, "error": format!("{e:#}")})
                }
            };
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("voice recording not removed: {e}");
                }
            }
            me.emit("me_done", done);
            me.status(tr("Prêt", "Ready"), "ok", false);
            me.idle();
        });
        true
    }

    fn learn_me_run(
        &self,
        dir: &Path,
        spk: &str,
        mic: Option<&str>,
        settings: &Settings,
        length: Duration,
    ) -> Result<()> {
        if mic.is_none() {
            bail!(tr(
                "Aucun micro : branchez-en un pour enregistrer votre voix.",
                "No microphone: plug one in to record your voice."
            ));
        }
        let Some(models) = self.0.back.voices() else {
            bail!(tr("Les modèles de voix sont absents.", "The voice models are missing."))
        };
        let (s, _) = self.record_for(dir, spk, mic, settings, length, "me_level")?;
        self.status(tr("Reconnaissance de votre voix…", "Learning your voice…"), "accent", true);
        let known = voices::Known::new();
        let w = voices::Work { voices: models.as_ref(), known: &known, threads: voices::threads(), book: None };
        let Some(voice) = voices::alone(&w, &s, &self.0.ctl)? else {
            bail!(tr(
                "Votre voix n'a pas été assez entendue, ou pas seule. Recommencez en parlant sans arrêt, au calme.",
                "Your voice was not heard enough, or not alone. Try again, speaking without a break, in a quiet place."
            ));
        };
        let name = text(settings, "name_me").to_string();
        self.change_voices(|b| b.learn(&name, true, "", &voice))
            .ok_or_else(|| anyhow::anyhow!(tr("Votre voix n'a pas pu être gardée.", "Your voice could not be kept.")))
    }

    /// Records for `length` in `dir`, with an event for the levels about 10
    /// times a second; returns the recording and the peaks (Autres, Moi).
    fn record_for(
        &self,
        dir: &Path,
        spk: &str,
        mic: Option<&str>,
        settings: &Settings,
        length: Duration,
        event: &str,
    ) -> Result<(Session, [f32; 2])> {
        let (out, inp) = self.0.back.open(spk, mic);
        let has_mic = inp.is_some();
        let cfg = recorder::Config::from_settings(settings);
        let (rec, _events) =
            Recorder::start(dir, cfg, out, inp, self.0.back.clock()).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut peak = [0f32; 2];
        let t = Instant::now();
        while t.elapsed() < length && !self.0.ctl.cancelled() {
            std::thread::sleep(Duration::from_millis(100));
            let [s, m] = rec.levels();
            peak = [peak[0].max(s), peak[1].max(m)];
            self.emit(event, json!({"others": s, "me": has_mic.then_some(m)}));
        }
        let outcome = rec.stop(None, false)?;
        self.checkpoint()?;
        if !outcome.ok {
            bail!(tr("Aucun son enregistré.", "No sound recorded."));
        }
        let s = Session::load(&outcome.folder)
            .ok_or_else(|| anyhow::anyhow!(tr("enregistrement illisible", "unreadable recording")))?;
        Ok((s, peak))
    }

    fn trial_run(
        &self,
        dir: &Path,
        spk: &str,
        mic: Option<&str>,
        settings: &Settings,
        length: Duration,
    ) -> Result<Value> {
        let has_mic = mic.is_some();
        let (mut s, peak) = self.record_for(dir, spk, mic, settings, length, "trial_level")?;
        self.status(tr("Essai : transcription…", "Test: transcribing…"), "accent", true);
        let (mut asr, mut vad) = self.0.back.load_asr(settings, &mut |m| self.toast(&m, "warn"))?;
        let opts = transcribe::Options::from_config(settings);
        let segments = match transcribe::transcribe_session(
            &mut s,
            asr.as_mut(),
            vad.as_mut().map(|v| &mut **v as &mut dyn Vad),
            &opts,
            None,
            &self.0.ctl,
            &mut |_| {},
        ) {
            Ok(saved) => saved.segments,
            // silence on both tracks is an answer too: nothing was heard
            Err(e) if e.is::<transcribe::NoSpeech>() => Vec::new(),
            Err(e) => return Err(e),
        };
        let words = |name: &str| {
            let t: Vec<&str> = segments.iter().filter(|g| g.speaker == name).map(|g| g.text.trim()).collect();
            t.join(" ")
        };
        let others = words(text(settings, "name_others"));
        let me = words(text(settings, "name_me"));
        Ok(json!({
            "ok": true,
            "levels": {"others": peak[0], "me": has_mic.then_some(peak[1])},
            "text": {"others": others, "me": has_mic.then_some(me)},
        }))
    }

    pub fn stop(&self) {
        self.end_capture(false);
    }

    /// Ends the capture (user, auto-stop and disk watch can ask at once:
    /// only the first one counts).
    fn end_capture(&self, cancelled: bool) {
        let (rec, ahead) = {
            let mut st = self.st();
            if st.phase != Phase::Recording {
                return;
            }
            st.phase = Phase::Finishing;
            (st.recorder.take(), st.ahead.take())
        };
        self.emit("phase", json!({"phase": "finishing", "cancellable": !cancelled}));
        self.set_paused(false);
        if !cancelled {
            self.status(tr("Finalisation de l'enregistrement…", "Finishing the recording…"), "warn", true);
        }
        let Some(rec) = rec else {
            self.idle();
            return;
        };
        let me = self.clone();
        std::thread::spawn(move || me.after_record(rec, ahead, cancelled));
    }

    fn after_record(&self, rec: Recorder, ahead: Option<Ahead>, cancelled: bool) {
        let settings = self.settings();
        let manual = mode_key(&settings) == "manual";
        let out = match rec.stop(if manual { None } else { Some("asr") }, cancelled) {
            Ok(o) => o,
            Err(e) => {
                // `active` stays: the meeting will be offered for resumption
                log::error!("recording not finished: {e:#}");
                self.set_stage("rec", "error");
                self.status(tr("Erreur", "Error"), "err", false);
                self.toast(&t!("Finalisation impossible : {e}", "Cannot finish the recording: {e}"), "err");
                self.idle();
                return;
            }
        };
        self.set_stage("rec", if out.ok { "done" } else { "error" });
        let files: Vec<String> =
            out.tracks.iter().filter_map(|t| t.file.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        self.emit("recorded", json!({"id": out.id, "files": files, "total": out.bytes}));
        if cancelled {
            self.status(tr("Annulé", "Cancelled"), "err", false);
            self.toast(tr("Annulé — audio conservé", "Cancelled, audio kept"), "warn");
            self.idle();
            return;
        }
        if !out.ok {
            self.status(tr("Échec de capture", "Capture failed"), "err", false);
            self.toast(tr("Aucun audio enregistré", "No audio recorded"), "err");
            self.idle();
            return;
        }
        self.toast(&t!("Enregistrement terminé ({})", "Recording finished ({})", human_size(Some(out.bytes))), "ok");
        if manual {
            self.status(
                tr("Prêt — lancez l'étape 2 quand vous voulez", "Ready: start step 2 whenever you like"),
                "ok",
                false,
            );
            self.notice(
                tr("Enregistrement terminé", "Recording finished"),
                tr(
                    "La réunion est gardée ; rien d'autre n'est lancé.",
                    "The meeting is kept; nothing else is started.",
                ),
                Some(&out.id),
            );
            self.idle();
            return;
        }
        let clear = |me: &Self| {
            if let Some(mut s) = Session::load(&out.folder) {
                let kept = me.st().closing || me.st().yielding;
                if !kept {
                    s.update([("active", Value::Null)]);
                }
            }
        };
        if mode_key(&settings) == "auto" {
            self.notice(
                tr("Enregistrement terminé", "Recording finished"),
                tr("La transcription commence.", "The transcription is starting."),
                None,
            );
        }
        let heard = ahead.map(Ahead::finish).unwrap_or_default();
        match self.ask(tr(
            "① Enregistrement terminé. Passer à ② la transcription ?",
            "① Recording finished. Go on to ② the transcription?",
        )) {
            Ok(true) => {
                let mut s = Session::load(&out.folder);
                match s.as_mut().map(|s| s.claim()) {
                    Some(true) => {
                        self.enter(Phase::Busy, &[], true);
                        self.work(s.unwrap(), 2, true, heard);
                    }
                    _ => {
                        self.toast(
                            tr("Réunion utilisée par une autre fenêtre", "Meeting used by another window"),
                            "err",
                        );
                        self.idle();
                    }
                }
            }
            Ok(false) => {
                clear(self);
                self.status(tr("Interrompu après l'étape 1", "Stopped after step 1"), "warn", false);
                self.idle();
            }
            Err(_) => {
                clear(self);
                self.finish_cancel();
                self.idle();
            }
        }
    }

    /// Notes the current moment of the recording; returns its position.
    pub fn mark(&self) -> Option<f64> {
        let mut st = self.st();
        if st.phase != Phase::Recording {
            return None;
        }
        let at = st.recorder.as_ref()?.mark()?;
        st.marks += 1;
        // the page counts from this: a shortcut marks too
        self.emit("marks", json!({"count": st.marks}));
        Some(at)
    }

    /// Keeps what the user types during the recording (checked text).
    pub fn note(&self, text: &str) -> bool {
        let st = self.st();
        st.phase == Phase::Recording && st.recorder.as_ref().is_some_and(|r| r.note(text))
    }

    pub fn pause(&self) {
        let (now, recording) = {
            let st = self.st();
            match st.phase {
                Phase::Recording => {
                    let Some(r) = &st.recorder else { return };
                    if r.is_paused() {
                        r.resume();
                    } else {
                        r.pause();
                    }
                    (r.is_paused(), true)
                }
                Phase::Busy => {
                    let p = !self.0.ctl.pause.load(Ordering::SeqCst);
                    self.0.ctl.pause.store(p, Ordering::SeqCst);
                    (p, false)
                }
                _ => return,
            }
        };
        self.set_paused(now);
        if now {
            if recording {
                self.set_stage("rec", "paused");
            }
            self.status(tr("En pause", "Paused"), "warn", false);
        } else {
            if recording {
                self.set_stage("rec", "running");
                self.status(tr("Enregistrement en cours", "Recording"), "err", true);
            } else {
                self.status("Reprise…", "accent", true);
            }
            self.toast("Reprise", "ok");
        }
    }

    /// Stops whatever runs: the recording keeps its audio, a transcription
    /// or minutes in progress stop at once.
    pub fn cancel(&self) {
        if !matches!(self.phase(), Phase::Recording | Phase::Finishing | Phase::Busy) {
            return;
        }
        self.0.ctl.cancel.store(true, Ordering::SeqCst);
        self.0.ctl.pause.store(false, Ordering::SeqCst);
        self.answer(false);
        self.status(tr("Annulation…", "Cancelling…"), "err", false);
        self.end_capture(true);
    }

    // ------------------------------------------------------------ gate

    /// The question between two steps of a chain (never asked in manual
    /// mode): yes in auto mode, else the user's answer. Cancel answers it too.
    fn ask(&self, question: &str) -> Result<bool> {
        if mode_key(&self.settings()) == "auto" {
            return Ok(true);
        }
        *self.0.answer.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.st().gate = Some(question.into());
        self.emit("gate", json!({"question": question}));
        self.notice(
            tr("Meeting AI attend votre réponse", "Meeting AI is waiting for your answer"),
            question.replace(['①', '②', '③'], "").replace("  ", " ").trim(),
            None,
        );
        self.status(tr("En attente de votre confirmation…", "Waiting for your answer…"), "warn", false);
        let r = loop {
            let g = self.0.answer.lock().unwrap_or_else(|e| e.into_inner());
            let (g, _) = self.0.answered.wait_timeout(g, Duration::from_millis(200)).unwrap_or_else(|e| e.into_inner());
            if self.0.ctl.cancelled() {
                let mut st = self.st();
                st.unanswered = st.yielding;
                break Err(Cancelled.into());
            }
            if let Some(a) = *g {
                break Ok(a);
            }
        };
        self.st().gate = None;
        self.emit("gate", json!({"question": null}));
        r
    }

    /// The user's answer to the question on screen (a stray answer is
    /// harmless: each question starts with none).
    pub fn answer(&self, yes: bool) {
        *self.0.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(yes);
        self.0.answered.notify_all();
    }

    // ------------------------------------------------------------ work

    fn checkpoint(&self) -> Result<()> {
        while self.0.ctl.pause.load(Ordering::SeqCst) && !self.0.ctl.cancelled() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if self.0.ctl.cancelled() {
            bail!(Cancelled);
        }
        Ok(())
    }

    fn is_cancel(&self, e: &anyhow::Error) -> bool {
        e.is::<Cancelled>() || e.is::<transcribe::Cancelled>() || e.is::<summary::Cancelled>() || self.0.ctl.cancelled()
    }

    fn postpone(&self, s: &Session, stage: u8) {
        log::info!("{} waits for the recording, stage {stage}", s.id());
        self.st().postponed.push_back((s.id(), stage));
        self.toast(
            tr(
                "La réunion précédente sera traitée après cet enregistrement",
                "The previous meeting will be processed after this recording",
            ),
            "ok",
        );
    }

    fn finish_cancel(&self) {
        let yielding = self.st().yielding;
        log::info!("work {}", if yielding { "stopped for a recording" } else { "cancelled by the user" });
        if !yielding {
            self.status(tr("Annulé", "Cancelled"), "err", false);
        }
        let running: Vec<String> = self
            .st()
            .stages
            .iter()
            .filter(|(_, v)| *v == "running" || *v == "paused")
            .map(|(k, _)| k.clone())
            .collect();
        for k in running {
            self.set_stage(&k, "idle");
        }
        if !yielding {
            self.toast(tr("Annulé", "Cancelled"), "warn");
        }
    }

    /// Transcription (stage 2) then minutes, or minutes only (stage 3), on a
    /// session this thread holds. The phase is already busy.
    fn work(&self, mut s: Session, stage: u8, chained: bool, heard: Heard) {
        let _awake = KeepAwake::new();
        let settings = self.settings();
        let t0 = Instant::now();
        let mut at = if stage <= 2 { "asr" } else { "llm" };
        let r = self.steps(&mut s, &settings, stage, chained, heard, &mut at);
        match r {
            // each step clears `active` itself when it succeeds
            Ok(()) => log::info!("work done in {:.1} s", t0.elapsed().as_secs_f64()),
            Err(e) if self.is_cancel(&e) => {
                // a recovered meeting stays offered until it is done; closing
                // the window is not cancelling
                let (yielding, asked) = {
                    let mut st = self.st();
                    (st.yielding, std::mem::take(&mut st.unanswered))
                };
                let keep = s.recovered || yielding || self.st().closing;
                s.update([("active", if keep { json!(at) } else { Value::Null })]);
                // a question without an answer: offered again on the home page
                if yielding && !asked {
                    self.postpone(&s, if at == "asr" { 2 } else { 3 });
                }
                self.finish_cancel();
            }
            Err(e) => {
                // `active` stays: the meeting is offered again
                log::error!("{at}: {e:#}");
                self.set_stage(at, "error");
                self.status(tr("Erreur", "Error"), "err", false);
                self.toast(&format!("{e:#}").chars().take(160).collect::<String>(), "err");
            }
        }
        self.0.ctl.pause.store(false, Ordering::SeqCst);
        self.set_paused(false);
        drop(s); // the lock goes before idle: a new job may claim the meeting
        self.idle();
    }

    fn steps(
        &self,
        s: &mut Session,
        settings: &Settings,
        stage: u8,
        chained: bool,
        heard: Heard,
        at: &mut &'static str,
    ) -> Result<()> {
        if stage <= 2 {
            self.checkpoint()?;
            self.set_stage("asr", "running");
            self.check_card("asr", tr("la transcription", "the transcription"));
            self.status(
                tr("Chargement du modèle de transcription…", "Loading the transcription model…"),
                "accent",
                true,
            );
            let (mut asr, mut vad) = self.0.back.load_asr(settings, &mut |m| self.toast(&m, "warn"))?;
            self.status(tr("Transcription en cours…", "Transcribing…"), "accent", true);
            let opts = transcribe::Options::from_config(settings);
            let known = heard.voices.clone();
            let voices = self.0.back.voices().filter(|_| opts.voices);
            let book = self.remembers().then(|| self.voice_book());
            let voices = voices.as_deref().map(|v| voices::Work {
                voices: v,
                known: &known,
                threads: voices::threads(),
                book: book.as_ref(),
            });
            let mut recall = Recall::new(asr.as_mut(), heard);
            let exports = transcribe::session::Exports::from_config(settings);
            let mut shown = -1i64;
            let saved = transcribe::transcribe_voices(
                s,
                &mut recall,
                vad.as_mut().map(|v| &mut **v as &mut dyn Vad),
                voices.as_ref(),
                &opts,
                Some(&exports),
                &self.0.ctl,
                &mut |e| match e {
                    transcribe::Event::RemovingEcho => self.status(
                        tr("Suppression de l'écho dans le micro…", "Removing the echo from the microphone…"),
                        "accent",
                        true,
                    ),
                    transcribe::Event::Voices => {
                        self.status(tr("Reconnaissance des voix…", "Recognising the voices…"), "accent", true)
                    }
                    transcribe::Event::Removed { speaker, removed: r } => {
                        log::info!("{speaker}: left out {} invented phrase(s), {} repeat(s)", r.invented, r.repeats)
                    }
                    transcribe::Event::Progress(p) => {
                        let pc = (p * 100.0) as i64;
                        if pc != shown {
                            shown = pc;
                            self.status(&t!("Transcription en cours… {pc} %", "Transcribing… {pc}%"), "accent", true);
                        }
                    }
                    _ => {}
                },
            )?;
            log::info!("{} of {} utterances heard during the recording", recall.reused, recall.asked);
            // the GPU memory goes to the summary model next
            drop((asr, vad));
            self.set_stage("asr", "done");
            self.emit("transcript", json!({"id": s.id(), "lines": saved.segments.len()}));
            if !chained {
                self.status(tr("Transcription terminée", "Transcription finished"), "ok", false);
                return Ok(());
            }
            if !self.ask(tr(
                "② Transcription terminée. Générer ③ le compte-rendu ?",
                "② Transcription finished. Write ③ the minutes?",
            ))? {
                self.status(tr("Interrompu après l'étape 2", "Stopped after step 2"), "warn", false);
                return Ok(());
            }
        }
        self.checkpoint()?;
        *at = "llm";
        self.set_stage("llm", "running");
        self.check_card("llm", tr("le compte-rendu", "writing the minutes"));
        self.status(tr("Chargement du modèle de compte-rendu…", "Loading the minutes model…"), "accent", true);
        let mut llm = self.0.back.load_llm(settings)?;
        self.status(tr("Génération du compte-rendu…", "Writing the minutes…"), "accent", true);
        let out = paths::output_dir(text(settings, "output_dir"));
        let prefix = text(settings, "file_prefix").trim();
        let prefix = if prefix.is_empty() { "meeting" } else { prefix };
        // about 15 s more on a card; minutes on the CPU
        let opts = summary::Options { two_drafts: llm.on_gpu(), ..Default::default() };
        let saved = summary::summarize_session(
            s,
            llm.as_mut(),
            text(settings, "prompt"),
            text(settings, "initial_prompt"),
            &opts,
            Some((&out, prefix, flag(settings, "save_markdown"))),
            &self.0.ctl.cancel,
            &mut |e| match e {
                summary::Event::Part(i, n) => {
                    self.status(&t!("Compte-rendu : partie {i} sur {n}…", "Minutes: part {i} of {n}…"), "accent", true)
                }
                summary::Event::Draft(i) => self.status(
                    &t!("Rédaction du compte-rendu ({i} sur 2)…", "Writing the minutes ({i} of 2)…"),
                    "accent",
                    true,
                ),
                summary::Event::Combining => self.status(
                    tr("Relecture et mise au propre du compte-rendu…", "Checking and tidying the minutes…"),
                    "accent",
                    true,
                ),
                summary::Event::Merging => {
                    self.status(tr("Compte-rendu : fusion des parties…", "Minutes: merging the parts…"), "accent", true)
                }
                summary::Event::Writing => {
                    self.status(tr("Rédaction du compte-rendu…", "Writing the minutes…"), "accent", true)
                }
                summary::Event::Text(t) => self.emit("minutes_text", json!({"text": t})),
            },
        )?;
        self.set_stage("llm", "done");
        if saved.minutes.truncated {
            self.toast(
                tr(
                    "Réunion très longue : le compte-rendu peut être incomplet",
                    "Very long meeting: the minutes may be incomplete",
                ),
                "warn",
            );
        }
        self.emit("minutes", json!({"id": s.id(), "truncated": saved.minutes.truncated}));
        // the minutes are saved: whatever happens to the chapters, this is done
        let segs = meetingai_core::editing::segments(s);
        if s.chapters().is_empty() && segs.last().is_some_and(|g| g.end >= CHAPTERS_FROM) {
            if let Err(e) = self.cut(s, llm.as_mut()) {
                log::warn!("no chapters: {e:#}");
            }
        }
        self.status(tr("Terminé", "Done"), "ok", false);
        self.emit("finished", json!({"id": s.id()}));
        let of = if s.title().is_empty() { tr("Cliquez pour le lire.", "Click to read them.") } else { s.title() };
        self.notice(tr("Le compte-rendu est prêt", "The minutes are ready"), of, Some(&s.id()));
        Ok(())
    }

    // ------------------------------------------------------- meetings

    fn find(&self, id: &str) -> Option<Session> {
        library::find(&self.root(), id)
    }

    /// Takes an interrupted meeting up at its next step.
    pub fn resume(&self, id: &str) -> bool {
        if !self.claim(Phase::Busy) {
            return false;
        }
        let Some(mut s) = self.find(id) else {
            self.toast(tr("Réunion introuvable", "Meeting not found"), "err");
            self.idle();
            return false;
        };
        if !s.claim() {
            self.toast(tr("Réunion utilisée par une autre fenêtre", "Meeting used by another window"), "warn");
            self.idle();
            return false;
        }
        let Some(stage) = s.next_stage() else {
            s.release();
            self.toast(
                tr("Plus rien à reprendre dans cette réunion", "Nothing left to resume in this meeting"),
                "warn",
            );
            self.idle();
            return false;
        };
        s.recovered = true;
        log::info!("resuming {} at stage {stage}", s.id());
        self.begin(s, stage);
        true
    }

    /// Writes the minutes of a transcribed meeting again (after its
    /// participants were given, or its transcript corrected). The old ones
    /// stay until the new ones are done.
    pub fn rewrite(&self, id: &str) -> bool {
        self.redo(
            id,
            3,
            |s| s.transcript().is_some(),
            tr("Aucune transcription à résumer", "No transcript to summarise"),
        )
    }

    /// Transcribes a meeting again from its audio, then does what the run
    /// mode says. The old transcript stays until the new one is done, and a
    /// corrected one is kept aside.
    pub fn transcribe_again(&self, id: &str) -> bool {
        self.redo(id, 2, |s| s.audio().any(), tr("Aucun enregistrement à transcrire", "No recording to transcribe"))
    }

    fn redo(&self, id: &str, stage: u8, can: impl Fn(&Session) -> bool, or_say: &str) -> bool {
        if !self.claim(Phase::Busy) {
            return false;
        }
        let Some(mut s) = self.find(id).filter(can) else {
            self.toast(or_say, "err");
            self.idle();
            return false;
        };
        if !s.claim() {
            self.toast(tr("Réunion utilisée par une autre fenêtre", "Meeting used by another window"), "warn");
            self.idle();
            return false;
        }
        log::info!("{} again, from stage {stage}", s.id());
        self.begin(s, stage);
        true
    }

    /// Answers a question about a meeting with the summary model: event
    /// `reply`, before idle. The meeting is only read, so it is not locked,
    /// and nothing is saved.
    pub fn question(&self, id: &str, question: &str) -> bool {
        let question = question.trim().to_string();
        if question.is_empty() || question.chars().count() > summary::ask::MAX_QUESTION || !self.claim(Phase::Busy) {
            return false;
        }
        let Some(s) = self.find(id).filter(|s| s.transcript().is_some()) else {
            self.toast(tr("Aucune transcription à interroger", "No transcript to ask"), "err");
            self.idle();
            return false;
        };
        self.answer_with("question", move |me| me.reply(&s, &question));
        true
    }

    /// The same to all the meetings, or those with this label (empty: all):
    /// event `reply_all`.
    pub fn question_all(&self, question: &str, label: &str) -> bool {
        let question = question.trim().to_string();
        if question.is_empty() || question.chars().count() > summary::ask::MAX_QUESTION || !self.claim(Phase::Busy) {
            return false;
        }
        let label = label.to_string();
        self.answer_with("question to all", move |me| me.reply_all(&question, &label));
        true
    }

    /// The settings and the known voices, copied with the meetings.
    fn own_files(&self) -> Vec<PathBuf> {
        let c = self.0.config_path.as_deref();
        c.map_or_else(Vec::new, |c| vec![c.to_path_buf(), voices::book::beside(c)])
    }

    /// Copies the meetings to `to` (`back`: brings back those missing here).
    /// Event `backup`.
    pub fn backup(&self, to: &Path, back: bool) -> bool {
        if !self.claim(Phase::Busy) {
            return false;
        }
        let to = to.to_path_buf();
        self.answer_with(if back { "restore" } else { "backup" }, move |me| {
            use meetingai_core::backup as b;
            let what = if back { tr("Restauration", "Restore") } else { tr("Sauvegarde", "Backup") };
            me.status(&format!("{what}…"), "accent", true);
            let mut shown = None;
            let mut go = |done: u64, total: u64| {
                let now = (done * 100).checked_div(total).unwrap_or(100);
                if shown.replace(now) != Some(now) {
                    me.status(&t!("{what} : {now} %", "{what}: {now}%"), "accent", true);
                }
                me.checkpoint().is_ok()
            };
            let run = if back { b::restore } else { b::save };
            match run(&me.root(), &me.own_files(), &to, &mut go) {
                Ok(r) => {
                    log::info!("{what}: {r:?}");
                    me.emit("backup", json!({"back": back, "report": r}));
                    Ok(())
                }
                Err(b::Stop::Cancelled) => {
                    if me.st().yielding {
                        me.toast(
                            &t!(
                                "{what} arrêtée par l'enregistrement : relancez-la ensuite",
                                "{what} stopped by the recording: start it again afterwards"
                            ),
                            "warn",
                        );
                    }
                    bail!(Cancelled)
                }
                Err(e) => {
                    log::error!("{what}: {e:?}");
                    Err(e.into())
                }
            }
        });
        true
    }

    /// What the next meeting of a folder must know: event `reply_all`.
    pub fn prepare(&self, label: &str) -> bool {
        if label.is_empty() || !self.claim(Phase::Busy) {
            return false;
        }
        let label = label.to_string();
        self.answer_with("next meeting", move |me| me.reply_prepare(&label));
        true
    }

    fn reply_prepare(&self, label: &str) -> Result<()> {
        self.status(tr("Lecture des réunions…", "Reading the meetings…"), "accent", true);
        let mut sessions = meetingai_core::session::sessions(&self.root());
        sessions.retain(|s| s.label() == label && s.minutes_text().is_some());
        sessions.sort_by(|a, b| b.ts().cmp(a.ts()));
        let (mut list, mut tasks) = (Vec::new(), Vec::new());
        for s in &sessions {
            let Some(src) = summary::across::Source::of(s) else { continue };
            for a in meetingai_core::actions::of(s).into_iter().filter(|a| !a.done) {
                let more: Vec<String> = [a.who, a.due].into_iter().filter(|x| !x.is_empty()).collect();
                let more = if more.is_empty() { String::new() } else { format!(" ({})", more.join(", ")) };
                tasks.push((list.len(), format!("{}{more}", a.text)));
            }
            list.push(src);
        }
        if list.is_empty() {
            anyhow::bail!(tr("Aucun compte-rendu dans ce dossier.", "No minutes in this folder."));
        }
        self.checkpoint()?;
        self.check_card("llm", tr("la préparation", "the preparation"));
        self.status(tr("Chargement du modèle…", "Loading the model…"), "accent", true);
        let mut llm = self.0.back.load_llm(&self.settings())?;
        self.checkpoint()?;
        self.status(tr("Préparation de la prochaine réunion…", "Preparing the next meeting…"), "accent", true);
        let r = summary::prepare::prepare(llm.as_mut(), &list, &tasks, &self.0.ctl.cancel)?;
        self.emit_all(tr("Préparer la prochaine réunion", "Prepare the next meeting"), label, &list, r, true);
        Ok(())
    }

    fn reply_all(&self, question: &str, label: &str) -> Result<()> {
        self.status(tr("Lecture des réunions…", "Reading the meetings…"), "accent", true);
        let mut sessions = meetingai_core::session::sessions(&self.root());
        sessions.retain(|s| label.is_empty() || s.label() == label);
        sessions.sort_by(|a, b| b.ts().cmp(a.ts()));
        let list: Vec<_> = sessions.iter().filter_map(summary::across::Source::of).collect();
        if list.is_empty() {
            anyhow::bail!(tr("Aucune réunion à interroger.", "No meeting to ask."));
        }
        self.checkpoint()?;
        self.check_card("llm", tr("la réponse", "the answer"));
        self.status(tr("Chargement du modèle…", "Loading the model…"), "accent", true);
        let mut llm = self.0.back.load_llm(&self.settings())?;
        self.checkpoint()?;
        self.status(tr("Recherche de la réponse…", "Looking for the answer…"), "accent", true);
        let r = summary::across::ask_all(llm.as_mut(), &list, question, &self.0.ctl.cancel)?;
        self.emit_all(question, label, &list, r, false);
        Ok(())
    }

    fn emit_all(
        &self,
        question: &str,
        label: &str,
        list: &[summary::across::Source],
        r: summary::across::Reply,
        prepared: bool,
    ) {
        let cited: Map<String, Value> = r
            .cited
            .iter()
            .map(|c| {
                let (m, n) = (&list[c.meeting], c.number.to_string());
                (n, json!({"id": m.id, "line": c.line, "start": c.line.map(|l| m.segs[l].start)}))
            })
            .collect();
        self.emit(
            "reply_all",
            json!({"question": question, "label": label, "text": r.text, "cited": cited, "read": r.read,
                   "of": list.len(), "truncated": r.truncated, "prepared": prepared}),
        );
    }

    /// Cuts a meeting into chapters again: event `chapters`.
    pub fn chapters(&self, id: &str) -> bool {
        if !self.claim(Phase::Busy) {
            return false;
        }
        let Some(mut s) = self.find(id).filter(|s| s.transcript().is_some()) else {
            self.toast(tr("Aucune transcription à découper", "No transcript to divide"), "err");
            self.idle();
            return false;
        };
        if !s.claim() {
            self.toast(tr("Réunion utilisée par une autre fenêtre", "Meeting used by another window"), "warn");
            self.idle();
            return false;
        }
        self.answer_with("chapters", move |me| {
            me.check_card("llm", tr("le découpage", "finding the chapters"));
            me.status(tr("Chargement du modèle…", "Loading the model…"), "accent", true);
            let mut llm = me.0.back.load_llm(&me.settings())?;
            me.checkpoint()?;
            me.cut(&mut s, llm.as_mut())
        });
        true
    }

    fn cut(&self, s: &mut Session, llm: &mut dyn Llm) -> Result<()> {
        self.status(tr("Découpage en chapitres…", "Finding the chapters…"), "accent", true);
        let segs = meetingai_core::editing::segments(s);
        let list = summary::chapters::chapters(llm, &segs, &self.0.ctl.cancel, &mut |i, n| {
            self.status(
                &t!("Découpage en chapitres : partie {i} sur {n}…", "Finding the chapters: part {i} of {n}…"),
                "accent",
                true,
            )
        })?;
        let list: Vec<Value> = list.iter().map(|c| json!({"start": c.start, "title": c.title})).collect();
        if !s.update([("chapters", json!(list))]) {
            bail!(tr(
                "Chapitres non enregistrés (disque plein ou protégé ?)",
                "Chapters not saved (disk full or protected?)"
            ));
        }
        self.emit("chapters", json!({"id": s.id()}));
        Ok(())
    }

    /// Makes a text from the minutes (an e-mail, a translation…): event
    /// `reply` too, titled by its kind. Nothing is saved.
    pub fn compose(&self, id: &str, kind: &str) -> bool {
        let Some(kind) = summary::compose::Kind::of(kind) else { return false };
        if !self.claim(Phase::Busy) {
            return false;
        }
        let Some(s) = self.find(id).filter(|s| s.minutes_text().is_some()) else {
            self.toast(tr("Aucun compte-rendu à utiliser", "No minutes to use"), "err");
            self.idle();
            return false;
        };
        self.answer_with("text from the minutes", move |me| me.write_text(&s, kind));
        true
    }

    /// Runs `work` with the phase already taken, then goes back to idle.
    fn answer_with(&self, what: &'static str, work: impl FnOnce(&Self) -> Result<()> + Send + 'static) {
        self.arm();
        let me = self.clone();
        std::thread::spawn(move || {
            let _awake = KeepAwake::new();
            let t0 = Instant::now();
            match work(&me) {
                Ok(()) => {
                    log::info!("{what}: done in {:.1} s", t0.elapsed().as_secs_f64());
                    me.status(tr("Prêt", "Ready"), "ok", false);
                }
                Err(e) if me.is_cancel(&e) => me.finish_cancel(),
                Err(e) => {
                    log::error!("{what}: {e:#}");
                    me.status(tr("Erreur", "Error"), "err", false);
                    me.toast(&format!("{e:#}").chars().take(160).collect::<String>(), "err");
                }
            }
            me.idle();
        });
    }

    fn write_text(&self, s: &Session, kind: summary::compose::Kind) -> Result<()> {
        let settings = self.settings();
        self.check_card("llm", tr("le texte", "the text"));
        self.status(tr("Chargement du modèle…", "Loading the model…"), "accent", true);
        let mut llm = self.0.back.load_llm(&settings)?;
        self.checkpoint()?;
        self.status(tr("Rédaction du texte…", "Writing the text…"), "accent", true);
        let about = summary::About::of(s, text(&settings, "initial_prompt"));
        let minutes = s.minutes_text().unwrap_or_default();
        let cancel = &self.0.ctl.cancel;
        let r = summary::compose::compose(llm.as_mut(), kind, &minutes, &about.facts, cancel, &mut |i, n| {
            self.status(
                &t!("Rédaction du texte : partie {i} sur {n}…", "Writing the text: part {i} of {n}…"),
                "accent",
                true,
            )
        })?;
        self.emit(
            "reply",
            json!({"id": s.id(), "question": kind.title(), "text": about.fix_names(&r.text), "times": {}, "made": true,
                   "truncated": r.truncated}),
        );
        Ok(())
    }

    fn reply(&self, s: &Session, question: &str) -> Result<()> {
        let settings = self.settings();
        self.check_card("llm", tr("la réponse", "the answer"));
        self.status(tr("Chargement du modèle…", "Loading the model…"), "accent", true);
        let mut llm = self.0.back.load_llm(&settings)?;
        self.checkpoint()?;
        self.status(tr("Recherche de la réponse…", "Looking for the answer…"), "accent", true);
        let segs = meetingai_core::editing::segments(s);
        let about = summary::About::of(s, text(&settings, "initial_prompt"));
        let cancel = &self.0.ctl.cancel;
        let r = summary::ask::ask(
            llm.as_mut(),
            &segs,
            question,
            &format!("{}{}", about.facts, about.notes),
            cancel,
            &mut |i, n| {
                self.status(
                    &t!("Recherche de la réponse : partie {i} sur {n}…", "Looking for the answer: part {i} of {n}…"),
                    "accent",
                    true,
                )
            },
        )?;
        // the time of each line: it stays right when lines are removed later
        let times: Map<String, Value> = r.lines.iter().map(|n| (n.to_string(), json!(segs[n - 1].start))).collect();
        self.emit(
            "reply",
            json!({"id": s.id(), "question": question, "text": about.fix_names(&r.text), "times": times,
                   "truncated": r.truncated}),
        );
        Ok(())
    }

    fn begin(&self, s: Session, stage: u8) {
        self.arm();
        self.set_stage("rec", "done");
        self.set_stage("asr", if stage == 3 { "done" } else { "idle" });
        self.set_stage("llm", "idle");
        let chained = mode_key(&self.settings()) != "manual";
        let me = self.clone();
        std::thread::spawn(move || me.work(s, stage, chained, Heard::default()));
    }

    /// Hides an interrupted meeting from the resume list (files kept).
    pub fn dismiss(&self, id: &str) -> bool {
        let Some(mut s) = self.find(id) else { return false };
        if !s.claim() {
            self.toast(tr("Réunion utilisée par une autre fenêtre", "Meeting used by another window"), "warn");
            return false;
        }
        let ok = s.update([("dismissed", json!(true))]);
        s.release();
        if !ok {
            self.toast(tr("Impossible d'enregistrer ce choix", "Cannot save this choice"), "err");
        }
        ok
    }

    /// Moves a whole meeting to the Recycle Bin. The files exported to the
    /// minutes folder stay, and so do the known voices.
    pub fn delete_meeting(&self, id: &str) -> Result<(), EditError> {
        let mut s = self.find(id).ok_or(EditError::Missing)?;
        if !s.claim() {
            return Err(EditError::Busy);
        }
        // Windows moves no folder with an open file in it
        s.release();
        self.0.back.recycle(std::slice::from_ref(&s.folder)).map_err(|e| {
            log::error!("{id} not deleted: {e}");
            EditError::Io
        })?;
        log::info!("{id} moved to the Recycle Bin");
        Ok(())
    }

    /// Moves the audio of old finished meetings to the Recycle Bin, if the
    /// user asked for it (`audio_days`). Returns the number of meetings.
    pub fn clean_audio(&self, now: f64) -> usize {
        let st = self.settings();
        let days = st.i64("audio_days");
        if days <= 0 || !AUDIO_DAYS.contains(&days) {
            return 0;
        }
        let root = paths::record_dir(text(&st, "record_dir"));
        let mut old = library::old_audio(&root, now - days as f64 * 86_400.0);
        old.retain_mut(|(s, _)| s.claim());
        let files: Vec<PathBuf> = old.iter().flat_map(|o| o.1.clone()).collect();
        if files.is_empty() {
            return 0;
        }
        if let Err(e) = self.0.back.recycle(&files) {
            log::error!("old audio not deleted: {e}");
            return 0;
        }
        let n = old.len();
        log::info!("audio of {n} meeting(s) older than {days} days moved to the Recycle Bin");
        let many = if n > 1 {
            t!("de {n} anciennes réunions", "{n} old meetings")
        } else {
            tr("d'une ancienne réunion", "an old meeting").into()
        };
        self.toast(&t!("Audio {many} mis à la Corbeille", "Audio of {many} moved to the Recycle Bin"), "");
        n
    }

    /// Copies an audio file into a new meeting and processes it. The path
    /// must come from the file dialog, never from the page.
    pub fn import(&self, path: &Path) -> bool {
        if !self.claim(Phase::Busy) {
            return false;
        }
        self.arm();
        self.st().importing = true;
        let me = self.clone();
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            me.status(tr("Import du fichier…", "Importing the file…"), "accent", true);
            let settings = me.settings();
            let root = paths::record_dir(text(&settings, "record_dir"));
            let done = recorder::import(&root, text(&settings, "file_prefix"), &path, &me.0.ctl.cancel);
            me.st().importing = false;
            match done {
                Ok(mut s) => {
                    log::info!("imported {} as {}", path.display(), s.id());
                    s.recovered = true;
                    me.begin(s, 2);
                }
                Err(e) => {
                    if me.0.ctl.cancelled() {
                        me.finish_cancel();
                    } else {
                        log::error!("import: {e:#}");
                        me.status(tr("Import impossible", "Import failed"), "err", false);
                        me.toast(&format!("{e}"), "err");
                    }
                    me.idle();
                }
            }
        });
        true
    }

    /// The window closes. Closing is not cancelling: the recording keeps
    /// its audio and every unfinished meeting is offered at the next start.
    pub fn close(&self) {
        let (rec, ahead) = {
            let mut st = self.st();
            st.closing = true;
            (st.recorder.take(), st.ahead.take())
        };
        self.0.ctl.cancel.store(true, Ordering::SeqCst);
        self.0.ctl.pause.store(false, Ordering::SeqCst);
        self.answer(false);
        drop(ahead);
        drop(rec); // files finished, the session stays `active: "rec"`
    }
}
