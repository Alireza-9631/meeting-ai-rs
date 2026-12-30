//! A transcription model in a helper process, `meetingai-asr`, for the
//! models whisper.cpp cannot read. Their library has its own copy of ggml,
//! and two copies cannot be linked into one program.
//!
//! ```text
//! → {"op":"load","model":"…"}
//! ← {"name":"…","gpu":true,"languages":["fr",…],"warn":null}   or {"error":"…"}
//! → {"op":"transcribe","language":"fr","samples":16000}, then the samples
//!   (f32, little-endian)
//! ← {"pieces":[[start,end,"text"],…]}   or {"error":"…"}
//! → the end of the pipe: stop
//! ```

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use meetingai_core::lang::tr;
use meetingai_core::t;
use serde_json::{json, Value};

use crate::ahead::read_pieces;
use crate::{Asr, Options, Piece};

/// The program, next to the app.
pub const PROGRAM: &str = if cfg!(windows) { "meetingai-asr.exe" } else { "meetingai-asr" };
/// Loading a large model from a slow disk can take a while.
const LOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// One utterance (28 s at most), on a slow processor.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(600);
/// Longer than any utterance: what comes is not one.
const MOST: usize = 600 * 16_000;

fn gone() -> &'static str {
    tr("Le moteur de transcription s'est arrêté.", "The transcription engine has stopped.")
}

/// An [`Asr`] served by another process (or any pair of streams, for tests).
pub struct RemoteAsr {
    orders: Option<Sender<Vec<u8>>>,
    lines: Receiver<Value>,
    name: String,
    pub gpu: bool,
    languages: Vec<String>,
    child: Option<Child>,
}

impl RemoteAsr {
    /// Where the program is, in the folder of the app.
    pub fn program(app_dir: &Path) -> PathBuf {
        app_dir.join(PROGRAM)
    }

    /// Starts the program and loads `model` in it. `on_fallback`: why it is
    /// on the processor.
    pub fn spawn(exe: &Path, model: &Path, on_fallback: &mut dyn FnMut(String)) -> Result<Self> {
        let mut cmd = Command::new(exe);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().with_context(|| {
            t!("Moteur de transcription introuvable ({})", "Transcription engine not found ({})", exe.display())
        })?;
        let input = child.stdin.take().context("stdin")?;
        let output = child.stdout.take().context("stdout")?;
        let mut me = Self::new(Box::new(input), Box::new(output));
        me.child = Some(child);
        me.load(model, on_fallback)?;
        Ok(me)
    }

    /// Talks to a server already running on these streams, and loads `model`.
    pub fn connect(
        out: Box<dyn Write + Send>,
        input: Box<dyn Read + Send>,
        model: &Path,
        on_fallback: &mut dyn FnMut(String),
    ) -> Result<Self> {
        let mut me = Self::new(out, input);
        me.load(model, on_fallback)?;
        Ok(me)
    }

    fn new(mut out: Box<dyn Write + Send>, input: Box<dyn Read + Send>) -> Self {
        // written by a thread: a program that reads no more must not hold
        // the app back. Both threads end with the process.
        let (orders, todo) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for o in todo {
                if out.write_all(&o).and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
        });
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(input).lines().map_while(Result::ok) {
                match serde_json::from_str::<Value>(&l) {
                    Ok(v) if v.is_object() => {
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                    // anything else its library may print
                    _ => log::warn!("asr helper: not an answer: {l}"),
                }
            }
        });
        Self { orders: Some(orders), lines, name: String::new(), gpu: false, languages: vec![], child: None }
    }

    fn load(&mut self, model: &Path, on_fallback: &mut dyn FnMut(String)) -> Result<()> {
        let v = self.ask(json!({"op": "load", "model": model.to_string_lossy()}), &[], LOAD_TIMEOUT)?;
        self.name = v["name"].as_str().unwrap_or("asr").to_string();
        self.gpu = v["gpu"] == json!(true);
        let all = v["languages"].as_array().into_iter().flatten();
        self.languages = all.filter_map(|l| l.as_str()).map(String::from).collect();
        if let Some(e) = v["warn"].as_str() {
            on_fallback(t!(
                "GPU indisponible ({e}). Repli CPU…",
                "Graphics card unavailable ({e}). Using the processor…"
            ));
        }
        Ok(())
    }

    /// Sends a request; an `error` answer becomes an error.
    fn ask(&self, order: Value, pcm: &[f32], timeout: Duration) -> Result<Value> {
        let mut bytes = format!("{order}\n").into_bytes();
        bytes.reserve(4 * pcm.len());
        bytes.extend(pcm.iter().flat_map(|x| x.to_le_bytes()));
        // an error (it has stopped) also shows below
        let _ = self.orders.as_ref().context(gone())?.send(bytes);
        let v = match self.lines.recv_timeout(timeout) {
            Ok(v) => v,
            Err(RecvTimeoutError::Timeout) => {
                bail!(tr("Le moteur de transcription ne répond plus.", "The transcription engine no longer answers."))
            }
            Err(RecvTimeoutError::Disconnected) => bail!(gone()),
        };
        if let Some(e) = v["error"].as_str() {
            bail!("{e}");
        }
        Ok(v)
    }
}

