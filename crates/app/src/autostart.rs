//! « Ouvrir avec Windows »: the user's `Run` key, only when they ask. The
//! launcher is started, not a version, so updates change nothing here.
//! Removed by the uninstaller.

use std::io;
use std::path::Path;

use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

const VERSION: &str = "Software\\Microsoft\\Windows\\CurrentVersion";
const NAME: &str = "MeetingAI-rs";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn check(r: u32) -> io::Result<()> {
    match r {
        0 => Ok(()),
        e => Err(io::Error::from_raw_os_error(e as i32)),
    }
}

/// Writes a text value of the current user's registry.
pub fn set_text(key: &str, value: &str, data: &str) -> io::Result<()> {
    let (key, value, data) = (wide(key), wide(value), wide(data));
    // SAFETY: NUL-terminated strings that outlive the call, and the size in
    // bytes of the data.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    })
}

/// The first bytes of a value, if it is there with this type.
fn get(key: &str, value: &str, kind: u32) -> Option<Vec<u8>> {
    let (key, value) = (wide(key), wide(value));
    let mut buf = vec![0u8; 4096];
    let mut len = buf.len() as u32;
    // SAFETY: NUL-terminated strings, and a buffer of the length given.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            kind,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (r == 0).then(|| {
        buf.truncate(len as usize);
        buf
    })
}

fn delete(key: &str, value: &str) -> io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: NUL-terminated strings that outlive the call.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        r => check(r),
    }
}

fn run(base: &str) -> String {
    format!("{base}\\Run")
}

/// Where Windows notes what the user turned off in the Task Manager.
fn approved(base: &str) -> String {
    format!("{base}\\Explorer\\StartupApproved\\Run")
}

fn is_on(base: &str) -> bool {
    // an odd first byte: turned off there
    let off = get(&approved(base), NAME, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|x| x & 1 == 1));
    !off && get(&run(base), NAME, RRF_RT_REG_SZ).is_some()
}

fn turn(base: &str, launcher: &Path, on: bool) -> io::Result<()> {
    delete(&approved(base), NAME)?;
    if on {
        // silent: no message box at each start of Windows
        set_text(&run(base), NAME, &format!("\"{}\" --silent", launcher.display()))
    } else {
        delete(&run(base), NAME)
    }
}

pub fn on() -> bool {
    is_on(VERSION)
}

pub fn set(launcher: &Path, on: bool) -> io::Result<()> {
    turn(VERSION, launcher, on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{RegDeleteTreeW, REG_BINARY};

    #[test]
    fn turned_on_and_off_also_from_the_task_manager() {
        // never the real key
        let base = format!("Software\\MeetingAI-rs-test-{}", std::process::id());
        let exe = Path::new("C:\\Mes programmes\\MeetingAI.exe");
        assert!(!is_on(&base));
        turn(&base, exe, false).unwrap();
        turn(&base, exe, true).unwrap();
        assert!(is_on(&base));
        let text = get(&run(&base), NAME, RRF_RT_REG_SZ).unwrap();
        let text: Vec<u16> = text.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16_lossy(&text), "\"C:\\Mes programmes\\MeetingAI.exe\" --silent\0");
        // turned off in the Task Manager: the page must show it
        let (key, value, data) = (wide(&approved(&base)), wide(NAME), [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // SAFETY: as in `set_text`.
        check(unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_BINARY, data.as_ptr().cast(), 12)
        })
        .unwrap();
        assert!(!is_on(&base));
        turn(&base, exe, true).unwrap();
        assert!(is_on(&base), "asked again here");
        turn(&base, exe, false).unwrap();
        assert!(!is_on(&base));
        // SAFETY: a key made by this test.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&base).as_ptr()) };
    }
}
