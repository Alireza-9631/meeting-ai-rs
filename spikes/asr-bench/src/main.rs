//! M0 spike: transcribe a real meeting with whisper.cpp and time every step.
//!
//! Reads the same files as the Python app (one session folder, or one or two
//! audio files), merges "Moi" and "Autres" by time, and writes:
//!   <out>.txt   the transcript in the Python app's format, to compare
//!   <out>.json  timings and settings
//!
//! Example (Windows, NVIDIA):
//!   asr-bench --model models\ggml-small.bin --session "%USERPROFILE%\MeetingAI\meeting_2026-12-04_14-30-00" --out results\asr-small-gpu

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::Parser;
use serde::Serialize;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadContext, WhisperVadContextParams,
    WhisperVadParams,
};

#[derive(Parser)]
#[command(about = "Whisper (whisper.cpp) benchmark on real meeting audio")]
struct Args {
    /// GGML Whisper model, e.g. ggml-small.bin or ggml-large-v3-turbo.bin
    #[arg(long)]
    model: PathBuf,
    /// Session folder of the Python app (uses *_speaker.* and *_mic.*)
    #[arg(long)]
    session: Option<PathBuf>,
    /// "Autres" track (system sound), when not using --session
    #[arg(long)]
    others: Option<PathBuf>,
    /// "Moi" track (microphone), when not using --session
    #[arg(long)]
    me: Option<PathBuf>,
    /// Spoken language ("auto" to detect)
    #[arg(long, default_value = "fr")]
    language: String,
    /// Beam size (the Python app uses 2)
    #[arg(long, default_value_t = 2)]
    beam: i32,
    /// CPU threads (default: all cores)
    #[arg(long)]
    threads: Option<i32>,
    /// Run on the CPU even when built with CUDA
    #[arg(long)]
    cpu: bool,
    /// Silero VAD model for whisper.cpp (ggml-silero-*.bin): skips silences
    #[arg(long)]
    vad_model: Option<PathBuf>,
    /// With VAD: a pause longer than this starts a new line (Python app: 1.5)
    #[arg(long, default_value_t = 1.5)]
    gap: f64,
    /// Output path without extension
    #[arg(long, default_value = "results/asr")]
    out: PathBuf,
}

#[derive(Serialize, Clone)]
struct Segment {
    start: f64,
    end: f64,
    speaker: String,
    text: String,
}

#[derive(Serialize)]
struct Track {
    speaker: String,
    file: String,
    audio_seconds: f64,
    decode_seconds: f64,
    vad_seconds: f64,
    transcribe_seconds: f64,
    realtime_factor: f64,
    segments: usize,
}

#[derive(Serialize)]
struct Report {
    engine: &'static str,
    gpu_build: bool,
    gpu_used: bool,
    model: String,
    language: String,
    beam: i32,
    threads: i32,
    vad: bool,
    load_seconds: f64,
    total_seconds: f64,
    audio_seconds: f64,
    realtime_factor: f64,
    tracks: Vec<Track>,
}

