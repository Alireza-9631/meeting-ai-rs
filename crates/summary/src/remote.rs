//! The summary model in a helper process.
//!
//! whisper.cpp and llama.cpp each bundle their own copy of ggml, and two
//! copies cannot be linked into one program (duplicate symbols, different
//! versions). The app keeps Whisper; llama.cpp runs in `meetingai-llm`,
//! which this module talks to with one JSON object per line:
//!
//! ```text
//! → {"op":"load","model":"…","temperature":0.2,"top_p":0.9}
//! ← {"ok":true,"name":"…","limit":32768,"gpu":true}  or {"error":"…"}
//! → {"op":"count","text":"…"}              ← {"n":123}
//! → {"op":"generate","prompt":"…","max":2048,"seed":1234}
//! ← {"text":"…"} …  then {"done":true,"text":"…","stop":"end"|"length"|"cancelled"}
//! → {"op":"cancel"}                          (any time during a generation)
//! → {"op":"quit"}
//! ```
//!
//! Other gains: closing the helper frees all its GPU memory, and a crash in
//! it cannot take the app (or a recording) down.

use meetingai_core::lang::tr;
use meetingai_core::t;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::{Generation, Llm, Stop};

/// Loading a 9B model from a slow disk can take a while.
const LOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// Any other answer but a generation's pieces.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);
/// After a cancel, how long the model may take to stop. A generation has no
/// other limit: on the CPU, reading a long prompt takes minutes before the
/// first word, and a helper that dies closes its pipe, which is seen at once.
const CANCEL_GRACE: Duration = Duration::from_secs(3);

fn gone() -> &'static str {
    tr("Le moteur de compte-rendu s'est arrêté.", "The minutes engine has stopped.")
}

/// A [`Llm`] served by another process (or any pair of streams, for tests).
pub struct RemoteLlm {
    out: Mutex<Box<dyn Write + Send>>,
    lines: Receiver<Value>,
    name: String,
    limit: usize,
    gpu: bool,
    seed: u32,
    child: Option<Child>,
}

impl RemoteLlm {
    /// Starts `exe` and loads `model` in it.
    pub fn spawn(exe: &Path, model: &Path, temperature: f32, top_p: f32) -> Result<Self> {
        let mut cmd = Command::new(exe);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().with_context(|| {
            t!("Moteur de compte-rendu introuvable ({})", "Minutes engine not found ({})", exe.display())
        })?;
        let input = child.stdin.take().context("stdin")?;
        let output = child.stdout.take().context("stdout")?;
        let mut me = Self::connect(Box::new(input), Box::new(output), model, temperature, top_p)?;
        me.child = Some(child);
        Ok(me)
    }

    /// Talks to a server already running on these streams, and loads `model`.
    pub fn connect(
        out: Box<dyn Write + Send>,
        input: Box<dyn Read + Send>,
        model: &Path,
        temperature: f32,
        top_p: f32,
    ) -> Result<Self> {
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(input).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => {
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                    Err(_) => log::warn!("llm helper: not JSON: {line}"),
                }
            }
        });
        let mut me = Self {
            out: Mutex::new(out),
            lines,
            name: String::new(),
            limit: 0,
            gpu: false,
            seed: crate::SEED,
            child: None,
        };
        me.send(&json!({"op": "load", "model": model.to_string_lossy(), "temperature": temperature, "top_p": top_p}))?;
        let v = me.answer(LOAD_TIMEOUT)?;
        me.name = v["name"].as_str().unwrap_or("llm").to_string();
        me.limit = v["limit"].as_u64().unwrap_or(4096) as usize;
        me.gpu = v["gpu"] == json!(true);
        Ok(me)
    }

    fn send(&self, v: &Value) -> Result<()> {
        let mut o = self.out.lock().map_err(|_| anyhow!(gone()))?;
        writeln!(o, "{v}").and_then(|_| o.flush()).map_err(|_| anyhow!(gone()))
    }

    fn next(&self, timeout: Duration) -> Result<Value> {
        match self.lines.recv_timeout(timeout) {
            Ok(v) => Ok(v),
            Err(RecvTimeoutError::Timeout) => {
                bail!(tr("Le moteur de compte-rendu ne répond plus.", "The minutes engine no longer answers."))
            }
            Err(RecvTimeoutError::Disconnected) => bail!(gone()),
        }
    }

    /// The next answer; an `error` answer becomes an error.
    fn answer(&self, timeout: Duration) -> Result<Value> {
        let v = self.next(timeout)?;
        if let Some(e) = v["error"].as_str() {
            bail!("{e}");
        }
        Ok(v)
    }
}

impl Llm for RemoteLlm {
    fn on_gpu(&self) -> bool {
        self.gpu
    }

    fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn context_limit(&self) -> usize {
        self.limit
    }

    fn count_tokens(&self, text: &str) -> usize {
        // a failure counts high, so the parts stay small enough
        let fallback = text.len() / 2 + 1;
        if self.send(&json!({"op": "count", "text": text})).is_err() {
            return fallback;
        }
        match self.answer(ANSWER_TIMEOUT) {
            Ok(v) => v["n"].as_u64().map_or(fallback, |n| n as usize),
            Err(_) => fallback,
        }
    }

