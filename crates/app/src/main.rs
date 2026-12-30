//! Meeting AI: the window. The page (`ui/`) calls `call(name, args)`; the
//! engine does everything else (see `engine::api`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use meetingai::backends;
use meetingai::desk;
use meetingai::lists;
use meetingai::updates::AppUpdates;
use meetingai::VERSION;
use meetingai_core::lang::tr;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::api::{Api, Host};
use engine::Engine;
use meetingai_core::{config, logs, paths};
use serde_json::Value;
use tauri::{AppHandle, Manager, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;

/// The window, and the launcher of an installed app.
#[cfg_attr(not(windows), allow(dead_code))]
struct Window {
    app: AppHandle,
    launcher: Option<PathBuf>,
    app_dir: PathBuf,
}

impl Host for Window {
    fn pick_audio(&self) -> Option<PathBuf> {
        self.app
            .dialog()
            .file()
            .add_filter("Audio", &meetingai_core::session::AUDIO_EXT)
            .add_filter(tr("Tous les fichiers", "All files"), &["*"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok())
    }

    fn pick_models(&self) -> Vec<PathBuf> {
        let files = self
            .app
            .dialog()
            .file()
            .set_title(tr("Choisir des modèles d'IA", "Choose AI models"))
            .add_filter(tr("Modèles d'IA", "AI models"), &["bin", "gguf"])
            .blocking_pick_files();
        files.into_iter().flatten().filter_map(|f| f.into_path().ok()).collect()
    }

    fn pick_calendar(&self) -> Option<PathBuf> {
        self.app
            .dialog()
            .file()
            .set_title(tr("Choisir un calendrier", "Choose a calendar"))
            .add_filter(tr("Calendrier", "Calendar"), &["ics"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok())
    }

    fn pick_folder(&self, start: &Path) -> Option<PathBuf> {
        let mut d = self.app.dialog().file().set_title(tr("Choisir un dossier", "Choose a folder"));
        if start.is_dir() {
            d = d.set_directory(start);
        }
        d.blocking_pick_folder().and_then(|f| f.into_path().ok())
    }

    fn save_word(&self, start: &Path, name: &str) -> Option<PathBuf> {
        let mut d = self
            .app
            .dialog()
            .file()
            .set_title(tr("Exporter en Word", "Export to Word"))
            .add_filter(tr("Document Word", "Word document"), &["docx"]);
        if start.is_dir() {
            d = d.set_directory(start);
        }
        d.set_file_name(name).blocking_save_file().and_then(|f| f.into_path().ok())
    }

    fn save_pdf(&self, start: &Path, name: &str) -> Option<PathBuf> {
        let mut d = self
            .app
            .dialog()
            .file()
            .set_title(tr("Exporter en PDF", "Export to PDF"))
            .add_filter(tr("Document PDF", "PDF document"), &["pdf"]);
        if start.is_dir() {
            d = d.set_directory(start);
        }
        d.set_file_name(name).blocking_save_file().and_then(|f| f.into_path().ok())
    }

    #[cfg(windows)]
    fn print(&self, to: &Path) -> anyhow::Result<()> {
        let w = self.app.get_webview_window("main").ok_or_else(|| anyhow::anyhow!("no window"))?;
        meetingai::print::pdf(&w, to)
    }

    #[cfg(windows)]
    fn open(&self, target: &str) -> bool {
        match meetingai::outside::open(&self.app_dir, target) {
            Ok(()) => true,
            Err(e) => {
                log::error!("{target} not opened: {e}");
                false
            }
        }
    }

    #[cfg(windows)]
    fn opens_with_windows(&self) -> Option<bool> {
        self.launcher.as_ref().map(|_| meetingai::autostart::on())
    }

    #[cfg(windows)]
    fn open_with_windows(&self, on: bool) -> bool {
        let Some(launcher) = &self.launcher else { return false };
        match meetingai::autostart::set(launcher, on) {
            Ok(()) => {
                log::info!("opens with Windows: {on}");
                true
            }
            Err(e) => {
                log::error!("opening with Windows not changed: {e}");
                false
            }
        }
    }

    fn close(&self) {
        if let Some(w) = self.app.get_webview_window("main") {
            // after this command has answered the page
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let _ = w.destroy();
            });
        }
    }
}

/// The installed app's updates, if any.
struct Installed(Option<AppUpdates>);

/// The page's only entry point. `async`: off the window's thread, so a
/// file dialog or a slow command never freezes the window.
#[tauri::command(async)]
fn call(api: State<'_, Arc<Api>>, up: State<'_, Installed>, name: String, args: Vec<Value>) -> Result<Value, String> {
    // the page answers: this version works (the launcher waits for it)
    if let Some(u) = &up.0 {
        u.confirm();
    }
    api.call(&name, &args)
}

/// Held while the app runs: the launcher tries no new version meanwhile.
#[cfg(windows)]
fn hold_app_mutex() {
    use std::os::windows::ffi::OsStrExt;
    let name: Vec<u16> = std::ffi::OsStr::new(update::APP_MUTEX).encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated name that outlives the call; the handle is
    // never closed, so the mutex lives as long as the process.
    unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}

#[cfg(not(windows))]
fn hold_app_mutex() {}

fn main() {
    // the helper that transcribes during a recording: no window, no log
    // file (what it says goes into the app's)
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == transcribe::ahead::ARG) {
        let (model, vad) = (args.next().map(PathBuf::from), args.next().map(PathBuf::from));
        let exe = std::env::current_exe().unwrap_or_default();
        let dir = exe.parent().unwrap_or(Path::new(""));
        let r = backends::transcribe_ahead(dir, &model.unwrap_or_default(), vad.as_deref());
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    let mut args = std::env::args_os().skip(1);
    // does this model file load? (see `Real::check_model`)
    if args.next().is_some_and(|a| a == backends::CHECK) {
        let file = args.next().map(PathBuf::from).unwrap_or_default();
        std::process::exit(if whisper::WhisperAsr::load(&file, true, &mut |_| {}).is_ok() { 0 } else { 1 });
    }
    let log = logs::setup(&paths::log_dir());
    log::info!("Meeting AI {VERSION} ({:?})", log.as_ref().ok());
    let exe = std::env::current_exe().unwrap_or_default();
    let app_dir = exe.parent().map(PathBuf::from).unwrap_or_default();
    let config_file = paths::config_file();
    // a first launch speaks the language of Windows; then it is a setting
    let settings = if config_file.exists() {
        config::load(&config_file).0
    } else {
        config::first(meetingai_core::lang::of_windows())
    };

    tauri::Builder::default()
        // a second start shows the open window instead
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            desk::show_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(move |app| {
            hold_app_mutex();
            let updates = AppUpdates::installed(&exe, VERSION);
            let models = Arc::new(lists::models(VERSION));
            let back = backends::Real::new(app_dir.clone(), models.clone());
            let engine = Engine::new(Box::new(back), settings, Some(config_file));
            let mut api = Api::new(
                engine.clone(),
                Box::new(Window {
                    app: app.handle().clone(),
                    launcher: updates.as_ref().map(AppUpdates::launcher),
                    app_dir: app_dir.clone(),
                }),
                VERSION,
            )
            .with_models(models.clone());
            if let Some(u) = &updates {
                api = api.with_updates(Box::new(u.clone()));
                u.start(&engine, models);
            }
            let api = Arc::new(api);
            if let Err(e) = desk::start(app.handle(), &api, &app_dir) {
                // the window works without it
                log::error!("no icon near the clock: {e}");
            }
            app.manage(api);
            app.manage(Installed(updates));
            std::thread::spawn(move || {
                engine.refresh_devices();
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                engine.clean_audio(now.map_or(0.0, |d| d.as_secs_f64()));
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api: close, .. } = event {
                let api = window.state::<Arc<Api>>();
                if desk::hides(api.engine()) {
                    close.prevent_close();
                    let _ = window.hide();
                    desk::say_hidden(window.app_handle(), api.engine());
                } else if !api.may_close() {
                    close.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![call])
        .run(tauri::generate_context!())
        .expect("error while running Meeting AI");
}