fn main() -> Result<()> {
    let a = Args::parse();
    let inputs = inputs(&a)?;
    whisper_rs::install_logging_hooks(); // whisper.cpp logs go through `log`, not stderr spam

    let threads = a.threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get() as i32));
    let gpu_build = cfg!(feature = "cuda");
    let use_gpu = gpu_build && !a.cpu;

    let t0 = Instant::now();
    let cp = WhisperContextParameters { use_gpu, flash_attn: use_gpu, ..Default::default() };
    let ctx = WhisperContext::new_with_params(path_str(&a.model)?, cp)
        .with_context(|| format!("load model {}", a.model.display()))?;
    let load_seconds = t0.elapsed().as_secs_f64();
    eprintln!("model loaded in {load_seconds:.1}s (gpu: {use_gpu})");

    let params = || {
        let mut p = FullParams::new(SamplingStrategy::BeamSearch { beam_size: a.beam, patience: -1.0 });
        p.set_n_threads(threads);
        p.set_language(Some(a.language.as_str()));
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        // anti-hallucination settings close to the Python app's
        p.set_temperature(0.0);
        p.set_no_speech_thold(0.6);
        p.set_logprob_thold(-1.0);
        p.set_entropy_thold(2.4);
        p.set_no_context(true); // condition_previous = False
        p.set_suppress_blank(true);
        p
    };

    let mut all = Vec::new();
    let mut tracks = Vec::new();
    for (speaker, file) in &inputs {
        let t = Instant::now();
        let pcm = audio::decode_16k_mono(file)?;
        let decode_seconds = t.elapsed().as_secs_f64();
        let audio_seconds = pcm.len() as f64 / RATE;
        eprintln!("{speaker}: {:.0}s of audio decoded in {decode_seconds:.1}s", audio_seconds);

        // With VAD, each utterance (speech without a pause longer than --gap)
        // is transcribed on its own: every line gets an exact start time, and
        // the long silences where Whisper invents text are never seen.
        // (whisper-rs's `full()` skips whisper.cpp's own VAD, so it is done here.)
        let t = Instant::now();
        let parts = match &a.vad_model {
            Some(vad) => group(&speech_parts(vad, &pcm)?, a.gap, MAX_UTTERANCE),
            None => vec![(0.0, audio_seconds)],
        };
        let vad_seconds = t.elapsed().as_secs_f64();
        if a.vad_model.is_some() {
            let kept: f64 = parts.iter().map(|p| p.1 - p.0).sum();
            eprintln!("{speaker}: VAD kept {kept:.0}s of speech in {} utterances ({vad_seconds:.1}s)", parts.len());
        }

        let t = Instant::now();
        let mut state = ctx.create_state()?;
        let before = all.len();
        for &(start, end) in &parts {
            let (i, j) = ((start * RATE) as usize, ((end * RATE) as usize).min(pcm.len()));
            if j <= i {
                continue;
            }
            state.full(params(), &pcm[i..j])?;
            for seg in state.as_iter() {
                let text = seg.to_str_lossy()?.trim().to_string();
                if text.is_empty() {
                    continue;
                }
                // whisper.cpp times are in hundredths of a second
                all.push(Segment {
                    start: start + seg.start_timestamp() as f64 / 100.0,
                    end: (start + seg.end_timestamp() as f64 / 100.0).min(end),
                    speaker: speaker.clone(),
                    text,
                });
            }
        }
        let transcribe_seconds = t.elapsed().as_secs_f64();
        let n = all.len() - before;
        eprintln!(
            "{speaker}: {n} lines in {transcribe_seconds:.1}s ({:.2}× real time)",
            audio_seconds / transcribe_seconds.max(1e-9)
        );
        tracks.push(Track {
            speaker: speaker.clone(),
            file: file.display().to_string(),
            audio_seconds,
            decode_seconds,
            vad_seconds,
            transcribe_seconds,
            realtime_factor: audio_seconds / transcribe_seconds.max(1e-9),
            segments: n,
        });
    }
    all.sort_by(|x, y| x.start.total_cmp(&y.start));

    let total_seconds = t0.elapsed().as_secs_f64();
    let audio_seconds = tracks.iter().map(|t| t.audio_seconds).fold(0.0, f64::max);
    let report = Report {
        engine: "whisper.cpp (whisper-rs 0.16)",
        gpu_build,
        gpu_used: use_gpu,
        model: a.model.display().to_string(),
        language: a.language.clone(),
        beam: a.beam,
        threads,
        vad: a.vad_model.is_some(),
        load_seconds,
        total_seconds,
        audio_seconds,
        realtime_factor: audio_seconds / total_seconds.max(1e-9),
        tracks,
    };
    if let Some(dir) = a.out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(a.out.with_extension("txt"), render(&all))?;
    std::fs::write(
        a.out.with_extension("json"),
        serde_json::to_string_pretty(&serde_json::json!({"report": report, "segments": all}))?,
    )?;
    eprintln!(
        "done: {:.0}s of meeting in {total_seconds:.1}s ({:.2}× real time) → {}.txt",
        audio_seconds,
        report.realtime_factor,
        a.out.display()
    );
    Ok(())
}

/// The Python app's format: "[mm:ss] Speaker: text".
fn render(segs: &[Segment]) -> String {
    segs.iter()
        .map(|s| {
            let t = s.start as u64;
            format!("[{:02}:{:02}] {}: {}\n", t / 60, t % 60, s.speaker, s.text)
        })
        .collect()
}

