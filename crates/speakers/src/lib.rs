//! The real models behind `transcribe::voices`, on the processor and on this
//! PC only. NVIDIA's Nemotron 3 Diarization finds who speaks when, in the
//! program `meetingai-turns`; WeSpeaker's takes the fingerprint of a voice
//! (sherpa-onnx). Without Nemotron, pyannote's segmentation finds the
//! changes of speaker (sherpa-onnx): less good when replies are quick
//! (decisions.md sections 50 and 51). `meetingai-voices` is the program the
//! app starts for them.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use serde_json::json;
use sherpa_onnx::{OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig, SpeakerEmbeddingExtractor};
use transcribe::voices::remote::{Link, FINGERPRINT, NEMOTRON, SEGMENTATION, TURNS};
use transcribe::voices::{join, Block, Group, Listen, Voices};
use transcribe::{Cancelled, RATE};

/// The segmentation reads windows of 10 s, this part of one apart. Closer
/// ones cost as much more time and changed nothing (decisions.md section 27).
const STEP: f32 = 0.5;
/// sherpa-onnx puts voices closer than this together. It only decides where
/// a turn ends: its groups mix people who sound a little alike, so each turn
/// has its own fingerprint (decisions.md section 28).
const SPLIT: f32 = 0.5;

pub struct Models {
    segmentation: PathBuf,
    fingerprint: PathBuf,
    /// The program and its model.
    nemotron: Option<(PathBuf, PathBuf)>,
}

impl Models {
    /// None: the files are not there. Nemotron is used when it is there and
    /// its program is next to this one.
    pub fn in_dir(dir: &Path) -> Option<Self> {
        // (an example is one folder deeper)
        let me = std::env::current_exe().unwrap_or_default();
        let program = me.ancestors().skip(1).take(2).map(|d| d.join(TURNS)).find(|p| p.is_file());
        let nemotron = program.map(|p| (p, dir.join(NEMOTRON))).filter(|n| n.1.is_file());
        let m = Self { segmentation: dir.join(SEGMENTATION), fingerprint: dir.join(FINGERPRINT), nemotron };
        (m.segmentation.is_file() && m.fingerprint.is_file()).then_some(m)
    }

    /// Another program and model than those.
    pub fn with_nemotron(self, nemotron: Option<(PathBuf, PathBuf)>) -> Self {
        Self { nemotron, ..self }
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
        Ok(Box::new(Ear { groups, prints, nemotron: Nemotron::start(self.nemotron.as_ref()) }))
    }
}

/// For the app's log, on the program's output.
fn warn(why: &str) {
    println!("{}", json!({"warn": format!("without Nemotron: {why}")}));
}

struct Ear {
    groups: OfflineSpeakerDiarization,
    prints: SpeakerEmbeddingExtractor,
    nemotron: Nemotron,
}

/// Who speaks: start, end, number.
type Turn = (f64, f64, i32);

/// The program `meetingai-turns`. None: not there, or it failed.
struct Nemotron(Option<Link>);

impl Nemotron {
    fn start(program: Option<&(PathBuf, PathBuf)>) -> Self {
        let link = program
            .ok_or_else(|| anyhow!("not there"))
            .and_then(|(program, model)| Link::start(program, std::slice::from_ref(model)));
        Self(link.map_err(|e| warn(&format!("{e:#}"))).ok())
    }

    /// Who speaks when. None: it cannot tell, now nor later. An error: stopped.
    fn turns(&mut self, pcm: &[f32], stop: &dyn Fn() -> bool) -> Result<Option<Vec<Turn>>> {
        let Some(link) = &mut self.0 else { return Ok(None) };
        let turns = link.ask(pcm, stop).and_then(|mut v| Ok(serde_json::from_value(v["turns"].take())?));
        match turns {
            Err(e) if !e.is::<Cancelled>() => {
                warn(&format!("{e:#}"));
                self.0 = None;
                Ok(None)
            }
            r => r.map(Some),
        }
    }
}

impl Ear {
    fn print(&self, speech: &[f32]) -> Result<Vec<f32>> {
        let s = self.prints.create_stream().ok_or_else(|| anyhow!("empreinte de voix impossible"))?;
        s.accept_waveform(RATE as i32, speech);
        s.input_finished();
        let print = if self.prints.is_ready(&s) { self.prints.compute(&s) } else { None };
        Ok(or_no_one(print, self.prints.dim().max(0) as usize))
    }
}

impl Listen for Ear {
    fn listen(&mut self, pcm: &[f32], stop: &dyn Fn() -> bool) -> Result<Block> {
        let mut b = Block::default();
        if let Some(turns) = self.nemotron.turns(pcm, stop)? {
            // each person's turns together: one too short for a fingerprint
            // goes with the one before, the same person's
            for (i, t) in turns.iter().enumerate() {
                let speech = alone(pcm, t, &turns);
                let seconds = (speech.len() as f64 / RATE) as f32;
                b.groups.push(Group { seconds, print: self.print(&speech)? });
                b.turns.push((t.0, t.1, i));
            }
            return Ok(b);
        }
        let Some(r) = self.groups.process(pcm) else { return Ok(b) };
        for (i, s) in r.sort_by_start_time().iter().enumerate() {
            let sample = |s: f32| ((s.max(0.0) * RATE as f32) as usize).min(pcm.len());
            let print = self.print(&pcm[sample(s.start)..sample(s.end)])?;
            b.groups.push(Group { seconds: s.end - s.start, print });
            b.turns.push((f64::from(s.start), f64::from(s.end), i));
        }
        Ok(b)
    }
}

