//! What the page may call (the Python app's `web/api.py`): one entry point,
//! [`Api::call`], that accepts only the names of [`COMMANDS`]. The page sends
//! JSON arguments; everything it sends is checked here.
//!
//! The window-side actions (the file dialog, closing the window) come from a
//! [`Host`], so this is tested without a window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use meetingai_core::editing::{self as e, EditError, MeetingView};
use meetingai_core::{library, Session};
use serde_json::{json, Value};

use crate::{Engine, Phase};

/// The only names the page may call.
pub const COMMANDS: [&str; 23] = [
    "state",
    "poll",
    "start",
    "stop",
    "cancel",
    "pause",
    "mark",
    "answer",
    "set_option",
    "refresh_devices",
    "meetings",
    "meeting",
    "resume",
    "dismiss",
    "import_audio",
    "close_window",
    "check_llm",
    "restart",
    "audio",
    "save_transcript",
    "save_summary",
    "rename_speaker",
    "rename",
];

/// The window's side.
pub trait Host: Send + Sync {
    /// The file dialog: an audio file to import, or None if cancelled. The
    /// path always comes from here, never from the page.
    fn pick_audio(&self) -> Option<PathBuf>;
    /// Closes the window (the engine is already closed).
    fn close(&self);
}

pub struct Api {
    engine: Engine,
    host: Box<dyn Host>,
    version: String,
    picking: AtomicBool,
    /// The user agreed to close while work was running.
    confirmed: AtomicBool,
}

fn arg(args: &[Value], i: usize) -> Option<&str> {
    args.get(i).and_then(Value::as_str)
}

fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    v?.as_array()?.iter().map(|x| x.as_str().map(String::from)).collect()
}

/// The updated meeting, or an error code (missing, busy, invalid, stale,
/// io), as with the Python app.
fn answer(r: Result<MeetingView, EditError>) -> Value {
    match r {
        Ok(v) => serde_json::to_value(v).unwrap_or(Value::Null),
        Err(err) => json!(err.code()),
    }
}

impl Api {
    pub fn new(engine: Engine, host: Box<dyn Host>, version: &str) -> Self {
        Self {
            engine,
            host,
            version: version.into(),
            picking: AtomicBool::new(false),
            confirmed: AtomicBool::new(false),
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Runs a command of the page. Err for a name that is not a command.
    pub fn call(&self, name: &str, args: &[Value]) -> Result<Value, String> {
        if !COMMANDS.contains(&name) {
            log::warn!("refused page call: {name:?}");
            return Err(format!("commande inconnue : {name}"));
        }
        let en = &self.engine;
        Ok(match name {
            "state" => {
                let mut v = en.state();
                v["version"] = json!(self.version);
                v["update"] = Value::Null;
                v
            }
            "poll" => en.poll(),
            "start" => json!(en.start()),
            "stop" => {
                en.stop();
                Value::Null
            }
            "cancel" => {
                en.cancel();
                Value::Null
            }
            "pause" => {
                en.pause();
                Value::Null
            }
            "mark" => json!(en.mark()),
            // only a real `true` is a yes
            "answer" => {
                en.answer(args.first() == Some(&Value::Bool(true)));
                Value::Null
            }
            "set_option" => match (arg(args, 0), arg(args, 1)) {
                (Some(k), Some(v)) => json!(en.set_option(k, v)),
                _ => json!(false),
            },
            "refresh_devices" => {
                if en.phase() == Phase::Idle {
                    en.refresh_devices();
                }
                Value::Null
            }
            "meetings" => serde_json::to_value(library::meetings(&en.root())).unwrap_or(json!([])),
            "meeting" => arg(args, 0).and_then(|id| e::view(&en.root(), id)).map_or(Value::Null, |v| json!(v)),
            "resume" => json!(arg(args, 0).is_some_and(|id| en.resume(id))),
            "dismiss" => json!(arg(args, 0).is_some_and(|id| en.dismiss(id))),
            "import_audio" => json!(self.import_audio()),
            "close_window" => {
                self.confirmed.store(true, Ordering::SeqCst);
                en.close();
                self.host.close();
                Value::Null
            }
            "check_llm" => json!(en.llm_ready()),
            // no updates yet (M6)
            "restart" => json!(false),
            "audio" => self.audio(args),
            "save_transcript" => self.edit(args, |s, a| {
                let texts = strings(a.first()).ok_or(EditError::Invalid)?;
                e::save_texts(s, &texts, arg(a, 1).unwrap_or(""))
            }),
            "save_summary" => self
                .edit(args, |s, a| e::save_minutes(s, arg(a, 0).ok_or(EditError::Invalid)?, arg(a, 1).unwrap_or(""))),
            "rename_speaker" => self.edit(args, |s, a| {
                let (old, new) = (arg(a, 0).ok_or(EditError::Invalid)?, arg(a, 1).ok_or(EditError::Invalid)?);
                e::rename_speaker(s, old, new, arg(a, 2).unwrap_or(""))
            }),
            "rename" => self.edit(args, |s, a| e::set_title(s, arg(a, 0).ok_or(EditError::Invalid)?)),
            _ => unreachable!("every command is handled"),
        })
    }

    /// The window asks to close. True: close now. False: work is running,
    /// the page asks the user first (`confirm_close`), then calls
    /// `close_window`.
    pub fn may_close(&self) -> bool {
        if self.confirmed.load(Ordering::SeqCst) {
            return true;
        }
        let phase = self.engine.phase();
        if phase == Phase::Idle {
            return true;
        }
        self.engine.emit("confirm_close", json!({"phase": phase.as_str()}));
        false
    }

    /// One dialog at a time; the engine refuses an import while it works.
    fn import_audio(&self) -> bool {
        if self.picking.swap(true, Ordering::SeqCst) {
            return false;
        }
        let path = self.host.pick_audio();
        self.picking.store(false, Ordering::SeqCst);
        path.is_some_and(|p| self.engine.import(&p))
    }

    /// A piece of a track for the player, in base64 (no file:// URL).
    fn audio(&self, args: &[Value]) -> Value {
        let (Some(id), Some(track), Some(offset)) = (arg(args, 0), arg(args, 1), args.get(2).and_then(Value::as_u64))
        else {
            return Value::Null;
        };
        let Some(s) = library::find(&self.engine.root(), id) else { return Value::Null };
        match e::read_chunk(&s, track, offset) {
            Some((data, info)) => json!({
                "data": base64::engine::general_purpose::STANDARD.encode(data),
                "size": info.size, "type": info.mime,
            }),
            None => Value::Null,
        }
    }

    /// A change under the meeting's lock ("busy" while the engine works on it).
    fn edit(&self, args: &[Value], change: impl FnOnce(&mut Session, &[Value]) -> e::Result<()>) -> Value {
        let Some(id) = arg(args, 0) else { return json!("missing") };
        answer(e::edit(&self.engine.root(), id, |s| change(s, &args[1..])))
    }
}
