//! Safe writes and timestamps.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

/// Replaces the file in one go: never a half-written JSON. Same layout as
/// Python's `json.dump(indent=2, ensure_ascii=False)`.
pub fn write_atomic<T: Serialize + ?Sized>(path: &Path, data: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(data).map_err(io::Error::other)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = Path::new(&tmp);
    {
        let mut f = File::create(tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    // an antivirus can briefly block the rename on Windows
    for attempt in 0..5 {
        match fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempt < 4 => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// Writes a new file, never overwriting: adds _2, _3… Returns the name used.
pub fn write_new(folder: &Path, name: &str, content: &str) -> io::Result<String> {
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let mut i = 1;
    loop {
        let nm = if i == 1 { name.to_string() } else { format!("{base}_{i}{ext}") };
        match OpenOptions::new().write(true).create_new(true).open(folder.join(&nm)) {
            Ok(mut f) => {
                f.write_all(content.as_bytes())?;
                return Ok(nm);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => i += 1,
            Err(e) => return Err(e),
        }
    }
}

/// `2026-12-14_09-30-00`, local time: the timestamp in session folder names.
pub fn now_ts() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}

/// Seconds since 1970, as Python's `time.time()`.
pub fn now_unix() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.json");
        write_atomic(&p, &serde_json::json!({"x": "é", "y": [1, 2]})).unwrap();
        write_atomic(&p, &serde_json::json!({"x": 2})).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "{\n  \"x\": 2\n}");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn non_ascii_is_written_as_is() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.json");
        write_atomic(&p, &serde_json::json!({"t": "réunion"})).unwrap();
        assert!(fs::read_to_string(&p).unwrap().contains("réunion"));
    }

    #[test]
    fn write_new_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(write_new(d.path(), "r.md", "1").unwrap(), "r.md");
        assert_eq!(write_new(d.path(), "r.md", "2").unwrap(), "r_2.md");
        assert_eq!(write_new(d.path(), "r.md", "3").unwrap(), "r_3.md");
        assert_eq!(fs::read_to_string(d.path().join("r.md")).unwrap(), "1");
    }

    #[test]
    fn timestamp_shape() {
        let t = now_ts();
        assert_eq!(t.len(), 19);
        assert_eq!(&t[10..11], "_");
    }
}
