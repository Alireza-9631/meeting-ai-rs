//! Quality test: checks minutes (or a transcript) against reference facts.
//!
//! A facts file lists what the minutes of one meeting must say (tasks with
//! owner and deadline, decisions, dates, names) and what they must not say
//! (wrong roles, misspelled names). Each fact is a list of word groups: the
//! fact is found when every group has at least one of its words, in one line
//! (`"scope": "line"`, the default: a task's owner and deadline must be in
//! the same table row or bullet) or anywhere (`"scope": "doc"`).
//!
//! Words are compared without case, accents or punctuation, as whole words;
//! a word ending in `*` is a prefix (`recrut*` matches "recrutement").

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct Facts {
    #[serde(default)]
    pub meeting: String,
    pub facts: Vec<Fact>,
    #[serde(default)]
    pub forbidden: Vec<Fact>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Fact {
    pub id: String,
    /// What a person reads in the report.
    pub text: String,
    #[serde(default)]
    pub scope: Scope,
    /// Every group must match; a group matches when one of its words does.
    pub all: Vec<Vec<String>>,
    /// And none of these words may be there (same line, or the document).
    #[serde(default)]
    pub none: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    Line,
    Doc,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub id: String,
    pub text: String,
    /// The line that matched (None: not found, or a whole-document match).
    pub line: Option<String>,
    pub found: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub meeting: String,
    pub found: usize,
    pub total: usize,
    /// found / total, 0 to 100.
    pub score: f64,
    /// Forbidden facts present in the text (invented or wrong).
    pub wrong: usize,
    pub facts: Vec<Hit>,
    pub forbidden: Vec<Hit>,
}

/// Lower case, no accents, every other character but `%` and `|` a space, single spaces,
/// with one space at each end (so " word " finds whole words).
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push(' ');
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' => 'a',
            'ç' => 'c',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' => 'i',
            'ô' | 'ö' | 'ó' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ÿ' => 'y',
            'œ' => {
                out.push('o');
                'e'
            }
            'æ' => {
                out.push('a');
                'e'
            }
            // the edge of a table cell or a list item: a phrase does not go over it
            '|' | ',' | ';' | '/' => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push('|');
                ' '
            }
            // kept: "20 %" is a fact, "20" alone is not
            c if c.is_alphanumeric() || c == '%' => c,
            _ => ' ',
        };
        if c != ' ' || !out.ends_with(' ') {
            out.push(c);
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

/// Does the normalized text contain this word (or phrase, or prefix*)?
fn has(text: &str, word: &str) -> bool {
    let (word, prefix) = match word.strip_suffix('*') {
        Some(w) => (w, true),
        None => (word, false),
    };
    let w = normalize(word);
    if w.trim().is_empty() {
        return false;
    }
    if prefix {
        // " recrut" then any letters
        text.contains(w.trim_end())
    } else {
        text.contains(&w)
    }
}

fn matches(text: &str, fact: &Fact) -> bool {
    !fact.all.is_empty()
        && fact.all.iter().all(|group| group.iter().any(|w| has(text, w)))
        && !fact.none.iter().any(|w| has(text, w))
}

fn check(lines: &[(String, &str)], doc: &str, fact: &Fact) -> Hit {
    let (found, line) = match fact.scope {
        Scope::Doc => (matches(doc, fact), None),
        Scope::Line => match lines.iter().find(|(n, _)| matches(n, fact)) {
            Some((_, raw)) => (true, Some(raw.trim().to_string())),
            None => (false, None),
        },
    };
    Hit { id: fact.id.clone(), text: fact.text.clone(), line, found }
}

pub fn score(facts: &Facts, text: &str) -> Report {
    let lines: Vec<(String, &str)> = text.lines().map(|l| (normalize(l), l)).collect();
    let doc = normalize(text);
    let hits: Vec<Hit> = facts.facts.iter().map(|f| check(&lines, &doc, f)).collect();
    let wrong: Vec<Hit> = facts.forbidden.iter().map(|f| check(&lines, &doc, f)).collect();
    let found = hits.iter().filter(|h| h.found).count();
    let total = hits.len();
    Report {
        meeting: facts.meeting.clone(),
        found,
        total,
        score: if total == 0 { 0.0 } else { 100.0 * found as f64 / total as f64 },
        wrong: wrong.iter().filter(|h| h.found).count(),
        facts: hits,
        forbidden: wrong,
    }
}

/// The report as a person reads it.
pub fn render(r: &Report, name: &str) -> String {
    let mut s = format!("{name}: {}/{} facts ({:.0}%), {} wrong\n", r.found, r.total, r.score, r.wrong);
    for h in &r.facts {
        if h.found {
            s += &format!("  ok      {} {}\n", h.id, h.text);
        } else {
            s += &format!("  MISSING {} {}\n", h.id, h.text);
        }
    }
    for h in r.forbidden.iter().filter(|h| h.found) {
        s += &format!("  WRONG   {} {}", h.id, h.text);
        if let Some(l) = &h.line {
            let short: String = l.chars().take(100).collect();
            s += &format!("  <- \"{short}\"");
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(id: &str, scope: Scope, all: &[&[&str]]) -> Fact {
        Fact {
            id: id.into(),
            text: id.into(),
            scope,
            all: all.iter().map(|g| g.iter().map(|w| w.to_string()).collect()).collect(),
            none: vec![],
        }
    }

    #[test]
    fn normalize_drops_case_accents_and_punctuation() {
        assert_eq!(normalize("**Réunion** : l'Équipe, 14h00 !"), " reunion l equipe | 14h00 ");
        assert_eq!(normalize("Marc|Président |"), " marc | president | ");
        assert_eq!(normalize("Cœur"), " coeur ");
        assert_eq!(normalize("+20 % ou 20%"), " 20 % ou 20% ");
        assert_eq!(normalize(""), " ");
    }

    #[test]
    fn whole_words_unless_prefix() {
        let t = normalize("Le recrutement de Marcel");
        assert!(!has(&t, "marc"));
        assert!(has(&t, "marcel"));
        assert!(has(&t, "recrut*"));
        assert!(!has(&t, "recrut"));
        assert!(has(&t, "Recrutement de"));
        assert!(!has(&t, ""));
        assert!(!has(&t, "*"));
        // « informer Marc | Président » is two cells, not « Marc Président »; nor is a list
        assert!(!has(&normalize("informer Marc | Président |"), "marc president"));
        assert!(!has(&normalize("Président, Marc (commercial)"), "president marc"));
        assert!(has(&normalize("Marc (président)"), "marc president"));
    }

    #[test]
    fn line_scope_needs_every_group_on_one_line() {
        let text = "| Rédiger le compte-rendu | Marc | Fin de semaine |\n| Budget | Nicolas | Prochainement |";
        let f = fact(
            "T1",
            Scope::Line,
            &[&["marc"], &["compte rendu", "proces verbal"], &["fin de semaine", "fin de la semaine"]],
        );
        let facts = Facts { meeting: String::new(), facts: vec![f], forbidden: vec![] };
        let r = score(&facts, text);
        assert_eq!((r.found, r.total), (1, 1));
        assert!(r.facts[0].line.as_deref().unwrap().contains("Marc"));
        // owner on another line: not found in line scope
        let r = score(&facts, "| Rédiger le compte-rendu | Nicolas | Fin de semaine |\nMarc est là");
        assert_eq!(r.found, 0);
        assert_eq!(r.facts[0].line, None);
    }

    #[test]
    fn doc_scope_can_span_lines() {
        let f = fact("D", Scope::Doc, &[&["mardi"], &["4 avril"]]);
        let facts = Facts { meeting: String::new(), facts: vec![f], forbidden: vec![] };
        assert_eq!(score(&facts, "Prochaine réunion : mardi\nle 4 avril").found, 1);
        assert_eq!(score(&facts, "Prochaine réunion : mardi 5 avril").found, 0);
    }

    #[test]
    fn forbidden_facts_count_as_wrong() {
        let facts = Facts {
            meeting: "m".into(),
            facts: vec![fact("A", Scope::Doc, &[&["joséphine"]]), fact("B", Scope::Doc, &[&["absent"]])],
            // X is in the text, Y is not: only X is wrong
            forbidden: vec![fact("X", Scope::Line, &[&["josphine"]]), fact("Y", Scope::Doc, &[&["president marc"]])],
        };
        let r = score(&facts, "Joséphine malade.\nConsulter Josphine sur les bonus.");
        assert_eq!((r.found, r.total, r.wrong), (1, 2, 1));
        assert_eq!(r.score, 50.0);
        let shown = render(&r, "llm");
        assert!(shown.starts_with("llm: 1/2 facts (50%), 1 wrong"));
        assert!(shown.contains("MISSING B"));
        assert!(shown.contains("WRONG   X"));
        assert!(shown.contains("Consulter Josphine"));
        assert!(!shown.contains("WRONG   Y"));
    }

    #[test]
    fn none_words_block_a_match() {
        let mut x = fact("X3", Scope::Line, &[&["recrut*"], &["president"]]);
        x.none = vec!["nicolas".into()];
        let facts = Facts { meeting: String::new(), facts: vec![], forbidden: vec![x] };
        assert_eq!(score(&facts, "| Lancer le recrutement | Le Président |").wrong, 1);
        assert_eq!(score(&facts, "Nicolas lance le recrutement, accepté par le président").wrong, 0);
    }

    #[test]
    fn empty_fact_never_matches_and_no_facts_scores_zero() {
        let facts = Facts { meeting: String::new(), facts: vec![fact("E", Scope::Doc, &[])], forbidden: vec![] };
        assert_eq!(score(&facts, "anything").found, 0);
        let none = Facts { meeting: String::new(), facts: vec![], forbidden: vec![] };
        assert_eq!(score(&none, "anything").score, 0.0);
    }

    #[test]
    fn reads_a_facts_file() {
        let j = r#"{"meeting":"m","facts":[{"id":"A","text":"a","all":[["x"]]},{"id":"B","text":"b","scope":"doc","all":[["y"]]}]}"#;
        let f: Facts = serde_json::from_str(j).unwrap();
        assert_eq!(f.facts[0].scope, Scope::Line);
        assert_eq!(f.facts[1].scope, Scope::Doc);
        assert!(f.forbidden.is_empty());
        assert!(f.facts[0].none.is_empty());
    }
}
