//! The next meeting of a folder: where the last ones left things. The model
//! writes from their minutes; the open tasks come from the list the user
//! ticks, never from the model.

use meetingai_core::lang::{tr, w, writes_english};
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};

use crate::across::{Cited, Reply, Source, CONTEXT};
use crate::ask::{one_line, tidy};
use crate::{split, wrap, Llm, Run, SEED};

const ANSWER: usize = 1024;
/// The latest meetings read.
const MEETINGS: usize = 5;
/// Tasks shown; the « Actions » page has them all.
const TASKS: usize = 30;

const INSTRUCTION: &str = "Prépare la prochaine réunion de ce groupe à partir des comptes-rendus de ses dernières \
réunions, de la plus ancienne à la plus récente. Chaque compte-rendu a un numéro entre crochets.\n\n\
Écris en français, en Markdown, avec exactement ces trois titres :\n\
### Dernières décisions\n### Points en suspens\n### À aborder\n\n\
Règles :\n\
- Utilise uniquement ce qui est écrit : n'ajoute aucun fait, nom, date ni engagement.\n\
- Sous chaque titre, une liste de 4 points au plus, les plus importants, 20 mots au plus chacun. S'il n'y a rien, écris « Rien de noté. »\n\
- Si une décision a changé d'une réunion à l'autre, garde la plus récente. Un point réglé depuis n'est plus en suspens.\n\
- « À aborder » : 4 questions courtes à poser pendant la réunion, chacune finissant par « ? », sur ce qui reste à trancher.\n\
- Termine chaque point par le numéro du compte-rendu d'où il vient, par exemple [2].\n\
- Ne liste pas les tâches : elles sont ajoutées ensuite.";

const INSTRUCTION_EN: &str = "Prepare the next meeting of this group from the minutes of its last meetings, from \
the oldest to the most recent. Each set of minutes has a number in square brackets.\n\n\
Write in English, in Markdown, with exactly these three headings:\n\
### Latest decisions\n### Open points\n### To discuss\n\n\
Rules:\n\
- Use only what is written: do not add any fact, name, date or commitment.\n\
- Under each heading, a list of 4 points at most, the most important ones, 20 words at most each. If there is nothing, write \"Nothing noted.\"\n\
- If a decision changed from one meeting to another, keep the latest. A point settled since is no longer open.\n\
- \"To discuss\": 4 short questions to ask during the meeting, each ending with \"?\", about what remains to be decided.\n\
- End each point with the number of the minutes it comes from, for example [2].\n\
- Do not list the tasks: they are added afterwards.";

/// `list`: newest first. `tasks`: the open ones, with the place of their
/// meeting in the list.
pub fn prepare(llm: &mut dyn Llm, list: &[Source], tasks: &[(usize, String)], cancel: &AtomicBool) -> Result<Reply> {
    let instruction = w(INSTRUCTION, INSTRUCTION_EN);
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(SEED);
    let left = run.llm.context_limit().min(CONTEXT);
    let mut left = left.saturating_sub(run.llm.count_tokens(&wrap(instruction, "")) + ANSWER + 64);
    if left < 256 {
        bail!(tr("Contexte du modèle trop petit.", "The model's context is too small."));
    }
    let share = left / 2;
    let name = |m: usize| if list[m].name.is_empty() { w("sans date", "no date") } else { &list[m].name };
    let block = |m: usize, n: usize, minutes: &str| {
        format!(
            "=== {} : {} ===\n[{n}] {} :\n{}\n\n",
            w("Réunion", "Meeting"),
            name(m),
            w("Compte-rendu", "Minutes"),
            minutes.trim()
        )
    };
    let mut kept: Vec<(usize, String)> = Vec::new();
    for (m, s) in list.iter().enumerate().filter(|x| !x.1.minutes.trim().is_empty()).take(MEETINGS) {
        let text = split(&*run.llm, &s.minutes.replace("\"\"\"", "\""), share).into_iter().next().unwrap_or_default();
        let n = run.llm.count_tokens(&block(m, 9, &text));
        if n > left {
            break; // an older one would leave a gap
        }
        left -= n;
        kept.push((m, text));
    }
    if kept.is_empty() {
        bail!(tr("Aucun compte-rendu dans ce dossier.", "No minutes in this folder."));
    }
    kept.reverse();
    let body: String = kept.iter().enumerate().map(|(i, (m, t))| block(*m, i + 1, t)).collect();
    let answer = run.call(&wrap(instruction, &body), ANSWER, None)?;
    let (mut text, numbers) = tidy(&answer, kept.len());
    let mut meetings: Vec<usize> = kept.iter().map(|k| k.0).collect();
    let mut used = numbers;

    text = format!("{}\n\n### {}\n", text.trim(), w("Tâches encore ouvertes", "Tasks still open"));
    for (m, task) in tasks.iter().take(TASKS) {
        let n = meetings.iter().position(|x| x == m).map_or_else(
            || {
                meetings.push(*m);
                meetings.len()
            },
            |i| i + 1,
        );
        if !used.contains(&n) {
            used.push(n);
        }
        text.push_str(&format!("- {} [{n}]\n", one_line(task)));
    }
    if tasks.is_empty() {
        text.push_str(w("Aucune.\n", "None.\n"));
    } else if tasks.len() > TASKS {
        let more = tasks.len() - TASKS;
        text.push_str(&if writes_english() {
            format!("\nAnd {more} more, on the Actions page.\n")
        } else {
            format!("\nEt {more} autres, sur la page Actions.\n")
        });
    }
    let cited = used.into_iter().map(|n| Cited { number: n, meeting: meetings[n - 1], line: None }).collect();
    Ok(Reply { text, cited, read: kept.len(), truncated: run.truncated })
}
