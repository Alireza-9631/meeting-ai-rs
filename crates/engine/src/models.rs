//! The model files the app needs, where they go, and which one is in use:
//! the models of the list (`catalog`) and the files added by the user.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use anyhow::Result;
use meetingai_core::card;
use meetingai_core::config::Get;
use meetingai_core::lang::tr;

use crate::catalog::{self, Both, Entry, List};
use crate::Settings;

pub use transcribe::models::{present, ModelFile, VAD, WHISPER};

/// The two tasks, each with one model in use, and the setting that keeps
/// the user's choice ("" = none made).
pub const TASKS: [(&str, &str); 2] = [("asr", "asr_model"), ("llm", "llm_model")];
/// The files added by the user are kept apart, in this folder.
const OWN: &str = "own";
/// Graphics memory a model takes on top of its file (a guess, for the files
/// of the user; the list has its own figure).
const ON_TOP: u64 = 5 << 28;

/// `%LOCALAPPDATA%\\MeetingAI\\models\\whisper`: Whisper and Silero.
pub fn whisper_dir() -> PathBuf {
    transcribe::models::dir()
}

/// `%LOCALAPPDATA%\\MeetingAI\\models\\llm`: the summary models.
pub fn llm_dir() -> PathBuf {
    meetingai_core::paths::models_dir().join("llm")
}

/// The summary helper next to the app: `meetingai-llm(.exe)`.
pub fn helper(app_dir: &Path) -> PathBuf {
    app_dir.join(format!("meetingai-llm{}", std::env::consts::EXE_SUFFIX))
}

/// What the files of a task end with, and start with.
fn kind(key: &str) -> (&'static str, &'static [u8; 4]) {
    if key == "asr" {
        ("bin", b"lmgg")
    } else {
        ("gguf", b"GGUF")
    }
}

/// The task a model file is for, from its name and first bytes.
pub fn task_of(path: &Path, start: &[u8]) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    TASKS.iter().map(|t| t.0).find(|k| kind(k).0 == ext && start == kind(k).1)
}

/// One model: its files, and where they are.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub entry: Entry,
    pub dir: PathBuf,
    /// A file added by the user: not tested, not in the list.
    pub own: bool,
}

impl Model {
    pub fn present(&self) -> bool {
        self.entry.files.iter().all(|f| present(f, &self.dir))
    }

    /// The model itself (its other files are helpers of it).
    pub fn path(&self) -> PathBuf {
        self.dir.join(&*self.entry.files[0].name)
    }

    /// Bytes of all its files, and bytes already on the disk (whole files
    /// and pieces of a cut download). The voice detection alone is not a
    /// beginning: every transcription model has it.
    pub fn sizes(&self) -> (u64, u64) {
        let have = |f: &ModelFile| {
            if present(f, &self.dir) {
                f.size
            } else {
                std::fs::metadata(part(&self.dir, f)).map_or(0, |m| m.len().min(f.size))
            }
        };
        let files = &self.entry.files;
        let total = files.iter().map(|f| f.size).sum();
        let begun = have(&files[0]) > 0;
        (total, if begun { files.iter().map(have).sum() } else { 0 })
    }
}

/// Where a download in progress is kept.
pub fn part(dir: &Path, f: &ModelFile) -> PathBuf {
    dir.join(format!("{}.part", f.name))
}

/// The app's models.
pub struct Models {
    whisper: PathBuf,
    llm: PathBuf,
    /// Download without the system proxy (tests on a local server).
    pub direct: bool,
    version: String,
    built_in: List,
    list: RwLock<List>,
    /// Bytes of the graphics card, read once.
    card: OnceLock<Option<u64>>,
    read_card: fn() -> Option<u64>,
}

impl Models {
    /// The real folders: `%LOCALAPPDATA%\MeetingAI\models\{whisper,llm}`.
    pub fn app(version: &str) -> Self {
        Self::with_list(catalog::BUILT_IN, version, whisper_dir(), llm_dir(), false).expect("built-in list")
    }

    pub fn with_list(json: &str, version: &str, whisper: PathBuf, llm: PathBuf, direct: bool) -> Result<Self> {
        let list = catalog::parse(json, version, direct)?;
        Ok(Self {
            whisper,
            llm,
            direct,
            version: version.into(),
            built_in: list.clone(),
            list: RwLock::new(list),
            card: OnceLock::new(),
            read_card: || None,
        })
    }

    /// How to read the size of the graphics card (None: no card).
    pub fn with_card(mut self, read: fn() -> Option<u64>) -> Self {
        self.read_card = read;
        self
    }

    /// Bytes of the graphics card.
    pub fn card(&self) -> Option<u64> {
        *self.card.get_or_init(self.read_card)
    }

    /// Takes a list of the publisher (its signature already checked) if it
    /// is newer than the one in use.
    pub fn offer(&self, json: &str) -> Result<bool> {
        let new = catalog::parse(json, &self.version, self.direct)?;
        let mut list = self.list.write().unwrap_or_else(|e| e.into_inner());
        if new.number <= list.number {
            return Ok(false);
        }
        log::info!("models: list {} with {} models", new.number, new.entries.len());
        *list = new;
        Ok(true)
    }