    fn generate(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generation> {
        self.send(&json!({"op": "generate", "prompt": prompt, "max": max_tokens, "seed": self.seed}))?;
        let mut asked = false;
        let mut since_cancel = Duration::ZERO;
        let mut so_far = String::new();
        loop {
            if cancel.load(Ordering::SeqCst) && !asked {
                asked = true;
                self.send(&json!({"op": "cancel"}))?;
            }
            let v = match self.lines.recv_timeout(Duration::from_millis(20)) {
                Ok(v) => v,
                Err(RecvTimeoutError::Timeout) => {
                    if asked {
                        since_cancel += Duration::from_millis(20);
                        // still busy (one long piece of work): stop waiting;
                        // dropping this client then ends the helper
                        if since_cancel > CANCEL_GRACE {
                            log::warn!("llm helper: no answer {CANCEL_GRACE:?} after cancel");
                            return Ok(Generation { text: so_far, stop: Stop::Cancelled });
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => bail!(gone()),
            };
            if let Some(e) = v["error"].as_str() {
                bail!("{e}");
            }
            if v["done"] == json!(true) {
                let stop = match v["stop"].as_str() {
                    Some("length") => Stop::Length,
                    Some("cancelled") => Stop::Cancelled,
                    _ => Stop::End,
                };
                return Ok(Generation { text: v["text"].as_str().unwrap_or("").to_string(), stop });
            }
            if let Some(t) = v["text"].as_str() {
                on_text(t);
                so_far.push_str(t);
            }
        }
    }
}

impl Drop for RemoteLlm {
    fn drop(&mut self) {
        let _ = self.send(&json!({"op": "quit"}));
        if let Some(mut c) = self.child.take() {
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

/// Loads a model in the helper: (file, temperature, top-p).
pub type Loader<'a> = dyn FnMut(&Path, f32, f32) -> Result<Box<dyn Llm>> + 'a;

/// The helper's side: answers requests from `input` on `out` with the
/// model `load` returns. Ends on `quit` or when the app goes away.
pub fn serve(input: impl Read + Send + 'static, out: impl Write, load: &mut Loader<'_>) -> Result<()> {
    let out = Mutex::new(out);
    let say = |v: Value| -> Result<()> {
        let mut o = out.lock().map_err(|_| anyhow!("poisoned"))?;
        writeln!(o, "{v}")?;
        o.flush()?;
        Ok(())
    };
    // cancel is read while a generation runs: requests come through a
    // thread that raises it at once, in order (a cancel is never lost by
    // being seen before its own generate)
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<Value>();
    let flag = cancel.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(input).lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["op"].as_str() {
                Some("cancel") => flag.store(true, Ordering::SeqCst),
                Some("generate") => {
                    flag.store(false, Ordering::SeqCst);
                    let _ = tx.send(v);
                }
                _ => {
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut llm: Option<Box<dyn Llm>> = None;
    for v in rx {
        match v["op"].as_str() {
            Some("load") => {
                let model = Path::new(v["model"].as_str().unwrap_or(""));
                let t = v["temperature"].as_f64().unwrap_or(0.2) as f32;
                let p = v["top_p"].as_f64().unwrap_or(0.9) as f32;
                match load(model, t, p) {
                    Ok(m) => {
                        say(json!({"ok": true, "name": m.name(), "limit": m.context_limit(), "gpu": m.on_gpu()}))?;
                        llm = Some(m);
                    }
                    Err(e) => say(json!({"error": format!("{e:#}")}))?,
                }
            }
            Some("count") => match &llm {
                Some(m) => say(json!({"n": m.count_tokens(v["text"].as_str().unwrap_or(""))}))?,
                None => say(json!({"error": "aucun modèle chargé"}))?,
            },
            Some("generate") => {
                let Some(m) = llm.as_mut() else {
                    say(json!({"error": "aucun modèle chargé"}))?;
                    continue;
                };
                let prompt = v["prompt"].as_str().unwrap_or("");
                let max = v["max"].as_u64().unwrap_or(2048) as usize;
                m.set_seed(v["seed"].as_u64().map_or(crate::SEED, |s| s as u32));
                let mut failed = None;
                let r = m.generate(prompt, max, &cancel, &mut |t| {
                    if failed.is_none() {
                        failed = say(json!({"text": t})).err();
                    }
                });
                if let Some(e) = failed {
                    return Err(e); // the app is gone
                }
                match r {
                    Ok(g) => {
                        let stop = match g.stop {
                            Stop::End => "end",
                            Stop::Length => "length",
                            Stop::Cancelled => "cancelled",
                        };
                        say(json!({"done": true, "text": g.text, "stop": stop}))?;
                    }
                    Err(e) => say(json!({"error": format!("{e:#}")}))?,
                }
            }
            Some("quit") => break,
            _ => say(json!({"error": "requête inconnue"}))?,
        }
    }
    Ok(())
}
