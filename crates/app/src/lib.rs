//! The app's real devices and models (the window is `main.rs`).

#[cfg(windows)]
pub mod autostart;
pub mod backends;
pub mod desk;
pub mod lists;
#[cfg(windows)]
pub mod outside;
#[cfg(windows)]
pub mod print;
pub mod updates;

/// This build's version: set by the release script, else the crate's.
pub const VERSION: &str = match option_env!("MEETINGAI_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
