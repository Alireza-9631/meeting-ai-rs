//! The voice models in a program of their own, `meetingai-voices`: their
//! library cannot be linked in the app (it has the same symbols as another
//! one there), and what goes wrong in it does not touch the app. One process
//! for each block worked on at once.
//!
//! ```text
//! → number of samples (u32), then the samples (f32), little-endian
//! ← {"groups":[[seconds,[fingerprint]],…],"turns":[[start,end,group],…]}
//!   or {"error":"…"}, on one line
//! → the end of the pipe: stop
//! ```

use meetingai_core::lang::tr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use super::{Block, Listen, Voices};
use crate::Cancelled;

/// The program, next to the app.
pub const PROGRAM: &str = if cfg!(windows) { "meetingai-voices.exe" } else { "meetingai-voices" };
/// The folder of its two models, next to the app as well.
pub const DIR: &str = "voices";
pub const SEGMENTATION: &str = "segmentation.onnx";
pub const FINGERPRINT: &str = "fingerprint.onnx";

/// Longer than any block: what comes is not a block.
const MOST: usize = 600 * 16_000;

pub struct Remote {
    program: PathBuf,
    args: Vec<PathBuf>,
}

impl Remote {
    /// None: the program or a model is not there.
    pub fn in_app(app_dir: &Path) -> Option<Self> {
        let models = app_dir.join(DIR);
        let r = Self { program: app_dir.join(PROGRAM), args: vec![models.clone()] };
        let all = [r.program.clone(), models.join(SEGMENTATION), models.join(FINGERPRINT)];
        all.iter().all(|f| f.is_file()).then_some(r)
    }

    /// Any program that talks like it.
    pub fn new(program: &Path, args: &[PathBuf]) -> Self {
        Self { program: program.into(), args: args.into() }
    }
}

impl Voices for Remote {
    fn open(&self) -> Result<Box<dyn Listen>> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // the PC stays usable
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        let mut child = cmd.spawn().context(tr("démarrage de meetingai-voices", "starting meetingai-voices"))?;
        let mut input = child.stdin.take().context("stdin")?;
        // written by a thread: a program that reads no more must not hold
        // a cancel back. Both threads end with the process.
        let (orders, todo) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for o in todo {
                if input.write_all(&o).and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
        });
        let output = child.stdout.take().context("stdout")?;
        let (tx, answers) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(output).lines().map_while(Result::ok) {
                // anything else its library may print
                if l.starts_with('{') && tx.send(l).is_err() {
                    break;
                }
            }
        });
        Ok(Box::new(Link { child, orders, answers }))
    }
}

struct Link {
    child: Child,
    orders: Sender<Vec<u8>>,
    answers: Receiver<String>,
}

impl Listen for Link {
    fn listen(&mut self, pcm: &[f32], stop: &dyn Fn() -> bool) -> Result<Block> {
        let mut order = u32::try_from(pcm.len())?.to_le_bytes().to_vec();
        order.extend(pcm.iter().flat_map(|x| x.to_le_bytes()));
        // an error (it has stopped) also shows below
        let _ = self.orders.send(order);
        loop {
            match self.answers.recv_timeout(Duration::from_millis(50)) {
                Ok(l) => {
                    let v: Value = serde_json::from_str(&l)?;
                    if let Some(e) = v["error"].as_str() {
                        bail!("{e}");
                    }
                    return Block::from_json(&v).ok_or_else(|| {
                        anyhow!(tr("réponse de meetingai-voices illisible", "unreadable answer from meetingai-voices"))
                    });
                }
                Err(RecvTimeoutError::Timeout) if stop() => bail!(Cancelled),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    bail!(tr("meetingai-voices s'est arrêté", "meetingai-voices has stopped"))
                }
            }
        }
    }
}

/// Dropped, also in the middle of a block: ended at once.
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The program's side: answers until the end of the pipe.
pub fn serve(mut input: impl Read, mut out: impl Write, voices: &dyn Voices) -> Result<()> {
    let mut ear = None;
    loop {
        let mut n = [0; 4];
        if input.read_exact(&mut n).is_err() {
            return Ok(());
        }
        let n = u32::from_le_bytes(n) as usize;
        if n > MOST {
            bail!("ordre illisible");
        }
        let mut bytes = vec![0; 4 * n];
        input.read_exact(&mut bytes)?;
        let pcm: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut answer = || -> Result<Block> {
            let l = match &mut ear {
                Some(l) => l,
                none => none.insert(voices.open()?),
            };
            l.listen(&pcm, &|| false)
        };
        let v = answer().map_or_else(|e| json!({"error": format!("{e:#}")}), |b| b.to_json());
        writeln!(out, "{v}")?;
        out.flush()?;
    }
}
