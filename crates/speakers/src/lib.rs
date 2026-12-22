//! The real models behind `transcribe::voices`: pyannote's segmentation
//! finds the changes of speaker, WeSpeaker's takes the fingerprint of a
//! voice, both through sherpa-onnx, on the processor and on this PC only.
//! `meetingai-voices` is the program the app starts for them.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use sherpa_onnx::{OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig, SpeakerEmbeddingExtractor};
use transcribe::voices::remote::{FINGERPRINT, SEGMENTATION};
use transcribe::voices::{join, Block, Group, Listen, Voices};
use transcribe::RATE;

/// The segmentation reads windows of 10 s, this part of one apart. Closer
/// ones cost as much more time and changed nothing (decisions.md section 27).
const STEP: f32 = 0.5;
/// Groups are made of voices closer than this: low, so that a group is one
/// person.
const SPLIT: f32 = 0.6;
/// Seconds of speech used for one fingerprint, the longest turns first.
const PRINT: f64 = 40.0;

pub struct Models {
    segmentation: PathBuf,
    fingerprint: PathBuf,
}

impl Models {
    /// None: the files are not there.
    pub fn in_dir(dir: &Path) -> Option<Self> {
        let m = Self { segmentation: dir.join(SEGMENTATION), fingerprint: dir.join(FINGERPRINT) };
        (m.segmentation.is_file() && m.fingerprint.is_file()).then_some(m)
    }
}

impl Voices for Models {
    fn open(&self) -> Result<Box<dyn Listen>> {
        let file = |p: &Path| p.to_str().map(str::to_string).ok_or_else(|| anyhow!("chemin illisible"));
        let mut c = OfflineSpeakerDiarizationConfig::default();
        c.segmentation.pyannote.model = Some(file(&self.segmentation)?);
        c.segmentation.pyannote.window_shift_ratio = STEP;
        c.embedding.model = Some(file(&self.fingerprint)?);
        c.clustering.threshold = SPLIT;
        let failed = || anyhow!("modèles de voix illisibles");
        let groups = OfflineSpeakerDiarization::create(&c).ok_or_else(failed)?;
        let prints = SpeakerEmbeddingExtractor::create(&c.embedding).ok_or_else(failed)?;
        Ok(Box::new(Ear { groups, prints }))
    }
}

struct Ear {
    groups: OfflineSpeakerDiarization,
    prints: SpeakerEmbeddingExtractor,
}

impl Ear {
    fn print(&self, speech: &[f32]) -> Result<Vec<f32>> {
        let s = self.prints.create_stream().ok_or_else(|| anyhow!("empreinte de voix impossible"))?;
        s.accept_waveform(RATE as i32, speech);
        s.input_finished();
        let print = if self.prints.is_ready(&s) { self.prints.compute(&s) } else { None };
        // too short for a fingerprint: like no one
        Ok(print.map_or_else(|| vec![0.0; self.prints.dim().max(0) as usize], join::unit))
    }
}

impl Listen for Ear {
    fn listen(&mut self, pcm: &[f32], _: &dyn Fn() -> bool) -> Result<Block> {
        let Some(r) = self.groups.process(pcm) else { return Ok(Block::default()) };
        let segs = r.sort_by_start_time();
        let mut ids: Vec<i32> = segs.iter().map(|s| s.speaker).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut b = Block::default();
        for (g, id) in ids.iter().enumerate() {
            let mut own: Vec<(f64, f64)> =
                segs.iter().filter(|s| s.speaker == *id).map(|s| (f64::from(s.start), f64::from(s.end))).collect();
            b.turns.extend(own.iter().map(|&(start, end)| (start, end, g)));
            let seconds = own.iter().map(|x| x.1 - x.0).sum::<f64>() as f32;
            own.sort_by(|a, b| (b.1 - b.0).total_cmp(&(a.1 - a.0)));
            let mut speech = Vec::new();
            for (start, end) in own {
                if speech.len() as f64 >= PRINT * RATE {
                    break;
                }
                let sample = |s: f64| ((s.max(0.0) * RATE) as usize).min(pcm.len());
                speech.extend_from_slice(&pcm[sample(start)..sample(end)]);
            }
            b.groups.push(Group { seconds, print: self.print(&speech)? });
        }
        b.turns.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(b)
    }
}
