//! The NVIDIA card's memory, as the driver sees it: what every program
//! holds, games included. Read from the driver's own library (NVML), so
//! nothing is loaded on the card for it.

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Bytes to load Whisper: 1.4 to 1.8 GB measured (decisions.md section 25).
pub const WHISPER_NEEDS: u64 = 2 << 30;
/// Bytes to load the summary model: 5.9 GB measured on a 25 min meeting.
pub const SUMMARY_NEEDS: u64 = 13 << 29;

/// Bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub free: u64,
    pub total: u64,
}

impl Memory {
    /// Other programs leave less than `need`: a model loaded now would share
    /// the card's memory with them and be several times slower. A card too
    /// small in itself is not that: closing programs would not help.
    pub fn taken(&self, need: u64) -> bool {
        self.free < need && self.total >= need
    }
    pub fn free_gb(&self) -> f64 {
        self.free as f64 / GB
    }
    pub fn total_gb(&self) -> f64 {
        self.total as f64 / GB
    }
}

/// None: no NVIDIA card or driver. With several cards, the largest one.
pub fn memory() -> Option<Memory> {
    #[cfg(windows)]
    return nvml::read().into_iter().max_by_key(|m| m.total);
    #[cfg(not(windows))]
    None
}

#[cfg(windows)]
mod nvml {
    use super::Memory;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

    type Void = unsafe extern "C" fn() -> i32;
    type Count = unsafe extern "C" fn(*mut u32) -> i32;
    type Handle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
    type Info = unsafe extern "C" fn(*mut c_void, *mut Raw) -> i32;

    /// nvmlMemory_t
    #[repr(C)]
    #[derive(Default)]
    struct Raw {
        total: u64,
        free: u64,
        used: u64,
    }

    /// The function `name` (ending with a zero byte) of the library.
    ///
    /// # Safety
    /// `T` must be the type of a pointer to that function.
    unsafe fn get<T: Copy>(lib: HMODULE, name: &[u8]) -> Option<T> {
        debug_assert!(name.ends_with(&[0]));
        let f = GetProcAddress(lib, name.as_ptr())?;
        Some(std::mem::transmute_copy(&f))
    }

    pub fn read() -> Vec<Memory> {
        // SAFETY: signatures from nvml.h; the library stays loaded
        unsafe { cards().unwrap_or_default() }
    }

    unsafe fn cards() -> Option<Vec<Memory>> {
        let name: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
        // the driver's copy only, never one lying next to the app
        let lib = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() {
            return None;
        }
        let init: Void = get(lib, b"nvmlInit_v2\0")?;
        let end: Void = get(lib, b"nvmlShutdown\0")?;
        let count: Count = get(lib, b"nvmlDeviceGetCount_v2\0")?;
        let handle: Handle = get(lib, b"nvmlDeviceGetHandleByIndex_v2\0")?;
        let info: Info = get(lib, b"nvmlDeviceGetMemoryInfo\0")?;
        if init() != 0 {
            return None;
        }
        let mut out = Vec::new();
        let mut n = 0;
        if count(&mut n) == 0 {
            for i in 0..n {
                let (mut h, mut m) = (std::ptr::null_mut(), Raw::default());
                if handle(i, &mut h) == 0 && info(h, &mut m) == 0 {
                    out.push(Memory { free: m.free, total: m.total });
                }
            }
        }
        end();
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_by_others_or_simply_small() {
        let m = |free: f64, total: f64| Memory { free: (free * GB) as u64, total: (total * GB) as u64 };
        assert!(m(3.4, 16.0).taken(SUMMARY_NEEDS), "a game on 16 GB");
        assert!(!m(14.0, 16.0).taken(SUMMARY_NEEDS));
        assert!(!m(7.0, 8.0).taken(SUMMARY_NEEDS), "the 8 GB laptop with Windows alone");
        assert!(!m(5.0, 6.0).taken(SUMMARY_NEEDS), "a small card, nothing to close");
        assert!(m(1.0, 6.0).taken(WHISPER_NEEDS) && !m(3.4, 16.0).taken(WHISPER_NEEDS));
        assert_eq!((m(3.4, 16.0).free_gb() * 10.0).round(), 34.0);
    }

    /// Whatever the PC: no crash, and figures that make sense.
    #[test]
    fn the_driver_answers_or_there_is_no_card() {
        if let Some(m) = memory() {
            assert!(m.free <= m.total && m.total > 1 << 28, "{m:?}");
        }
    }
}
