//! The installed app's updates (`crates/update`): checked in the
//! background while nothing runs, shown on the home page, tried at the
//! next start by the launcher.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use engine::models::Models;
use engine::{Engine, Phase};
use serde_json::json;
use update::Updater;

/// Clones share it.
#[derive(Clone)]
pub struct AppUpdates {
    up: Arc<Updater>,
    confirmed: Arc<AtomicBool>,
}

impl AppUpdates {
    /// None unless this is an installed app (development builds) with a
    /// publisher key.
    pub fn installed(exe: &Path, version: &str) -> Option<AppUpdates> {
        let Some(key) = update::public_key() else {
            log::info!("updates: no publisher key in this build");
            return None;
        };
        let up = Updater::installed(exe, version, key)?;
        log::info!("updates: installed in {}, source {:?}", up.root().display(), up.source());
        Some(AppUpdates { up: Arc::new(up), confirmed: Arc::default() })
    }

    /// The installed launcher, which starts the current version.
    pub fn launcher(&self) -> std::path::PathBuf {
        self.up.root().join(update::LAUNCHER_EXE)
    }

    /// The page is up: this version works. Once.
    pub fn confirm(&self) {
        if !self.confirmed.swap(true, Ordering::SeqCst) {
            match self.up.confirm() {
                Ok(()) => log::info!("updates: version {} confirmed", self.up.version()),
                Err(e) => log::warn!("updates: confirm failed: {e}"),
            }
        }
    }

    /// Background checks while the engine is idle; the page hears of a
    /// prepared version, or of a new list of models.
    pub fn start(&self, engine: &Engine, models: Arc<Models>) {
        let (e1, e2, e3) = (engine.clone(), engine.clone(), engine.clone());
        self.up.start_with(
            move |v| {
                log::info!("updates: version {v} ready");
                e1.emit("update", json!({"version": v}));
            },
            |e| log::warn!("updates: {e}"),
            move || e2.phase() == Phase::Idle,
            move |up| match crate::lists::refresh(&models, up) {
                Ok(true) => e3.emit("models", json!({})),
                Ok(false) => {}
                Err(e) => log::warn!("models: list not read: {e:#}"),
            },
        );
    }
}

impl engine::api::Updates for AppUpdates {
    fn ready(&self) -> Option<String> {
        self.up.ready()
    }

    /// The launcher waits for this process to end, then tries the new version.
    fn restart(&self) -> bool {
        let launcher = self.launcher();
        match Command::new(&launcher).args(["--after", &std::process::id().to_string()]).spawn() {
            Ok(_) => {
                log::info!("updates: restarting on {:?}", self.up.ready());
                true
            }
            Err(e) => {
                log::warn!("updates: cannot start {}: {e}", launcher.display());
                false
            }
        }
    }
}
