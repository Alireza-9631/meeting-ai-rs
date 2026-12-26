//! What reaches the user when the window is not in front of them: notices
//! (shown by Windows), the shortcuts, and the reminder that a call has
//! started without a recording. The window side is `crates/app/src/desk.rs`.

use meetingai_core::lang::tr;
use meetingai_core::t;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::{flag, text, Engine, Phase};

/// The global shortcuts, as shown to the user; the second one if another
/// program holds the first (Ctrl+Alt+M is taken on the first PC tried).
pub const KEYS: [(Press, [&str; 2]); 2] =
    [(Press::Record, ["Ctrl+Alt+R", "Ctrl+Alt+Shift+R"]), (Press::Mark, ["Ctrl+Alt+M", "Ctrl+Alt+Shift+M"])];

/// The shortcuts in place, in the order of [`KEYS`] (None: both held by
/// other programs).
pub type Held = [Option<&'static str>; 2];

/// A second press this soon after the start does not end the recording.
const DOUBLE_PRESS: f64 = 3.0;
/// ... nor does one this soon after the end start another.
const AGAIN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    /// The meeting that a click opens.
    pub meeting: Option<String>,
    /// A call without a recording: offers to record, even with the window
    /// in front.
    pub offer: bool,
}

/// A shortcut, or a line of the menu near the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Record,
    Mark,
    Pause,
}

pub(crate) type Sink = Box<dyn Fn(Notice) + Send + Sync>;

impl Engine {
    /// Who shows the notices (once, at the start; without it, nobody).
    pub fn on_notice(&self, show: impl Fn(Notice) + Send + Sync + 'static) {
        let _ = self.0.notices.set(Box::new(show));
    }

    fn show(&self, n: Notice) {
        if let Some(show) = self.0.notices.get() {
            log::info!("notice: {} / {}", n.title, n.text);
            show(n);
        }
    }

    /// Tells the user, if they want notifications.
    pub(crate) fn notice(&self, title: &str, text: &str, meeting: Option<&str>) {
        if flag(&self.st().settings, "notifications") {
            self.show(Notice {
                title: title.into(),
                text: text.into(),
                meeting: meeting.map(String::from),
                offer: false,
            });
        }
    }

    /// A shortcut or the menu near the clock. What it did is always said,
    /// even without notifications: the window may be hidden.
    pub fn press(&self, p: Press) {
        let say = |title: &str, text: &str| {
            self.show(Notice { title: title.into(), text: text.into(), meeting: None, offer: false })
        };
        match (p, self.phase()) {
            (Press::Record, Phase::Idle | Phase::Busy | Phase::Finishing) => {
                // pressed twice at the end: not the start of another one
                if self.0.ended.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < AGAIN) {
                    return;
                }
                if let Some(title) = self.start_now() {
                    let name = if title.is_empty() { String::new() } else { t!("« {title} ». ", "“{title}”. ") };
                    say(
                        tr("Enregistrement commencé", "Recording started"),
                        &t!("{name}Prévenez les participants.", "{name}Tell the participants."),
                    );
                } else {
                    say(
                        tr("L'enregistrement n'a pas commencé", "The recording did not start"),
                        tr("Ouvrez Meeting AI pour voir pourquoi.", "Open Meeting AI to see why."),
                    );
                }
            }
            (Press::Record, Phase::Recording) => {
                let since = self.st().recorder.as_ref().map_or(0.0, |r| r.elapsed());
                if since >= DOUBLE_PRESS {
                    *self.0.ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                    self.stop();
                }
            }
            (Press::Record, Phase::Starting) => {}
            (Press::Mark, _) => match self.mark() {
                Some(at) => {
                    let at = at as u64;
                    say(
                        tr("Moment marqué", "Moment marked"),
                        &t!("à {:02}:{:02}:{:02}", "at {:02}:{:02}:{:02}", at / 3600, at / 60 % 60, at % 60),
                    )
                }
                None => say(
                    tr("Moment non marqué", "Moment not marked"),
                    tr("Aucun enregistrement n'est en cours.", "No recording is in progress."),
                ),
            },
            (Press::Pause, Phase::Recording) => self.pause(),
            (Press::Pause, _) => {}
        }
    }

    /// The shortcuts now in place, for the settings page.
    pub fn set_shortcuts(&self, keys: Held) {
        *self.0.keys.lock().unwrap_or_else(|e| e.into_inner()) = keys;
        self.emit("shortcuts", json!({"keys": keys}));
    }

    pub fn shortcuts(&self) -> Held {
        *self.0.keys.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The programs using the microphone now: offers to record a call.
    /// `now` is any steady clock.
    pub fn mic_users(&self, now: Duration, programs: &[String]) {
        let (phase, wanted, no_mic) = {
            let st = self.st();
            (st.phase, flag(&st.settings, "call_reminder"), text(&st.settings, "mic_label").is_empty())
        };
        let mut calls = self.0.calls.lock().unwrap_or_else(|e| e.into_inner());
        if !wanted {
            *calls = Calls::default();
            return;
        }
        // no microphone chosen yet: the first-launch assistant is not done
        if no_mic {
            return;
        }
        let Some(app) = calls.seen(now, programs, phase) else { return };
        drop(calls);
        self.show(Notice {
            title: t!("{app} utilise votre micro", "{app} is using your microphone"),
            text: tr(
                "Enregistrer cette réunion ? Prévenez les participants.",
                "Record this meeting? Tell the participants.",
            )
            .into(),
            meeting: None,
            offer: true,
        });
    }
}

