//! Search in what was said and in the minutes. Capitals and accents do not
//! count, and a word may be only begun: « reunion bud » finds « Réunion » and
//! « budget ».

use std::path::Path;

use serde::Serialize;

use crate::editing::segments;
use crate::session::sessions;

/// Passages shown for a meeting.
const SHOWN: usize = 3;
/// Characters kept on each side of the first word found.
const AROUND: usize = 70;
const WORDS: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Passage {
    /// The line of the transcript; None: in the minutes.
    pub line: Option<usize>,
    pub start: f64,
    pub speaker: String,
    /// The text around, in pieces: (text, is a word searched for).
    pub text: Vec<(String, bool)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    pub id: String,
    /// For each word: is it in this meeting? The page adds the title and the
    /// date, which it writes itself.
    pub has: Vec<bool>,
    /// The passages with the most words, in order.
    pub passages: Vec<Passage>,
    /// As good, but not shown.
    pub more: usize,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Results {
    pub words: Vec<String>,
    pub meetings: Vec<Found>,
}

/// A character without capitals or accents (none for a loose accent).
pub(crate) fn fold(c: char, out: &mut Vec<char>) {
    for c in c.to_lowercase() {
        match c {
            '\u{300}'..='\u{36f}' => {}
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'œ' => out.extend(['o', 'e']),
            'æ' => out.extend(['a', 'e']),
            c => out.push(c),
        }
    }
}

/// Every word of a text, folded.
pub fn all_words(text: &str) -> Vec<String> {
    let mut f = Vec::new();
    text.chars().for_each(|c| fold(c, &mut f));
    let f: String = f.into_iter().collect();
    f.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// The words of a search, folded; single letters say nothing.
pub fn words(query: &str) -> Vec<String> {
    let mut f = Vec::new();
    query.chars().for_each(|c| fold(c, &mut f));
    let f: String = f.into_iter().collect();
    let mut out: Vec<String> = Vec::new();
    for w in f.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 1) {
        if out.len() < WORDS && !out.iter().any(|o| o == w) {
            out.push(w.into());
        }
    }
    out
}

/// Where the words begin a word of `text`: (word, from, to) in characters.
fn matches(text: &[char], words: &[Vec<char>]) -> Vec<(usize, usize, usize)> {
    let (mut folded, mut at) = (Vec::new(), Vec::new());
    for (i, &c) in text.iter().enumerate() {
        fold(c, &mut folded);
        at.resize(folded.len(), i);
    }
    let mut out = Vec::new();
    for i in 0..folded.len() {
        if i > 0 && folded[i - 1].is_alphanumeric() {
            continue;
        }
        for (w, word) in words.iter().enumerate() {
            if folded[i..].starts_with(word) {
                out.push((w, at[i], at[i + word.len() - 1] + 1));
            }
        }
    }
    out
}

/// The text around the first word found, cut between words.
fn around(text: &[char], found: &[(usize, usize, usize)]) -> Vec<(String, bool)> {
    let (first, last) = (found[0].1, found[0].2);
    let mut from = first.saturating_sub(AROUND);
    if from > 0 {
        from = (from..first).find(|&i| text[i].is_whitespace()).map_or(first, |i| i + 1);
    }
    let mut to = (last + AROUND).min(text.len());
    if to < text.len() {
        to = (last..to).rev().find(|&i| text[i].is_whitespace()).unwrap_or(last);
    }
    let mut marked = vec![false; text.len()];
    for f in found {
        marked[f.1..f.2].fill(true);
    }
    let mut out: Vec<(String, bool)> = Vec::new();
    if from > 0 {
        out.push(("… ".into(), false));
    }
    for i in from..to {
        match out.last_mut() {
            Some(p) if p.1 == marked[i] => p.0.push(text[i]),
            _ => out.push((text[i].into(), marked[i])),
        }
    }
    if to < text.len() {
        out.push((" …".into(), false));
    }
    out
}

/// A line of the minutes without its Markdown marks.
fn bare(line: &str) -> String {
    let l = line.trim().trim_start_matches(['#', '>', '-', '*', '+', ' ']).trim_matches(['|', ' ']);
    l.replace("**", "").replace('`', "").replace('|', "·")
}

pub fn search(root: &Path, query: &str) -> Results {
    let list = words(query);
    if list.is_empty() {
        return Results::default();
    }
    let chars: Vec<Vec<char>> = list.iter().map(|w| w.chars().collect()).collect();
    let mut meetings = Vec::new();
    for s in sessions(root) {
        let mut has = vec![false; list.len()];
        let mut best = 0;
        let mut all: Vec<(usize, Passage)> = Vec::new();
        let mut look = |text: &str, line: Option<usize>, start: f64, speaker: &str| {
            let text: Vec<char> = text.chars().collect();
            let found = matches(&text, &chars);
            if found.is_empty() {
                return;
            }
            let mut here = vec![false; chars.len()];
            for f in &found {
                here[f.0] = true;
                has[f.0] = true;
            }
            let n = here.iter().filter(|h| **h).count();
            // the poorer ones are never shown: no need to cut them
            if n >= best {
                best = n;
                all.push((n, Passage { line, start, speaker: speaker.into(), text: around(&text, &found) }));
            }
        };
        for l in s.minutes_text().unwrap_or_default().lines() {
            look(&bare(l), None, 0.0, "");
        }
        let segs = segments(&s);
        for (i, g) in segs.iter().enumerate() {
            look(&g.text, Some(i), g.start, &g.speaker);
        }
        // a name counts, but every line of that person is no passage
        for g in &segs {
            for m in matches(&g.speaker.chars().collect::<Vec<_>>(), &chars) {
                has[m.0] = true;
            }
        }
        if !has.contains(&true) {
            continue;
        }
        let mut passages: Vec<Passage> = all.into_iter().filter(|p| p.0 == best).map(|p| p.1).collect();
        let more = passages.len().saturating_sub(SHOWN);
        passages.truncate(SHOWN);
        meetings.push(Found { id: s.id(), has, passages, more });
    }
    Results { words: list, meetings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use serde_json::json;

    fn meeting(root: &Path, name: &str, lines: &[(&str, &str)], minutes: &str) {
        let mut s = Session::create(root, name, "2026-12-01_10-00-00").unwrap();
        let segs: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| json!({"start": i * 10, "end": i * 10 + 5, "speaker": l.0, "text": l.1}))
            .collect();
        assert!(s.save_transcript("x", &json!(segs)));
        if !minutes.is_empty() {
            assert!(s.save_minutes(minutes, false));
        }
        s.release();
    }

    fn flat(p: &Passage) -> String {
        p.text.iter().map(|t| if t.1 { format!("[{}]", t.0) } else { t.0.clone() }).collect()
    }

    #[test]
    fn words_are_folded_and_split() {
        assert_eq!(words("  L'Été, RÉUNION d’œuvre été 20 000 €"), ["ete", "reunion", "oeuvre", "20", "000"]);
        assert_eq!(words("e\u{301}te\u{301}"), ["ete"]);
        assert!(words("a ? €").is_empty());
        assert_eq!(words(&"ab1 ab2 ab3 ".repeat(9)).len(), 3);
    }

    #[test]
    fn lines_and_minutes_are_found() {
        let d = tempfile::tempdir().unwrap();
        let lines =
            [("Zoé", "Le budget est serré."), ("Marc", "Martin parle."), ("Zoé", "Le BUDGET de la réunion d'été !")];
        meeting(d.path(), "a", &lines, "## Décisions\n- Le **budget** est `validé`\n| Été | Zoé |\n|---|---|");
        meeting(d.path(), "b", &[("Moi", "Rien.")], "");
        let r = search(d.path(), "budg");
        assert_eq!((r.words.len(), r.meetings.len()), (1, 1));
        let m = &r.meetings[0];
        let texts: Vec<String> = m.passages.iter().map(flat).collect();
        assert_eq!(texts, ["Le [budg]et est validé", "Le [budg]et est serré.", "Le [BUDG]ET de la réunion d'été !"]);
        let at: Vec<_> = m.passages.iter().map(|p| (p.line, p.start, p.speaker.as_str())).collect();
        assert_eq!(at, [(None, 0.0, ""), (Some(0), 0.0, "Zoé"), (Some(2), 20.0, "Zoé")]);
        // the passages with both words only
        let m = &search(d.path(), "ete budget").meetings[0];
        assert_eq!(m.passages.iter().map(flat).collect::<Vec<_>>(), ["Le [BUDGET] de la réunion d'[été] !"]);
        // a word of another meeting: said, for the page to decide
        assert_eq!(search(d.path(), "budget absent").meetings[0].has, [true, false]);
        // the start of a word, not its middle
        assert!(search(d.path(), "udget").meetings.is_empty());
        assert_eq!(flat(&search(d.path(), "ete zoe").meetings[0].passages[0]), "[Été] · [Zoé]");
    }

    #[test]
    fn a_name_counts_without_filling_the_passages() {
        let d = tempfile::tempdir().unwrap();
        meeting(d.path(), "a", &[("Zoé", "Oui."), ("Zoé", "Le plan.")], "");
        let r = search(d.path(), "zoe");
        assert_eq!((r.meetings[0].has.clone(), r.meetings[0].passages.len()), (vec![true], 0));
        let r = search(d.path(), "zoe plan");
        assert_eq!((r.meetings[0].has.clone(), flat(&r.meetings[0].passages[0])), (vec![true; 2], "Le [plan].".into()));
    }

    #[test]
    fn three_passages_and_the_number_left() {
        let d = tempfile::tempdir().unwrap();
        meeting(d.path(), "a", &[("Moi", "le plan"); 5], "");
        let m = &search(d.path(), "plan").meetings[0];
        assert_eq!((m.passages.len(), m.more), (3, 2));
    }

    #[test]
    fn long_lines_are_cut_between_words() {
        let d = tempfile::tempdir().unwrap();
        let long = format!("{}cœur {}", "avant ".repeat(40), "après ".repeat(40));
        meeting(d.path(), "a", &[("Moi", &long), ("Moi", &"x".repeat(500))], "");
        let t = flat(&search(d.path(), "coeur").meetings[0].passages[0]);
        assert!(t.starts_with("… avant ") && t.ends_with("après …") && t.contains(" [cœur] après"), "{t}");
        assert!(t.chars().count() < 160, "{t}");
        assert_eq!(flat(&search(d.path(), "xx").meetings[0].passages[0]), "[xx] …");
    }
}
