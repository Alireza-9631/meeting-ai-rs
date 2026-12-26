//! The two languages the app speaks, French and English, chosen apart:
//! - the interface (`ui_language`): the page, the messages, the menu near
//!   the clock ([`tr`], [`t!`](crate::t));
//! - what is written into the meetings (`minutes_language`): the minutes and
//!   what the app adds to them ([`w`]). It is not the spoken language
//!   (`language`), which is Whisper's.
//!
//! The French text stays in the code, its English beside it: a text cannot
//! be added in one language only. One pair for the whole program: messages
//! are made deep in the crates, far from the settings.

use std::sync::atomic::{AtomicBool, Ordering};

pub const LANGS: [&str; 2] = ["fr", "en"];

static SCREEN: AtomicBool = AtomicBool::new(false);
static WRITING: AtomicBool = AtomicBool::new(false);

/// `ui_language` and `minutes_language`; anything but "en" is French.
pub fn set(ui: &str, minutes: &str) {
    SCREEN.store(ui == "en", Ordering::SeqCst);
    WRITING.store(minutes == "en", Ordering::SeqCst);
}

/// The interface is in English.
pub fn english() -> bool {
    SCREEN.load(Ordering::SeqCst)
}

/// What is written into the meetings is in English.
pub fn writes_english() -> bool {
    WRITING.load(Ordering::SeqCst)
}

/// A text of the interface.
pub fn tr(fr: &'static str, en: &'static str) -> &'static str {
    if english() {
        en
    } else {
        fr
    }
}

/// A text written into a meeting, or a prompt for the model.
pub fn w(fr: &'static str, en: &'static str) -> &'static str {
    if writes_english() {
        en
    } else {
        fr
    }
}

/// `format!` for the interface: `t!("{n} réunions", "{n} meetings")`. The
/// arguments, if any, serve both.
#[macro_export]
macro_rules! t {
    ($fr:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::lang::english() { format!($en $(, $arg)*) } else { format!($fr $(, $arg)*) }
    };
}

/// The language of Windows, for the first launch: "fr" on a French Windows,
/// else "en".
pub fn of_windows() -> &'static str {
    #[cfg(windows)]
    {
        // SAFETY: no argument, a plain number back. The low 10 bits are the
        // language, the others the country.
        let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        if id & 0x3ff == 0x0c {
            "fr"
        } else {
            "en"
        }
    }
    #[cfg(not(windows))]
    "fr"
}
