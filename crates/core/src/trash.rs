//! The Windows Recycle Bin: what the app deletes can be taken back.

use std::io;
use std::path::PathBuf;

/// Moves files or folders to the Recycle Bin, all or an error. Where there
/// is none (a network drive), Windows asks the user before it destroys them.
#[cfg(windows)]
pub fn recycle(paths: &[PathBuf]) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE,
        SHFILEOPSTRUCTW,
    };
    if paths.is_empty() {
        return Ok(());
    }
    let mut from: Vec<u16> = Vec::new();
    for p in paths {
        // a relative path, or a wildcard, could mean something else
        if !p.is_absolute() || p.to_string_lossy().contains(['*', '?']) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, p.display().to_string()));
        }
        // Windows wants its own separators here
        from.extend(p.as_os_str().encode_wide().map(|c| if c == u16::from(b'/') { u16::from(b'\\') } else { c }));
        from.push(0);
    }
    from.push(0);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: flags as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // SAFETY: `from` is a double-null-terminated list that outlives the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.fAnyOperationsAborted != 0 {
        return Err(io::Error::other(format!("Recycle Bin: code {code:#x}, stopped {}", op.fAnyOperationsAborted)));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn recycle(_: &[PathBuf]) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn an_unclear_path_is_refused() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "x").unwrap();
        for bad in [PathBuf::from("a.txt"), d.path().join("*.txt"), d.path().join("a.tx?")] {
            assert_eq!(recycle(&[bad]).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        assert!(recycle(&[d.path().join("missing")]).is_err());
        assert!(d.path().join("a.txt").exists());
        assert!(recycle(&[]).is_ok());
    }

    /// Puts a folder in the real Recycle Bin: run by hand.
    #[test]
    #[ignore]
    fn a_folder_goes_to_the_recycle_bin() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("meetingai essai corbeille é");
        std::fs::create_dir(&f).unwrap();
        std::fs::write(f.join("a.txt"), "x").unwrap();
        recycle(std::slice::from_ref(&f)).unwrap();
        assert!(!f.exists());
    }
}
