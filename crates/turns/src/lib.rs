//! NVIDIA's Nemotron 3 Diarization finds who speaks when in a block of
//! sound, two people at once included. Its library cannot be linked with the
//! one of the fingerprints (another C runtime), hence a program of its own,
//! `meetingai-turns`, started by `meetingai-voices` (decisions.md section 51).

use std::path::Path;

use anyhow::Result;
use transcribe_cpp::{Backend, DiarizeOptions, DiarizeSession, DiarizeSessionOptions, Model, ModelOptions};

pub struct Nemotron(DiarizeSession);

impl Nemotron {
    pub fn load(model: &Path) -> Result<Self> {
        transcribe_cpp::init_backends_default()?;
        let m = Model::load_with(model, &ModelOptions { backend: Backend::Cpu, ..Default::default() })?;
        // one thread: the app listens to several blocks at once, each in
        // programs of its own
        Ok(Self(m.diarize_session_with(&DiarizeSessionOptions { n_threads: 1 })?))
    }

    /// (start, end, who) in seconds: each person's turns together, in order.
    pub fn turns(&mut self, pcm: &[f32]) -> Result<Vec<(f64, f64, i32)>> {
        let r = self.0.run(pcm, &DiarizeOptions::default())?;
        Ok(r.iter().map(|s| (s.t0_ms as f64 / 1e3, s.t1_ms as f64 / 1e3, s.speaker_id)).collect())
    }
}
