//! The user's calendar file: which meeting is on, and what a recording takes
//! from it. The file is only read, each time it is needed.

use std::path::{Path, PathBuf};

use meetingai_core::calendar::{self, Event};
use meetingai_core::config::Get;
use meetingai_core::editing as e;

use crate::Engine;

/// What a recording takes from an event: its title and participants, within
/// the limits of the page's own fields.
pub(crate) fn about(ev: &Event) -> (String, String) {
    let title: String = ev.title.chars().take(e::MAX_TITLE).collect();
    let mut people = String::new();
    for p in &ev.people {
        let more = if people.is_empty() { p.clone() } else { format!("{people} ; {p}") };
        if more.chars().count() > e::MAX_ABOUT {
            break;
        }
        people = more;
    }
    (e::one_line(&title, e::MAX_TITLE).unwrap_or_default(), e::list(&people, e::MAX_ABOUT).unwrap_or_default())
}

pub(crate) fn now() -> i64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0, |d| d.as_secs() as i64)
}

/// The events of the file between two times; None if it cannot be read.
pub(crate) fn read(path: &Path, from: i64, to: i64) -> Option<Vec<Event>> {
    let size = std::fs::metadata(path).ok()?.len();
    if size > calendar::MAX_FILE {
        return None;
    }
    let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
    calendar::read(&text, from, to, &calendar::pc_time)
}

impl Engine {
    pub(crate) fn calendar_file(&self) -> Option<PathBuf> {
        let s = self.settings();
        Some(s.str("calendar_file")).filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    /// The one meeting on now in the calendar: a recording started without
    /// the page takes its title and participants.
    fn meeting_now(&self) -> Option<(String, String)> {
        let now = now();
        let all = read(&self.calendar_file()?, now - 86_400, now + 3600)?;
        calendar::current(&all, now).map(about)
    }

    /// Starts a recording without the page's form; answers its title.
    pub(crate) fn start_now(&self) -> Option<String> {
        let (title, people) = self.meeting_now().unwrap_or_default();
        self.start_about(&[("title", &title), ("participants", &people)]).then_some(title)
    }
}
