//! Where things live. Same places as the installed Python app, so both
//! share settings and meetings:
//!
//! ```text
//! %LOCALAPPDATA%\MeetingAI           settings (config.json), logs, models
//! %USERPROFILE%\MeetingAI\Enregistrements   meetings (record_dir default)
//! %USERPROFILE%\MeetingAI\Comptes-rendus    exported minutes (output_dir)
//! ```
//! Not Documents: OneDrive often moves it online.
//! `MEETINGAI_DATA` / `MEETINGAI_HOME` override both roots (tests, portable use).

use std::path::{Path, PathBuf};

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn home() -> PathBuf {
    env_dir("USERPROFILE").or_else(|| env_dir("HOME")).unwrap_or_else(|| PathBuf::from("."))
}

/// Settings, logs, models: `%LOCALAPPDATA%\MeetingAI`.
pub fn data_dir() -> PathBuf {
    env_dir("MEETINGAI_DATA").unwrap_or_else(|| env_dir("LOCALAPPDATA").unwrap_or_else(home).join("MeetingAI"))
}

/// The user's files: `%USERPROFILE%\MeetingAI`.
pub fn user_dir() -> PathBuf {
    env_dir("MEETINGAI_HOME").unwrap_or_else(|| home().join("MeetingAI"))
}

pub fn config_file() -> PathBuf {
    data_dir().join("config.json")
}

pub fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

/// A folder setting: absolute as written, relative ones under `user_dir`
/// with the French name the Python app uses.
pub fn place(setting: &str, user_dir: &Path, fallback: &str) -> PathBuf {
    let p = Path::new(setting.trim());
    if !setting.trim().is_empty() && p.is_absolute() {
        p.to_path_buf()
    } else {
        user_dir.join(fallback)
    }
}

pub fn record_dir(setting: &str) -> PathBuf {
    place(setting, &user_dir(), "Enregistrements")
}

pub fn output_dir(setting: &str) -> PathBuf {
    place(setting, &user_dir(), "Comptes-rendus")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_settings_go_to_the_user_folder() {
        let u = Path::new("/u/MeetingAI");
        assert_eq!(place("recordings", u, "Enregistrements"), u.join("Enregistrements"));
        assert_eq!(place("", u, "Enregistrements"), u.join("Enregistrements"));
        let abs = std::env::temp_dir().join("x");
        assert_eq!(place(abs.to_str().unwrap(), u, "Enregistrements"), abs);
    }
}
