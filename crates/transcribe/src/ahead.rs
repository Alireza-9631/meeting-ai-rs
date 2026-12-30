//! Transcribing during the recording (todo S1), so little is left at Stop.
//!
//! A helper process (the app itself, started with [`ARG`]) reads the files
//! being recorded from time to time and transcribes the utterances already
//! over. At Stop the usual transcription runs on the whole recording, and
//! [`Recall`] answers for Whisper when an utterance is, sample for sample,
//! one the helper has heard. So the transcript is the same with or without
//! the helper, whatever it did or missed.
//!
//! It works because every step only looks back: decoding, echo removal and
//! the VAD give the same start for the beginning of a recording as for all
//! of it (but its last seconds, left alone here).
//!
//! A process of its own because Whisper runs on the graphics card: a crash
//! there must not take the recording down. One JSON object per line:
//!
//! ```text
//! → {"folder":"…","settings":{…},"every":60,"grow":0.1}
//! ← {"asr":"…"}  {"key":"…","pieces":[[start,end,"text"],…]}  {"log":"…"}
//!   {"voices":"…","block":{…}}  (see `crate::voices`)
//! → anything, or the end of the pipe: stop
//! ```

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use meetingai_core::session::Tracks;
use meetingai_core::Session;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::session::remove_echo;
use crate::voices::{self, Block, Known, Voices};
use crate::{utterances, Asr, Cancelled, Control, Options, Piece, Vad, RATE};

/// The app started with this argument is the helper.
pub const ARG: &str = "--transcribe-ahead";
/// Seconds at the end of an unfinished recording that may still change.
const UNSETTLED: f64 = 5.0;
/// First look, and the shortest time between two.
const EVERY: f64 = 60.0;
/// A look starts again from the beginning (except for Whisper): one every
/// time the recording is 10 % longer keeps that small, and leaves 10 % at
/// most to do at Stop.
const GROW: f64 = 0.1;
/// How long the helper may take to end its current utterance at Stop.
const GRACE: Duration = Duration::from_secs(2);

/// Names an utterance: its samples and the settings Whisper gets.
pub fn key(pcm: &[f32], opts: &Options) -> String {
    let mut h = Sha256::new();
    h.update(format!("{opts:?}"));
    let mut bytes = Vec::with_capacity(4 * 4096);
    for part in pcm.chunks(4096) {
        bytes.clear();
        bytes.extend(part.iter().flat_map(|x| x.to_le_bytes()));
        h.update(&bytes);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// What the helper heard, and with which engine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Heard {
    pub asr: String,
    pub pieces: HashMap<String, Vec<Piece>>,
    pub voices: Known,
}

/// Whisper, except for the utterances already heard by the same engine.
pub struct Recall<'a> {
    asr: &'a mut dyn Asr,
    heard: Heard,
    /// Utterances answered from memory, and all of them.
    pub reused: usize,
    pub asked: usize,
}

impl<'a> Recall<'a> {
    pub fn new(asr: &'a mut dyn Asr, heard: Heard) -> Self {
        // the graphics card and the processor may not write the same words
        let heard = if heard.asr == asr.name() { heard } else { Heard::default() };
        Self { asr, heard, reused: 0, asked: 0 }
    }
}

impl Asr for Recall<'_> {
    fn name(&self) -> String {
        self.asr.name()
    }

    fn transcribe(&mut self, pcm: &[f32], opts: &Options) -> Result<Vec<Piece>> {
        self.asked += 1;
        if !self.heard.pieces.is_empty() {
            if let Some(p) = self.heard.pieces.get(&key(pcm, opts)) {
                self.reused += 1;
                return Ok(p.clone());
            }
        }
        self.asr.transcribe(pcm, opts)
    }
}

// ------------------------------------------------------------- the helper

/// Loads the VAD (None: not installed), then the model (None: no graphics
/// card; on the processor it would slow the whole PC during the meeting).
pub struct Load<'a> {
    /// Room on the graphics card: without it, a look is put off (a game
    /// would slow down, and so would Whisper).
    pub room: &'a mut dyn FnMut() -> bool,
    pub vad: &'a mut dyn FnMut() -> Result<Option<Box<dyn Vad>>>,
    pub asr: &'a mut dyn FnMut() -> Result<Option<Box<dyn Asr>>>,
    /// Tells the voices apart (None: models not there).
    pub voices: Option<&'a dyn Voices>,
}

