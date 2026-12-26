//! The minutes of a meeting, written by a local LLM inside the app (no
//! Ollama). The model is behind [`Llm`], so the planning, streaming and
//! cancelling are tested without one; [`llama::LlamaLlm`] is the real one.
//!
//! - Short meeting: one call with the user's prompt, streamed.
//! - Long meeting: each part is summarised, then the parts are merged
//!   (map-reduce, as the Python app does). Part sizes come from the
//!   model's own token count and context, not from a `num_ctx` setting.
//! - Cancel stops between batches and between tokens: within a second.

use meetingai_core::lang::{tr, w, writes_english};
use meetingai_core::t;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};

pub mod about;
pub mod across;
pub mod ask;
pub mod chapters;
pub mod compose;
mod session;

pub mod prepare;
pub mod remote;
pub use about::About;
pub use session::{summarize_session, Saved, EDITED_PREFIX};

/// The instructions used today by the Python app (same wording).
pub const MAP_PROMPT: &str = "Voici une PARTIE d'une réunion. Résume fidèlement les sujets, \
décisions et tâches de cet extrait uniquement. Conserve les horodatages clés. En français.";
pub const MERGE_PROMPT: &str = "Voici les résumés des parties de la réunion. \
Fusionne-les en UN SEUL compte-rendu cohérent, sans répétition.";

/// The same two when the minutes are written in English.
pub const MAP_PROMPT_EN: &str = "Here is a PART of a meeting. Summarise faithfully the topics, decisions and \
tasks of this extract only. Keep the key timestamps. In English.";
pub const MERGE_PROMPT_EN: &str = "Here are the summaries of the parts of the meeting. \
Merge them into ONE coherent set of minutes, without repetition.";

/// The usual draw: the same transcript gives the same minutes.
pub const SEED: u32 = 1234;

/// How a generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The model finished its answer.
    End,
    /// Out of room (max tokens or context): the answer is cut.
    Length,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Generation {
    pub text: String,
    pub stop: Stop,
}

/// A local language model.
pub trait Llm {
    /// Name shown in the log and the exported minutes.
    fn name(&self) -> String;
    /// Tokens the model can hold at once (prompt + answer).
    fn context_limit(&self) -> usize;
    fn count_tokens(&self, text: &str) -> usize;
    /// The model runs on a graphics card: a second look costs seconds.
    fn on_gpu(&self) -> bool {
        false
    }
    /// Another draw for the next generations; the same one gives the same text.
    fn set_seed(&mut self, _seed: u32) {}
    /// Answers `prompt` (one user message), calling `on_text` with each new
    /// piece of visible text. Checks `cancel` often.
    fn generate(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generation>;
}

/// What the summary is doing, for the page.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Summarising part `i` of `n` (long meetings).
    Part(usize, usize),
    /// Merging the parts' summaries.
    Merging,
    /// Writing the text for the first or second time (`two_drafts`).
    Draft(usize),
    /// Making one text of the two.
    Combining,
    /// Writing the final text: pieces follow.
    Writing,
    /// A new piece of the final text.
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Minutes {
    pub text: String,
    /// The model ran out of room somewhere: the minutes may be incomplete.
    pub truncated: bool,
    /// Calls made (1 for a short meeting).
    pub calls: usize,
}

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("annulé")
    }
}

impl std::error::Error for Cancelled {}

#[derive(Debug, Clone)]
pub struct Options {
    /// Longest answer, in tokens.
    pub max_tokens: usize,
    /// Longest answer for one part of a long meeting.
    pub part_tokens: usize,
    /// Write a meeting that fits in one call twice, and combine both: fewer
    /// facts forgotten, about three times longer (for a graphics card).
    pub two_drafts: bool,
    /// No second text when the first took longer (a card short of memory).
    pub draft_max: Duration,
    /// The draw (see [`SEED`]); another one only to compare settings.
    pub seed: u32,
    /// What the user knows about the meeting; may be empty.
    pub about: About,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_tokens: 2048,
            part_tokens: 768,
            two_drafts: false,
            draft_max: Duration::from_secs(60),
            seed: SEED,
            about: About::default(),
        }
    }
}

fn wrap(instruction: &str, text: &str) -> String {
    format!("{instruction}\n\n\"\"\"\n{}\n\"\"\"", text.trim_end())
}

