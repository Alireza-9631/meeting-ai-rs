//! The actions of every meeting, read in the minutes: a table or a list under
//! a heading such as « Tâches à accomplir ». No model: what the minutes say.
//!
//! What the user ticks is kept beside, in `actions.json` (`{"done": {key:
//! bool}}`), so the Python app's files do not change. The key is the text of
//! the action: minutes written again keep the ticks of the actions whose words
//! did not change.

use std::path::Path;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::editing::EditError;
use crate::files::write_atomic;
use crate::library;
use crate::search::{fold, words};
use crate::session::{sessions, Session};

pub const ACTIONS: &str = "actions.json";

const TASK: [&str; 9] = ["tache", "taches", "action", "actions", "task", "tasks", "todo", "etapes", "steps"];
const WHO: [&str; 11] = [
    "who",
    "responsable",
    "responsables",
    "qui",
    "porteur",
    "pilote",
    "assigne",
    "assignee",
    "owner",
    "owners",
    "responsible",
];
const DUE: [&str; 10] =
    ["echeance", "echeances", "delai", "delais", "date", "quand", "deadline", "deadlines", "due", "when"];
/// Cells that say nothing.
const EMPTY: [&str; 14] = [
    "not specified",
    "unspecified",
    "not defined",
    "none",
    "n a",
    "",
    "non precise",
    "non precisee",
    "non specifie",
    "non specifiee",
    "non defini",
    "non definie",
    "aucun",
    "aucune",
];

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Action {
    /// Given back by the page to tick it.
    pub key: String,
    pub text: String,
    pub who: String,
    pub due: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Meeting {
    pub id: String,
    pub ts: String,
    pub title: String,
    pub actions: Vec<Action>,
}

/// Letters and digits only, without capitals or accents.
fn key(text: &str) -> String {
    let mut f = Vec::new();
    text.chars().for_each(|c| fold(c, &mut f));
    let f: String = f.into_iter().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    f.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn says(text: &str, list: &[&str]) -> bool {
    words(text).iter().any(|w| list.contains(&w.as_str()))
}

/// Text without its Markdown marks.
fn bare(text: &str) -> String {
    text.replace("**", "").replace("__", "").replace('`', "").trim().trim_matches('*').trim().to_string()
}

/// A cell or a label's value; empty when it says nothing.
fn value(text: &str) -> String {
    let t = bare(text);
    if EMPTY.contains(&key(&t).as_str()) {
        String::new()
    } else {
        t
    }
}

/// The level of a heading and its text; a whole line in bold is one too.
fn heading(line: &str) -> Option<(usize, &str)> {
    let l = line.trim();
    let level = l.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&level) && l[level..].starts_with(' ') {
        return Some((level, l[level..].trim()));
    }
    let b = l.trim_end_matches(':').trim_end();
    let inner = b.strip_prefix("**")?.strip_suffix("**")?;
    (!inner.is_empty() && !inner.contains("**")).then_some((7, inner))
}

/// The indentation of a list item and its text.
fn item(line: &str) -> Option<(usize, &str)> {
    let l = line.trim_start();
    let indent = line[..line.len() - l.len()].chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let mut c = l.chars();
    let rest = match c.next()? {
        '-' | '*' | '+' | '•' => c.as_str(),
        d if d.is_ascii_digit() => l
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .strip_prefix(['.', ')'])
            .filter(|r| r.starts_with(' '))?,
        _ => return None,
    };
    rest.starts_with([' ', '\t']).then(|| (indent, rest.trim()))
}

fn cells(line: &str) -> Option<Vec<&str>> {
    let l = line.trim();
    (l.len() > 1 && l.starts_with('|')).then(|| {
        let l = &l[1..];
        l.strip_suffix('|').unwrap_or(l).split('|').map(str::trim).collect()
    })
}

fn is_rule(line: &str) -> bool {
    line.contains('-') && line.contains('|') && line.trim().chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// « Responsable : Marc » → what it is and what it says.
fn label(text: &str) -> Option<(bool, String)> {
    let t = bare(text);
    let (name, v) = t.split_once(':')?;
    let w = words(name);
    let all = |list: &[&str]| !w.is_empty() && w.iter().all(|x| list.contains(&x.as_str()));
    if all(&WHO) {
        Some((true, value(v)))
    } else if all(&DUE) {
        Some((false, value(v)))
    } else {
        None
    }
}

fn push(out: &mut Vec<Action>, text: &str, who: String, due: String) {
    let (mut text, mut done) = (text.trim(), false);
    if let Some(b) = ["[x]", "[X]", "[ ]"].iter().find(|b| text.starts_with(**b)) {
        done = *b != "[ ]";
        text = text[3..].trim();
    }
    let mut text = bare(text);
    // « Tâche : envoyer… »
    if let Some((name, rest)) = text.split_once(':') {
        let w = words(name);
        if !rest.trim().is_empty() && !w.is_empty() && w.iter().all(|x| TASK.contains(&x.as_str())) {
            text = rest.trim().to_string();
        }
    }
    let key = key(&text);
    let none = ["aucun ", "aucune ", "neant", "rien a ", "no action", "no task"].iter().any(|n| key.starts_with(n));
    if none || EMPTY.contains(&key.as_str()) || out.iter().any(|a| a.key == key) {
        return;
    }
    out.push(Action { key, text, who, due, done });
}

/// The actions of the minutes, in order, each once.
pub fn read(minutes: &str) -> Vec<Action> {
    let lines: Vec<&str> = minutes.lines().collect();
    let mut out = Vec::new();
    // the level of the heading of the part about actions, while inside it
    let mut part: Option<usize> = None;
    // the list: the indentation of its items, and « Marc : » above its own
    let (mut base, mut person) = (None, None::<String>);
    // the last item read is in `out` at this place
    let mut last: Option<usize> = None;
    let mut n = 0;
    while n < lines.len() {
        let line = lines[n];
        n += 1;
        if let Some((level, text)) = heading(line) {
            if says(text, &TASK) || key(text).ends_with("a faire") {
                part = part.filter(|&p| p < level).or(Some(level));
            } else if part.is_some_and(|p| level <= p) {
                part = None;
            }
            (base, person, last) = (None, None, None);
            continue;
        }
        if let (Some(head), true) = (cells(line), lines.get(n).is_some_and(|l| is_rule(l))) {
            n += 1;
            let col = |list: &[&str]| head.iter().position(|h| says(h, list));
            let (task, who, due) = (col(&TASK), col(&WHO), col(&DUE));
            let task = task.or_else(|| {
                let other = |i: usize| Some(i) != who && Some(i) != due && !words(head[i]).is_empty();
                part.and((0..head.len()).find(|&i| other(i)))
            });
            while let Some(row) = lines.get(n).and_then(|l| cells(l)) {
                n += 1;
                let at = |c: Option<usize>| c.and_then(|c| row.get(c)).copied().unwrap_or("");
                if let Some(t) = task {
                    push(&mut out, at(Some(t)), value(at(who)), value(at(due)));
                }
            }
            continue;
        }
        if part.is_none() {
            continue;
        }
        let Some((indent, text)) = item(line) else { continue };
        if indent <= *base.get_or_insert(indent) + 1 {
            person = bare(text).strip_suffix(':').map(|p| p.trim().to_string());
            last = None;
            if person.is_none() {
                let before = out.len();
                push(&mut out, text, String::new(), String::new());
                last = (out.len() > before).then_some(before);
            }
        } else if let Some((is_who, v)) = label(text) {
            // under « Envoyer le devis : » the labels are about that action
            if let Some(p) = person.take() {
                let before = out.len();
                push(&mut out, &p, String::new(), String::new());
                last = (out.len() > before).then_some(before);
            }
            if let Some(a) = last.and_then(|i| out.get_mut(i)) {
                *(if is_who { &mut a.who } else { &mut a.due }) = v;
            }
        } else if let Some(p) = &person {
            push(&mut out, text, p.clone(), String::new());
        }
    }
    out
}

fn ticks(s: &Session) -> Map<String, Value> {
    let v = std::fs::read(s.folder.join(ACTIONS)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    v.and_then(|v| v.get("done")?.as_object().cloned()).unwrap_or_default()
}

pub fn of(s: &Session) -> Vec<Action> {
    let mut list = read(&s.minutes_text().unwrap_or_default());
    if !list.is_empty() {
        let ticks = ticks(s);
        for a in &mut list {
            a.done = ticks.get(&a.key).and_then(Value::as_bool).unwrap_or(a.done);
        }
    }
    list
}

/// The meetings with actions, newest first.
pub fn all(root: &Path) -> Vec<Meeting> {
    let mut out: Vec<Meeting> = sessions(root)
        .iter()
        .map(|s| Meeting { id: s.id(), ts: s.ts().into(), title: s.title().into(), actions: of(s) })
        .filter(|m| !m.actions.is_empty())
        .collect();
    out.sort_by(|a, b| b.ts.cmp(&a.ts));
    out
}

/// Ticks an action, or takes the tick away.
pub fn tick(root: &Path, id: &str, key: &str, done: bool) -> Result<(), EditError> {
    // two quick clicks: one after the other
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let s = library::find(root, id).ok_or(EditError::Missing)?;
    if !of(&s).iter().any(|a| a.key == key) {
        return Err(EditError::Stale);
    }
    let mut t = ticks(&s);
    t.insert(key.into(), json!(done));
    write_atomic(&s.folder.join(ACTIONS), &json!({ "done": t })).map_err(|_| EditError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(minutes: &str) -> Vec<String> {
        read(minutes).iter().map(|a| format!("{}|{}|{}|{}", a.text, a.who, a.due, a.done)).collect()
    }

    #[test]
    fn a_table_as_the_model_writes_it() {
        let m = "### 2. Décisions\n| Décision | Responsable |\n|---|---|\n| Garder le lieu | Zoé |\n\
                 ### 3. Tâches à accomplir, responsables et échéances\n\
                 | Tâche | Responsable(s) suggéré(s) | Échéance / Statut |\n| :--- | :--- | :--- |\n\
                 | **Finaliser les plans** et `signaler` | Équipe (Marc) | Immédiat |\n\
                 | Appeler Léa | non précisé | - |\n| Appeler LEA ! | Zoé | |\n| Aucune tâche | | |\n\n\
                 ### 4. Points en suspens\n- Le budget\n";
        assert_eq!(flat(m), ["Finaliser les plans et signaler|Équipe (Marc)|Immédiat|false", "Appeler Léa|||false"]);
    }

    #[test]
    fn a_table_alone_or_with_other_columns() {
        // « Actions uniquement »: no heading, any order
        let m = "| N° | Échéance | Action | Qui |\n|--|--|--|--|\n| 1 | Lundi | Payer | Zoé |";
        assert_eq!(flat(m), ["Payer|Zoé|Lundi|false"]);
        // in the part about actions the first free column is the action
        let m = "## Actions\n| # | Responsable | Description |\n|--|--|--|\n| 1 | Zoé | Payer |";
        assert_eq!(flat(m), ["Payer|Zoé||false"]);
        // another table elsewhere is not
        assert!(flat("| Sujet | Durée |\n|--|--|\n| Budget | 5 min |").is_empty());
        assert!(flat("## Actionnaires\n- Marc").is_empty());
    }

    #[test]
    fn lists() {
        let m = "**3. Tâches à accomplir**\n*   **Envoyer le devis**\n    *   Responsable : Marc\n    *   **Échéance :** lundi\n\
                 *   Tâche : payer\n    *   détail sans importance\n- [x] Relancer Léa\n1. Écrire 2 pages\n\
                 **4. Points en suspens**\n- Le budget";
        assert_eq!(
            flat(m),
            ["Envoyer le devis|Marc|lundi|false", "payer|||false", "Relancer Léa|||true", "Écrire 2 pages|||false"]
        );
        // grouped by person, sub-headings, and labels under « … : »
        let m = "## Actions\n### Équipe\n- **Marc** :\n  - Payer\n  - Signer\n- Envoyer le devis :\n  - Qui : Zoé\n\
                 ## Divers\n- Rien";
        assert_eq!(flat(m), ["Payer|Marc||false", "Signer|Marc||false", "Envoyer le devis|Zoé||false"]);
        assert_eq!(flat("## À faire\n- Payer"), ["Payer|||false"]);
        let m = "## Tâches\n* Aucune tâche n'a été identifiée.\n";
        assert!(flat(m).is_empty());
    }

    #[test]
    fn odd_text_is_no_crash() {
        for m in ["", "|", "||\n|-|", "## Actions\n|\n| a\n|-|\n| b", "**", "****", "## Actions\n-\n- \n1.\né", "#é"]
        {
            read(m);
        }
    }

    fn meeting(root: &Path, name: &str, ts: &str, minutes: &str) -> Session {
        let mut s = Session::create(root, name, ts).unwrap();
        assert!(s.save_minutes(minutes, false));
        s.release();
        s
    }

    #[test]
    fn ticks_stay_beside_the_minutes() {
        let d = tempfile::tempdir().unwrap();
        let a = meeting(d.path(), "a", "2026-12-01_10-00-00", "## Actions\n- Payer\n- [x] Signer");
        meeting(d.path(), "b", "2026-12-02_10-00-00", "## Actions\n- Payer");
        meeting(d.path(), "c", "2026-12-03_10-00-00", "## Décisions\n- Oui");
        let state = || -> Vec<(String, Vec<bool>)> {
            all(d.path()).iter().map(|m| (m.ts[..10].into(), m.actions.iter().map(|a| a.done).collect())).collect()
        };
        let is = |b: bool, a: [bool; 2]| vec![("2026-12-02".to_string(), vec![b]), ("2026-12-01".into(), a.to_vec())];
        assert_eq!(state(), is(false, [false, true]));
        let before = std::fs::read(a.folder.join("minutes.json")).unwrap();
        tick(d.path(), &a.id(), "payer", true).unwrap();
        tick(d.path(), &a.id(), "signer", false).unwrap();
        assert_eq!(state(), is(false, [true, false]));
        assert_eq!(std::fs::read(a.folder.join("minutes.json")).unwrap(), before);
        // written again: the same words keep their tick
        let mut s = Session::load(&a.folder).unwrap();
        assert!(s.claim() && s.save_minutes("## Tâches\n1. **Payer**\n2. Partir", false));
        s.release();
        assert_eq!(state(), is(false, [true, false]));
        assert_eq!(tick(d.path(), &a.id(), "signer", true), Err(EditError::Stale));
        assert_eq!(tick(d.path(), "..", "payer", true), Err(EditError::Missing));
        // a damaged file loses the ticks, not the list
        std::fs::write(a.folder.join(ACTIONS), "{").unwrap();
        assert_eq!(state(), is(false, [false, false]));
        tick(d.path(), &a.id(), "partir", true).unwrap();
        assert_eq!(state(), is(false, [false, true]));
    }
}
