//! Texts made from the finished minutes: a follow-up e-mail, a short summary,
//! a translation. Only the minutes are given, so what the user corrected in
//! them is what gets sent.

use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};

use crate::{split, wrap, Llm, Run, SEED};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mail,
    Short,
    English,
    Spanish,
    German,
}

impl Kind {
    /// The page's name for it.
    pub fn of(name: &str) -> Option<Self> {
        Some(match name {
            "mail" => Self::Mail,
            "short" => Self::Short,
            "en" => Self::English,
            "es" => Self::Spanish,
            "de" => Self::German,
            _ => return None,
        })
    }

    /// Shown above the text.
    pub fn title(self) -> &'static str {
        match self {
            Self::Mail => "E-mail de suivi",
            Self::Short => "Résumé court",
            Self::English => "Compte-rendu en anglais",
            Self::Spanish => "Compte-rendu en espagnol",
            Self::German => "Compte-rendu en allemand",
        }
    }

    fn language(self) -> Option<&'static str> {
        match self {
            Self::English => Some("anglais"),
            Self::Spanish => Some("espagnol"),
            Self::German => Some("allemand"),
            _ => None,
        }
    }

    fn instruction(self) -> String {
        const ONLY: &str = "Utilise uniquement ce qui est écrit dans le compte-rendu : n'ajoute aucun fait, nom, date \
                            ni engagement.";
        match self.language() {
            Some(l) => format!(
                "Traduis ce compte-rendu de réunion en {l}. Traduis tout, titres et tableaux compris, sans rien résumer \
                 ni ajouter. Garde la même mise en forme Markdown, les noms propres et les chiffres. \
                 Écris uniquement la traduction."
            ),
            None if self == Self::Mail => format!(
                "Rédige l'e-mail de suivi à envoyer aux participants après cette réunion, à partir de son compte-rendu. \
                 {ONLY}\n\
                 - Première ligne : « Objet : » suivi d'un objet court.\n\
                 - Puis « Bonjour à tous, », une phrase d'introduction, les décisions, puis les actions en liste avec \
                 le responsable et l'échéance quand ils sont donnés.\n\
                 - Termine par « Bonne journée, » sans signature ni nom.\n\
                 - Ton professionnel et direct, 200 mots au plus, en français, sans titres ni tableaux.\n\
                 Écris uniquement l'e-mail."
            ),
            None => format!(
                "Résume ce compte-rendu de réunion en français, en 5 phrases au plus, dans un seul paragraphe : \
                 d'abord l'essentiel, puis ce qui est décidé et ce qui reste à faire. {ONLY} \
                 Écris uniquement le résumé."
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub text: String,
    /// The model ran out of room: the end may be missing.
    pub truncated: bool,
}

/// `facts`: as for a question ([`crate::About::facts`]). `on_part` is told
/// which part of long minutes is being translated.
pub fn compose(
    llm: &mut dyn Llm,
    kind: Kind,
    minutes: &str,
    facts: &str,
    cancel: &AtomicBool,
    on_part: &mut dyn FnMut(usize, usize),
) -> Result<Text> {
    let minutes = minutes.replace("\"\"\"", "\"");
    if minutes.trim().is_empty() {
        bail!("Aucun compte-rendu à utiliser.");
    }
    // a translation needs nothing else, and would copy the facts
    let facts = if facts.is_empty() || kind.language().is_some() { String::new() } else { format!("\n\n{facts}") };
    let instruction = format!("{}{facts}", kind.instruction());
    let mut run = Run { llm, cancel, truncated: false, calls: 0 };
    run.llm.set_seed(SEED);
    let left = run.llm.context_limit().saturating_sub(run.llm.count_tokens(&wrap(&instruction, "")) + 64);
    let text = if kind.language().is_some() {
        // a translation is about as long as its text: 2 of 5 parts for the
        // text, 3 for what is written
        let room = left * 2 / 5;
        if room < 128 {
            bail!("Contexte du modèle trop petit.");
        }
        let parts = split(&*run.llm, &minutes, room);
        let mut out = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            if parts.len() > 1 {
                on_part(i + 1, parts.len());
            }
            out.push(run.call(&wrap(&instruction, p), left - room, None)?);
        }
        out.join("\n\n")
    } else {
        const ANSWER: usize = 1024;
        if run.llm.count_tokens(&minutes) + ANSWER > left {
            bail!("Compte-rendu trop long pour ce texte.");
        }
        run.call(&wrap(&instruction, &minutes), ANSWER, None)?
    };
    Ok(Text { text: bare(&text).to_string(), truncated: run.truncated })
}

/// Without the quotes or the code fence a model likes to put around.
fn bare(text: &str) -> &str {
    let t = text.trim().trim_start_matches("\"\"\"").trim_end_matches("\"\"\"").trim();
    let inside = t.strip_prefix("```").and_then(|r| r.strip_suffix("```")).and_then(|r| r.split_once('\n'));
    inside.map_or(t, |(_, body)| body.trim())
}
