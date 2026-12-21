//! The model files the app needs, and where they go.

use std::path::{Path, PathBuf};

pub use transcribe::models::{present, ModelFile, VAD, WHISPER};

/// THE summary model (decided with the user): Qwen3.5-9B, Q4_K_M, 5.7 GB.
pub const QWEN: ModelFile = ModelFile {
    name: "Qwen3.5-9B-Q4_K_M.gguf",
    url: "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/main/Qwen3.5-9B-Q4_K_M.gguf",
    size: 5_680_522_464,
    sha256: "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8",
};

/// `%LOCALAPPDATA%\\MeetingAI\\models\\whisper`: Whisper and Silero.
pub fn whisper_dir() -> PathBuf {
    transcribe::models::dir()
}

/// `%LOCALAPPDATA%\\MeetingAI\\models\\llm`: the summary model.
pub fn llm_dir() -> PathBuf {
    meetingai_core::paths::models_dir().join("llm")
}

/// The summary helper next to the app: `meetingai-llm(.exe)`.
pub fn helper(app_dir: &Path) -> PathBuf {
    app_dir.join(format!("meetingai-llm{}", std::env::consts::EXE_SUFFIX))
}

/// One model card of the Settings page: the files it needs, and where.
#[derive(Debug, Clone)]
pub struct ModelSet {
    /// `asr` (Whisper and its voice detection) or `llm` (the summary model).
    pub key: &'static str,
    pub dir: PathBuf,
    pub files: Vec<ModelFile>,
}

impl ModelSet {
    pub fn present(&self) -> bool {
        self.files.iter().all(|f| present(f, &self.dir))
    }

    /// Bytes of the full set, and bytes already on the disk (whole files
    /// and pieces of a cut download).
    pub fn sizes(&self) -> (u64, u64) {
        let total = self.files.iter().map(|f| f.size).sum();
        let have = self
            .files
            .iter()
            .map(|f| {
                if present(f, &self.dir) {
                    f.size
                } else {
                    std::fs::metadata(part(&self.dir, f)).map_or(0, |m| m.len().min(f.size))
                }
            })
            .sum();
        (total, have)
    }
}

/// Where a download in progress is kept.
pub fn part(dir: &Path, f: &ModelFile) -> PathBuf {
    dir.join(format!("{}.part", f.name))
}

/// The app's models, as the Settings page shows them.
#[derive(Debug, Clone)]
pub struct Models {
    pub sets: Vec<ModelSet>,
    /// Download without the system proxy (tests on a local server).
    pub direct: bool,
}

impl Models {
    /// The real folders: `%LOCALAPPDATA%\MeetingAI\models\{whisper,llm}`.
    pub fn app() -> Self {
        Self::in_dirs(whisper_dir(), llm_dir())
    }

    pub fn in_dirs(whisper: PathBuf, llm: PathBuf) -> Self {
        Self {
            sets: vec![
                ModelSet { key: "asr", dir: whisper, files: vec![WHISPER, VAD] },
                ModelSet { key: "llm", dir: llm, files: vec![QWEN] },
            ],
            direct: false,
        }
    }

    pub fn get(&self, key: &str) -> Option<&ModelSet> {
        self.sets.iter().find(|s| s.key == key)
    }
}
