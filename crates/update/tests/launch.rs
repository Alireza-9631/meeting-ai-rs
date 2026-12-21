//! The launcher: a new version is tried once, kept only if it confirms,
//! otherwise set aside for good and the previous one started.

mod support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use support::*;
use update::launch::{Child, Launcher, Os};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Does {
    /// confirms and keeps running
    Works,
    /// confirms then quits (the user closed it quickly)
    WorksThenQuits,
    /// stops before confirming
    Crashes,
    /// keeps running without ever confirming
    Silent,
    /// cannot even be started
    WontStart,
}

struct Fake {
    root: PathBuf,
    open: bool,
    does: HashMap<String, Does>,
    started: RefCell<Vec<String>>,
}

struct Run(bool);

impl Child for Run {
    fn exited(&mut self) -> bool {
        self.0
    }
}

impl Os for Fake {
    fn app_open(&self) -> bool {
        self.open
    }

    fn start(&self, dir: &Path) -> io::Result<Box<dyn Child>> {
        assert_eq!(dir.parent().unwrap(), self.root.join("versions"));
        let v = dir.file_name().unwrap().to_string_lossy().into_owned();
        let does = self.does.get(&v).copied().unwrap_or(Does::Works);
        if does == Does::WontStart {
            return Err(io::Error::other("no"));
        }
        self.started.borrow_mut().push(v.clone());
        if matches!(does, Does::Works | Does::WorksThenQuits) {
            fs::write(self.root.join("started.txt"), &v).unwrap();
        }
        Ok(Box::new(Run(matches!(does, Does::Crashes | Does::WorksThenQuits))))
    }
}

fn setup(versions: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("app");
    for v in versions {
        install(&root, v, "");
    }
    fs::write(root.join("current.txt"), versions[0]).unwrap();
    (t, root)
}

fn fake(root: &Path, does: &[(&str, Does)]) -> Fake {
    Fake {
        root: root.to_path_buf(),
        open: false,
        does: does.iter().map(|(v, d)| (v.to_string(), *d)).collect(),
        started: RefCell::new(vec![]),
    }
}

fn launch(os: &Fake) -> Option<String> {
    let mut l = Launcher::new(&os.root, os);
    l.patience = Duration::from_millis(300);
    l.tick = Duration::from_millis(5);
    l.run()
}

#[test]
fn the_version_in_use_starts() {
    let (_t, root) = setup(&["1.0.0", "1.1.0"]);
    let os = fake(&root, &[]);
    assert_eq!(launch(&os).as_deref(), Some("1.0.0"));
    assert_eq!(*os.started.borrow(), ["1.0.0"]);
}

#[test]
fn a_new_version_that_confirms_is_kept() {
    for does in [Does::Works, Does::WorksThenQuits] {
        let (_t, root) = setup(&["1.0.0", "1.1.0"]);
        fs::write(root.join("pending.txt"), "1.1.0").unwrap();
        let os = fake(&root, &[("1.1.0", does)]);
        assert_eq!(launch(&os).as_deref(), Some("1.1.0"), "{does:?}");
        assert_eq!(*os.started.borrow(), ["1.1.0"]);
        assert!(!root.join("trying.txt").exists());
        assert_eq!(read(&root.join("bad.txt")), "");
    }
}

#[test]
fn a_new_version_that_fails_is_set_aside_and_the_previous_one_starts() {
    for does in [Does::Crashes, Does::WontStart] {
        let (_t, root) = setup(&["1.0.0", "1.1.0"]);
        fs::write(root.join("pending.txt"), "1.1.0").unwrap();
        // left by an earlier start of that same version: not a confirmation
        fs::write(root.join("started.txt"), "1.1.0").unwrap();
        let os = fake(&root, &[("1.1.0", does)]);
        assert_eq!(launch(&os).as_deref(), Some("1.0.0"), "{does:?}");
        assert_eq!(read(&root.join("bad.txt")).split_whitespace().collect::<Vec<_>>(), ["1.1.0"]);
        assert!(!root.join("pending.txt").exists());
        assert!(!root.join("trying.txt").exists());
        assert_eq!(read(&root.join("current.txt")), "1.0.0");

        // never tried again, even if pending comes back
        fs::write(root.join("pending.txt"), "1.1.0").unwrap();
        let again = fake(&root, &[("1.1.0", Does::Works)]);
        assert_eq!(launch(&again).as_deref(), Some("1.0.0"));
        assert_eq!(*again.started.borrow(), ["1.0.0"]);
        assert!(!root.join("pending.txt").exists());
    }
}