/// The fingerprint, of length 1. Too little sound gives none, or (under
/// 0.1 s) numbers that are not: zeros then, like no one.
fn or_no_one(print: Option<Vec<f32>>, size: usize) -> Vec<f32> {
    print.map(join::unit).filter(|p| p.iter().all(|x| x.is_finite())).unwrap_or_else(|| vec![0.0; size])
}

/// The sound of a turn (start, end, who) without the moments where someone
/// else speaks too: a fingerprint of two voices is like no one's.
fn alone(pcm: &[f32], turn: &Turn, all: &[Turn]) -> Vec<f32> {
    let sample = |s: f64| ((s.max(0.0) * RATE) as usize).min(pcm.len());
    let mut others: Vec<(usize, usize)> =
        all.iter().filter(|o| o.2 != turn.2).map(|o| (sample(o.0), sample(o.1))).collect();
    others.sort_unstable();
    let (mut at, end) = (sample(turn.0), sample(turn.1));
    let mut out = Vec::new();
    for (a, b) in others {
        if a > at {
            out.extend_from_slice(&pcm[at..a.min(end).max(at)]);
        }
        at = at.max(b);
    }
    out.extend_from_slice(&pcm[at.min(end)..end]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_that_is_not_one_is_no_ones() {
        assert_eq!(or_no_one(Some(vec![3.0, 4.0]), 2), [0.6, 0.8]);
        for p in [None, Some(vec![f32::NAN, 1.0]), Some(vec![1.0, f32::INFINITY])] {
            assert_eq!(or_no_one(p, 2), [0.0, 0.0]);
        }
    }

    #[test]
    fn a_fingerprint_is_taken_where_no_one_else_speaks() {
        // quarters of a second, each with its number
        let pcm: Vec<f32> = (0..40).flat_map(|i| vec![i as f32; 4000]).collect();
        let kept = |t: Turn, all: &[Turn]| -> Vec<usize> {
            let a = alone(&pcm, &t, all);
            assert_eq!(a.len() % 4000, 0);
            a.chunks(4000).map(|c| c[0] as usize).collect()
        };
        let me = (1.0, 3.0, 1);
        let all = [4, 5, 6, 7, 8, 9, 10, 11];
        assert_eq!(kept(me, &[me]), all);
        // before, after, and the same person: nothing is cut
        assert_eq!(kept(me, &[me, (0.0, 1.0, 2), (3.0, 4.0, 2), (1.5, 2.0, 1)]), all);
        // at both ends, then one inside another, out of order
        assert_eq!(kept(me, &[(2.0, 4.0, 3), me, (0.5, 1.25, 2)]), [5, 6, 7]);
        assert_eq!(kept(me, &[me, (2.25, 2.5, 3), (1.5, 2.75, 2)]), [4, 5, 11]);
        assert_eq!(kept(me, &[me, (0.0, 9.0, 2), (1.5, 2.0, 3)]).len(), 0);
        // a turn that ends after the sound
        assert_eq!(kept((9.0, 12.0, 1), &[(8.0, 9.5, 2)]), [38, 39]);
    }

    /// This test program started again as `meetingai-turns`.
    fn program(how: &str) -> Nemotron {
        let args = ["--exact", "tests::plays_the_program", "--nocapture", "--include-ignored", "--skip", how];
        Nemotron(Some(Link::start(&std::env::current_exe().unwrap(), &args.map(Into::into)).unwrap()))
    }

    /// Not a test: see [`program`]. One turn as long as the block.
    #[test]
    #[ignore]
    fn plays_the_program() {
        let how = std::env::args().next_back().unwrap();
        println!();
        let mut left = if how == "stops-later" { 1 } else { 9 };
        transcribe::voices::remote::answer(std::io::stdin().lock(), std::io::stdout(), &mut |pcm| {
            if how == "stops" || left == 0 {
                std::process::exit(3);
            }
            left -= 1;
            match how.as_str() {
                "fails" => Err(anyhow!("broken model")),
                "raves" => Ok(json!({"turns": [["a", 1]]})),
                "sleeps" => {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    Ok(json!({"turns": []}))
                }
                _ => Ok(json!({"turns": [[0.0, pcm.len() as f64 / RATE, 7]]})),
            }
        })
        .unwrap();
    }

    #[test]
    fn nemotron_is_asked_until_it_fails() {
        let pcm = [0.0; 1600];
        let go = |n: &mut Nemotron| n.turns(&pcm, &|| false).unwrap();
        let one = Some(vec![(0.0, 0.1, 7)]);
        let mut n = program("works");
        assert_eq!((go(&mut n), go(&mut n)), (one.clone(), one.clone()));
        let mut n = program("stops-later");
        assert_eq!((go(&mut n), go(&mut n), go(&mut n)), (one, None, None));
        for how in ["fails", "stops", "raves"] {
            let mut n = program(how);
            assert_eq!(go(&mut n), None, "{how}");
            assert!(n.0.is_none(), "{how}: not asked again");
        }
        // no program, or one that does not start
        let nowhere = ("nowhere/meetingai-turns".into(), "m".into());
        for p in [None, Some(&nowhere)] {
            assert_eq!(go(&mut Nemotron::start(p)), None);
        }
    }

    #[test]
    fn a_cancel_is_not_a_failure() {
        let t = std::time::Instant::now();
        let stop = || t.elapsed() > std::time::Duration::from_millis(500);
        let e = program("sleeps").turns(&[0.0; 1600], &stop).unwrap_err();
        assert!(e.is::<Cancelled>(), "{e:#}");
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
    }
}
