//! The transcription models of transcribe.cpp (`.gguf` files): Cohere
//! Transcribe 2 (decisions.md sections 48 and 49).

use std::path::Path;

use anyhow::{Context, Result};
use transcribe::remote::Loaded;
use transcribe::{Asr, Options, Piece};
use transcribe_cpp::{Backend, Model, ModelOptions, RunOptions, Session, TimestampKind, TranscriptStyle};

/// The longest utterance the app sends, in samples, with a margin.
const LONGEST: usize = 30 * 16_000;

pub struct GgufAsr {
    session: Session,
    name: String,
}

/// Loads on the graphics card when built for it and `gpu` is asked; if that
/// fails, on the processor, and says why.
pub fn load(model: &Path, gpu: bool) -> Result<Loaded> {
    transcribe_cpp::init_backends_default()?;
    let open = |backend: Backend| -> Result<(Model, Session)> {
        let m = Model::load_with(model, &ModelOptions { backend, ..Default::default() })?;
        let mut s = m.session()?;
        // not enough memory is said now, not at the first utterance
        s.run(&vec![0.0; LONGEST], &options(None))?;
        Ok((m, s))
    };
    let (mut warn, mut gpu) = (None, gpu && cfg!(feature = "cuda"));
    let (m, session) = match open(if gpu { Backend::Cuda } else { Backend::Cpu }) {
        Err(e) if gpu => {
            gpu = false;
            warn = Some(format!("{e:#}"));
            open(Backend::Cpu)
        }
        r => r,
    }
    .with_context(|| model.display().to_string())?;
    let stem = model.file_stem().unwrap_or_default().to_string_lossy();
    let name = format!("{stem} ({})", if gpu { "GPU" } else { "CPU" });
    let languages = m.capabilities()?.languages;
    Ok(Loaded { asr: Box::new(GgufAsr { session, name }), gpu, languages, warn })
}

fn options(language: Option<String>) -> RunOptions {
    RunOptions {
        language,
        timestamps: TimestampKind::Word,
        // without the hesitations, as Whisper writes
        transcript_style: TranscriptStyle::Clean,
        ..Default::default()
    }
}

impl Asr for GgufAsr {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn transcribe(&mut self, pcm: &[f32], o: &Options) -> Result<Vec<Piece>> {
        let r = self.session.run(pcm, &options(o.language.clone()))?;
        let words = r.words.iter().map(|w| (w.t0_ms as f64 / 1e3, w.t1_ms as f64 / 1e3, w.text.as_str()));
        Ok(sentences(words, &r.text, pcm.len() as f64 / transcribe::RATE))
    }
}

/// One piece per sentence, timed by its words. The text is the model's own,
/// whole: what stands alone (« ? » after a space) or has no time goes with
/// the word before it.
fn sentences<'a>(words: impl Iterator<Item = (f64, f64, &'a str)>, text: &str, seconds: f64) -> Vec<Piece> {
    // where each word begins in the text, and its times
    let mut found: Vec<(usize, f64, f64)> = Vec::new();
    let mut from = 0;
    for (start, end, word) in words {
        let word = word.trim();
        if let Some(at) = text[from..].find(word).filter(|_| !word.is_empty()) {
            found.push((from + at, start, end));
            from += at + word.len();
        }
    }
    if found.is_empty() {
        found.push((0, 0.0, seconds));
    }
    found[0].0 = 0;
    let mut out: Vec<Piece> = Vec::new();
    let mut open = false;
    for (i, &(at, start, end)) in found.iter().enumerate() {
        let part = &text[at..found.get(i + 1).map_or(text.len(), |n| n.0)];
        match out.last_mut().filter(|_| open) {
            Some(p) => {
                p.text.push_str(part);
                p.end = end;
            }
            None => out.push(Piece { start, end, text: part.into() }),
        }
        open = !part.trim_end().ends_with(['.', '?', '!', '…', '。', '？', '！']);
    }
    for p in &mut out {
        p.text = p.text.trim().into();
    }
    out.retain(|p| !p.text.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(start: f64, end: f64, text: &str) -> Piece {
        Piece { start, end, text: text.into() }
    }

    #[test]
    fn a_sentence_is_a_piece_timed_by_its_words() {
        // the « ? » alone has no time of its own
        let w = [(0.1, 0.4, "Bonjour."), (1.0, 1.2, " Ça"), (1.2, 1.5, "va"), (2.0, 2.4, "Oui")];
        let all = sentences(w.into_iter(), " Bonjour. Ça va ? Oui", 3.0);
        assert_eq!(all, [p(0.1, 0.4, "Bonjour."), p(1.0, 1.5, "Ça va ?"), p(2.0, 2.4, "Oui")]);
        // no spaces between words
        let w = [(0.0, 0.5, "你好"), (0.5, 0.6, "。"), (1.0, 1.5, "谢谢")];
        assert_eq!(sentences(w.into_iter(), "你好。谢谢", 2.0), [p(0.0, 0.6, "你好。"), p(1.0, 1.5, "谢谢")]);
    }

    #[test]
    fn no_word_is_lost() {
        // words without a time, first, in the middle and last
        let w = [(0.5, 0.8, "bien"), (0.8, 0.9, "autre"), (1.0, 1.2, "merci.")];
        assert_eq!(
            sentences(w.into_iter(), "Eh bien, oui merci. Au revoir.", 3.0),
            [p(0.5, 1.2, "Eh bien, oui merci. Au revoir.")]
        );
        assert_eq!(sentences([].into_iter(), " Oui ", 3.0), [p(0.0, 3.0, "Oui")]);
        assert_eq!(sentences([].into_iter(), " ", 3.0), []);
    }
}
