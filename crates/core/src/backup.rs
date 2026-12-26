//! A copy of the meetings, the settings and the known voices in a folder the
//! user chooses (an external drive). Only what changed is copied again, and
//! nothing is ever deleted from the copy. Restoring brings back the meetings
//! that are missing here and never touches one that is there.

use crate::lang::tr;
use crate::t;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use crate::disk;
use crate::files::{now_ts, write_atomic};
use crate::session::{sessions, LOCK, MANIFEST};

/// Made in the folder the user chooses.
pub const FOLDER: &str = "Sauvegarde Meeting AI";
const MEETINGS: &str = "Réunions";
const SETTINGS: &str = "Réglages";
/// When the last one ended.
const INFO: &str = "sauvegarde.json";
/// Left free on the drive.
const MARGIN: u64 = 50 * disk::MB;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Meetings with something copied.
    pub copied: usize,
    /// Meetings already the same (or, restoring, already here).
    pub same: usize,
    /// In use (a recording in the other app): not copied.
    pub busy: usize,
    /// Files that could not be copied.
    pub failed: usize,
    /// Folders that are not meetings: left out.
    pub others: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    /// The copy would be inside the meetings, or the other way round.
    Inside,
    /// Not enough room: bytes needed.
    Full(u64),
    /// No backup in this folder.
    Nothing,
    /// The folder is not there (drive unplugged), or refuses.
    Gone(String),
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str(tr("Annulé", "Cancelled")),
            Self::Inside => f.write_str(tr(
                "Choisissez un dossier en dehors de celui des enregistrements.",
                "Choose a folder outside the recordings folder.",
            )),
            Self::Full(n) => write!(
                f,
                "{}",
                t!(
                    "Place insuffisante pour la sauvegarde : il faut {} Mo.",
                    "Not enough room for the backup: {} MB needed.",
                    n.div_ceil(disk::MB)
                )
            ),
            Self::Nothing => f.write_str(tr(
                "Aucune sauvegarde de Meeting AI dans ce dossier.",
                "No Meeting AI backup in this folder.",
            )),
            Self::Gone(_) => f.write_str(tr(
                "Dossier de sauvegarde inaccessible : le disque est-il branché ?",
                "The backup folder cannot be reached: is the disk plugged in?",
            )),
        }
    }
}

impl std::error::Error for Stop {}

/// Told the bytes done and to do; false stops.
pub type Go<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

fn gone(e: io::Error) -> Stop {
    Stop::Gone(e.to_string())
}

/// The backup of a chosen folder (which may be the backup itself).
fn home(chosen: &Path) -> PathBuf {
    if chosen.file_name().is_some_and(|n| n == FOLDER) {
        chosen.to_path_buf()
    } else {
        chosen.join(FOLDER)
    }
}

/// When the last backup there ended (`2026-12-24_18-00-00`).
pub fn last(chosen: &Path) -> Option<String> {
    let v: Value = serde_json::from_slice(&fs::read(home(chosen).join(INFO)).ok()?).ok()?;
    v.get("last")?.as_str().map(String::from)
}

/// The backup and the meetings would be lost together.
pub fn same_disk(a: &Path, b: &Path) -> bool {
    let drive = |p: &Path| match fs::canonicalize(p).ok()?.components().next()? {
        Component::Prefix(x) => Some(x.as_os_str().to_ascii_lowercase()),
        _ => None,
    };
    drive(a).is_some_and(|d| Some(d) == drive(b))
}

/// Neither may contain the other: the copy would copy itself.
pub fn apart(root: &Path, chosen: &Path) -> bool {
    let Ok(chosen) = fs::canonicalize(chosen) else { return true };
    let Ok(root) = fs::canonicalize(root) else { return true };
    let to = home(&chosen);
    !to.starts_with(&root) && !root.starts_with(&to)
}

struct Copy {
    from: PathBuf,
    to: PathBuf,
    size: u64,
}

/// The files of a folder and of those inside it, the manifest last: a folder
/// copied halfway is not a meeting.
fn files(folder: &Path, to: &Path, out: &mut Vec<Copy>) -> io::Result<()> {
    let mut list: Vec<_> = fs::read_dir(folder)?.collect::<io::Result<_>>()?;
    list.sort_by_key(|e| (e.file_name() == MANIFEST, e.file_name()));
    for e in list {
        let (kind, name) = (e.file_type()?, e.file_name());
        let text = name.to_string_lossy();
        if kind.is_dir() {
            files(&e.path(), &to.join(&name), out)?;
        } else if kind.is_file() && text != LOCK && !text.ends_with(".tmp") && !text.ends_with(".part") {
            out.push(Copy { from: e.path(), to: to.join(&name), size: e.metadata()?.len() });
        }
    }
    Ok(())
}

/// Same size and same time (a FAT drive keeps even seconds only).
fn same(c: &Copy) -> bool {
    let (Ok(a), Ok(b)) = (fs::metadata(&c.from), fs::metadata(&c.to)) else { return false };
    let (Ok(x), Ok(y)) = (a.modified(), b.modified()) else { return false };
    let apart = x.duration_since(y).or_else(|_| y.duration_since(x)).unwrap_or(Duration::MAX);
    a.len() == b.len() && apart <= Duration::from_secs(2)
}