    pub fn dir(&self, key: &str) -> &Path {
        if key == "asr" {
            &self.whisper
        } else {
            &self.llm
        }
    }

    pub fn own_dir(&self, key: &str) -> PathBuf {
        self.dir(key).join(OWN)
    }

    /// The models of a task: the list's, in its order, then the user's.
    pub fn all(&self, key: &str) -> Vec<Model> {
        let of = |e: &Entry| Model { entry: e.clone(), dir: self.dir(key).to_path_buf(), own: false };
        let list = self.list.read().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<Model> = list.entries.iter().filter(|e| e.key == key).map(of).collect();
        // one that left the list still works on the PCs that have it
        let left = self.built_in.entries.iter().filter(|e| e.key == key && !out.iter().any(|m| m.entry.id == e.id));
        let left: Vec<Model> = left.map(of).filter(Model::present).collect();
        out.extend(left);
        out.extend(self.own(key));
        out
    }

    fn own(&self, key: &str) -> Vec<Model> {
        let Some(&(key, _)) = TASKS.iter().find(|t| t.0 == key) else { return vec![] };
        let dir = self.own_dir(key);
        let mut files: Vec<(String, u64)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|x| x.eq_ignore_ascii_case(kind(key).0)))
            .filter_map(|f| Some((f.file_name().into_string().ok()?, f.metadata().ok().filter(|m| m.is_file())?.len())))
            .collect();
        files.sort();
        let model = |(name, size): (String, u64)| Model {
            entry: Entry {
                id: format!("own:{name}"),
                key,
                name: Path::new(&name).file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                // the page says what it is
                note: Both::default(),
                languages: Both::default(),
                codes: vec![],
                licence: String::new(),
                needs: size + ON_TOP,
                temperature: 0.2,
                top_p: 0.9,
                files: vec![ModelFile { name: name.into(), url: Cow::Borrowed(""), size, sha256: Cow::Borrowed("") }],
            },
            dir: dir.clone(),
            own: true,
        };
        files.into_iter().map(model).collect()
    }

    pub fn get(&self, key: &str, id: &str) -> Option<Model> {
        self.all(key).into_iter().find(|m| m.entry.id == id)
    }

    /// The first of the list that fits on this graphics card, or the
    /// smallest one.
    pub fn recommended(&self, key: &str) -> String {
        let total = self.card();
        let list = self.list.read().unwrap_or_else(|e| e.into_inner());
        let mine = || list.entries.iter().filter(|e| e.key == key);
        let fits = |e: &&Entry| total.is_none_or(|t| e.needs <= t);
        mine().find(fits).or_else(|| mine().min_by_key(|e| e.needs)).map_or(String::new(), |e| e.id.clone())
    }

    /// The model in use: the user's choice if it is installed, else one that
    /// is (a missing file must not stop a meeting), else the one to install.
    pub fn active(&self, key: &str, settings: &Settings) -> Option<Model> {
        let setting = TASKS.iter().find(|t| t.0 == key)?.1;
        let chosen = settings.str(setting);
        let all = self.all(key);
        let by = |id: &str| all.iter().find(|m| m.entry.id == id);
        let best = self.recommended(key);
        let installed = |m: &&Model| m.present();
        by(chosen)
            .filter(installed)
            .or_else(|| by(&best).filter(installed))
            .or_else(|| all.iter().find(installed))
            .or_else(|| by(chosen))
            .or_else(|| by(&best))
            .cloned()
    }

    /// Another installed model of the task uses this file too.
    pub fn shared(&self, m: &Model, f: &ModelFile) -> bool {
        let voice = m.entry.key == "asr" && f.name == VAD.name;
        self.all(m.entry.key)
            .iter()
            .filter(|o| o.entry.id != m.entry.id && present(&o.entry.files[0], &o.dir))
            .any(|o| o.entry.files.contains(f) || (o.own && voice))
    }

    /// The file of the list with this size (its fingerprint tells the rest).
    pub fn of_size(&self, key: &str, size: u64) -> Option<(Model, ModelFile)> {
        let mut all = self.all(key).into_iter().filter(|m| !m.own);
        all.find_map(|m| m.entry.files.iter().find(|f| f.size == size).cloned().map(|f| (m, f)))
    }

    /// The error of a task whose model is not installed.
    pub fn missing(key: &str) -> &'static str {
        if key == "asr" {
            tr(
                "Le modèle de transcription n'est pas installé : installez-le dans Réglages, Modèles d'IA.",
                "The transcription model is not installed: install it in Settings, AI models.",
            )
        } else {
            tr(
                "Le modèle de compte-rendu n'est pas installé : installez-le dans Réglages, Modèles d'IA.",
                "The minutes model is not installed: install it in Settings, AI models.",
            )
        }
    }
}

/// Graphics memory a task needs when nothing more is known.
pub fn usual_needs(key: &str) -> u64 {
    if key == "asr" {
        card::WHISPER_NEEDS
    } else {
        card::SUMMARY_NEEDS
    }
}