#[test]
fn a_silent_version_is_left_running_then_set_aside_next_time() {
    let (_t, root) = setup(&["1.0.0", "1.1.0"]);
    fs::write(root.join("pending.txt"), "1.1.0").unwrap();
    let os = fake(&root, &[("1.1.0", Does::Silent)]);
    assert_eq!(launch(&os).as_deref(), Some("1.1.0"), "not killed");
    assert_eq!(read(&root.join("trying.txt")), "1.1.0");
    assert_eq!(read(&root.join("bad.txt")), "");

    // the next start: it never confirmed
    let next = fake(&root, &[]);
    assert_eq!(launch(&next).as_deref(), Some("1.0.0"));
    assert_eq!(*next.started.borrow(), ["1.0.0"]);
    assert!(read(&root.join("bad.txt")).contains("1.1.0"));
    assert!(!root.join("trying.txt").exists());
}

#[test]
fn while_the_app_is_open_nothing_is_tried() {
    let (_t, root) = setup(&["1.0.0", "1.1.0"]);
    fs::write(root.join("pending.txt"), "1.1.0").unwrap();
    let mut os = fake(&root, &[]);
    os.open = true;
    assert_eq!(launch(&os).as_deref(), Some("1.0.0"));
    assert_eq!(read(&root.join("pending.txt")), "1.1.0", "kept for later");
    assert!(!root.join("trying.txt").exists());
}

#[test]
fn a_pending_version_that_is_missing_or_set_aside_is_dropped() {
    for (pending, bad) in [("1.2.0", ""), ("1.1.0", "1.1.0\r\n"), ("../1.0.0", ""), ("x", "")] {
        let (_t, root) = setup(&["1.0.0", "1.1.0"]);
        fs::write(root.join("pending.txt"), pending).unwrap();
        fs::write(root.join("bad.txt"), bad).unwrap();
        let os = fake(&root, &[]);
        assert_eq!(launch(&os).as_deref(), Some("1.0.0"), "{pending}");
        assert_eq!(*os.started.borrow(), ["1.0.0"]);
        assert!(!root.join("pending.txt").exists());
    }
}

#[test]
fn without_a_usable_current_version_the_newest_good_one_starts() {
    for current in ["", "9.9.9", "garbage"] {
        let (_t, root) = setup(&["1.0.0", "1.1.0", "1.2.0", "1.10.0"]);
        fs::write(root.join("current.txt"), current).unwrap();
        fs::write(root.join("bad.txt"), "1.10.0\r\n").unwrap();
        fs::create_dir_all(root.join("versions/2.0.0")).unwrap(); // no app inside
        fs::create_dir_all(root.join("versions/.staging-3.0.0")).unwrap();
        let os = fake(&root, &[]);
        assert_eq!(launch(&os).as_deref(), Some("1.2.0"), "{current:?}");
    }
    // by number, not by text: 1.10.0 is newer than 1.9.0
    let (_t, root) = setup(&["1.0.0", "1.9.0", "1.10.0"]);
    fs::write(root.join("current.txt"), "").unwrap();
    assert_eq!(launch(&fake(&root, &[])).as_deref(), Some("1.10.0"));
    // the current one set aside too
    let (_t, root) = setup(&["1.1.0", "1.0.0"]);
    fs::write(root.join("bad.txt"), "1.1.0").unwrap();
    assert_eq!(launch(&fake(&root, &[])).as_deref(), Some("1.0.0"));
}

#[test]
fn with_no_version_at_all_the_installation_is_broken() {
    let (_t, root) = setup(&["1.0.0"]);
    fs::remove_dir_all(root.join("versions/1.0.0")).unwrap();
    assert_eq!(launch(&fake(&root, &[])), None);
    let (_t, root) = setup(&["1.0.0"]);
    assert_eq!(launch(&fake(&root, &[("1.0.0", Does::WontStart)])), None);
}
