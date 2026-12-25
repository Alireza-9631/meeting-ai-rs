//! Outside the window: our own files and pages in the user's programs, and
//! the icon of the shortcuts.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const ICON: &[u8] = include_bytes!("../icons/icon.ico");

/// Opens an `https://` address, or a file of the app's folder.
pub fn open(app_dir: &Path, target: &str) -> io::Result<()> {
    let what = if target.starts_with("https://") {
        target.into()
    } else {
        let f = app_dir.join(target);
        if !f.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        f.into_os_string()
    };
    let what: Vec<u16> = what.encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated string that outlives the call; the others may
    // be null.
    let r = unsafe {
        let null = std::ptr::null;
        ShellExecuteW(std::ptr::null_mut(), null(), what.as_ptr(), null(), null(), SW_SHOWNORMAL)
    };
    // above 32: opened
    if r as usize > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!("ShellExecute {}", r as usize)))
    }
}

/// Puts this version's icon in place of the installed one, whole or not at
/// all. True if it changed.
pub fn refresh_icon(ico: &Path) -> io::Result<bool> {
    if std::fs::read(ico)? == ICON {
        return Ok(false);
    }
    let tmp = ico.with_extension("ico.tmp");
    std::fs::write(&tmp, ICON)?;
    std::fs::rename(&tmp, ico)?;
    // SAFETY: no item is given; Windows reads the icons again.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_icon_is_replaced_once() {
        let d = tempfile::tempdir().unwrap();
        let ico = d.path().join("MeetingAI.ico");
        assert!(refresh_icon(&ico).is_err(), "nothing installed: nothing made");
        std::fs::write(&ico, b"old").unwrap();
        assert!(refresh_icon(&ico).unwrap());
        assert_eq!(std::fs::read(&ico).unwrap(), ICON);
        assert!(!refresh_icon(&ico).unwrap());
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "nothing left beside");
    }

    #[test]
    fn the_icon_has_every_size_and_a_missing_file_is_an_error() {
        assert_eq!(ICON[..6], [0, 0, 1, 0, 9, 0]);
        let sizes: Vec<u8> = (0..9).map(|i| ICON[6 + 16 * i]).collect();
        assert_eq!(sizes, [32, 16, 20, 24, 40, 48, 64, 128, 0]);
        assert!(open(tempfile::tempdir().unwrap().path(), "LICENSE.txt").is_err());
    }
}