/// Beside, then under its name: a drive pulled out leaves the old copy whole.
/// Ok(false): stopped.
fn copy(c: &Copy, go: &mut dyn FnMut(u64) -> bool) -> io::Result<bool> {
    if let Some(p) = c.to.parent() {
        fs::create_dir_all(p)?;
    }
    let mut part = c.to.clone();
    part.as_mut_os_string().push(".part");
    let mut run = || -> io::Result<bool> {
        let (mut from, mut to) = (File::open(&c.from)?, File::create(&part)?);
        let mut buf = vec![0; 1 << 20];
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            if !go(n as u64) {
                return Ok(false);
            }
        }
        // refused by some drives: the file is only copied again next time
        let _ = from.metadata()?.modified().map(|t| to.set_modified(t));
        to.sync_all()?;
        drop(to);
        fs::rename(&part, &c.to)?;
        Ok(true)
    };
    let r = run();
    if !matches!(r, Ok(true)) {
        let _ = fs::remove_file(&part);
    }
    r
}

/// Copies everything of `list`; the number of files that failed.
fn copy_all(list: &[&Copy], there: &Path, done: &mut u64, total: u64, go: Go) -> Result<usize, Stop> {
    let mut failed = 0;
    for c in list {
        match copy(c, &mut |n| {
            *done += n;
            go(*done, total)
        }) {
            Ok(true) => {}
            Ok(false) => return Err(Stop::Cancelled),
            Err(e) if !there.is_dir() => return Err(gone(e)),
            Err(e) => {
                log::error!("{} not copied: {e}", c.from.display());
                failed += 1;
            }
        }
    }
    Ok(failed)
}

fn room(there: &Path, need: u64) -> Result<(), Stop> {
    match disk::free_bytes(there) {
        Some(free) if need > 0 && free < need + MARGIN => Err(Stop::Full(need + MARGIN)),
        _ => Ok(()),
    }
}

/// `settings`: files copied too, when they exist.
pub fn save(root: &Path, settings: &[PathBuf], chosen: &Path, go: Go) -> Result<Report, Stop> {
    fs::read_dir(chosen).map_err(gone)?;
    if !apart(root, chosen) {
        return Err(Stop::Inside);
    }
    let home = home(chosen);
    let mut r = Report::default();
    let mut meetings = Vec::new();
    let list = sessions(root);
    let folders = fs::read_dir(root).map_or(0, |d| d.flatten().filter(|e| e.path().is_dir()).count());
    r.others = folders.saturating_sub(list.len());
    for mut s in list {
        let mut all = Vec::new();
        if !s.is_free() {
            r.busy += 1;
        } else if let Err(e) = files(&s.folder, &home.join(MEETINGS).join(s.id()), &mut all) {
            log::error!("{} not read: {e}", s.id());
            r.failed += 1;
        } else {
            all.retain(|c| !same(c));
            meetings.push(all);
        }
    }
    let own: Vec<Copy> = settings
        .iter()
        .filter_map(|p| {
            let to = home.join(SETTINGS).join(p.file_name()?);
            Some(Copy { from: p.clone(), to, size: fs::metadata(p).ok()?.len() })
        })
        .filter(|c| !same(c))
        .collect();
    let total = meetings.iter().flatten().chain(&own).map(|c| c.size).sum();
    room(chosen, total)?;
    fs::create_dir_all(&home).map_err(gone)?;
    let mut done = 0;
    for m in &meetings {
        if !go(done, total) {
            return Err(Stop::Cancelled);
        }
        r.failed += copy_all(&m.iter().collect::<Vec<_>>(), &home, &mut done, total, go)?;
        *if m.is_empty() { &mut r.same } else { &mut r.copied } += 1;
    }
    r.failed += copy_all(&own.iter().collect::<Vec<_>>(), &home, &mut done, total, go)?;
    write_atomic(&home.join(INFO), &json!({"last": now_ts(), "failed": r.failed})).map_err(gone)?;
    Ok(r)
}

/// Brings back the meetings missing in `root`, and the `settings` files that
/// do not exist here.
pub fn restore(root: &Path, settings: &[PathBuf], chosen: &Path, go: Go) -> Result<Report, Stop> {
    fs::read_dir(chosen).map_err(gone)?;
    if !apart(root, chosen) {
        return Err(Stop::Inside);
    }
    let home = home(chosen);
    if !home.join(INFO).is_file() && !home.join(MEETINGS).is_dir() {
        return Err(Stop::Nothing);
    }
    let mut r = Report::default();
    let mut meetings = Vec::new();
    for s in sessions(&home.join(MEETINGS)) {
        let to = root.join(s.id());
        if to.exists() {
            r.same += 1;
            continue;
        }
        let mut all = Vec::new();
        match files(&s.folder, &to, &mut all) {
            Ok(()) => meetings.push((to, all)),
            Err(e) => {
                log::error!("{} not read: {e}", s.id());
                r.failed += 1;
            }
        }
    }
    let own: Vec<Copy> = settings
        .iter()
        .filter(|p| !p.exists())
        .filter_map(|p| {
            let from = home.join(SETTINGS).join(p.file_name()?);
            let size = fs::metadata(&from).ok()?.len();
            Some(Copy { from, to: p.clone(), size })
        })
        .collect();
    let total = meetings.iter().flat_map(|m| &m.1).chain(&own).map(|c| c.size).sum();
    room(root, total)?;
    fs::create_dir_all(root).map_err(gone)?;
    let mut done = 0;
    for (to, all) in &meetings {
        let one = if go(done, total) {
            copy_all(&all.iter().collect::<Vec<_>>(), &home, &mut done, total, go)
        } else {
            Err(Stop::Cancelled)
        };
        match one {
            Ok(0) => r.copied += 1,
            bad => {
                // half a meeting would never be completed: it exists. All of
                // it was made just now, and the backup still has it.
                let _ = fs::remove_dir_all(to);
                r.failed += bad?;
            }
        }
    }
    r.failed += copy_all(&own.iter().collect::<Vec<_>>(), &home, &mut done, total, go)?;
    Ok(r)
}
