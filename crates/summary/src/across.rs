//! A question to all the meetings. They do not fit in one call, so the ones
//! that share words with the question are chosen first (then the latest),
//! with their minutes and the lines around those words. Each piece has a
//! number, which the model puts in its answer: `[3]`.

use meetingai_core::lang::tr;
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};
use meetingai_core::text::Segment;
use meetingai_core::{editing, search, Session};

use crate::about::date;
use crate::ask::{one_line, tidy, MAX_QUESTION};
use crate::{split, wrap, Llm, Run, SEED};

/// Enough for about ten meetings, and answered in seconds on a card.
pub(crate) const CONTEXT: usize = 16_384;
const ANSWER: usize = 1024;
/// Transcript lines shown for one meeting, neighbours included.
const LINES: usize = 24;
/// Words that say nothing about the subject (folded).
const COMMON: &str = "le la les un une des du de et ou où est sont etait ete etre avoir ont avons quel quelle quels \
quelles que qui quoi quand comment combien pourquoi dans sur pour par avec sans entre vers chez nous vous ils elles \
elle il on se sa son ses leur leurs notre nos votre vos mon ma mes ce cet cette ces ne pas plus moins au aux en dit \
fait faire parle parler reunion reunions dernier derniere derniers dernieres toutes tous tout toute the of and to in \
is are was what who when how did do does we our";

/// What is read of a meeting.
pub struct Source {
    pub id: String,
    /// « Budget 2027, mardi 22 décembre 2026 ».
    pub name: String,
    pub minutes: String,
    pub segs: Vec<Segment>,
}

impl Source {
    /// None: nothing to read in it.
    pub fn of(s: &Session) -> Option<Self> {
        let (minutes, segs) = (s.minutes_text().unwrap_or_default(), editing::segments(s));
        if minutes.is_empty() && segs.is_empty() {
            return None;
        }
        // an import is dated by the day it was imported
        let imported = s.data.get("imported") == Some(&serde_json::Value::Bool(true));
        let day = date(s.ts()).filter(|_| !imported);
        let name = [Some(one_line(s.title())).filter(|t| !t.is_empty()), day];
        let name = name.into_iter().flatten().collect::<Vec<_>>().join(", ");
        Some(Self { id: s.id(), name, minutes, segs })
    }
}

/// What a number of the answer stands for.
#[derive(Debug, Clone, PartialEq)]
pub struct Cited {
    pub number: usize,
    /// Its place in the list given.
    pub meeting: usize,
    /// The line of its transcript; None: its minutes.
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// Markdown, with `[n]` for the pieces cited.
    pub text: String,
    pub cited: Vec<Cited>,
    /// Meetings given to the model: the others were not read.
    pub read: usize,
    pub truncated: bool,
}

