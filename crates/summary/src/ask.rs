//! A question about a meeting, answered from its transcript only. The lines
//! are numbered for the model, which puts the numbers of the lines it used in
//! its answer: `[12]`. The page turns them into links.

use meetingai_core::lang::tr;
use meetingai_core::t;
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};
use meetingai_core::text::Segment;

use crate::{split, wrap, Llm, Run, SEED};

/// Longest question, in characters.
pub const MAX_QUESTION: usize = 500;
/// Said without the model when no part of a long meeting helps.
pub const NOTHING: &str = "La réunion n'en parle pas.";
/// What the model writes for a part that does not help.
const NONE: &str = "RIEN";

const RULES: &str = "Règles :\n\
- Utilise uniquement ce qui est dit dans la réunion. Si elle ne permet pas de répondre, dis-le en une phrase, sans deviner.\n\
- Après chaque fait, mets entre crochets le numéro de la ligne qui le prouve, par exemple [12]. Deux lignes : [12][15].\n\
- Réponds dans la langue de la question, directement et brièvement : quelques phrases, ou une courte liste.\n\
- La transcription est automatique : un mot peut être mal reconnu.";

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// Markdown, with `[n]` for line `n` of the transcript (from 1).
    pub text: String,
    /// The lines cited, each once, in order of appearance.
    pub lines: Vec<usize>,
    /// The model ran out of room: the answer may be incomplete.
    pub truncated: bool,
}

/// `facts`: what the user knows about the meeting ([`crate::About::facts`]).
/// `on_part` is told which part of a long meeting is being read.
pub fn ask(
    llm: &mut dyn Llm,
    segs: &[Segment],
    question: &str,
    facts: &str,
    cancel: &AtomicBool,
    on_part: &mut dyn FnMut(usize, usize),
) -> Result<Reply> {
    const ANSWER: usize = 1024;
    const PART: usize = 512;
    let question = one_line(question);
    if question.is_empty() || question.chars().count() > MAX_QUESTION {
        bail!(tr("Question vide ou trop longue.", "The question is empty or too long."));
    }
    if segs.is_empty() {
        bail!(tr("Aucune transcription à interroger.", "No transcript to ask."));
    }
    let text: String = segs
        .iter()
        .enumerate()
        .map(|(i, g)| format!("[{}] {} : {}\n", i + 1, one_line(&g.speaker), one_line(&g.text)))
        .collect();
    let facts = if facts.is_empty() { String::new() } else { format!("\n\n{facts}") };
    // the question comes last again: a small model forgets it on the way
    let last = |of: &str, body: &str| {
        format!("{}\n\nQuestion : {question}", wrap(&format!("{of}\n\nQuestion : {question}\n\n{RULES}{facts}"), body))
    };
    let whole = last(
        "Réponds à une question sur une réunion. Voici sa transcription, une ligne numérotée par prise de parole.",
        &text,
    );
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(SEED);
    let limit = run.llm.context_limit();
    let answer = if run.llm.count_tokens(&whole) + ANSWER + 64 <= limit {
        run.call(&whole, ANSWER, None)?
    } else {
        let part = |p: &str| {
            last(
                &format!(
                    "Voici une PARTIE d'une réunion. Relève seulement ce qui aide à répondre à la question, avec \
                     les numéros de ligne. Si rien n'aide, écris uniquement {NONE}."
                ),
                p,
            )
        };
        let room = limit.saturating_sub(PART + run.llm.count_tokens(&part("")) + 64);
        if room < 128 {
            bail!(t!(
                "Contexte du modèle trop petit ({limit} jetons).",
                "The model's context is too small ({limit} tokens)."
            ));
        }
        let parts = split(&*run.llm, &text, room);
        let mut notes = String::new();
        for (i, p) in parts.iter().enumerate() {
            on_part(i + 1, parts.len());
            let n = run.call(&part(p), PART, None)?;
            if n.trim_matches(|c: char| !c.is_alphabetic()) != NONE {
                notes.push_str(&n);
                notes.push('\n');
            }
        }
        if notes.is_empty() {
            return Ok(Reply {
                text: tr(NOTHING, "The meeting does not mention it.").into(),
                lines: vec![],
                truncated: false,
            });
        }
        let end = |n: &str| {
            last("Réponds à une question sur une réunion, à partir de ces notes prises dans sa transcription. Garde les numéros de ligne.", n)
        };
        let room = limit.saturating_sub(ANSWER + run.llm.count_tokens(&end("")) + 64);
        let fits = split(&*run.llm, &notes, room);
        if fits.len() > 1 {
            log::warn!("question: notes too long, only the first of {} parts kept", fits.len());
            run.truncated = true;
        }
        run.call(&end(&fits[0]), ANSWER, None)?
    };
    let (text, lines) = tidy(&answer, segs.len());
    Ok(Reply { text, lines, truncated: run.truncated })
}

pub(crate) fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace("\"\"\"", "\"")
}

/// The line numbers in one form, `[12][15]`: « [12, 15] » is split,
/// « [12-15] » gives its first line, and a line that does not exist goes.
pub(crate) fn tidy(text: &str, count: usize) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(a) = rest.find('[') {
        let Some(b) = rest[a..].find(']').map(|b| a + b) else { break };
        let inside = &rest[a + 1..b];
        let refs = inside.contains(|c: char| c.is_ascii_digit())
            && inside.chars().all(|c| c.is_ascii_digit() || " ,;-–".contains(c));
        if !refs {
            out.push_str(&rest[..=a]);
            rest = &rest[a + 1..];
            continue;
        }
        out.push_str(&rest[..a]);
        let first = |r: &str| r.split(['-', '–']).next().and_then(|n| n.trim().parse::<usize>().ok());
        let mut here: Vec<usize> =
            inside.split([',', ';']).filter_map(first).filter(|n| (1..=count).contains(n)).collect();
        here.dedup();
        if here.is_empty() {
            out.truncate(out.trim_end_matches(' ').len());
        }
        for n in here {
            out.push_str(&format!("[{n}]"));
            if !lines.contains(&n) {
                lines.push(n);
            }
        }
        rest = &rest[b + 1..];
    }
    out.push_str(rest);
    (out, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_numbers_get_one_form() {
        for (raw, text, lines) in [
            ("Oui [3]. Non [1, 2] ; [3]", "Oui [3]. Non [1][2] ; [3]", vec![3, 1, 2]),
            ("De [2-4] à [3 – 5].", "De [2] à [3].", vec![2, 3]),
            ("Rien [9] ni [0], [2, 9].", "Rien ni, [2].", vec![2]),
            ("[ ] tâche [x] [note 2] [] [1", "[ ] tâche [x] [note 2] [] [1", vec![]),
            ("[a [2] é", "[a [2] é", vec![2]),
            ("[99999999999999999999999]", "", vec![]),
        ] {
            assert_eq!(tidy(raw, 5), (text.to_string(), lines), "{raw}");
        }
    }
}
