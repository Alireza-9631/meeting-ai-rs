//! What the page may call (the Python app's `web/api.py`): one entry point,
//! [`Api::call`], that accepts only the names of [`COMMANDS`]. The page sends
//! JSON arguments; everything it sends is checked here.
//!
//! The window-side actions (the file dialog, closing the window) come from a
//! [`Host`], so this is tested without a window.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine as _;
use meetingai_core::config::{self, Get, PROMPT_PRESETS};
use meetingai_core::editing::{self as e, EditError, MeetingView};
use meetingai_core::lang::LANGS;
use meetingai_core::{actions, calendar, library, paths, Session};
use serde_json::{json, Value};
use transcribe::voices::book;

use crate::adding;
use crate::agenda;
use crate::models::{part, present, Model, Models, TASKS};
use crate::word;
use crate::{Engine, Phase, Settings, AUDIO_DAYS, LANGUAGES, MODES};

/// The only names the page may call.
pub const COMMANDS: [&str; 54] = [
    "open",
    "backup",
    "export_pdf",
    "prepare",
    "chapters",
    "calendar",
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
    "search",
    "actions",
    "tick",
    "meeting",
    "about",
    "rewrite",
    "question",
    "question_all",
    "note",
    "compose",
    "transcribe_again",
    "export_word",
    "delete_meeting",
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
    "settings",
    "save_settings",
    "pick_folder",
    "models",
    "choose_model",
    "add_models",
    "download_model",
    "cancel_download",
    "delete_model",
    "trial",
    "voices",
    "forget_voice",
    "learn_me",
];

/// Where the source code is published.
pub const REPO: &str = "https://github.com/Alireza-9631/meeting-ai-rs";
/// The licence and the notices of the libraries, next to the app.
pub const LICENCE: &str = "LICENSE.txt";
pub const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";

/// The source code of this very version (AGPL); a build of our own has no tag.
fn source_of(version: &str) -> String {
    let released = version.split('.').count() == 3
        && version.split('.').all(|n| n.parse::<u32>().is_ok())
        && !version.starts_with("0.0.");
    if released {
        format!("{REPO}/tree/v{version}")
    } else {
        REPO.into()
    }
}

/// The longest name for « Moi » / « Autres », and the longest prompt.
pub const NAME_MAX: usize = 40;
pub const PROMPT_MAX: usize = 8000;
/// The global list of names and words (`initial_prompt`, as in Python).
pub const WORDS_MAX: usize = 2000;
/// Auto-stop: at most 12 hours.
pub const AUTOSTOP_MAX: i64 = 720;
/// The device test of the first-launch assistant.
pub const TRIAL: std::time::Duration = std::time::Duration::from_secs(8);
/// The recording of the user's own voice lasts this many trials.
const OWN_VOICE: u32 = 2;

/// Meetings of the calendar offered on the page.
const EVENTS_MAX: usize = 60;

/// The user's templates of minutes: at most this many, with short names.
pub const TEMPLATES_MAX: usize = 30;
pub const TEMPLATE_NAME_MAX: usize = 60;

/// The user's templates in the settings (name, text); a damaged one is left out.
fn templates(settings: &Settings) -> Vec<(String, String)> {
    let read = |t: &Value| Some((t.get("name")?.as_str()?.to_string(), t.get("text")?.as_str()?.to_string()));
    settings.get("templates").and_then(Value::as_array).into_iter().flatten().filter_map(read).collect()
}

/// The app's own instructions, in the language of the minutes.
fn presets() -> impl Iterator<Item = (&'static str, &'static str)> {
    PROMPT_PRESETS.iter().enumerate().map(|(i, p)| (p.0, config::preset(i)))
}

/// The whole list from the page, checked: one name, one template.
fn own_templates(v: &Value) -> Option<Value> {
    let list = v.as_array().filter(|l| l.len() <= TEMPLATES_MAX)?;
    let mut seen: Vec<String> = PROMPT_PRESETS.iter().map(|p| p.0.to_lowercase()).collect();
    let mut out = Vec::new();
    for t in list {
        let name = e::one_line(t.get("name")?.as_str()?, TEMPLATE_NAME_MAX).ok().filter(|n| !n.is_empty())?;
        let text = t.get("text")?.as_str()?.trim();
        if text.is_empty() || text.chars().count() > PROMPT_MAX || seen.contains(&name.to_lowercase()) {
            return None;
        }
        seen.push(name.to_lowercase());
        out.push(json!({"name": name, "text": text}));
    }
    Some(json!(out))
}