/// One look at an unfinished recording: each settled utterance not in
/// `done` goes through Whisper, loaded only if there is one. Returns the
/// seconds recorded, or None without a graphics card.
fn look(
    tracks: &Tracks,
    load: &mut Load<'_>,
    opts: &Options,
    done: &mut HashSet<String>,
    ctl: &Control,
    say: &mut dyn FnMut(Value) -> Result<()>,
) -> Result<Option<f64>> {
    let mut pcm = Vec::new();
    for (k, path) in tracks.iter() {
        pcm.push((k, audio::decode_16k_mono(path)?));
    }
    // the files are not written at the same instant: up to where both are
    let n = pcm.iter().map(|t| t.1.len()).min().unwrap_or(0);
    let seconds = n as f64 / RATE;
    remove_echo(&mut pcm, ctl, &mut |_| {})?;
    hear(&pcm, seconds, load, opts, done, ctl, say).and_then(|gpu| {
        let Some(v) = load.voices.filter(|_| gpu) else { return Ok(gpu.then_some(seconds)) };
        listen_ahead(v, &pcm, done, ctl, say)?;
        Ok(Some(seconds))
    })
}

/// The blocks of [`voices`] already whole, a few at a time.
fn listen_ahead(
    v: &dyn Voices,
    pcm: &[(&str, Vec<f32>)],
    done: &mut HashSet<String>,
    ctl: &Control,
    say: &mut dyn FnMut(Value) -> Result<()>,
) -> Result<()> {
    let mut todo = Vec::new();
    for (_, p) in pcm {
        let mut at = voices::blocks(p.len());
        at.pop(); // the last one still grows
        for (a, b) in at {
            let k = voices::key(&p[a..b]);
            if !done.contains(&k) {
                todo.push((k, &p[a..b]));
            }
        }
    }
    // the meeting comes first: a third of the threads used after it
    let threads = (voices::threads() / 3).max(1);
    for some in todo.chunks(threads) {
        let new = Mutex::new(Vec::new());
        let parts: Vec<&[f32]> = some.iter().map(|t| t.1).collect();
        voices::listen(v, threads, &parts, &|| ctl.cancelled(), &|i, b| {
            new.lock().unwrap_or_else(|e| e.into_inner()).push((i, b));
        })?;
        for (i, b) in new.into_inner().unwrap_or_else(|e| e.into_inner()) {
            say(json!({"voices": some[i].0, "block": b.to_json()}))?;
            done.insert(some[i].0.clone());
        }
    }
    Ok(())
}

/// Whisper's part of a look; false without a graphics card.
fn hear(
    pcm: &[(&str, Vec<f32>)],
    seconds: f64,
    load: &mut Load<'_>,
    opts: &Options,
    done: &mut HashSet<String>,
    ctl: &Control,
    say: &mut dyn FnMut(Value) -> Result<()>,
) -> Result<bool> {
    let mut vad = (load.vad)()?;
    let mut todo = Vec::new();
    for (_, p) in pcm {
        let parts = utterances(vad.as_mut().map(|v| &mut **v as &mut dyn Vad), p, opts)?;
        for (start, end) in parts {
            if end > seconds - UNSETTLED {
                break;
            }
            let u = crate::samples(p, start, end);
            let k = key(u, opts);
            if !u.is_empty() && !done.contains(&k) {
                todo.push((k, u));
            }
        }
        if ctl.cancelled() {
            bail!(Cancelled);
        }
    }
    if todo.is_empty() {
        return Ok(true);
    }
    let Some(mut asr) = (load.asr)()? else { return Ok(false) };
    say(json!({"asr": asr.name()}))?;
    for (k, u) in todo {
        if ctl.cancelled() {
            bail!(Cancelled);
        }
        let pieces: Vec<Value> = asr.transcribe(u, opts)?.iter().map(|p| json!([p.start, p.end, p.text])).collect();
        say(json!({"key": k, "pieces": pieces}))?;
        done.insert(k);
    }
    Ok(true)
}