impl Asr for RemoteAsr {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn transcribe(&mut self, pcm: &[f32], o: &Options) -> Result<Vec<Piece>> {
        if let Some(l) = o.language.as_ref().filter(|l| !self.languages.is_empty() && !self.languages.contains(l)) {
            bail!(t!(
                "Ce modèle de transcription ne connaît pas la langue parlée choisie ({l}) : choisissez un autre modèle dans Réglages, Modèles d'IA.",
                "This transcription model does not know the spoken language you chose ({l}): choose another model in Settings, AI models."
            ));
        }
        let v =
            self.ask(json!({"op": "transcribe", "language": o.language, "samples": pcm.len()}), pcm, ANSWER_TIMEOUT)?;
        read_pieces(&v["pieces"]).context(tr(
            "Réponse illisible du moteur de transcription.",
            "Unreadable answer from the transcription engine.",
        ))
    }
}

impl Drop for RemoteAsr {
    fn drop(&mut self) {
        self.orders = None; // the end of the pipe tells it to stop
        if let Some(mut c) = self.child.take() {
            // its graphics memory is free once it is gone
            for _ in 0..100 {
                if matches!(c.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// A model loaded in the helper.
pub struct Loaded {
    pub asr: Box<dyn Asr>,
    pub gpu: bool,
    /// The languages it knows (empty: not said).
    pub languages: Vec<String>,
    /// Why it is not on the graphics card.
    pub warn: Option<String>,
}

/// The helper's side: answers requests from `input` on `out` until the end
/// of the pipe.
pub fn serve(input: impl Read, mut out: impl Write, load: &mut dyn FnMut(&Path) -> Result<Loaded>) -> Result<()> {
    let mut input = BufReader::new(input);
    let mut asr: Option<Box<dyn Asr>> = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let v: Value = serde_json::from_str(&line)?;
        let answer = match v["op"].as_str() {
            Some("load") => load(Path::new(v["model"].as_str().unwrap_or(""))).map(|l| {
                let a = json!({"name": l.asr.name(), "gpu": l.gpu, "languages": l.languages, "warn": l.warn});
                asr = Some(l.asr);
                a
            }),
            Some("transcribe") => {
                // read first: an error must not leave the samples in the pipe
                let n = v["samples"].as_u64().map_or(usize::MAX, |n| n as usize);
                ensure!(n <= MOST, "{n} samples");
                let mut bytes = vec![0u8; 4 * n];
                input.read_exact(&mut bytes)?;
                let pcm: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
                let o = Options { language: v["language"].as_str().map(String::from), ..Options::default() };
                asr.as_mut().context("no model").and_then(|a| a.transcribe(&pcm, &o)).map(|p| {
                    let p: Vec<Value> = p.iter().map(|p| json!([p.start, p.end, p.text])).collect();
                    json!({"pieces": p})
                })
            }
            _ => bail!("unknown request"),
        };
        writeln!(out, "{}", answer.unwrap_or_else(|e| json!({"error": format!("{e:#}")})))?;
        out.flush()?;
    }
}