/// Two texts written separately from the same transcript become one: they
/// do not forget the same things (decisions.md section 21).
fn combine_prompt(instruction: &str, one: &str, two: &str) -> String {
    if writes_english() {
        return format!(
            "Here are two texts written separately from the transcript of the same meeting. \
             Both answer this instruction:\n\"\"\"\n{instruction}\n\"\"\"\n\n\
             Text 1:\n\"\"\"\n{one}\n\"\"\"\n\nText 2:\n\"\"\"\n{two}\n\"\"\"\n\n\
             Merge them into ONE text that follows the same instruction (language, form, length, sections): \
             keep every decision, task (owner, deadline), figure and fact found in either one, \
             without repetition. Write only the merged text."
        );
    }
    format!(
        "Voici deux textes écrits séparément à partir de la transcription d'une même réunion. \
         Ils répondent tous les deux à cette consigne :\n\"\"\"\n{instruction}\n\"\"\"\n\n\
         Texte 1 :\n\"\"\"\n{one}\n\"\"\"\n\nTexte 2 :\n\"\"\"\n{two}\n\"\"\"\n\n\
         Fusionne-les en UN SEUL texte qui respecte la même consigne (langue, forme, longueur, parties) : \
         garde chaque décision, tâche (responsable, échéance), chiffre et fait présent dans l'un ou l'autre, \
         sans répétition. Écris uniquement le texte fusionné."
    )
}

/// Splits `text` at line ends into parts of at most `budget` tokens. A line
/// longer than that is cut (at spaces when possible).
pub fn split(llm: &dyn Llm, text: &str, budget: usize) -> Vec<String> {
    let budget = budget.max(1);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_tokens = 0;
    for line in text.split_inclusive('\n') {
        let n = llm.count_tokens(line);
        if n > budget {
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur.clear();
            cur_tokens = 0;
            cut(llm, line, budget, &mut out);
            continue;
        }
        if cur_tokens + n > budget && !cur.trim().is_empty() {
            out.push(std::mem::take(&mut cur));
            cur_tokens = 0;
        }
        cur.push_str(line);
        cur_tokens += n;
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// A line too long for one part: halves until every piece fits.
fn cut(llm: &dyn Llm, piece: &str, budget: usize, out: &mut Vec<String>) {
    let chars: Vec<char> = piece.chars().collect();
    if llm.count_tokens(piece) <= budget || chars.len() < 2 {
        if !piece.trim().is_empty() {
            out.push(piece.to_string());
        }
        return;
    }
    let mid = chars.len() / 2;
    // prefer a space near the middle, so words stay whole
    let at = (mid..chars.len()).find(|&i| chars[i] == ' ').map_or(mid, |i| i + 1);
    let at = if at >= chars.len() { mid } else { at };
    cut(llm, &chars[..at].iter().collect::<String>(), budget, out);
    cut(llm, &chars[at..].iter().collect::<String>(), budget, out);
}

/// Writes the minutes of `transcript` with `prompt` (empty = the default
/// preset). Long transcripts are summarised in parts, then merged.
pub fn summarize(
    llm: &mut dyn Llm,
    transcript: &str,
    prompt: &str,
    opts: &Options,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(Event),
) -> Result<Minutes> {
    if transcript.trim().is_empty() {
        bail!(tr("Aucun texte à analyser.", "No text to analyse."));
    }
    let prompt = if prompt.trim().is_empty() { meetingai_core::config::preset(0) } else { prompt.trim() };
    // the header comes first, in the page and in the saved text
    let mut show = |e: Event| {
        let writing = e == Event::Writing;
        on_event(e);
        if writing && !opts.about.header.is_empty() {
            on_event(Event::Text(opts.about.header.clone()));
        }
    };
    let on_event: &mut dyn FnMut(Event) = &mut show;
    let with_about =
        |p: &str| if opts.about.block.is_empty() { p.to_string() } else { format!("{p}\n\n{}", opts.about.block) };
    // the notes are about the whole meeting: not in the parts
    let (prompt, map_prompt) = (with_about(prompt) + &opts.about.notes, with_about(w(MAP_PROMPT, MAP_PROMPT_EN)));
    let (prompt, map_prompt) = (prompt.as_str(), map_prompt.as_str());
    let merge = w(MERGE_PROMPT, MERGE_PROMPT_EN);
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(opts.seed);
    let limit = run.llm.context_limit();
    let count = |llm: &dyn Llm, t: &str| llm.count_tokens(t);
    // room for the text of the final call, its answer kept free
    let room = limit.saturating_sub(opts.max_tokens + 64);
    if room < 256 {
        bail!(t!(
            "Contexte du modèle trop petit ({limit} jetons).",
            "The model's context is too small ({limit} tokens)."
        ));
    }
    let whole = wrap(prompt, transcript);
    let text = if count(&*run.llm, &whole) <= room {
        if opts.two_drafts {
            run.two_drafts(prompt, &whole, opts, on_event)?
        } else {
            run.call(&whole, opts.max_tokens, Some(on_event))?
        }
    } else {
        // map: each part on its own, with a shorter answer
        let map_budget = limit.saturating_sub(opts.part_tokens + count(&*run.llm, map_prompt) + 64);
        let parts = split(&*run.llm, transcript, map_budget);
        let mut summaries = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            on_event(Event::Part(i + 1, parts.len()));
            let s = run.call(&wrap(map_prompt, p), opts.part_tokens, None)?;
            summaries.push(format!("--- {} {} ---\n{s}", w("Extrait", "Extract"), i + 1));
        }
        // reduce: merge groups until everything fits in the final call
        let final_room = room.saturating_sub(count(&*run.llm, prompt) + count(&*run.llm, merge) + 32);
        let group_budget = limit.saturating_sub(opts.part_tokens + count(&*run.llm, merge) + 64);
        let mut joined = summaries.join("\n\n");
        let mut rounds = 0;
        while count(&*run.llm, &joined) > final_room && rounds < 3 {
            rounds += 1;
            on_event(Event::Merging);
            let mut merged = Vec::new();
            for g in split(&*run.llm, &joined, group_budget) {
                merged.push(run.call(&wrap(merge, &g), opts.part_tokens, None)?);
            }
            let before = count(&*run.llm, &joined);
            joined = merged.join("\n\n");
            if count(&*run.llm, &joined) >= before {
                break; // the model does not shorten any more
            }
        }
        // still too long (very verbose model): keep what fits, flagged as cut
        let fits = split(&*run.llm, &joined, final_room);
        if fits.len() > 1 {
            log::warn!("summaries still too long after merging: {} parts, only the first kept", fits.len());
            run.truncated = true;
            joined = fits[0].clone();
        }
        on_event(Event::Merging);
        run.call(&wrap(&format!("{prompt}\n\n{merge}"), &joined), opts.max_tokens, Some(on_event))?
    };
    let text = format!("{}{}", opts.about.header, opts.about.fix_names(&text));
    Ok(Minutes { text, truncated: run.truncated, calls: run.calls })
}

struct Run<'a> {
    llm: &'a mut dyn Llm,
    cancel: &'a AtomicBool,
    truncated: bool,
    calls: usize,
}