const BROWSER: &str = "Votre navigateur";

/// The programs people call with, in lower case, and their names.
const CALL_APPS: [(&str, &str); 22] = [
    ("ms-teams.exe", "Teams"),
    ("ms-teams_modulehost.exe", "Teams"),
    ("teams.exe", "Teams"),
    ("zoom.exe", "Zoom"),
    ("ciscocollabhost.exe", "Webex"),
    ("webexmta.exe", "Webex"),
    ("webex.exe", "Webex"),
    ("atmgr.exe", "Webex"),
    ("slack.exe", "Slack"),
    ("discord.exe", "Discord"),
    ("skype.exe", "Skype"),
    ("whatsapp.exe", "WhatsApp"),
    ("whatsapp.root.exe", "WhatsApp"),
    ("signal.exe", "Signal"),
    ("telegram.exe", "Telegram"),
    // Google Meet and the web versions of the others
    ("chrome.exe", BROWSER),
    ("msedge.exe", BROWSER),
    ("firefox.exe", BROWSER),
    ("brave.exe", BROWSER),
    ("opera.exe", BROWSER),
    ("vivaldi.exe", BROWSER),
    ("arc.exe", BROWSER),
];

fn call_app(program: &str) -> Option<&'static str> {
    let p = program.to_lowercase();
    let name = CALL_APPS.iter().find(|a| a.0 == p)?.1;
    Some(if name == BROWSER { tr(BROWSER, "Your browser") } else { name })
}

/// The microphone must be held this long: not a test of the settings, nor a
/// ringing call that is refused.
const STEADY: Duration = Duration::from_secs(8);
/// Away from the microphone this long: the next use is another call (a call
/// app can let it go for a moment when muted).
const GONE: Duration = Duration::from_secs(120);

#[derive(Debug)]
struct Call {
    since: Duration,
    last: Duration,
    /// Offered already, or recorded: say nothing more about this call.
    done: bool,
}

/// The calls in progress, by app.
#[derive(Debug, Default)]
pub(crate) struct Calls(HashMap<&'static str, Call>);

impl Calls {
    /// The app to offer a recording for, once per call.
    fn seen(&mut self, now: Duration, programs: &[String], phase: Phase) -> Option<&'static str> {
        self.0.retain(|_, c| now.saturating_sub(c.last) < GONE);
        let mut offer = None;
        for app in programs.iter().filter_map(|p| call_app(p)) {
            let c = self.0.entry(app).or_insert(Call { since: now, last: now, done: false });
            c.last = now;
            match phase {
                Phase::Starting | Phase::Recording | Phase::Finishing => c.done = true,
                // the work on the last meeting would wait
                Phase::Busy | Phase::Idle => {
                    if !c.done && now.saturating_sub(c.since) >= STEADY {
                        c.done = true;
                        offer = offer.or(Some(app));
                    }
                }
            }
        }
        offer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(c: &mut Calls, s: u64, programs: &[&str], phase: Phase) -> Option<&'static str> {
        c.seen(Duration::from_secs(s), &programs.iter().map(|p| p.to_string()).collect::<Vec<_>>(), phase)
    }

    #[test]
    fn a_call_is_offered_once_and_not_too_early() {
        let mut c = Calls::default();
        assert_eq!(at(&mut c, 100, &["Zoom.exe"], Phase::Idle), None, "just opened");
        assert_eq!(at(&mut c, 105, &["Zoom.exe"], Phase::Idle), None);
        assert_eq!(at(&mut c, 110, &["Zoom.exe"], Phase::Idle), Some("Zoom"));
        assert_eq!(at(&mut c, 115, &["Zoom.exe"], Phase::Idle), None, "once");
        // muted for a minute: the same call
        assert_eq!(at(&mut c, 175, &["Zoom.exe"], Phase::Idle), None);
        assert_eq!(at(&mut c, 185, &["Zoom.exe"], Phase::Idle), None);
        // two minutes later it is another one
        assert_eq!(at(&mut c, 310, &["Zoom.exe"], Phase::Idle), None);
        assert_eq!(at(&mut c, 320, &["Zoom.exe"], Phase::Idle), Some("Zoom"));
    }

    #[test]
    fn a_recorded_call_is_not_offered_afterwards() {
        let mut c = Calls::default();
        at(&mut c, 0, &["ms-teams.exe"], Phase::Recording);
        assert_eq!(at(&mut c, 20, &["ms-teams.exe"], Phase::Busy), None);
        assert_eq!(at(&mut c, 40, &["ms-teams.exe"], Phase::Idle), None);
        // another one begins while the last meeting is at work
        assert_eq!(at(&mut c, 50, &["ms-teams.exe", "chrome.exe"], Phase::Busy), None);
        assert_eq!(at(&mut c, 70, &["chrome.exe"], Phase::Busy), Some("Votre navigateur"));
    }

    #[test]
    fn other_programs_are_not_calls() {
        let mut c = Calls::default();
        for s in [0, 10, 20] {
            assert_eq!(at(&mut c, s, &["meetingai.exe", "audacity.exe", "notzoom.exe"], Phase::Idle), None);
        }
    }
}
