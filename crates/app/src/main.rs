//! Meeting AI: the window. The page (`ui/`) calls `call(name, args)`; the
//! engine does everything else (see `engine::api`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use meetingai::backends;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::api::{Api, Host};
use engine::Engine;
use meetingai_core::{config, logs, paths};
use serde_json::Value;
use tauri::{AppHandle, Manager, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;

struct Window(AppHandle);

impl Host for Window {
    fn pick_audio(&self) -> Option<PathBuf> {
        self.0
            .dialog()
            .file()
            .add_filter("Audio", &meetingai_core::session::AUDIO_EXT)
            .add_filter("Tous les fichiers", &["*"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok())
    }

    fn pick_folder(&self, start: &Path) -> Option<PathBuf> {
        let mut d = self.0.dialog().file().set_title("Choisir un dossier");
        if start.is_dir() {
            d = d.set_directory(start);
        }
        d.blocking_pick_folder().and_then(|f| f.into_path().ok())
    }

    fn close(&self) {
        if let Some(w) = self.0.get_webview_window("main") {
            // after this command has answered the page
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let _ = w.destroy();
            });
        }
    }
}

/// The page's only entry point. `async`: off the window's thread, so a
/// file dialog or a slow command never freezes the window.
#[tauri::command(async)]
fn call(api: State<'_, Arc<Api>>, name: String, args: Vec<Value>) -> Result<Value, String> {
    api.call(&name, &args)
}

fn main() {
    let log = logs::setup(&paths::log_dir());
    log::info!("Meeting AI {} ({:?})", env!("CARGO_PKG_VERSION"), log.as_ref().ok());
    let app_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    let config_file = paths::config_file();
    let (settings, _) = config::load(&config_file);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let engine = Engine::new(Box::new(backends::Real::new(app_dir)), settings, Some(config_file));
            let api =
                Arc::new(Api::new(engine.clone(), Box::new(Window(app.handle().clone())), env!("CARGO_PKG_VERSION")));
            app.manage(api);
            std::thread::spawn(move || engine.refresh_devices());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api: close, .. } = event {
                if !window.state::<Arc<Api>>().may_close() {
                    close.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![call])
        .run(tauri::generate_context!())
        .expect("error while running Meeting AI");
}