impl Run<'_> {
    /// Writes the text twice with two draws, then combines both. Whatever
    /// goes wrong after the first text, that one is kept.
    fn two_drafts(
        &mut self,
        instruction: &str,
        whole: &str,
        opts: &Options,
        ev: &mut dyn FnMut(Event),
    ) -> Result<String> {
        ev(Event::Draft(1));
        let t0 = Instant::now();

        let one = self.call(whole, opts.max_tokens, None)?;
        let took = t0.elapsed();
        // already out of room: another text would be cut as well
        let more = if self.truncated || took > opts.draft_max {
            log::info!("minutes: one text only ({took:.0?})");
            Ok(None)
        } else {
            self.second_look(instruction, whole, &one, opts, ev)
        };

        let text = match more {
            Ok(Some(better)) => better,
            Ok(None) => one,
            Err(e) if e.is::<Cancelled>() => return Err(e),
            Err(e) => {
                log::warn!("minutes: the first text is kept: {e:#}");
                one
            }
        };
        ev(Event::Writing);
        ev(Event::Text(text.clone()));
        Ok(text)
    }

    /// The second text, and both combined; None if one of them was cut.
    fn second_look(
        &mut self,
        instruction: &str,
        whole: &str,
        one: &str,
        opts: &Options,
        ev: &mut dyn FnMut(Event),
    ) -> Result<Option<String>> {
        ev(Event::Draft(2));
        self.llm.set_seed(opts.seed.wrapping_add(100));
        let two = self.call(whole, opts.max_tokens, None)?;
        let prompt = combine_prompt(instruction, one, &two);
        // both texts together may be a little longer than each
        let max = opts.max_tokens * 3 / 2;
        let fits = self.llm.count_tokens(&prompt) + max + 64 <= self.llm.context_limit();
        let text = if self.truncated || !fits {
            None
        } else {
            ev(Event::Combining);
            Some(self.call(&prompt, max, None)?)
        };
        if self.truncated || !fits {
            log::warn!("minutes: second text not used (out of room)");
            self.truncated = false; // the first one is whole
            return Ok(None);
        }
        Ok(text)
    }
    /// One model call; `stream` = this is the text the user reads.
    fn call(&mut self, prompt: &str, max_tokens: usize, stream: Option<&mut dyn FnMut(Event)>) -> Result<String> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(Cancelled.into());
        }
        self.calls += 1;
        let g = match stream {
            Some(ev) => {
                ev(Event::Writing);
                let mut f = |t: &str| ev(Event::Text(t.to_string()));
                self.llm.generate(prompt, max_tokens, self.cancel, &mut f)?
            }
            None => self.llm.generate(prompt, max_tokens, self.cancel, &mut |_| {})?,
        };
        match g.stop {
            Stop::Cancelled => return Err(Cancelled.into()),
            Stop::Length => {
                log::warn!("LLM answer cut: out of room");
                self.truncated = true;
            }
            Stop::End => {}
        }
        let text = strip_thinking(&g.text).trim().to_string();
        if text.is_empty() {
            bail!(
                "{}{}",
                tr("Réponse vide du modèle", "Empty answer from the model"),
                if g.stop == Stop::Length {
                    tr(" (réponse coupée : texte trop long).", " (answer cut: the text is too long).")
                } else {
                    "."
                }
            );
        }
        Ok(text)
    }
}

