//! File lock released by the OS even after a crash.
//!
//! Compatible with the Python app: there, Windows locks byte 0 with
//! `msvcrt.locking` and other systems use `flock`; here `File::try_lock`
//! uses `LockFileEx` over the whole file (which covers byte 0) and `flock`.
//! Either app sees the other's lock.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct FileLock {
    path: PathBuf,
    file: Option<File>,
}

impl FileLock {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), file: None }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn held(&self) -> bool {
        self.file.is_some()
    }

    /// True if the lock is ours (also if it already was).
    pub fn acquire(&mut self) -> bool {
        if self.file.is_some() {
            return true;
        }
        let Ok(f) = OpenOptions::new().create(true).append(true).read(true).open(&self.path) else {
            return false;
        };
        if f.try_lock().is_err() {
            return false;
        }
        self.file = Some(f);
        true
    }

    pub fn release(&mut self) {
        self.file = None; // closing the handle releases the lock
    }
}

/// The application's lock, or None if another instance is open.
pub fn single_instance(data_dir: &Path) -> Option<FileLock> {
    if std::fs::create_dir_all(data_dir).is_err() {
        // forbidden folder: never block the user for that
        return Some(FileLock::new(data_dir.join("app.lock")));
    }
    let mut l = FileLock::new(data_dir.join("app.lock"));
    l.acquire().then_some(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_holder_is_refused_until_release() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.lock");
        let (mut a, mut b) = (FileLock::new(&p), FileLock::new(&p));
        assert!(a.acquire());
        assert!(a.acquire(), "re-acquire by the owner");
        assert!(!b.acquire());
        a.release();
        assert!(b.acquire());
        drop(b);
        assert!(a.acquire(), "drop releases");
    }

    #[test]
    fn single_instance_once() {
        let d = tempfile::tempdir().unwrap();
        let first = single_instance(d.path());
        assert!(first.is_some());
        assert!(single_instance(d.path()).is_none());
        drop(first);
        assert!(single_instance(d.path()).is_some());
    }

    #[test]
    fn missing_folder_is_not_a_lock() {
        let d = tempfile::tempdir().unwrap();
        assert!(!FileLock::new(d.path().join("no/such/x.lock")).acquire());
    }
}
