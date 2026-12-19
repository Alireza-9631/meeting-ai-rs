//! Disk space: refuse, warn or stop in time.

use std::path::Path;

pub const MB: u64 = 1_000_000;
/// Below this: do not start.
pub const REFUSE: u64 = 200 * MB;
/// Below this: finish the file before writes fail.
pub const STOP: u64 = 100 * MB;
pub const WARN: u64 = 500 * MB;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    Warn,
    Stop,
}

/// Free bytes, or None if the system does not answer. A folder that does not
/// exist yet gets the space of its nearest existing parent, where it will be
/// created: Windows already answers so, Linux would refuse.
pub fn free_bytes(path: &Path) -> Option<u64> {
    let place = path.ancestors().find(|p| p.exists()).unwrap_or(path);
    fs4::available_space(place).ok()
}

/// `mb_per_hour`: recording rate, to warn when less than 2 h remain.
pub fn verdict(free: Option<u64>, mb_per_hour: f64, running: bool) -> Verdict {
    let Some(free) = free else { return Verdict::Ok };
    if free < if running { STOP } else { REFUSE } {
        return Verdict::Stop;
    }
    let left_for_audio = free.saturating_sub(STOP) as f64;
    if free < WARN || (!running && left_for_audio < 2.0 * mb_per_hour * MB as f64) {
        return Verdict::Warn;
    }
    Verdict::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds() {
        assert_eq!(verdict(None, 0.0, false), Verdict::Ok);
        assert_eq!(verdict(Some(150 * MB), 0.0, false), Verdict::Stop);
        assert_eq!(verdict(Some(150 * MB), 0.0, true), Verdict::Warn);
        assert_eq!(verdict(Some(50 * MB), 0.0, true), Verdict::Stop);
        assert_eq!(verdict(Some(400 * MB), 0.0, false), Verdict::Warn);
        assert_eq!(verdict(Some(10_000 * MB), 0.0, false), Verdict::Ok);
        // 2 h at 6000 MB/h do not fit in 10 GB
        assert_eq!(verdict(Some(10_000 * MB), 6000.0, false), Verdict::Warn);
        assert_eq!(verdict(Some(10_000 * MB), 6000.0, true), Verdict::Ok);
    }

    #[test]
    fn free_space_is_reported() {
        assert!(free_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
        // not created yet: the space where it will be created
        let tmp = std::env::temp_dir();
        assert!(free_bytes(&tmp.join("no-such-folder-mai").join("x")).is_some_and(|b| b > 0));
    }
}