/// "Thinking" models write a <think>…</think> block first: it is not the answer.
pub fn strip_thinking(s: &str) -> String {
    let mut out = s.to_string();
    while let Some(a) = out.find("<think>") {
        match out[a..].find("</think>") {
            Some(b) => out.replace_range(a..a + b + "</think>".len(), ""),
            None => out.truncate(a),
        }
    }
    out
}

/// Turns raw model output, arriving in pieces, into the visible text pieces:
/// UTF-8 characters split across tokens are joined, and a <think> block
/// is never shown (not even its first letters).
#[derive(Default)]
pub struct Visible {
    raw: Vec<u8>,
    shown: usize,
}

impl Visible {
    pub fn push(&mut self, bytes: &[u8]) -> Option<String> {
        self.raw.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&self.raw) {
            Ok(s) => s,
            Err(e) => std::str::from_utf8(&self.raw[..e.valid_up_to()]).unwrap_or(""),
        };
        let mut visible = strip_thinking(valid);
        // hold back what could be the start of "<think>"
        for k in (1.."<think>".len()).rev() {
            if visible.ends_with(&"<think>"[..k]) {
                visible.truncate(visible.len() - k);
                break;
            }
        }
        // a leading newline left by a removed block is not shown either
        let visible = visible.trim_start();
        if visible.len() > self.shown && visible.is_char_boundary(self.shown) {
            let piece = visible[self.shown..].to_string();
            self.shown = visible.len();
            Some(piece)
        } else {
            None
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.raw).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_is_removed() {
        assert_eq!(strip_thinking("<think>hmm</think>\nRésumé"), "\nRésumé");
        assert_eq!(strip_thinking("A<think>x</think>B<think>y"), "AB");
    }

    #[test]
    fn visible_pieces_skip_thinking_and_join_split_characters() {
        let mut v = Visible::default();
        let mut shown = String::new();
        let raw = "<think>je réfléchis</think>\n\nCompte-rendu : réunion".as_bytes();
        // feed byte by byte: every split point, including inside "é" and "<think>"
        for b in raw {
            if let Some(p) = v.push(&[*b]) {
                assert!(!p.contains('<') && !p.contains("réfléchis"), "{p:?}");
                shown += &p;
            }
        }
        assert_eq!(shown, "Compte-rendu : réunion");
    }

    #[test]
    fn a_lone_angle_bracket_is_shown_once_it_is_clearly_not_think() {
        let mut v = Visible::default();
        let mut shown = String::new();
        for p in ["a <", "b", " c"] {
            shown += &v.push(p.as_bytes()).unwrap_or_default();
        }
        assert_eq!(shown, "a <b c");
    }
}
