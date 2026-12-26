//! A long meeting cut by subject: the model gives the line where each
//! chapter begins and a short title.

use meetingai_core::lang::{tr, writes_english};
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};
use meetingai_core::text::Segment;

use crate::ask::one_line;
use crate::{split, wrap, Llm, Run, SEED};

const ANSWER: usize = 512;
const TITLE: usize = 80;
/// Read at once, in tokens: about half an hour. Given two hours, the model
/// skipped one of them and misplaced subjects.
const PART: usize = 10_000;
/// Shorter chapters are part of the one before (seconds).
const SHORT: f64 = 30.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub title: String,
}

/// The rules come again after the text: a small model forgets them on the
/// way, and copies lines instead of writing titles.
fn prompt(count: usize, part: bool, text: &str) -> String {
    if writes_english() {
        let what = if part { "a PART" } else { "the transcript" };
        let rules = format!(
            "Write one line per chapter, and nothing else: the number of its first line in square brackets, then a \
             title that you write. Example:\n[1] Opening and agenda\n[48] Late deliveries\n\n\
             - About {count} chapters, in order; the first one starts at the first line.\n\
             - Title: 2 to 7 words in English, the precise subject being discussed. Never copy a sentence that was \
             said, nor the name of the person speaking.\n\
             - Do not invent anything."
        );
        let first = format!(
            "Here is {what} of a meeting, one numbered line for each time someone speaks. Divide it into chapters, one \
             per subject.\n\n{rules}"
        );
        return format!("{}\n\nNow divide this meeting into chapters.\n{rules}", wrap(&first, text));
    }
    let what = if part { "une PARTIE" } else { "la transcription" };
    let rules = format!(
        "Écris une ligne par chapitre, et rien d'autre : le numéro de sa première ligne entre crochets, puis un titre \
         que tu rédiges. Exemple :\n[1] Ouverture et ordre du jour\n[48] Retard des livraisons\n\n\
         - {count} chapitres environ, dans l'ordre ; le premier commence à la première ligne.\n\
         - Titre : 2 à 7 mots en français, le sujet précis dont on parle. Ne recopie jamais une phrase dite, ni le nom \
         de la personne qui parle.\n\
         - N'invente rien."
    );
    let first = format!(
        "Voici {what} d'une réunion, une ligne numérotée par prise de parole. Découpe-la en chapitres, un par sujet.\n\n\
         {rules}"
    );
    format!("{}\n\nDécoupe maintenant cette réunion en chapitres.\n{rules}", wrap(&first, text))
}

/// `on_part` is told which part of a long meeting is being read.
pub fn chapters(
    llm: &mut dyn Llm,
    segs: &[Segment],
    cancel: &AtomicBool,
    on_part: &mut dyn FnMut(usize, usize),
) -> Result<Vec<Chapter>> {
    let text: String = segs
        .iter()
        .enumerate()
        .map(|(i, g)| format!("[{}] {} : {}\n", i + 1, one_line(&g.speaker), one_line(&g.text)))
        .collect();
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(SEED);
    let room = run.llm.context_limit().saturating_sub(ANSWER + run.llm.count_tokens(&prompt(99, true, "")) + 64);
    if segs.len() < 2 || room < 128 {
        bail!(tr("Réunion trop courte pour des chapitres.", "The meeting is too short for chapters."));
    }
    let length = segs[segs.len() - 1].end - segs[0].start;
    // one for about 3 minutes: with fewer, subjects are joined
    let count = ((length / 180.0).round() as usize).max(3);
    let parts = split(&*run.llm, &text, room.min(PART));
    let mut found: Vec<(usize, String)> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if parts.len() > 1 {
            on_part(i + 1, parts.len());
        }
        let n = (count * p.lines().count()).div_ceil(segs.len()).max(2);
        found.extend(read(&run.call(&prompt(n, parts.len() > 1, p), ANSWER, None)?));
    }
    found.retain(|(n, title)| !copied(title, *n, segs));
    let out = tidy(found, segs);
    if out.len() < 2 {
        bail!(tr("Un seul sujet trouvé : pas de chapitres.", "Only one subject found: no chapters."));
    }
    Ok(out)
}

/// « [12] Title », also behind a bullet or in bold.
fn read(answer: &str) -> Vec<(usize, String)> {
    let line = |l: &str| {
        let (_, l) = l.split_once('[')?;
        let (n, title) = l.split_once(']')?;
        let title = one_line(&title.replace("**", "").replace('`', ""));
        let title = title.trim_matches(|c: char| c.is_whitespace() || ":-–—\"«».".contains(c));
        Some((n.trim().parse().ok()?, title.chars().take(TITLE).collect::<String>()))
    };
    answer.lines().filter_map(line).filter(|c| !c.1.is_empty()).collect()
}

/// A title that is only the beginning of its line says nothing.
fn copied(title: &str, n: usize, segs: &[Segment]) -> bool {
    let Some(g) = n.checked_sub(1).and_then(|i| segs.get(i)) else { return false };
    let title = title.to_lowercase();
    let said = one_line(&g.text).to_lowercase();
    title.split_whitespace().count() > 2 && said.starts_with(&title)
        || title.starts_with(&format!("{} :", one_line(&g.speaker).to_lowercase()))
}

/// In order, on lines that exist, none too short; the first from the start.
fn tidy(found: Vec<(usize, String)>, segs: &[Segment]) -> Vec<Chapter> {
    let mut found: Vec<_> = found.into_iter().filter(|c| (1..=segs.len()).contains(&c.0)).collect();
    found.sort_by_key(|c| c.0);
    let mut out: Vec<Chapter> = Vec::new();
    for (n, title) in found {
        let start = if out.is_empty() { segs[0].start } else { segs[n - 1].start };
        let again = |c: &Chapter| start - c.start < SHORT || c.title.to_lowercase() == title.to_lowercase();
        if !out.last().is_some_and(again) {
            out.push(Chapter { start, title });
        }
    }
    out
}
