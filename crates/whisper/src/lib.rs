//! The real engine: whisper.cpp (whisper-rs) and its Silero VAD.

use meetingai_core::lang::tr;
use meetingai_core::t;
use std::path::Path;

use anyhow::{Context, Result};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadContext, WhisperVadContextParams,
    WhisperVadParams,
};

use meetingai_core::card;
use transcribe::ahead::{serve, Load};
use transcribe::voices::Voices;
use transcribe::{Asr, Options, Piece, Vad};

fn path_str(p: &Path) -> Result<&str> {
    p.to_str().context(tr("chemin de modèle invalide (caractères non UTF-8)", "invalid model path (not UTF-8)"))
}

pub struct WhisperAsr {
    ctx: WhisperContext,
    name: String,
    threads: i32,
    pub gpu: bool,
}

impl WhisperAsr {
    /// Loads on the GPU when built with CUDA and `gpu` is asked; if that
    /// fails (no card, driver too old, not enough memory), on the CPU.
    /// `on_fallback` gets the reason, for the journal.
    pub fn load(model: &Path, gpu: bool, on_fallback: &mut dyn FnMut(String)) -> Result<Self> {
        whisper_rs::install_logging_hooks();
        let path = path_str(model)?;
        let try_gpu = gpu && cfg!(feature = "cuda");
        let open = |use_gpu: bool| {
            let cp = WhisperContextParameters { use_gpu, flash_attn: use_gpu, ..Default::default() };
            WhisperContext::new_with_params(path, cp)
        };
        let (ctx, used_gpu) = match open(try_gpu) {
            Ok(c) => (c, try_gpu),
            Err(e) if try_gpu => {
                on_fallback(t!(
                    "GPU indisponible ({e}). Repli CPU…",
                    "Graphics card unavailable ({e}). Using the processor…"
                ));
                (open(false).with_context(|| t!("Chargement de {}", "Loading {}", model.display()))?, false)
            }
            Err(e) => return Err(e).with_context(|| t!("Chargement de {}", "Loading {}", model.display())),
        };
        // not enough memory is said now, not at the first utterance
        drop(ctx.create_state().context(tr("Préparation du modèle", "Preparing the model"))?);
        let name = model.file_stem().map_or_else(|| "whisper".into(), |s| s.to_string_lossy().into_owned());
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() as i32);
        Ok(Self { ctx, name, threads, gpu: used_gpu })
    }
}

impl Asr for WhisperAsr {
    fn name(&self) -> String {
        format!("{} ({})", self.name, if self.gpu { "GPU" } else { "CPU" })
    }

    fn transcribe(&mut self, pcm: &[f32], o: &Options) -> Result<Vec<Piece>> {
        let strategy = if o.beam > 1 {
            SamplingStrategy::BeamSearch { beam_size: o.beam, patience: -1.0 }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        };
        let mut p = FullParams::new(strategy);
        p.set_n_threads(self.threads);
        p.set_language(Some(o.language.as_deref().unwrap_or("auto")));
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        // as faster-whisper with one temperature: no fallback to higher ones
        p.set_temperature(o.temperature);
        p.set_temperature_inc(0.0);
        p.set_no_speech_thold(o.no_speech);
        p.set_logprob_thold(o.log_prob);
        p.set_entropy_thold(o.compression_ratio);
        p.set_no_context(!o.condition_previous);
        p.set_suppress_blank(true);
        // faster-whisper's default suppress_tokens=[-1]: no non-speech symbols
        p.set_suppress_nst(true);
        if !o.initial_prompt.is_empty() {
            p.set_initial_prompt(&o.initial_prompt);
        }
        // a new state each time: a beam search (not used by the app) draws at
        // random and never resets its first generator: with one state, the
        // same sound would give other words after other utterances
        let mut state = self.ctx.create_state().context(tr("Préparation du modèle", "Preparing the model"))?;
        state.full(p, pcm).context("Transcription")?;
        let mut out = Vec::new();
        for seg in state.as_iter() {
            // times in hundredths of a second
            out.push(Piece {
                start: seg.start_timestamp() as f64 / 100.0,
                end: seg.end_timestamp() as f64 / 100.0,
                text: seg.to_str_lossy()?.into_owned(),
            });
        }
        Ok(out)
    }
}

/// Whisper for [`transcribe_ahead`].
pub fn on_card(model: &Path) -> Result<Option<Box<dyn Asr>>> {
    let asr = WhisperAsr::load(model, true, &mut |_| {})?;
    Ok(asr.gpu.then(|| Box::new(asr) as Box<dyn Asr>))
}

pub struct SileroVad {
    ctx: WhisperVadContext,
}

impl SileroVad {
    /// Always on the CPU, on ONE thread: on CUDA ggml aborts ("pre-allocated
    /// tensor in a buffer that cannot run the operation"), and Silero runs a
    /// tiny step per 32 ms of audio, so threads only add waiting (25 min: 131 s
    /// with all 24 cores of a Core Ultra 7 270K, 2.8 s with one).
    pub fn load(model: &Path) -> Result<Self> {
        let mut cp = WhisperVadContextParams::new();
        cp.set_n_threads(1);
        cp.set_use_gpu(false);
        let ctx = WhisperVadContext::new(path_str(model)?, cp)
            .with_context(|| t!("Chargement du VAD {}", "Loading the voice detector {}", model.display()))?;
        Ok(Self { ctx })
    }
}

impl Vad for SileroVad {
    fn speech(&mut self, pcm: &[f32], o: &Options) -> Result<Vec<(f64, f64)>> {
        let mut vp = WhisperVadParams::new();
        vp.set_threshold(o.vad_threshold);
        vp.set_min_silence_duration(o.vad_silence_ms);
        vp.set_speech_pad(o.speech_pad_ms);
        let segs = self.ctx.segments_from_samples(vp, pcm).context(tr("Détection de la parole", "Detecting speech"))?;
        Ok((0..segs.num_segments())
            .filter_map(|i| {
                // hundredths of a second
                let s = segs.get_segment_start_timestamp(i)? as f64 / 100.0;
                let e = segs.get_segment_end_timestamp(i)? as f64 / 100.0;
                (e > s).then_some((s, e))
            })
            .collect())
    }
}

/// The helper that transcribes during the recording (see
/// `transcribe::ahead`): talks on stdin and stdout until told to stop.
/// Both models are loaded for each look only, so the graphics card is
/// free in between. `asr` loads `model` (None: no graphics card).
pub fn transcribe_ahead(
    model: &Path,
    vad: Option<&Path>,
    voices: Option<&dyn Voices>,
    asr: &mut dyn FnMut() -> Result<Option<Box<dyn Asr>>>,
) -> Result<()> {
    // a larger model than the usual one needs more room
    let size = std::fs::metadata(model).map_or(0, |m| m.len());
    let need = card::WHISPER_NEEDS.max(size + (1 << 30));
    serve(
        std::io::stdin(),
        std::io::stdout(),
        Load {
            voices,
            room: &mut || !card::memory().is_some_and(|m| m.taken(need)),
            vad: &mut || vad.map(|v| Ok(Box::new(SileroVad::load(v)?) as Box<dyn Vad>)).transpose(),
            asr,
        },
    )
}
