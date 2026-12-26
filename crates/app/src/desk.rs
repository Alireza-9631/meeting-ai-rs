//! The app outside its window: the icon near the clock, the shortcuts,
//! Windows notifications, and the watch on the microphone. What to say, and
//! when, is decided in `engine::desk`.

use meetingai_core::lang::{english, tr};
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
            title: tr("Meeting AI reste ouvert", "Meeting AI is still open").into(),
            text: tr(
                "Son icône est près de l'horloge. Clic droit pour quitter.",
                "Its icon is near the clock. Right-click it to quit.",
            )
            .into(),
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
    if let Err(e) = register(app_dir) {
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
        record: item("record", tr("Commencer l'enregistrement", "Start recording"), true)?,
        mark: item("mark", tr("Marquer un moment", "Mark a moment"), false)?,
        pause: item("pause", "Pause", false)?,
    };
    let line = PredefinedMenuItem::separator(app)?;
    let line2 = PredefinedMenuItem::separator(app)?;
    let (open, quit) =
        (item("open", tr("Ouvrir Meeting AI", "Open Meeting AI"), true)?, item("quit", tr("Quitter", "Quit"), true)?);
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
            let now = (engine.phase(), engine.paused(), english());
            if before != Some(now) {
                before = Some(now);
                let live = now.0 == Phase::Recording;
                let _ = items.record.set_text(if live {
                    tr("Terminer l'enregistrement", "Stop recording")
                } else {
                    tr("Commencer l'enregistrement", "Start recording")
                });
                let _ = open.set_text(tr("Ouvrir Meeting AI", "Open Meeting AI"));
                let _ = quit.set_text(tr("Quitter", "Quit"));
                let _ = items.mark.set_text(tr("Marquer un moment", "Mark a moment"));
                let _ = items.record.set_enabled(now.0 != Phase::Starting);
                let _ = items.mark.set_enabled(live);
                let _ = items.pause.set_enabled(live);
                let _ = items.pause.set_text(if live && now.1 { tr("Reprendre", "Resume") } else { "Pause" });
                let _ = tray.set_tooltip(Some(match now {
                    (Phase::Recording, true, _) => {
                        tr("Meeting AI : enregistrement en pause", "Meeting AI: recording paused")
                    }
                    (Phase::Recording, false, _) => tr("Meeting AI : enregistrement en cours", "Meeting AI: recording"),
                    (Phase::Idle, ..) => "Meeting AI",
                    _ => tr("Meeting AI : traitement en cours", "Meeting AI: working"),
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
        t = t.add_button(tr("Enregistrer", "Record"), "record").add_button(tr("Pas cette fois", "Not this time"), "no");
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

/// Windows shows the notifications of a program without a package only
/// under a name written here (removed by the uninstaller).
#[cfg(windows)]
fn register(app_dir: &Path) -> std::io::Result<()> {
    let key = format!("Software\\Classes\\AppUserModelId\\{APP_ID}");
    crate::autostart::set_text(&key, "DisplayName", "Meeting AI")?;
    // installed: <root>/versions/<version>/, the icon is in <root>
    let icon = app_dir.parent().and_then(Path::parent).map(|r| r.join("MeetingAI.ico"));
    match icon.filter(|i| i.is_file()) {
        Some(i) => {
            // the installer wrote it, updates never come here: ours is newer
            if let Err(e) = crate::outside::refresh_icon(&i) {
                log::warn!("shortcut icon not changed: {e}");
            }
            crate::autostart::set_text(&key, "IconUri", &i.to_string_lossy())
        }
        None => Ok(()),
    }
}