/// The helper: looks at the recording again and again until told to stop.
pub fn serve(input: impl Read + Send + 'static, mut out: impl Write, mut load: Load<'_>) -> Result<()> {
    let mut input = BufReader::new(input);
    let mut line = String::new();
    input.read_line(&mut line)?;
    let v: Value = serde_json::from_str(&line).context("ordre illisible")?;
    let folder = Path::new(v["folder"].as_str().unwrap_or("")).to_path_buf();
    let empty = Map::new();
    let opts = Options::from_config(v["settings"].as_object().unwrap_or(&empty));
    if !opts.voices {
        load.voices = None;
    }
    let every = v["every"].as_f64().unwrap_or(EVERY);
    let grow = v["grow"].as_f64().unwrap_or(GROW);
    let ctl = Arc::new(Control::default());
    let stop = ctl.clone();
    std::thread::spawn(move || {
        // a word or the end of the pipe (the app is gone): stop
        let _ = input.read(&mut [0u8; 1]);
        stop.cancel.store(true, Ordering::SeqCst);
    });
    let mut say = |v: Value| -> Result<()> {
        writeln!(out, "{v}")?;
        Ok(out.flush()?)
    };
    let (mut done, mut size, mut wait, mut errors) = (HashSet::new(), 0, every, 0);
    loop {
        let t = Instant::now();
        while t.elapsed().as_secs_f64() < wait {
            if ctl.cancelled() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let Some(s) = Session::load(&folder) else { return Ok(()) };
        let now = s.size();
        if now == size {
            continue; // paused: nothing new
        }
        if !(load.room)() {
            say(json!({"log": "another program fills the graphics card: later"}))?;
            continue;
        }
        size = now;
        let t = Instant::now();
        let before = done.len();
        match look(&s.audio(), &mut load, &opts, &mut done, &ctl, &mut say) {
            Ok(Some(seconds)) => {
                errors = 0;
                wait = every.max(seconds * grow);
                let n = done.len() - before;
                say(json!({"log": format!("{seconds:.0} s recorded, {n} new in {:.1} s", t.elapsed().as_secs_f64())}))?;
            }
            Ok(None) => return say(json!({"log": "no graphics card: transcribed after the recording"})),
            Err(e) if e.is::<Cancelled>() => return Ok(()),
            Err(e) => {
                errors += 1;
                say(json!({"log": format!("look failed: {e:#}")}))?;
                if errors == 3 {
                    return Ok(());
                }
            }
        }
    }
}

// ---------------------------------------------------------------- the app

/// The helper as the app sees it. Dropped: ended at once.
pub struct Ahead {
    out: Option<Box<dyn Write + Send>>,
    heard: Arc<Mutex<Heard>>,
    reader: Option<JoinHandle<()>>,
    child: Option<Child>,
}

impl Ahead {
    /// Starts the helper `cmd` on a meeting folder being recorded.
    pub fn spawn(cmd: Command, folder: &Path, settings: &Map<String, Value>) -> Result<Self> {
        Self::spawn_every(cmd, folder, settings, EVERY, GROW)
    }

    /// `every`: seconds between two looks, at least; `grow`: and this part
    /// of the length recorded (other values only to try it faster).
    pub fn spawn_every(
        mut cmd: Command,
        folder: &Path,
        settings: &Map<String, Value>,
        every: f64,
        grow: f64,
    ) -> Result<Self> {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // the recording and the user's other programs go first
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        let mut child = cmd.spawn().context("démarrage de la transcription anticipée")?;
        let (input, output) = (child.stdin.take().context("stdin")?, child.stdout.take().context("stdout")?);
        let order = json!({"folder": folder.to_string_lossy(), "settings": settings, "every": every, "grow": grow});
        let mut me = Self::connect(Box::new(input), Box::new(output), &order)?;
        me.child = Some(child);
        Ok(me)
    }

    /// Talks to a helper already running on these streams.
    pub fn connect(mut out: Box<dyn Write + Send>, input: Box<dyn Read + Send>, order: &Value) -> Result<Self> {
        writeln!(out, "{order}")?;
        out.flush()?;
        let heard = Arc::new(Mutex::new(Heard::default()));
        let to = heard.clone();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(input).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let mut h = to.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(l) = v["log"].as_str() {
                    log::info!("ahead: {l}");
                } else if let Some(a) = v["asr"].as_str() {
                    h.asr = a.to_string();
                } else if let (Some(k), Some(p)) = (v["key"].as_str(), read_pieces(&v["pieces"])) {
                    h.pieces.insert(k.to_string(), p);
                } else if let (Some(k), Some(b)) = (v["voices"].as_str(), Block::from_json(&v["block"])) {
                    h.voices.insert(k.to_string(), b);
                }
            }
        });
        Ok(Self { out: Some(out), heard, reader: Some(reader), child: None })
    }

    /// The recording is over: what was heard, two seconds later at most.
    pub fn finish(mut self) -> Heard {
        self.out = None; // the end of the pipe tells it to stop
        let t = Instant::now();
        while t.elapsed() < GRACE && self.reader.as_ref().is_some_and(|r| !r.is_finished()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let h = std::mem::take(&mut *self.heard.lock().unwrap_or_else(|e| e.into_inner()));
        h
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.out = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub(crate) fn read_pieces(v: &Value) -> Option<Vec<Piece>> {
    v.as_array()?
        .iter()
        .map(|p| Some(Piece { start: p[0].as_f64()?, end: p[1].as_f64()?, text: p[2].as_str()?.to_string() }))
        .collect()
}