/// The window's side.
pub trait Host: Send + Sync {
    /// The file dialog: an audio file to import, or None if cancelled. The
    /// path always comes from here, never from the page.
    fn pick_audio(&self) -> Option<PathBuf>;
    /// Closes the window (the engine is already closed).
    fn close(&self);
    /// The folder dialog, opened at `start`: a folder, or None if cancelled.
    fn pick_folder(&self, start: &Path) -> Option<PathBuf>;
    /// The « save as » dialog for a Word file, opened in `start` with this
    /// name; it asks before replacing a file. None if cancelled.
    fn save_word(&self, start: &Path, name: &str) -> Option<PathBuf>;
    /// The same for a PDF file.
    fn save_pdf(&self, _start: &Path, _name: &str) -> Option<PathBuf> {
        None
    }
    /// Prints what the page has laid out (`#paper`) into this file.
    fn print(&self, _to: &Path) -> anyhow::Result<()> {
        anyhow::bail!("no window to print")
    }
    /// The dialog for model files (`.bin`, `.gguf`); empty if cancelled.
    fn pick_models(&self) -> Vec<PathBuf> {
        vec![]
    }
    /// The dialog for a calendar file (`.ics`); None if cancelled.
    fn pick_calendar(&self) -> Option<PathBuf> {
        None
    }
    /// Opens one of our own files next to the app, or one of our own web
    /// addresses (`https://`), in the user's program. Never a path or an
    /// address given by the page. False if it could not be opened.
    fn open(&self, _target: &str) -> bool {
        false
    }
    /// The app opens when the user signs in to Windows (None: not an
    /// installed app, nothing to open).
    fn opens_with_windows(&self) -> Option<bool> {
        None
    }
    /// Turns that on or off; false if it could not be done.
    fn open_with_windows(&self, _on: bool) -> bool {
        false
    }
}

/// Updates of the installed app (`crates/update`, wired in the app).
pub trait Updates: Send + Sync {
    /// The version prepared for the next start, if any.
    fn ready(&self) -> Option<String>;
    /// Starts the launcher, which waits for this app to close and then
    /// tries the new version. False if it could not be started.
    fn restart(&self) -> bool;
}

