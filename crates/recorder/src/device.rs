//! What the recorder needs from a sound device, and test devices.
//!
//! A [`Device`] is opened by the track's own thread (WASAPI wants that) and
//! may be opened again after it is lost. A [`Stream`] hands over whatever
//! audio arrived since the last call, already 16 kHz mono f32.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Result};

use crate::clock::Clock;

pub trait Device: Send {
    /// Name shown to the user (also used for the same-headset warning).
    fn name(&self) -> String;
    fn open(&mut self) -> Result<Box<dyn Stream>>;
}

pub trait Stream {
    /// Appends the samples available now (possibly none). An error means
    /// the device is gone: the stream is dropped and the device reopened.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<()>;
}

/// True if the output and the mic look like the same headset: recording
/// both then captures the other people twice (echo in "Moi").
pub fn same_headset(output: &str, mic: &str) -> bool {
    let norm = |s: &str| s.trim().to_lowercase();
    !output.trim().is_empty() && norm(output) == norm(mic)
}

// ------------------------------------------------------------- test devices

/// A device driven by the test: push samples, unplug, plug back.
#[derive(Clone, Default)]
pub struct Fake {
    state: Arc<Mutex<FakeState>>,
    name: String,
}

#[derive(Default)]
struct FakeState {
    unplugged: bool,
    pending: Vec<f32>,
    opened: u32,
}

impl Fake {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), ..Default::default() }
    }
    pub fn push(&self, samples: &[f32]) {
        self.state.lock().unwrap().pending.extend_from_slice(samples);
    }
    /// The open stream fails at its next read; opening fails until `plug`.
    pub fn unplug(&self) {
        self.state.lock().unwrap().unplugged = true;
    }
    pub fn plug(&self) {
        self.state.lock().unwrap().unplugged = false;
    }
    pub fn times_opened(&self) -> u32 {
        self.state.lock().unwrap().opened
    }
    pub fn pending(&self) -> usize {
        self.state.lock().unwrap().pending.len()
    }
}

impl Device for Fake {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn open(&mut self) -> Result<Box<dyn Stream>> {
        let mut st = self.state.lock().unwrap();
        if st.unplugged {
            bail!("device not found");
        }
        st.opened += 1;
        st.pending.clear(); // a new stream starts now
        Ok(Box::new(FakeStream(self.state.clone())))
    }
}

struct FakeStream(Arc<Mutex<FakeState>>);

impl Stream for FakeStream {
    fn read(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let mut st = self.0.lock().unwrap();
        if st.unplugged {
            bail!("device lost");
        }
        out.append(&mut st.pending);
        Ok(())
    }
}

/// A sine wave delivered in real time by `clock`, like a sound card would.
pub struct Tone {
    pub hz: f32,
    pub amp: f32,
    pub clock: Arc<dyn Clock>,
}

impl Device for Tone {
    fn name(&self) -> String {
        format!("Tone {} Hz", self.hz)
    }
    fn open(&mut self) -> Result<Box<dyn Stream>> {
        Ok(Box::new(ToneStream { hz: self.hz, amp: self.amp, clock: self.clock.clone(), start: None, sent: 0 }))
    }
}

struct ToneStream {
    hz: f32,
    amp: f32,
    clock: Arc<dyn Clock>,
    start: Option<Duration>,
    sent: u64,
}

impl Stream for ToneStream {
    fn read(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let now = self.clock.now();
        let start = *self.start.get_or_insert(now);
        let due = ((now - start).as_secs_f64() * crate::RATE as f64) as u64;
        let w = std::f32::consts::TAU * self.hz / crate::RATE as f32;
        out.extend((self.sent..due).map(|i| self.amp * (w * i as f32).sin()));
        self.sent = due;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_headset_ignores_case_and_spaces() {
        assert!(same_headset("Casque Jabra ", "casque jabra"));
        assert!(!same_headset("Haut-parleurs (Realtek)", "Microphone (Realtek)"));
        assert!(!same_headset("", ""));
    }
}
