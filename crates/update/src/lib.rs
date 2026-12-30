//! Updates of the installed app: the same layout and rules as the Python
//! app (`meetingai/core/update.py`), with signed versions.
//!
//! ```text
//! <install>/
//!     MeetingAI.exe          launcher (crates/launcher): never updated
//!     current.txt            version in use
//!     pending.txt            version to try at the next start
//!     trying.txt             the launcher is trying this one
//!     started.txt            written by the app once it is up
//!     bad.txt                versions set aside, never tried again
//!     source.txt             where versions are published: a folder or an address
//!     versions/1.2.3/        a whole version (meetingai.exe, meetingai-llm.exe, …)
//!     components/cuda/       NVIDIA libraries, from the installer, not in updates
//! ```
//!
//! A version is prepared NEXT TO the one in use, then tried at the next
//! start. It is kept only once it confirms it started; otherwise the
//! launcher goes back to the previous one and never tries it again.
//!
//! The manifest (`latest.json`) is signed (Ed25519) with a key that stays on
//! the publisher's PC; the app knows only the public key ([`key`]). The
//! manifest carries the archive's SHA-256, checked on our own copy. So a
//! source may be an Internet address: whoever serves the files cannot
//! change them, nor offer an older version.

pub mod key;
pub mod launch;
#[cfg(feature = "updater")]
pub mod list;
#[cfg(feature = "updater")]
mod updater;

#[cfg(feature = "updater")]
pub use ed25519_dalek::{SigningKey, VerifyingKey};
#[cfg(feature = "updater")]
pub use updater::*;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

pub const MANIFEST: &str = "latest.json";
/// The app, inside a version folder.
pub const APP_EXE: &str = if cfg!(windows) { "meetingai.exe" } else { "meetingai" };
/// The launcher, at the top of the installation.
pub const LAUNCHER_EXE: &str = if cfg!(windows) { "MeetingAI.exe" } else { "MeetingAI" };
/// Held by the open app; the launcher tries no new version while it exists.
/// Not the Python app's name: both may be installed until the Rust one
/// replaces it.
pub const APP_MUTEX: &str = "Local\\MeetingAI-rs.App";
/// One launcher at a time.
pub const LAUNCHER_MUTEX: &str = "Local\\MeetingAI-rs.Launcher";
pub const MAX_SIZE: u64 = 2_000_000_000;
pub const MAX_FILES: usize = 20_000;
/// Checks after the first one, at start.
pub const EVERY: Duration = Duration::from_secs(6 * 3600);

/// `(1, 2, 3)`, or None unless it is exactly `a.b.c` (no sign, no leading
/// zero, at most 6 digits each).
pub fn parse(v: &str) -> Option<(u32, u32, u32)> {
    let mut n = [0u32; 3];
    let mut parts = v.split('.');
    for x in &mut n {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0'))
        {
            return None;
        }
        *x = p.parse().ok()?;
    }
    parts.next().is_none().then_some((n[0], n[1], n[2]))
}

/// The archive of a version, as published.
pub fn archive_name(version: &str) -> String {
    format!("MeetingAI-{version}.zip")
}

pub fn read_text(path: &Path) -> String {
    fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').trim().to_string())
        .unwrap_or_default()
}

/// Written whole or not at all.
pub fn write_text(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}
