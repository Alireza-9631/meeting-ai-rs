//! Backup and restore, in temporary folders.

use std::fs;
use std::path::{Path, PathBuf};

use meetingai_core::backup::{apart, last, restore, save, Report, Stop, FOLDER};
use meetingai_core::Session;

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    drive: PathBuf,
    settings: Vec<PathBuf>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    fs::create_dir(at("drive")).unwrap();
    fs::write(at("config.json"), "{}").unwrap();
    let settings = vec![at("config.json"), at("voices.json")];
    Rig { root: at("rec"), drive: at("drive"), settings, _dir: dir }
}

impl Rig {
    fn meeting(&self, name: &str) -> PathBuf {
        let mut s = Session::create(&self.root, name, "2026-12-01_10-00-00").unwrap();
        s.save_minutes("un", false);
        s.release();
        fs::write(s.folder.join("a_mic.opus"), vec![7; 3_000_000]).unwrap();
        s.folder.clone()
    }
    fn save(&self) -> Result<Report, Stop> {
        save(&self.root, &self.settings, &self.drive, &mut |_, _| true)
    }
    fn restore(&self) -> Result<Report, Stop> {
        restore(&self.root, &self.settings, &self.drive, &mut |_, _| true)
    }
    fn copy(&self) -> PathBuf {
        self.drive.join(FOLDER)
    }
}

fn report(copied: usize, same: usize) -> Report {
    Report { copied, same, ..Report::default() }
}

fn names(p: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

#[test]
fn only_what_changed_is_copied_again_and_nothing_is_deleted() {
    let r = rig();
    let (a, b) = (r.meeting("a"), r.meeting("b"));
    fs::write(a.join("x.tmp"), "half").unwrap();
    fs::create_dir(a.join("sub")).unwrap();
    fs::write(a.join("sub/y"), "y").unwrap();
    fs::create_dir(r.root.join("photos")).unwrap();
    assert_eq!(last(&r.drive), None);
    let one = Report { others: 1, ..report(2, 0) };
    assert_eq!(r.save(), Ok(one));
    assert_eq!(last(&r.drive).unwrap().len(), 19);
    let to = r.copy().join("Réunions");
    let ida = a.file_name().unwrap();
    assert_eq!(names(&to.join(ida)), ["a_mic.opus", "minutes.json", "session.json", "sub"]);
    assert_eq!(fs::read(to.join(ida).join("a_mic.opus")).unwrap(), vec![7; 3_000_000]);
    assert_eq!(names(&r.copy().join("Réglages")), ["config.json"]);

    // nothing new; then one changed, one gone
    let mut sizes = Vec::new();
    let again = save(&r.root, &r.settings, &r.drive, &mut |d, t| {
        sizes.push((d, t));
        true
    });
    assert_eq!(again.unwrap(), Report { others: 1, ..report(0, 2) });
    assert!(sizes.iter().all(|s| *s == (0, 0)), "{sizes:?}");
    fs::write(a.join("minutes.json"), "deux !").unwrap();
    fs::remove_dir_all(&b).unwrap();
    assert_eq!(r.save(), Ok(Report { others: 1, ..report(1, 0) }));
    assert_eq!(fs::read(to.join(ida).join("minutes.json")).unwrap(), b"deux !");
    assert!(to.join(b.file_name().unwrap()).join("a_mic.opus").exists(), "kept in the backup");
}

#[test]
fn a_change_of_the_same_size_is_seen() {
    let r = rig();
    let a = r.meeting("a");
    r.save().unwrap();
    fs::write(a.join("a_mic.opus"), vec![8; 3_000_000]).unwrap();
    let f = fs::File::options().write(true).open(a.join("a_mic.opus")).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(9)).unwrap();
    drop(f);
    assert_eq!(r.save(), Ok(report(1, 0)));
}

#[test]
fn a_meeting_in_use_waits_for_the_next_one() {
    let r = rig();
    let a = r.meeting("a");
    let mut s = Session::load(&a).unwrap();
    assert!(s.claim());
    assert_eq!(r.save(), Ok(Report { busy: 1, ..report(0, 0) }));
    s.release();
    assert_eq!(r.save(), Ok(report(1, 0)));
}

#[test]
fn restoring_brings_back_what_is_missing_and_changes_nothing_else() {
    let r = rig();
    let (a, b) = (r.meeting("a"), r.meeting("b"));
    fs::write(&r.settings[1], "voix").unwrap();
    r.save().unwrap();
    fs::write(a.join("minutes.json"), "corrigé ici").unwrap();
    fs::remove_dir_all(&b).unwrap();
    fs::write(&r.settings[0], "ici").unwrap();
    fs::remove_file(&r.settings[1]).unwrap();
    // the backup folder itself may be the one chosen
    let got = restore(&r.root, &r.settings, &r.copy(), &mut |_, _| true);
    assert_eq!(got, Ok(report(1, 1)));
    assert_eq!(fs::read(a.join("minutes.json")).unwrap(), b"corrig\xc3\xa9 ici");
    assert_eq!(fs::read(b.join("a_mic.opus")).unwrap().len(), 3_000_000);
    assert_eq!(Session::load(&b).unwrap().minutes_text().unwrap(), "un");
    assert_eq!(fs::read(&r.settings[0]).unwrap(), b"ici", "the settings here stay");
    assert_eq!(fs::read(&r.settings[1]).unwrap(), b"voix");
    // on a new PC: no meetings folder yet
    fs::remove_dir_all(&r.root).unwrap();
    assert_eq!(r.restore(), Ok(report(2, 0)));
}

#[test]
fn stopped_halfway_leaves_no_half_file_nor_half_meeting() {
    let r = rig();
    let a = r.meeting("a");
    let mut half = |d: u64, _: u64| d < 2_000_000;
    assert_eq!(save(&r.root, &r.settings, &r.drive, &mut half), Err(Stop::Cancelled));
    let to = r.copy().join("Réunions").join(a.file_name().unwrap());
    assert!(names(&to).is_empty(), "{:?}", names(&to));
    assert_eq!(last(&r.drive), None);
    assert_eq!(r.save(), Ok(report(1, 0)));
    fs::remove_dir_all(&a).unwrap();
    assert_eq!(restore(&r.root, &r.settings, &r.drive, &mut half), Err(Stop::Cancelled));
    assert!(!a.exists());
    assert_eq!(r.restore(), Ok(report(1, 0)));
}

#[test]
fn wrong_folders_are_refused() {
    let r = rig();
    r.meeting("a");
    assert_eq!(r.restore(), Err(Stop::Nothing));
    assert!(names(&r.drive).is_empty());
    let inside = r.root.join("x");
    fs::create_dir(&inside).unwrap();
    assert!(!apart(&r.root, &inside) && !apart(&r.root, &r.root));
    assert!(apart(&r.root, r.root.parent().unwrap()), "beside the meetings");
    assert_eq!(save(&r.root, &[], &inside, &mut |_, _| true), Err(Stop::Inside));
    // the meetings folder is the backup, or is in it
    let own = r.drive.join(FOLDER).join("Réunions");
    fs::create_dir_all(&own).unwrap();
    assert_eq!(save(&own, &[], &r.drive, &mut |_, _| true), Err(Stop::Inside));
    fs::remove_dir_all(&r.drive).unwrap();
    assert!(matches!(r.save(), Err(Stop::Gone(_))));
    assert!(!r.drive.exists(), "a drive that is not there is not made");
}
