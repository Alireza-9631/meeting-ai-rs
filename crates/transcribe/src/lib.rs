//! Meeting transcription in the app (M3): the Python app's step 2, with
//! whisper.cpp instead of faster-whisper.
//!
//! Each track ("Autres" = PC sound, "Moi" = microphone) is decoded to 16 kHz
//! mono, Silero VAD finds the speech, each utterance is transcribed on its
//! own (exact times, and Whisper never sees the long silences where it
//! invents text), pieces closer than `gap` seconds make one line, and both
//! tracks are merged by time. Same lines as Python: speech without a pause
//! longer than `gap_split_sec` is one line.
//!
//! The engine is behind [`Asr`] and [`Vad`] so the rules are tested without
//! a model; [`whisper`] is the real one.

use meetingai_core::lang::tr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{bail, Result};
use meetingai_core::config::Get;
use meetingai_core::text::Segment;
use serde_json::{Map, Value};

pub mod ahead;
pub mod clean;
pub mod models;
pub mod remote;
pub mod session;
pub mod voices;

pub use session::{transcribe_session, transcribe_voices, Saved};

/// Whisper reads 30 s windows: a longer utterance is cut (at a pause
/// between VAD parts when there is one).
pub const MAX_UTTERANCE: f64 = 28.0;

/// The longest line, in seconds (see `lines`).
pub const MAX_LINE: f64 = 30.0;
pub const RATE: f64 = audio::WHISPER_RATE as f64;

/// The Python app's settings, same keys in `config.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// None = detect.
    pub language: Option<String>,
    pub beam: i32,
    pub temperature: f32,
    pub condition_previous: bool,
    /// Text given to Whisper before each utterance. Never set by the app:
    /// names given this way made it skip passages and invent others
    /// (decisions.md section 20); they go to the minutes only.
    pub initial_prompt: String,
    pub no_speech: f32,
    pub log_prob: f32,
    /// faster-whisper's compression-ratio threshold; whisper.cpp's entropy
    /// threshold plays the same role (same default, 2.4).
    pub compression_ratio: f32,
    pub vad: bool,
    pub vad_threshold: f32,
    pub vad_silence_ms: i32,
    pub speech_pad_ms: i32,
    /// A pause longer than this starts a new line.
    pub gap: f64,
    pub timestamps: bool,
    pub name_others: String,
    pub name_me: String,
    /// Tell the voices of a track apart.
    pub voices: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self::from_config(&meetingai_core::config::defaults())
    }
}

impl Options {
    pub fn from_config(c: &Map<String, Value>) -> Self {
        let lang = c.str("language").trim();
        let name = |k: &str, d: &str| {
            let v = c.str(k).trim();
            if v.is_empty() {
                d.to_string()
            } else {
                v.to_string()
            }
        };
        Self {
            language: (!lang.is_empty() && lang != "auto").then(|| lang.to_string()),
            // not `beam_size` (for faster-whisper): whisper.cpp draws the words
            // of a beam at random, and the minutes are no better with it
            // (decisions.md section 24)
            beam: 1,
            temperature: c.f64("temperature_asr") as f32,
            condition_previous: c.bool("condition_previous"),
            initial_prompt: String::new(),
            no_speech: c.f64("no_speech") as f32,
            log_prob: c.f64("log_prob") as f32,
            compression_ratio: c.f64("compression_ratio") as f32,
            vad: c.bool("vad_filter"),
            vad_threshold: c.f64("vad_threshold") as f32,
            vad_silence_ms: c.i64("vad_silence_ms") as i32,
            speech_pad_ms: c.i64("speech_pad_ms") as i32,
            gap: c.f64("gap_split_sec").max(0.0),
            timestamps: c.bool("show_timestamps"),
            name_others: name("name_others", "Autres"),
            name_me: name("name_me", "Moi"),
            voices: c.bool("separate_voices"),
        }
    }
}

/// Text Whisper heard in some audio, times in seconds from its start.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// A speech-to-text engine: one call per utterance.
pub trait Asr {
    fn name(&self) -> String;
    fn transcribe(&mut self, pcm: &[f32], opts: &Options) -> Result<Vec<Piece>>;
}

/// Finds speech: (start, end) in seconds.
pub trait Vad {
    fn speech(&mut self, pcm: &[f32], opts: &Options) -> Result<Vec<(f64, f64)>>;
}

/// What the page shows while it runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A track starts: its speaker and length.
    Track {
        speaker: String,
        seconds: f64,
    },
    /// Audio done so far over all tracks, 0.0 to 1.0.
    Progress(f64),
    /// A new line.
    Line(Segment),
    Paused,
    Resumed,
    /// What Whisper invented in a track, left out (at the end of the track).
    Removed {
        speaker: String,
        removed: clean::Removed,
    },
    /// The mic track is being cleaned of the PC sound's echo (both tracks).
    RemovingEcho,
    /// Mic level before and after, in dB.
    EchoRemoved {
        before_db: f32,
        after_db: f32,
    },
    /// The text is there; telling the voices apart is not finished.
    Voices,
}

/// Cancel and pause, set from the page while the work runs.
#[derive(Debug, Default)]
pub struct Control {
    pub cancel: AtomicBool,
    pub pause: AtomicBool,
}

impl Control {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Between utterances: stops on cancel, waits while paused.
    fn checkpoint(&self, on_event: &mut dyn FnMut(Event)) -> Result<()> {
        if self.cancelled() {
            bail!(Cancelled);
        }
        if self.pause.load(Ordering::SeqCst) {
            on_event(Event::Paused);
            while self.pause.load(Ordering::SeqCst) {
                if self.cancelled() {
                    bail!(Cancelled);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            on_event(Event::Resumed);
        }
        Ok(())
    }
}

/// The user stopped the transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("Transcription annulée.", "Transcription cancelled."))
    }
}

