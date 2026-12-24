//! The app outside its window: the icon near the clock, the shortcuts,
//! Windows notifications, and the watch on the microphone. What to say, and
//! when, is decided in `engine::desk`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use engine::api::Api;
use engine::desk::{Held, Notice, Press, KEYS};
use engine::{Engine, Phase};
use meetingai_core::config::Get;
use serde_json::json;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// The name Windows shows the notifications under.
const APP_ID: &str = "app.meetingai.desktop";
/// How often the menu follows the engine, and the microphone is looked at.
const TICK: Duration = Duration::from_millis(500);
const MIC_EVERY: Duration = Duration::from_secs(5);

pub fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
}

/// Off the calling thread: starting a recording opens the devices.
fn press(engine: &Engine, p: Press) {
    let e = engine.clone();
    std::thread::spawn(move || e.press(p));
}

/// Hides the window instead of closing it, if the user chose so.
pub fn hides(engine: &Engine) -> bool {
    engine.settings().bool("keep_in_tray")
}

/// Said the first time: the app is still there.
pub fn say_hidden(app: &AppHandle, engine: &Engine) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::SeqCst) {
        let n = Notice {
            title: "Meeting AI reste ouvert".into(),
            text: "Son icône est près de l'horloge. Clic droit pour quitter.".into(),
            meeting: None,
            offer: false,
        };
        toast(app, engine, &n);
    }
}

struct Items {
    record: MenuItem<Wry>,
    mark: MenuItem<Wry>,
    pause: MenuItem<Wry>,
}

pub fn start(app: &AppHandle, api: &Arc<Api>, app_dir: &Path) -> tauri::Result<()> {
    let engine = api.engine().clone();
    #[cfg(windows)]
    if let Err(e) = win::register(APP_ID, "Meeting AI", app_dir) {
        log::warn!("notifications: not registered: {e}");
    }
    #[cfg(not(windows))]
    let _ = app_dir;
    let (a, e) = (app.clone(), engine.clone());
    engine.on_notice(move |n| {
        // in front of the user, the page says it already
        if n.offer || !in_front(&a) {
            toast(&a, &e, &n);
        }
    });

    let item = |id: &str, text: &str, on: bool| MenuItem::with_id(app, id, text, on, None::<&str>);
    let items = Items {
        record: item("record", "Commencer l'enregistrement", true)?,
        mark: item("mark", "Marquer un moment", false)?,
        pause: item("pause", "Pause", false)?,
    };
    let line = PredefinedMenuItem::separator(app)?;
    let line2 = PredefinedMenuItem::separator(app)?;
    let (open, quit) = (item("open", "Ouvrir Meeting AI", true)?, item("quit", "Quitter", true)?);
    let menu = Menu::with_items(app, &[&open, &line, &items.record, &items.mark, &items.pause, &line2, &quit])?;
    let (e, api) = (engine.clone(), api.clone());
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Meeting AI")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, ev| match ev.id.as_ref() {
            "open" => show_window(app),
            "record" => press(&e, Press::Record),
            "mark" => press(&e, Press::Mark),
            "pause" => press(&e, Press::Pause),
            "quit" => {
                if api.may_close() {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.destroy();
                    }
                } else {
                    // the page asks first
                    show_window(app);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_window(tray.app_handle());
            }
        });
    let icon = app.default_window_icon().map(|i| Image::new_owned(i.rgba().to_vec(), i.width(), i.height()));
    if let Some(i) = &icon {
        tray = tray.icon(i.clone());
    }
    let tray = tray.build(app)?;

    let app = app.clone();
    std::thread::spawn(move || {
        let red = icon.as_ref().map(with_dot);
        let t0 = Instant::now();
        let mut looked: Option<Instant> = None;
        let mut before = None;
        let mut keys = false;
        #[cfg(windows)]
        recorder::wasapi::com_init();
        loop {
            let now = (engine.phase(), engine.paused());
            if before != Some(now) {
                before = Some(now);
                let live = now.0 == Phase::Recording;
                let _ = items.record.set_text(if live {
                    "Terminer l'enregistrement"
                } else {
                    "Commencer l'enregistrement"
                });
                let _ = items.record.set_enabled(matches!(now.0, Phase::Idle | Phase::Recording));
                let _ = items.mark.set_enabled(live);
                let _ = items.pause.set_enabled(live);
                let _ = items.pause.set_text(if live && now.1 { "Reprendre" } else { "Pause" });
                let _ = tray.set_tooltip(Some(match now {
                    (Phase::Recording, true) => "Meeting AI : enregistrement en pause",
                    (Phase::Recording, false) => "Meeting AI : enregistrement en cours",
                    (Phase::Idle, _) => "Meeting AI",
                    _ => "Meeting AI : traitement en cours",
                }));
                let _ = tray.set_icon(if live { red.clone() } else { icon.clone() });
            }
            let wanted = engine.settings().bool("shortcuts");
            if wanted != keys {
                keys = wanted;
                engine.set_shortcuts(if wanted { hold_keys(&app, &engine) } else { drop_keys(&app) });
            }
            if looked.is_none_or(|t| t.elapsed() >= MIC_EVERY) {
                looked = Some(Instant::now());
                #[cfg(windows)]
                match recorder::wasapi::mic_users() {
                    Ok(p) => engine.mic_users(t0.elapsed(), &p),
                    Err(e) => log::debug!("microphone users: {e:#}"),
                }
            }
            std::thread::sleep(TICK);
        }
    });
    Ok(())
}

