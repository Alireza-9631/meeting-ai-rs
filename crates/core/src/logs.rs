//! Technical log: `app.log`, rotated at 1 MB, 3 old files kept.
//! Never the content of meetings (no transcript or minutes text).
//! Panics are logged too, with their place in the code.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

pub const MAX_BYTES: u64 = 1_000_000;
pub const KEEP: usize = 3;

struct FileLog {
    path: PathBuf,
    file: Mutex<Option<File>>,
}

impl FileLog {
    fn rotate(&self, slot: &mut Option<File>) {
        *slot = None;
        for i in (1..KEEP).rev() {
            let _ = fs::rename(numbered(&self.path, i), numbered(&self.path, i + 1));
        }
        let _ = fs::rename(&self.path, numbered(&self.path, 1));
    }
}

fn numbered(p: &Path, i: usize) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(format!(".{i}"));
    s.into()
}

impl Log for FileLog {
    fn enabled(&self, m: &Metadata) -> bool {
        m.level() <= Level::Info
    }

    fn log(&self, r: &Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!(
            "{} {} {} {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            r.level(),
            std::thread::current().name().unwrap_or("?"),
            r.args()
        );
        let Ok(mut slot) = self.file.lock() else { return };
        if fs::metadata(&self.path).is_ok_and(|m| m.len() + line.len() as u64 > MAX_BYTES) {
            self.rotate(&mut slot);
        }
        if slot.is_none() {
            *slot = OpenOptions::new().create(true).append(true).open(&self.path).ok();
        }
        if let Some(f) = slot.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Ok(mut slot) = self.file.lock() {
            if let Some(f) = slot.as_mut() {
                let _ = f.flush();
            }
        }
    }
}

/// Starts the log in `folder` and logs panics. Returns the log file path.
/// Call once; later calls only return the path.
pub fn setup(folder: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let path = folder.join("app.log");
    let logger = FileLog { path: path.clone(), file: Mutex::new(None) };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(LevelFilter::Info);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log::error!("panic: {info}");
            log::logger().flush();
            previous(info);
        }));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_keeps_three() {
        let d = tempfile::tempdir().unwrap();
        let l = FileLog { path: d.path().join("app.log"), file: Mutex::new(None) };
        let big = "x".repeat(100_000);
        for _ in 0..60 {
            l.log(&Record::builder().level(Level::Info).args(format_args!("{big}")).build());
        }
        l.log(&Record::builder().level(Level::Debug).args(format_args!("hidden")).build());
        let mut names: Vec<_> =
            fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["app.log", "app.log.1", "app.log.2", "app.log.3"]);
        for n in &names {
            assert!(fs::metadata(d.path().join(n)).unwrap().len() <= MAX_BYTES);
        }
        assert!(!fs::read_to_string(d.path().join("app.log")).unwrap().contains("hidden"));
    }
}
