//! The next meeting of a folder: where the last ones left things. The model
//! writes from their minutes; the open tasks come from the list the user
//! ticks, never from the model.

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

/// `list`: newest first. `tasks`: the open ones, with the place of their
/// meeting in the list.
pub fn prepare(llm: &mut dyn Llm, list: &[Source], tasks: &[(usize, String)], cancel: &AtomicBool) -> Result<Reply> {
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(SEED);
    let left = run.llm.context_limit().min(CONTEXT);
    let mut left = left.saturating_sub(run.llm.count_tokens(&wrap(INSTRUCTION, "")) + ANSWER + 64);
    if left < 256 {
        bail!("Contexte du modèle trop petit.");
    }
    let share = left / 2;
    let name = |m: usize| if list[m].name.is_empty() { "sans date" } else { &list[m].name };
    let block = |m: usize, n: usize, minutes: &str| {
        format!("=== Réunion : {} ===\n[{n}] Compte-rendu :\n{}\n\n", name(m), minutes.trim())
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
        bail!("Aucun compte-rendu dans ce dossier.");
    }
    kept.reverse();
    let body: String = kept.iter().enumerate().map(|(i, (m, t))| block(*m, i + 1, t)).collect();
    let answer = run.call(&wrap(INSTRUCTION, &body), ANSWER, None)?;
    let (mut text, numbers) = tidy(&answer, kept.len());
    let mut meetings: Vec<usize> = kept.iter().map(|k| k.0).collect();
    let mut used = numbers;

    text = format!("{}\n\n### Tâches encore ouvertes\n", text.trim());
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
        text.push_str("Aucune.\n");
    } else if tasks.len() > TASKS {
        text.push_str(&format!("\nEt {} autres, sur la page Actions.\n", tasks.len() - TASKS));
    }
    let cited = used.into_iter().map(|n| Cited { number: n, meeting: meetings[n - 1], line: None }).collect();
    Ok(Reply { text, cited, read: kept.len(), truncated: run.truncated })
}