impl std::error::Error for Cancelled {}

/// Whisper found no words in any track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoSpeech;

impl std::fmt::Display for NoSpeech {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("Aucune parole détectée dans les fichiers.", "No speech found in the files."))
    }
}

impl std::error::Error for NoSpeech {}

/// Joins speech parts separated by less than `gap` seconds into utterances
/// of at most `max` seconds; a longer part is cut in pieces.
pub fn group(parts: &[(f64, f64)], gap: f64, max: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(s, e) in parts {
        match out.last_mut() {
            Some(last) if s - last.1 < gap && e - last.0 <= max => last.1 = e,
            _ => {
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

/// Python's rule on words, applied to pieces: a pause longer than `gap`
/// starts a new line. Unlike Python, the end of a sentence also does:
/// fluent speech has few 1.5 s pauses, and on a real 25 min meeting the
/// pause rule alone gave 8 lines, one of them 7 minutes long. A line also
/// stops before it would pass `MAX_LINE` seconds (Whisper sometimes writes
/// no full stop for minutes). Empty pieces are dropped.
pub fn lines(pieces: &[Piece], gap: f64, speaker: &str) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for p in pieces {
        let text = p.text.trim();
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(l) if p.start - l.end <= gap && !ends_sentence(&l.text) && p.end - l.start <= MAX_LINE => {
                l.text.push(' ');
                l.text.push_str(text);
                l.end = l.end.max(p.end);
            }
            _ => out.push(Segment { start: p.start, end: p.end, speaker: speaker.to_string(), text: text.to_string() }),
        }
    }
    out
}

fn ends_sentence(text: &str) -> bool {
    text.ends_with(['.', '!', '?', '…'])
}

/// Where someone speaks, cut in utterances for Whisper (seconds).
fn utterances(vad: Option<&mut dyn Vad>, pcm: &[f32], opts: &Options) -> Result<Vec<(f64, f64)>> {
    let seconds = pcm.len() as f64 / RATE;
    if let Some(v) = vad.filter(|_| opts.vad) {
        return Ok(group(&v.speech(pcm, opts)?, opts.gap, MAX_UTTERANCE));
    }
    // no VAD: Whisper's own 30 s windows, cut here so cancel works
    let mut p = Vec::new();
    let mut s = 0.0;
    while s < seconds {
        p.push((s, (s + MAX_UTTERANCE).min(seconds)));
        s += MAX_UTTERANCE;
    }
    Ok(p)
}

/// The samples of an utterance.
fn samples(pcm: &[f32], start: f64, end: f64) -> &[f32] {
    let j = ((end * RATE) as usize).min(pcm.len());
    &pcm[((start * RATE) as usize).min(j)..j]
}

/// One track: VAD, then each utterance on its own. `done`/`total` are
/// seconds of audio over all tracks, for the progress bar.
#[allow(clippy::too_many_arguments)]
pub fn transcribe_track(
    asr: &mut dyn Asr,
    vad: Option<&mut dyn Vad>,
    pcm: &[f32],
    speaker: &str,
    opts: &Options,
    ctl: &Control,
    on_event: &mut dyn FnMut(Event),
    done: f64,
    total: f64,
) -> Result<Vec<Segment>> {
    let p = track_pieces(asr, vad, pcm, speaker, opts, ctl, on_event, done, total)?;
    Ok(lines(&p, opts.gap, speaker))
}

/// The text of a track, not yet in lines. The [`Event::Line`]s it sends on
/// the way have the track's name: who speaks is known at the end.
#[allow(clippy::too_many_arguments)]
fn track_pieces(
    asr: &mut dyn Asr,
    vad: Option<&mut dyn Vad>,
    pcm: &[f32],
    speaker: &str,
    opts: &Options,
    ctl: &Control,
    on_event: &mut dyn FnMut(Event),
    done: f64,
    total: f64,
) -> Result<Vec<Piece>> {
    let seconds = pcm.len() as f64 / RATE;
    on_event(Event::Track { speaker: speaker.to_string(), seconds });
    ctl.checkpoint(on_event)?;
    let parts = utterances(vad, pcm, opts)?;
    let mut pieces = Vec::new();
    let mut sent = 0;
    let mut removed = clean::Removed::default();
    for (start, end) in parts {
        ctl.checkpoint(on_event)?;
        let u = samples(pcm, start, end);
        if !u.is_empty() {
            let (heard, r) = clean::clean(asr.transcribe(u, opts)?);
            removed.invented += r.invented;
            removed.repeats += r.repeats;
            for p in heard {
                pieces.push(Piece { start: start + p.start, end: (start + p.end).min(end), text: p.text });
            }
        }
        // lines are final once the next piece is further than `gap`
        let now = lines(&pieces, opts.gap, speaker);
        let ready = now.len().saturating_sub(1);
        for l in &now[sent.min(ready)..ready] {
            on_event(Event::Line(l.clone()));
        }
        sent = sent.max(ready);
        if total > 0.0 {
            on_event(Event::Progress(((done + end) / total).min(1.0)));
        }
    }
    if removed != clean::Removed::default() {
        on_event(Event::Removed { speaker: speaker.to_string(), removed });
    }
    let all = lines(&pieces, opts.gap, speaker);
    for l in &all[sent.min(all.len())..] {
        on_event(Event::Line(l.clone()));
    }
    Ok(pieces)
}

/// Both tracks merged by start time ("Autres" first on a tie, as Python's
/// stable sort of `spk + mic`).
pub fn merge(mut spk: Vec<Segment>, mic: Vec<Segment>) -> Vec<Segment> {
    spk.extend(mic);
    spk.sort_by(|a, b| a.start.total_cmp(&b.start));
    spk
}
