//! MeetingAI.exe, at the top of the installation: picks the version, tries
//! a new one and goes back to the previous one if it does not start
//! (`update::launch`). Deliberately tiny, and never replaced by an update.
//!
//! `MeetingAI.exe --after <pid>`: the app asked for a restart; wait until
//! it has closed. `--silent`: no message box.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use update::launch::{Child, Launcher, Os};

struct Proc(std::process::Child);

impl Child for Proc {
    fn exited(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

struct System {
    root: PathBuf,
}

impl Os for System {
    fn app_open(&self) -> bool {
        sys::mutex_exists(update::APP_MUTEX)
    }

    fn start(&self, dir: &Path) -> io::Result<Box<dyn Child>> {
        // the NVIDIA libraries come with the installer, outside the versions
        let mut path = vec![self.root.join("components").join("cuda")];
        path.extend(
            std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default(),
        );
        let child = Command::new(dir.join(update::APP_EXE))
            .current_dir(dir)
            .env("PATH", std::env::join_paths(path).map_err(io::Error::other)?)
            .spawn()?;
        Ok(Box::new(Proc(child)))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, pid] = args.as_slice() {
        if flag == "--after" {
            if let Ok(pid) = pid.parse() {
                sys::wait_for(pid, 30_000);
            }
        }
    }
    let silent = args.iter().any(|a| a == "--silent");
    let Some(_once) = sys::only_one(update::LAUNCHER_MUTEX) else { return };
    let root = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    if !sys::has_nvidia() {
        if !silent {
            sys::error(sys::tr(
                "Meeting AI a besoin d'une carte NVIDIA et de son pilote (version 580 ou plus récente).\n\
                 Installez le pilote depuis le site de NVIDIA, puis relancez Meeting AI.",
                "Meeting AI needs an NVIDIA card and its driver (version 580 or later).\n\
                 Install the driver from NVIDIA's website, then start Meeting AI again.",
            ));
        }
        std::process::exit(1);
    }
    let os = System { root: root.clone() };
    if Launcher::new(&root, &os).run().is_none() {
        if !silent {
            sys::error(sys::tr(
                "Meeting AI est incomplet. Réinstallez l'application ; vos réunions sont conservées.",
                "Meeting AI is incomplete. Install it again; your meetings are kept.",
            ));
        }
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod sys {
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, OpenMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub struct Held(HANDLE);

    impl Drop for Held {
        fn drop(&mut self) {
            // SAFETY: a handle we created and still own.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The named mutex, or None if another process holds it.
    pub fn only_one(name: &str) -> Option<Held> {
        let n = wide(name);
        // SAFETY: n is a NUL-terminated UTF-16 string that outlives the call.
        let h = unsafe { CreateMutexW(std::ptr::null(), 1, n.as_ptr()) };
        // SAFETY: no other call in between.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if h.is_null() {
            return None;
        }
        let held = Held(h);
        (!existed).then_some(held)
    }

    pub fn mutex_exists(name: &str) -> bool {
        let n = wide(name);
        // SAFETY: n is a NUL-terminated UTF-16 string that outlives the call.
        let h = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, n.as_ptr()) };
        if h.is_null() {
            return false;
        }
        drop(Held(h));
        true
    }

    pub fn wait_for(pid: u32, ms: u32) {
        // SAFETY: plain calls; the handle is closed by Held.
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                let held = Held(h);
                WaitForSingleObject(held.0, ms);
            }
        }
    }

    /// The language of Windows: the launcher does not read the settings.
    pub fn tr<'a>(fr: &'a str, en: &'a str) -> &'a str {
        // SAFETY: no argument, a plain number back; the low 10 bits are the
        // language (0x0c: French).
        let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        if id & 0x3ff == 0x0c {
            fr
        } else {
            en
        }
    }

    /// The NVIDIA driver installs nvcuda.dll in System32.
    pub fn has_nvidia() -> bool {
        let win = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        win.join("System32").join("nvcuda.dll").is_file()
    }

    pub fn error(text: &str) {
        let (t, c) = (wide(text), wide("Meeting AI"));
        // SAFETY: both strings are NUL-terminated and outlive the call.
        unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONERROR) };
    }
}

/// Elsewhere (development only): no mutexes, no GPU check.
#[cfg(not(windows))]
mod sys {
    pub struct Held;

    pub fn only_one(_: &str) -> Option<Held> {
        Some(Held)
    }

    pub fn mutex_exists(_: &str) -> bool {
        false
    }

    pub fn wait_for(_: u32, _: u32) {}

    pub fn has_nvidia() -> bool {
        true
    }

    pub fn tr<'a>(fr: &'a str, _: &'a str) -> &'a str {
        fr
    }

    pub fn error(text: &str) {
        eprintln!("{text}");
    }
}
