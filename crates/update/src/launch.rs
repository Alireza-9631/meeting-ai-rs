//! The launcher's choice: which version to start, and whether a new one
//! has started. The same rules as the Python app's launcher
//! (`installer/launcher.cs`); the Windows parts (mutexes, message box) are
//! in `crates/launcher`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{parse, read_text, write_text, APP_EXE};

/// A started app.
pub trait Child {
    fn exited(&mut self) -> bool;
}

/// What the launcher needs from the system.
pub trait Os {
    /// The app is already open (its mutex exists).
    fn app_open(&self) -> bool;
    /// Starts `<dir>/meetingai.exe` with `dir` as working folder.
    fn start(&self, dir: &Path) -> io::Result<Box<dyn Child>>;
}

pub struct Launcher<'a> {
    pub root: PathBuf,
    pub os: &'a dyn Os,
    /// How long a new version has to confirm it started.
    pub patience: Duration,
    pub tick: Duration,
}

impl Launcher<'_> {
    pub fn new<'a>(root: &Path, os: &'a dyn Os) -> Launcher<'a> {
        Launcher { root: root.to_path_buf(), os, patience: Duration::from_secs(120), tick: Duration::from_millis(100) }
    }

    fn p(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn dir(&self, v: &str) -> PathBuf {
        self.root.join("versions").join(v)
    }

    fn valid(&self, v: &str) -> bool {
        parse(v).is_some() && self.dir(v).join(APP_EXE).is_file()
    }

    fn is_bad(&self, v: &str) -> bool {
        read_text(&self.p("bad.txt")).split_whitespace().any(|b| b == v)
    }

    fn remove(&self, name: &str) {
        let _ = fs::remove_file(self.p(name));
    }

    fn reject(&self, v: &str) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(self.p("bad.txt")) {
            let _ = write!(f, "{v}\r\n");
        }
        self.remove("pending.txt");
        self.remove("trying.txt");
    }

    fn newest(&self) -> Option<String> {
        fs::read_dir(self.root.join("versions"))
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|v| self.valid(v) && !self.is_bad(v))
            .max_by_key(|v| parse(v))
    }

    /// True unless the version stops BEFORE confirming it started.
    fn try_version(&self, v: &str) -> bool {
        self.remove("started.txt");
        if write_text(&self.p("trying.txt"), v).is_err() {
            return false;
        }
        let Ok(mut child) = self.os.start(&self.dir(v)) else { return false };
        let end = Instant::now() + self.patience;
        while Instant::now() < end {
            if read_text(&self.p("started.txt")) == v {
                self.remove("trying.txt");
                return true;
            }
            if child.exited() {
                // confirmed just before stopping?
                if read_text(&self.p("started.txt")) != v {
                    return false;
                }
                self.remove("trying.txt");
                return true;
            }
            std::thread::sleep(self.tick);
        }
        // Still running but silent (slow PC, antivirus): do not kill it.
        // trying.txt stays: it is set aside at the next start unless it
        // confirms by then.
        true
    }

    /// Starts the right version. The version started, or None: the
    /// installation is broken.
    pub fn run(&self) -> Option<String> {
        let pending = read_text(&self.p("pending.txt"));
        // already open: the open app says an update is ready, nothing to try
        if !pending.is_empty() && !self.os.app_open() {
            if !self.valid(&pending) || self.is_bad(&pending) {
                self.remove("pending.txt");
            } else if read_text(&self.p("trying.txt")) == pending {
                // the last try never confirmed
                self.reject(&pending);
            } else if self.try_version(&pending) {
                return Some(pending);
            } else {
                self.reject(&pending);
            }
        }
        let mut v = read_text(&self.p("current.txt"));
        if !self.valid(&v) || self.is_bad(&v) {
            v = self.newest()?;
        }
        self.os.start(&self.dir(&v)).ok().map(|_| v)
    }
}