/// The model download in progress: which task and model (none while files
/// are added), and its cancel switch.
type Download = Arc<Mutex<Option<(Option<(&'static str, String)>, Arc<AtomicBool>)>>>;

pub struct Api {
    engine: Engine,
    host: Box<dyn Host>,
    version: String,
    picking: AtomicBool,
    /// The user agreed to close while work was running.
    confirmed: AtomicBool,
    models: Arc<Models>,
    download: Download,
    trial: (std::time::Duration, PathBuf),
    updates: Option<Box<dyn Updates>>,
}

/// Writes beside, then takes the name: a file open in Word, or a full disk,
/// leaves the old one whole.
fn replace(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut tmp = path.to_path_buf();
    tmp.as_mut_os_string().push(".tmp");
    let r = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(r?)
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
            models: Arc::new(Models::app(version)),
            download: Arc::default(),
            trial: (TRIAL, std::env::temp_dir()),
            updates: None,
        }
    }

    /// The installed app's updates (none in development).
    pub fn with_updates(mut self, updates: Box<dyn Updates>) -> Self {
        self.updates = Some(updates);
        self
    }

    /// The models to use instead of the app's own.
    pub fn with_models(mut self, models: Arc<Models>) -> Self {
        self.models = models;
        self
    }

    /// Another length and temporary folder for the device test (tests).
    pub fn with_trial(mut self, length: std::time::Duration, tmp: &Path) -> Self {
        self.trial = (length, tmp.to_path_buf());
        self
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
                v["update"] = json!(self.updates.as_ref().and_then(|u| u.ready()));
                v
            }
            "poll" => en.poll(),
            // from the page of a work in progress: no form was shown
            "start" if args.is_empty() => json!(en.start_now().is_some()),
            "start" => {
                let list = |i| e::list(arg(args, i).unwrap_or(""), e::MAX_ABOUT);
                let label = e::one_line(arg(args, 3).unwrap_or(""), e::MAX_LABEL);
                let title = e::one_line(arg(args, 4).unwrap_or(""), e::MAX_TITLE);
                match (list(0), list(1), self.template(arg(args, 2).unwrap_or("")), label, title) {
                    (Ok(p), Ok(w), Some((name, text)), Ok(label), Ok(title)) => json!(en.start_about(&[
                        ("participants", &p),
                        ("words", &w),
                        ("template", &name),
                        ("template_text", &text),
                        ("label", &label),
                        ("title", &title),
                    ])),
                    _ => json!(false),
                }
            }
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
            "search" => arg(args, 0)
                .filter(|q| q.chars().count() <= 200)
                .map_or(Value::Null, |q| json!(meetingai_core::search::search(&en.root(), q))),
            "actions" => json!(actions::all(&en.root())),
            // `[meeting, key, done]`: "ok" or an error code
            "tick" => match (arg(args, 0), arg(args, 1), args.get(2).and_then(Value::as_bool)) {
                (Some(id), Some(key), Some(done)) => {
                    json!(actions::tick(&en.root(), id, key, done).map_or_else(|e| e.code(), |()| "ok"))
                }
                _ => json!("invalid"),
            },
            "meeting" => arg(args, 0).map_or(Value::Null, |id| self.meeting(id)),
            "resume" => json!(arg(args, 0).is_some_and(|id| en.resume(id))),
            "dismiss" => json!(arg(args, 0).is_some_and(|id| en.dismiss(id))),
            "import_audio" => json!(self.import_audio()),
            "close_window" => {
                self.confirmed.store(true, Ordering::SeqCst);
                // a download stops; its piece is kept for next time
                if let Some((_, cancel)) = &*self.download.lock().unwrap_or_else(|e| e.into_inner()) {
                    cancel.store(true, Ordering::SeqCst);
                }
                en.close();
                self.host.close();
                Value::Null
            }
            "check_llm" => json!(en.llm_ready()),
            "restart" => json!(self.restart()),
            "audio" => self.audio(args),
            "save_transcript" => self.edit(args, |s, a| {
                let texts = strings(a.first()).ok_or(EditError::Invalid)?;
                e::save_texts(s, &texts, arg(a, 1).unwrap_or(""))
            }),
            "save_summary" => self
                .edit(args, |s, a| e::save_minutes(s, arg(a, 0).ok_or(EditError::Invalid)?, arg(a, 1).unwrap_or(""))),
            "rename_speaker" => self.rename_speaker(args),
            "about" => self.about(args),
            "note" => json!(arg(args, 0).and_then(|n| e::notes(n).ok()).is_some_and(|n| en.note(&n))),
            "question_all" => json!(arg(args, 0).is_some_and(|q| en.question_all(q, arg(args, 1).unwrap_or("")))),
            "prepare" => json!(arg(args, 0).is_some_and(|l| en.prepare(l))),
            "chapters" => json!(arg(args, 0).is_some_and(|id| en.chapters(id))),
            "rewrite" => json!(arg(args, 0).is_some_and(|id| en.rewrite(id))),
            "question" => json!(matches!((arg(args, 0), arg(args, 1)), (Some(id), Some(q)) if en.question(id, q))),
            "compose" => json!(matches!((arg(args, 0), arg(args, 1)), (Some(id), Some(k)) if en.compose(id, k))),
            "delete_meeting" => match arg(args, 0).map(|id| en.delete_meeting(id)) {
                Some(Ok(())) => json!(true),
                Some(Err(EditError::Busy)) => json!("busy"),
                Some(Err(EditError::Io)) => json!("trash"),
                _ => json!("missing"),
            },
            "export_word" => self.export_word(args),
            "transcribe_again" => json!(arg(args, 0).is_some_and(|id| en.transcribe_again(id))),
            "rename" => self.edit(args, |s, a| e::set_title(s, arg(a, 0).ok_or(EditError::Invalid)?)),
            "settings" => self.settings(),
            "save_settings" => self.save_settings(args.first()),
            "pick_folder" => self.pick_folder(arg(args, 0)),
            "models" => self.models_state(),
            "download_model" => self.download_model(arg(args, 0), arg(args, 1)),
            "cancel_download" => json!(self.cancel_download()),
            "delete_model" => self.delete_model(arg(args, 0), arg(args, 1)),
            "choose_model" => self.choose_model(arg(args, 0), arg(args, 1)),
            "add_models" => self.add_models(),
            "trial" => json!(self.trial()),
            "open" => json!(match arg(args, 0) {
                Some("licence") => self.host.open(LICENCE),
                Some("notices") => self.host.open(NOTICES),
                Some("source") => self.host.open(&source_of(&self.version)),
                Some("commercial") => self.host.open(&format!("{REPO}/blob/main/LICENSE-COMMERCIAL.md")),
                _ => false,
            }),
            "backup" => self.backup(arg(args, 0)),
            "export_pdf" => self.export_pdf(args),
            "calendar" => self.calendar(arg(args, 0)),
            "voices" => json!(en
                .voice_book()
                .people()
                .map(|(name, me, n)| json!({"name": name, "me": me, "recordings": n}))
                .collect::<Vec<_>>()),
            "forget_voice" => {
                let me = args.get(1) == Some(&Value::Bool(true));
                json!(arg(args, 0).is_some_and(|n| en.change_voices(|b| b.forget(n, me)) == Some(true)))
            }
            "learn_me" => json!(self.learn_me()),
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

    /// Closes on the prepared version; never during a recording, a work or
    /// a download.
    fn restart(&self) -> bool {
        let Some(u) = &self.updates else { return false };
        let downloading = self.download.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        if u.ready().is_none() || self.engine.phase() != Phase::Idle || downloading || !u.restart() {
            return false;
        }
        self.confirmed.store(true, Ordering::SeqCst);
        self.engine.close();
        self.host.close();
        true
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

    /// Where the save dialogs open. Made if needed: Windows would open the
    /// last folder used, anywhere.
    fn exports(&self) -> PathBuf {
        let dir = paths::output_dir(self.engine.settings().str("output_dir"));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::warn!("{} not made: {e}", dir.display());
        }
        dir
    }

    /// `[meeting, title]`: what the page has laid out, in a PDF file chosen
    /// by the user. Answers as `export_word`.
    fn export_pdf(&self, args: &[Value]) -> Value {
        let (Some(id), Some(title)) = (arg(args, 0), arg(args, 1)) else { return json!("invalid") };
        if library::find(&self.engine.root(), id).is_none() {
            return json!("missing");
        }
        if self.picking.swap(true, Ordering::SeqCst) {
            return Value::Null;
        }
        let start = self.exports();
        let name = word::file_name(title).replace(".docx", ".pdf");
        let done = self.host.save_pdf(&start, &name).map(|mut path| {
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")) {
                path.as_mut_os_string().push(".pdf");
            }
            // beside, then under its name, as for Word
            let mut tmp = path.clone();
            tmp.as_mut_os_string().push(".tmp");
            let r = self.host.print(&tmp).and_then(|()| Ok(std::fs::rename(&tmp, &path)?));
            if r.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            r.map(|()| path)
        });
        self.picking.store(false, Ordering::SeqCst);
        match done {
            None => Value::Null,
            Some(Ok(path)) => json!({"file": path.file_name().map(|n| n.to_string_lossy())}),
            Some(Err(e)) => {
                log::error!("PDF file: {e:#}");
                json!("pdf")
            }
        }
    }

    /// The backup folder and its last backup. `"pick"` chooses the folder,
    /// `"now"` starts a backup, `"restore"` brings missing meetings back.
    fn backup(&self, what: Option<&str>) -> Value {
        use meetingai_core::backup as b;
        let en = &self.engine;
        let dir = || Some(PathBuf::from(en.settings().str("backup_dir"))).filter(|d| d.is_absolute());
        match what {
            Some("now") => return json!(dir().is_some_and(|d| en.backup(&d, false))),
            Some("restore") => return json!(dir().is_some_and(|d| en.backup(&d, true))),
            Some("pick") => {
                if en.phase() != Phase::Idle || self.picking.swap(true, Ordering::SeqCst) {
                    return Value::Null;
                }
                let picked = self.host.pick_folder(&dir().unwrap_or_default());
                self.picking.store(false, Ordering::SeqCst);
                let Some(p) = picked.filter(|p| p.is_absolute() && p.is_dir()) else { return Value::Null };
                if !b::apart(&en.root(), &p) {
                    return json!("inside");
                }
                if !en.update_settings(vec![("backup_dir", json!(p.to_string_lossy()))]) {
                    return Value::Null;
                }
            }
            Some(_) => return json!("invalid"),
            None => {}
        }
        let Some(d) = dir() else { return json!({"dir": null}) };
        json!({"dir": d.to_string_lossy(), "reachable": d.is_dir(), "last": b::last(&d),
               "same_disk": b::same_disk(&d, &en.root())})
    }

    /// `[meeting, title, date, minutes]`: the meeting in a Word file chosen
    /// by the user. The minutes are the page's Markdown blocks. Answers the
    /// file's name, null if cancelled, or an error code.
    fn export_word(&self, args: &[Value]) -> Value {
        let (Some(id), Some(title), Some(about), Some(minutes)) =
            (arg(args, 0), arg(args, 1), arg(args, 2), args.get(3).and_then(Value::as_array))
        else {
            return json!("invalid");
        };
        let Some(s) = library::find(&self.engine.root(), id) else { return json!("missing") };
        let lines = e::segments(&s);
        if minutes.is_empty() && lines.is_empty() {
            return json!("invalid");
        }
        if self.picking.swap(true, Ordering::SeqCst) {
            return Value::Null;
        }
        let start = self.exports();
        let picked = self.host.save_word(&start, &word::file_name(title));
        self.picking.store(false, Ordering::SeqCst);
        let Some(mut path) = picked else { return Value::Null };
        if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("docx")) {
            path.as_mut_os_string().push(".docx");
        }
        let done = word::docx(&word::Page { title, about, minutes, lines: &lines }).and_then(|b| replace(&path, &b));
        match done {
            Ok(()) => json!({"file": path.file_name().map(|n| n.to_string_lossy())}),
            Err(e) => {
                log::error!("Word file: {e:#}");
                json!("word")
            }
        }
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
        match answer(e::edit(&self.engine.root(), id, |s| change(s, &args[1..]))) {
            Value::Object(_) => self.meeting(id),
            code => code,
        }
    }

    /// A template by its name, the app's or the user's: name and text. An
    /// empty name is the usual one, whatever it is when the minutes are written.
    fn template(&self, name: &str) -> Option<(String, String)> {
        if name.is_empty() {
            return Some(Default::default());
        }
        let own = templates(&self.engine.settings());
        let all = presets().map(|(n, t)| (n.to_string(), t.to_string())).chain(own);
        all.into_iter().find(|t| t.0 == name)
    }

    /// `[meeting, participants, words, notes, template, label]`; the last
    /// three are left as they are when absent.
    fn about(&self, args: &[Value]) -> Value {
        self.edit(args, |s, a| {
            let get = |i| arg(a, i).ok_or(EditError::Invalid);
            let (people, words) = (e::list(get(0)?, e::MAX_ABOUT)?, e::list(get(1)?, e::MAX_ABOUT)?);
            let mut fields = vec![("participants", json!(people)), ("words", json!(words))];
            if let Some(n) = arg(a, 2) {
                fields.push(("notes", json!(e::notes(n)?)));
            }
            // its template may be gone from the settings: the meeting keeps it
            if let Some(t) = arg(a, 3).filter(|t| *t != s.template().0) {
                let (name, text) = self.template(t).ok_or(EditError::Invalid)?;
                fields.extend([("template", json!(name)), ("template_text", json!(text))]);
            }
            if let Some(l) = arg(a, 4) {
                fields.push(("label", json!(e::one_line(l, e::MAX_LABEL)?)));
            }
            s.update(fields).then_some(()).ok_or(EditError::Io)
        })
    }

    /// The meeting page. `voices`: the speakers whose voice can be
    /// remembered when they are renamed.
    fn meeting(&self, id: &str) -> Value {
        let Some(view) = e::view(&self.engine.root(), id) else { return Value::Null };
        let mut v = json!(view);
        let folder = library::find(&self.engine.root(), id).filter(|_| self.engine.remembers()).map(|s| s.folder);
        let heard = folder.map(|f| book::heard(&f)).unwrap_or_default();
        v["voices"] = json!(heard.iter().filter(|h| h.1.seconds >= book::ENOUGH).map(|h| h.0).collect::<Vec<_>>());
        v
    }

    /// `[meeting, old, new, revision, remember]`: with `remember`, the voice
    /// is that person's in the next meetings too.
    fn rename_speaker(&self, args: &[Value]) -> Value {
        let remember = args.get(4) == Some(&Value::Bool(true));
        self.edit(args, |s, a| {
            let (old, new) = (arg(a, 0).ok_or(EditError::Invalid)?, arg(a, 1).ok_or(EditError::Invalid)?);
            e::rename_speaker(s, old, new, arg(a, 2).unwrap_or(""))?;
            // as the transcript has it: one line, trimmed
            let new = new.split_whitespace().collect::<Vec<_>>().join(" ");
            if new != old {
                self.voice_renamed(s, old, &new, remember);
            }
            Ok(())
        })
    }

    /// The transcript is renamed: what follows never fails the command.
    fn voice_renamed(&self, s: &Session, old: &str, new: &str, remember: bool) {
        let voice = book::rename_heard(&s.folder, old, new).unwrap_or_else(|e| {
            log::warn!("voice not renamed: {e}");
            None
        });
        if !self.engine.remembers() {
            return;
        }
        let st = self.engine.settings();
        let me = |n: &str| n == st.str("name_me");
        // a name that says nothing of who it is
        let nobody = new == st.str("name_others") || ["Intervenant ", "Speaker "].iter().any(|p| new.starts_with(p));
        let voice = voice.filter(|v| remember && !nobody && v.seconds >= book::ENOUGH);
        self.engine.change_voices(|b| {
            b.unlearn(old, me(old), &s.id());
            b.unlearn(new, me(new), &s.id());
            if let Some(v) = &voice {
                b.learn(new, me(new), &s.id(), v);
            }
        });
    }

    // ------------------------------------------------------------ settings

    /// What the Settings page shows (devices, language and mode are in
    /// `state`). Folders are absolute, as the app uses them.
    fn settings(&self) -> Value {
        let st = self.engine.settings();
        json!({
            "name_me": st.str("name_me"), "name_others": st.str("name_others"),
            "prompt": st.str("prompt"),
            "words": st.str("initial_prompt"),
            "presets": presets().map(|(n, t)| json!({"name": n, "text": t})).collect::<Vec<_>>(),
            "templates": templates(&st).iter().map(|(n, t)| json!({"name": n, "text": t})).collect::<Vec<_>>(),
            "record_dir": paths::record_dir(st.str("record_dir")).to_string_lossy(),
            "output_dir": paths::output_dir(st.str("output_dir")).to_string_lossy(),
            "autostop_min": st.i64("autostop_min"),
            "audio_days": st.i64("audio_days"),
            "warn_same_device": st.bool("warn_same_device"),
            "transcribe_ahead": st.bool("transcribe_ahead"),
            "separate_voices": st.bool("separate_voices"),
            "remember_voices": st.bool("remember_voices"),
            "notifications": st.bool("notifications"),
            "call_reminder": st.bool("call_reminder"),
            "shortcuts": st.bool("shortcuts"),
            "keep_in_tray": st.bool("keep_in_tray"),
            "open_with_windows": self.host.opens_with_windows(),
            "shortcut_keys": self.engine.shortcuts(),
            "limits": {"name": NAME_MAX, "prompt": PROMPT_MAX, "words": WORDS_MAX, "autostop": AUTOSTOP_MAX},
        })
    }

    /// Saves the page's settings, all or nothing: `{"ok": true}`, or
    /// `{"ok": false, "error": <the first wrong key, or "busy">}`.
    fn save_settings(&self, v: Option<&Value>) -> Value {
        let refuse = |k: &str| json!({"ok": false, "error": k});
        let Some(map) = v.and_then(Value::as_object) else { return refuse("invalid") };
        let mut changes: Vec<(&str, Value)> = Vec::new();
        // kept by Windows, not in our file
        let mut with_windows = None;
        for (k, v) in map {
            if k == "open_with_windows" {
                with_windows = v.as_bool().filter(|_| self.host.opens_with_windows().is_some());
                if with_windows.is_none() {
                    return refuse(k);
                }
                continue;
            }
            let checked = match k.as_str() {
                "ui_language" | "minutes_language" => v
                    .as_str()
                    .filter(|l| LANGS.contains(l))
                    .map(|l| (if k == "ui_language" { "ui_language" } else { "minutes_language" }, json!(l))),
                "language" => v.as_str().filter(|l| LANGUAGES.contains(l)).map(|l| ("language", json!(l))),
                "mode" => v.as_str().and_then(|m| MODES.iter().find(|x| x.0 == m)).map(|m| ("run_mode", json!(m.1))),
                "name_me" | "name_others" => {
                    name(v).map(|n| (if k == "name_me" { "name_me" } else { "name_others" }, json!(n)))
                }
                "prompt" => v
                    .as_str()
                    .map(str::trim)
                    .filter(|p| !p.is_empty() && p.chars().count() <= PROMPT_MAX)
                    .map(|p| ("prompt", json!(p))),
                "words" => v.as_str().and_then(|w| e::list(w, WORDS_MAX).ok()).map(|w| ("initial_prompt", json!(w))),
                "templates" => own_templates(v).map(|t| ("templates", t)),
                "autostop_min" => {
                    v.as_i64().filter(|m| (0..=AUTOSTOP_MAX).contains(m)).map(|m| ("autostop_min", json!(m)))
                }
                "audio_days" => v.as_i64().filter(|d| AUDIO_DAYS.contains(d)).map(|d| ("audio_days", json!(d))),
                "warn_same_device" => v.as_bool().map(|b| ("warn_same_device", json!(b))),
                "transcribe_ahead" => v.as_bool().map(|b| ("transcribe_ahead", json!(b))),
                "separate_voices" => v.as_bool().map(|b| ("separate_voices", json!(b))),
                "remember_voices" => v.as_bool().map(|b| ("remember_voices", json!(b))),
                "notifications" => v.as_bool().map(|b| ("notifications", json!(b))),
                "call_reminder" => v.as_bool().map(|b| ("call_reminder", json!(b))),
                "shortcuts" => v.as_bool().map(|b| ("shortcuts", json!(b))),
                "keep_in_tray" => v.as_bool().map(|b| ("keep_in_tray", json!(b))),
                _ => None,
            };
            match checked {
                Some(c) => changes.push(c),
                None => return refuse(k),
            }
        }
        let cur = self.engine.settings();
        // the names and the instruction never touched follow the language of
        // the minutes; one just typed by the user stays
        if changes.iter().any(|c| c.0 == "minutes_language") {
            let mut next = cur.clone();
            next.extend(changes.iter().map(|c| (c.0.to_string(), c.1.clone())));
            config::follow_language(&mut next);
            for k in ["name_me", "name_others", "prompt"] {
                if !changes.iter().any(|c| c.0 == k) && next[k] != cur[k] {
                    changes.push((k, next[k].clone()));
                }
            }
        }
        // the two tracks keep two names
        let after = |key: &str| {
            changes
                .iter()
                .find(|c| c.0 == key)
                .and_then(|c| c.1.as_str().map(String::from))
                .unwrap_or_else(|| cur.str(key).to_string())
        };
        if after("name_me").to_lowercase() == after("name_others").to_lowercase() {
            return refuse("name_others");
        }
        if !self.engine.update_settings(changes) {
            return refuse("busy");
        }
        if let Some(on) = with_windows {
            if self.host.opens_with_windows() != Some(on) && !self.host.open_with_windows(on) {
                return refuse("open_with_windows");
            }
        }
        json!({"ok": true})
    }

    /// The meetings of the calendar file, from two hours ago to two weeks
    /// ahead. "pick" chooses the file first, "forget" leaves it.
    fn calendar(&self, what: Option<&str>) -> Value {
        let en = &self.engine;
        let now = agenda::now();
        let events = |p: &Path| agenda::read(p, now - 2 * 3600, now + 14 * 86_400);
        match what {
            Some("pick") => {
                if en.phase() != Phase::Idle || self.picking.swap(true, Ordering::SeqCst) {
                    return Value::Null;
                }
                let picked = self.host.pick_calendar();
                self.picking.store(false, Ordering::SeqCst);
                let Some(p) = picked else { return Value::Null };
                if events(&p).is_none() {
                    return json!("invalid");
                }
                if !en.update_settings(vec![("calendar_file", json!(p.to_string_lossy()))]) {
                    return Value::Null;
                }
            }
            Some("forget") => {
                en.update_settings(vec![("calendar_file", json!(""))]);
            }
            _ => {}
        }
        let Some(path) = en.calendar_file() else { return json!({"file": null, "events": []}) };
        let list = events(&path);
        let on = list.as_deref().and_then(|l| calendar::current(l, now)).cloned();
        let show = |ev: &calendar::Event| {
            let (title, people) = agenda::about(ev);
            json!({"start": ev.start, "end": ev.end, "title": title, "people": people, "now": on.as_ref() == Some(ev)})
        };
        json!({
            "file": path.file_name().map(|n| n.to_string_lossy()),
            "readable": list.is_some(),
            "events": list.iter().flatten().take(EVENTS_MAX).map(show).collect::<Vec<_>>(),
        })
    }

    /// A folder for the recordings (`record_dir`) or the minutes
    /// (`output_dir`), from the dialog only. Returns the new path, or null.
    fn pick_folder(&self, which: Option<&str>) -> Value {
        let Some(key) = which.filter(|w| *w == "record_dir" || *w == "output_dir") else { return Value::Null };
        if self.engine.phase() != Phase::Idle || self.picking.swap(true, Ordering::SeqCst) {
            return Value::Null;
        }
        let st = self.engine.settings();
        let start = if key == "record_dir" { paths::record_dir(st.str(key)) } else { paths::output_dir(st.str(key)) };
        let picked = self.host.pick_folder(&start);
        self.picking.store(false, Ordering::SeqCst);
        match picked.filter(|p| p.is_absolute() && p.is_dir()) {
            Some(p) => {
                let text = p.to_string_lossy().into_owned();
                if self.engine.update_settings(vec![(key, json!(text))]) {
                    log::info!("{key} = {text}");
                    json!(text)
                } else {
                    Value::Null
                }
            }
            None => Value::Null,
        }
    }

    // -------------------------------------------------------------- models

    /// Every task: its models, and the one in use.
    fn models_state(&self) -> Value {
        let busy = self.download.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|d| d.0.clone());
        let (settings, card) = (self.engine.settings(), self.models.card());
        let both = |b: &(String, String)| json!({"fr": b.0, "en": b.1});
        json!(TASKS.map(|(key, _)| {
            let best = self.models.recommended(key);
            let all: Vec<Value> = self
                .models
                .all(key)
                .iter()
                .map(|m| {
                    let ((total, have), e) = (m.sizes(), &m.entry);
                    json!({
                        "id": e.id, "name": e.name, "note": both(&e.note), "languages": both(&e.languages),
                        "licence": e.licence, "needs": e.needs, "own": m.own,
                        "best": e.id == best, "codes": e.codes, "too_big": card.is_some_and(|c| e.needs > c),
                        // a file of the user works without it, less well
                        "no_vad": m.own && key == "asr" && !present(&crate::models::VAD, self.models.dir(key)),
                        "present": m.present(), "total": total, "have": have,
                        "downloading": matches!(&busy, Some(Some((k, id))) if *k == key && *id == e.id),
                    })
                })
                .collect();
            let active = self.models.active(key, &settings).map(|m| m.entry.id);
            json!({"key": key, "active": active, "busy": busy.is_some(), "models": all})
        }))
    }

    /// The model `id` of a task; without `id`, the one in use.
    fn model(&self, key: Option<&str>, id: Option<&str>) -> Option<Model> {
        match id {
            Some(id) => self.models.get(key?, id),
            None => self.models.active(key?, &self.engine.settings()),
        }
    }

    /// Uses this model from now on: true, or an error code (`unknown`,
    /// `absent` when it is not installed, `busy` while something runs).
    fn choose_model(&self, key: Option<&str>, id: Option<&str>) -> Value {
        let Some(m) = id.and_then(|_| self.model(key, id)) else { return json!("unknown") };
        if !m.present() {
            return json!("absent");
        }
        if !choose(&self.engine, &m) {
            return json!("busy");
        }
        self.engine.emit("llm", json!({"ok": self.engine.llm_ready()}));
        json!(true)
    }

    /// Takes the only place for a download or a copy, if nothing runs.
    fn take(&self, what: Option<(&'static str, String)>) -> Option<Arc<AtomicBool>> {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut d = self.download.lock().unwrap_or_else(|e| e.into_inner());
        if d.is_some() || self.engine.phase() != Phase::Idle {
            return None;
        }
        *d = Some((what, cancel.clone()));
        Some(cancel)
    }

    /// Starts downloading a model in the background: true, or an error
    /// code (`unknown`, `present`, `busy`). Progress comes as
    /// `model_progress` events, the end as `model_done`. Then it is used.
    fn download_model(&self, key: Option<&str>, id: Option<&str>) -> Value {
        let Some(m) = self.model(key, id) else { return json!("unknown") };
        if m.present() {
            return json!("present");
        }
        let (key, id) = (m.entry.key, m.entry.id.clone());
        let Some(cancel) = self.take(Some((key, id.clone()))) else { return json!("busy") };
        let (engine, slot, direct) = (self.engine.clone(), self.download.clone(), self.models.direct);
        log::info!("model download: {id}");
        std::thread::spawn(move || {
            let (total, mut before) = (m.sizes().0, 0u64);
            let mut shown = Shown::new();
            let mut result = Ok(());
            for f in &m.entry.files {
                if present(f, &m.dir) {
                    before += f.size;
                    continue;
                }
                let agent =
                    if direct { transcribe::models::agent(Some(None)) } else { transcribe::models::agent(None) };
                let mut progress = |done: u64, _: u64| {
                    let all = before + done;
                    if shown.now(all, total) {
                        engine.emit("model_progress", json!({"key": key, "id": id, "done": all, "total": total}));
                    }
                };
                result = transcribe::models::download(
                    &agent,
                    &f.url,
                    f.size,
                    &f.sha256,
                    &m.dir.join(&*f.name),
                    &cancel,
                    &mut progress,
                );
                if result.is_err() {
                    break;
                }
                before += f.size;
            }
            let chosen = result.is_ok() && choose(&engine, &m);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let done = match &result {
                Ok(()) => json!({"key": key, "id": id, "ok": true, "chosen": chosen}),
                Err(e) if e.is::<transcribe::Cancelled>() => {
                    json!({"key": key, "id": id, "ok": false, "cancelled": true})
                }
                Err(e) => {
                    log::error!("model download {id}: {e:#}");
                    json!({"key": key, "id": id, "ok": false, "error": format!("{e:#}")})
                }
            };
            log::info!("model download done: {done}");
            engine.emit("model_done", done);
            engine.emit("llm", json!({"ok": engine.llm_ready()}));
        });
        json!(true)
    }

    /// Copies model files chosen in the dialog (a USB drive) in the
    /// background: true, false if none was chosen, or `busy`. Progress comes
    /// as `adding` events, the end as `added`.
    fn add_models(&self) -> Value {
        // the place is kept while the dialog is open
        let Some(cancel) = self.take(None) else { return json!("busy") };
        let files = self.host.pick_models();
        if files.is_empty() {
            *self.download.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return json!(false);
        }
        let (engine, slot, models) = (self.engine.clone(), self.download.clone(), self.models.clone());
        std::thread::spawn(move || {
            let mut shown = Shown::new();
            let mut progress = |done: u64, total: u64, name: &str| {
                if shown.now(done, total) {
                    engine.emit("adding", json!({"done": done, "total": total, "name": name}));
                }
            };
            let mut out = adding::Added::default();
            let check = |key: &str, p: &Path| engine.check_model(key, p);
            let result = adding::add(&models, &files, &cancel, &mut progress, &check, &mut out);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let mut done = json!({"ok": result.is_ok(), "names": out.names, "same": out.same});
            match &result {
                Err(e) if e.is::<transcribe::Cancelled>() => done["cancelled"] = json!(true),
                Err(e) => {
                    log::error!("model not added: {e:#}");
                    done["error"] = json!(format!("{e:#}"));
                }
                Ok(()) => {}
            }
            log::info!("models added: {done}");
            engine.emit("added", done);
            engine.emit("llm", json!({"ok": engine.llm_ready()}));
        });
        json!(true)
    }

    fn cancel_download(&self) -> bool {
        match &*self.download.lock().unwrap_or_else(|e| e.into_inner()) {
            Some((_, cancel)) => {
                cancel.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// The device test (not while a model downloads: it needs Whisper).
    fn trial(&self) -> bool {
        let d = self.download.lock().unwrap_or_else(|e| e.into_inner());
        d.is_none() && self.engine.trial(self.trial.0, &self.trial.1)
    }

    /// Records the user's voice for the voice book.
    fn learn_me(&self) -> bool {
        self.engine.learn_me(self.trial.0 * OWN_VOICE, &self.trial.1)
    }

    /// Deletes a model (and any piece of a download): true, or an error
    /// code (`unknown`, `busy` while it is used or downloaded, `io`).
    fn delete_model(&self, key: Option<&str>, id: Option<&str>) -> Value {
        let Some(m) = self.model(key, id) else { return json!("unknown") };
        let d = self.download.lock().unwrap_or_else(|e| e.into_inner());
        if d.is_some() || self.engine.phase() != Phase::Idle {
            return json!("busy");
        }
        let mut ok = true;
        for f in &m.entry.files {
            if self.models.shared(&m, f) {
                continue;
            }
            for p in [m.dir.join(&*f.name), part(&m.dir, f)] {
                match std::fs::remove_file(&p) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        log::error!("delete {}: {e}", p.display());
                        ok = false;
                    }
                    _ => {}
                }
            }
        }
        drop(d);
        log::info!("model deleted: {} ({})", m.entry.id, if ok { "ok" } else { "partly" });
        self.engine.emit("llm", json!({"ok": self.engine.llm_ready()}));
        if ok {
            json!(true)
        } else {
            json!("io")
        }
    }
}

/// Keeps the user's choice of a model; false while something runs.
fn choose(engine: &Engine, m: &Model) -> bool {
    let setting = TASKS.iter().find(|t| t.0 == m.entry.key).map_or("", |t| t.1);
    let ok = engine.update_settings(vec![(setting, json!(m.entry.id))]);
    log::info!("model in use for {}: {} ({ok})", m.entry.key, m.entry.id);
    ok
}

/// When to tell the page of a progress: each new thousandth, five times a
/// second at most, and the end.
struct Shown(u64, Instant);

impl Shown {
    fn new() -> Self {
        Self(u64::MAX, Instant::now())
    }
    fn now(&mut self, done: u64, total: u64) -> bool {
        let pct = done * 1000 / total.max(1);
        let yes = pct != self.0 && (self.1.elapsed().as_millis() >= 200 || done == total);
        if yes {
            *self = Self(pct, Instant::now());
        }
        yes
    }
}

/// A track name: one line, 1 to NAME_MAX characters once trimmed.
fn name(v: &Value) -> Option<&str> {
    v.as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().count() <= NAME_MAX && !n.chars().any(char::is_control))
}
