//! Keeps the PC from sleeping during a recording.

/// Held by one thread; Windows ties the request to the thread that made it,
/// so create and drop it on the same thread.
pub struct KeepAwake {
    pub granted: bool,
}

impl KeepAwake {
    pub fn new() -> Self {
        Self { granted: set(true) }
    }
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if self.granted {
            set(false);
        }
    }
}

#[cfg(windows)]
fn set(on: bool) -> bool {
    use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    let flags = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: plain Win32 call with constant flags
    unsafe { SetThreadExecutionState(flags) != 0 }
}

#[cfg(not(windows))]
fn set(_on: bool) -> bool {
    false
}
