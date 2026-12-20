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