fn inputs(a: &Args) -> Result<Vec<(String, PathBuf)>> {
    let mut v = Vec::new();
    if let Some(dir) = &a.session {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .with_context(|| format!("read {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        names.sort();
        for (speaker, end) in [("Autres", "_speaker"), ("Moi", "_mic")] {
            if let Some(p) = names.iter().rev().find(|p| {
                p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.ends_with(end))
                    && p.metadata().map(|m| m.len() > 512).unwrap_or(false)
            }) {
                v.push((speaker.to_string(), p.clone()));
            }
        }
    }
    if let Some(p) = &a.others {
        v.push(("Autres".into(), p.clone()));
    }
    if let Some(p) = &a.me {
        v.push(("Moi".into(), p.clone()));
    }
    if v.is_empty() {
        bail!("give --session, or --others and/or --me");
    }
    Ok(v)
}

const RATE: f64 = audio::WHISPER_RATE as f64;
/// Whisper reads 30 s windows: an utterance longer than this is cut at a
/// pause between VAD parts (or, failing that, simply cut).
const MAX_UTTERANCE: f64 = 28.0;

/// Silero VAD: (start, end) of each speech part, in seconds.
fn speech_parts(model: &Path, pcm: &[f32]) -> Result<Vec<(f64, f64)>> {
    let mut cp = WhisperVadContextParams::new();
    // One thread: Silero runs one tiny step per 32 ms of audio, and more
    // threads only add waiting between steps. 10 min of audio: 1.4 s with 1
    // thread, 2.2 s with 2; 25 min took 131 s with all cores of a 24-core
    // Core Ultra 7 270K.
    cp.set_n_threads(1);
    // Always on the CPU: on CUDA, ggml aborts with "pre-allocated tensor
    // (leaf_0) in a buffer (CUDA0) that cannot run the operation" (seen on an
    // RTX 4070, CUDA 13.4). The model is tiny: ~0.15 s per minute of audio.
    cp.set_use_gpu(false);
    let mut vctx = WhisperVadContext::new(path_str(model)?, cp)?;
    let mut vp = WhisperVadParams::new();
    vp.set_threshold(0.5);
    vp.set_min_silence_duration(500);
    vp.set_speech_pad(200);
    let segs = vctx.segments_from_samples(vp, pcm)?;
    Ok((0..segs.num_segments())
        .filter_map(|i| {
            // VAD times are in hundredths of a second
            let s = segs.get_segment_start_timestamp(i)? as f64 / 100.0;
            let e = segs.get_segment_end_timestamp(i)? as f64 / 100.0;
            (e > s).then_some((s, e))
        })
        .collect())
}

/// Joins speech parts separated by less than `gap` seconds into utterances of
/// at most `max` seconds.
fn group(parts: &[(f64, f64)], gap: f64, max: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(s, e) in parts {
        match out.last_mut() {
            Some(last) if s - last.1 < gap && e - last.0 <= max => last.1 = e,
            _ => {
                // a single part longer than `max` is cut into pieces
                let mut s = s;
                while e - s > max {
                    out.push((s, s + max));
                    s += max;
                }
                out.push((s, e));
            }
        }
    }
    out
}

fn path_str(p: &Path) -> Result<&str> {
    p.to_str().context("path is not valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::group;

    #[test]
    fn close_parts_become_one_utterance() {
        let g = group(&[(1.0, 3.0), (3.5, 6.0), (9.0, 12.0)], 1.5, 28.0);
        assert_eq!(g, vec![(1.0, 6.0), (9.0, 12.0)]);
    }

    #[test]
    fn utterances_stay_within_a_whisper_window() {
        let g = group(&[(0.0, 20.0), (20.5, 27.0), (27.2, 40.0)], 1.5, 28.0);
        assert_eq!(g, vec![(0.0, 27.0), (27.2, 40.0)]);
        let g = group(&[(0.0, 70.0)], 1.5, 28.0);
        assert_eq!(g, vec![(0.0, 28.0), (28.0, 56.0), (56.0, 70.0)]);
    }

    #[test]
    fn nothing_in_nothing_out() {
        assert!(group(&[], 1.5, 28.0).is_empty());
    }
}