/// Takes the shortcuts, each with its second choice if another program
/// holds the first.
fn hold_keys(app: &AppHandle, engine: &Engine) -> Held {
    KEYS.map(|(p, choices)| {
        choices.into_iter().find(|key| {
            let e = engine.clone();
            let r = app.global_shortcut().on_shortcut(*key, move |_, _, ev| {
                if ev.state == ShortcutState::Pressed {
                    press(&e, p);
                }
            });
            if let Err(e) = &r {
                log::warn!("shortcut {key}: {e}");
            }
            r.is_ok()
        })
    })
}

fn drop_keys(app: &AppHandle) -> Held {
    if let Err(e) = app.global_shortcut().unregister_all() {
        log::warn!("shortcuts: {e}");
    }
    KEYS.map(|k| Some(k.1[0]))
}

/// The icon with a red dot in the corner: recording.
fn with_dot(i: &Image<'static>) -> Image<'static> {
    let (w, h) = (i.width(), i.height());
    let mut px = i.rgba().to_vec();
    let r = w.min(h) as f32 * 0.3;
    let (cx, cy) = (w as f32 - r, h as f32 - r);
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            if d <= r {
                let at = ((y * w + x) * 4) as usize;
                px[at..at + 4].copy_from_slice(&[0xE0, 0x24, 0x24, 0xFF]);
            }
        }
    }
    Image::new_owned(px, w, h)
}

#[cfg(windows)]
fn toast(app: &AppHandle, engine: &Engine, n: &Notice) {
    use tauri_winrt_notification::Toast;
    let (a, e, meeting) = (app.clone(), engine.clone(), n.meeting.clone());
    let mut t = Toast::new(APP_ID).title(&n.title).text1(&n.text).sound(None);
    if n.offer {
        t = t.add_button("Enregistrer", "record").add_button("Pas cette fois", "no");
    }
    let r = t
        .on_activated(move |action| {
            log::info!("notice clicked: {action:?}");
            match action.as_deref() {
                Some("record") => press(&e, Press::Record),
                Some("no") => {}
                _ => {
                    show_window(&a);
                    if let Some(id) = &meeting {
                        e.emit("open_meeting", json!({"id": id}));
                    }
                }
            }
            Ok(())
        })
        .show();
    if let Err(e) = r {
        log::warn!("notification not shown: {e}");
    }
}

#[cfg(not(windows))]
fn toast(_: &AppHandle, _: &Engine, n: &Notice) {
    log::info!("notification: {} / {}", n.title, n.text);
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::path::Path;

    use windows_sys::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Windows shows the notifications of a program without a package only
    /// under a name written here (removed by the uninstaller).
    pub fn register(id: &str, name: &str, app_dir: &Path) -> io::Result<()> {
        let key = wide(&format!("Software\\Classes\\AppUserModelId\\{id}"));
        let set = |value: &str, data: &str| {
            let (value, data) = (wide(value), wide(data));
            // SAFETY: NUL-terminated strings that outlive the call, and the
            // size in bytes of the data.
            let r = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    value.as_ptr(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            if r == 0 {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(r as i32))
            }
        };
        set("DisplayName", name)?;
        // installed: <root>/versions/<version>/, the icon is in <root>
        let icon = app_dir.parent().and_then(Path::parent).map(|r| r.join("MeetingAI.ico"));
        match icon.filter(|i| i.is_file()) {
            Some(i) => set("IconUri", &i.to_string_lossy()),
            None => Ok(()),
        }
    }
}