/// The beginnings of the words that matter: « décidé » finds « décision ».
fn stems(question: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in search::words(question) {
        if COMMON.split_whitespace().any(|c| c == w) {
            continue;
        }
        let n = w.chars().count();
        let keep = if n >= 7 {
            n - 2
        } else if n >= 5 {
            n - 1
        } else {
            n
        };
        let stem: String = w.chars().take(keep).collect();
        if !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// Which stems begin a word of `text`.
fn hits(text: &str, stems: &[String]) -> Vec<bool> {
    let words = search::all_words(text);
    stems.iter().map(|s| words.iter().any(|w| w.starts_with(s.as_str()))).collect()
}

/// `list`: newest first.
pub fn ask_all(llm: &mut dyn Llm, list: &[Source], question: &str, cancel: &AtomicBool) -> Result<Reply> {
    let question = one_line(question);
    if question.is_empty() || question.chars().count() > MAX_QUESTION {
        bail!(tr("Question vide ou trop longue.", "The question is empty or too long."));
    }
    if list.is_empty() {
        bail!(tr("Aucune réunion à interroger.", "No meeting to ask."));
    }
    let instruction = format!(
        "Réponds à une question sur plusieurs réunions. Voici des extraits, de la réunion la plus ancienne à la plus \
         récente. Chaque compte-rendu et chaque ligne dite a un numéro entre crochets.\n\nQuestion : {question}\n\n\
         Règles :\n\
         - Utilise uniquement ces extraits. S'ils ne permettent pas de répondre, dis-le en une phrase, sans deviner.\n\
         - Après chaque fait, mets entre crochets le numéro de l'extrait qui le prouve, par exemple [2].\n\
         - Dis de quelle réunion vient chaque fait (sa date ou son titre). Si une décision a changé d'une réunion à \
         l'autre, donne la plus récente et dis ce qui a changé.\n\
         - Réponds dans la langue de la question, directement et brièvement : quelques phrases, ou une courte liste.\n\
         - Les transcriptions sont automatiques : un mot peut être mal reconnu."
    );
    let whole = |body: &str| format!("{}\n\nQuestion : {question}", wrap(&instruction, body));
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(SEED);
    let mut left = run.llm.context_limit().min(CONTEXT).saturating_sub(run.llm.count_tokens(&whole("")) + ANSWER + 64);
    if left < 256 {
        bail!(tr("Contexte du modèle trop petit.", "The model's context is too small."));
    }

    // a rare word says more than one of every meeting
    let stems = stems(&question);
    let found: Vec<(Vec<bool>, Vec<Vec<bool>>)> = list
        .iter()
        .map(|m| {
            let lines: Vec<_> = m.segs.iter().map(|g| hits(&format!("{} {}", g.speaker, g.text), &stems)).collect();
            (hits(&format!("{} {}", m.name, m.minutes), &stems), lines)
        })
        .collect();
    let has = |m: usize, w: usize| found[m].0[w] || found[m].1.iter().any(|l| l[w]);
    let weight: Vec<f64> = (0..stems.len())
        .map(|w| {
            let n = (0..list.len()).filter(|&m| has(m, w)).count();
            (1.0 + list.len() as f64 / n.max(1) as f64).ln()
        })
        .collect();
    let score = |m: usize| -> f64 {
        (0..stems.len())
            .map(|w| {
                if found[m].0[w] {
                    weight[w] * 1.5
                } else if has(m, w) {
                    weight[w]
                } else {
                    0.0
                }
            })
            .sum()
    };
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by(|&a, &b| score(b).total_cmp(&score(a))); // stable: the newest first among equals

    // the text of each meeting kept: its minutes, then lines of what was said
    let share = left / 3;
    let mut kept: Vec<(usize, String, Vec<usize>)> = Vec::new();
    for m in order {
        let s = &list[m];
        let minutes =
            split(&*run.llm, &s.minutes.replace("\"\"\"", "\""), share).into_iter().next().unwrap_or_default();
        let lines = around(&found[m].1, &weight);
        if minutes.trim().is_empty() && lines.is_empty() {
            continue;
        }
        // the numbers, not known yet, are counted as a wide one
        let text = block(&s.name, &minutes, &lines, &s.segs, &mut 9000);
        let n = run.llm.count_tokens(&text);
        if n <= left {
            left -= n;
            kept.push((m, minutes, lines));
        }
    }
    if kept.is_empty() {
        bail!(tr("Aucune réunion à interroger.", "No meeting to ask."));
    }
    kept.sort_by_key(|k| std::cmp::Reverse(k.0));
    let (mut body, mut pieces, mut number) = (String::new(), Vec::new(), 0);
    for (m, minutes, lines) in &kept {
        body.push_str(&block(&list[*m].name, minutes, lines, &list[*m].segs, &mut number));
        if !minutes.trim().is_empty() {
            pieces.push((*m, None));
        }
        pieces.extend(lines.iter().map(|&l| (*m, Some(l))));
    }
    let answer = run.call(&whole(&body), ANSWER, None)?;
    let (text, numbers) = tidy(&answer, pieces.len());
    let cited =
        numbers.into_iter().map(|n| Cited { number: n, meeting: pieces[n - 1].0, line: pieces[n - 1].1 }).collect();
    Ok(Reply { text, cited, read: kept.len(), truncated: run.truncated })
}

/// The best lines and the one before and after each, in order.
fn around(lines: &[Vec<bool>], weight: &[f64]) -> Vec<usize> {
    let value = |l: &[bool]| -> f64 { l.iter().zip(weight).filter(|x| *x.0).map(|x| x.1).sum() };
    let mut best: Vec<(usize, f64)> =
        lines.iter().enumerate().map(|(i, l)| (i, value(l))).filter(|x| x.1 > 0.0).collect();
    best.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut out = std::collections::BTreeSet::new();
    for (i, _) in best {
        if out.len() + 3 > LINES {
            break;
        }
        out.extend(i.saturating_sub(1)..=(i + 1).min(lines.len() - 1));
    }
    out.into_iter().collect()
}

fn block(name: &str, minutes: &str, lines: &[usize], segs: &[Segment], number: &mut usize) -> String {
    let mut out = format!("=== Réunion : {} ===\n", if name.is_empty() { "sans date" } else { name });
    if !minutes.trim().is_empty() {
        *number += 1;
        out.push_str(&format!("[{number}] Compte-rendu :\n{}\n", minutes.trim()));
    }
    for &l in lines {
        *number += 1;
        out.push_str(&format!("[{number}] {} : {}\n", one_line(&segs[l].speaker), one_line(&segs[l].text)));
    }
    out.push('\n');
    out
}
