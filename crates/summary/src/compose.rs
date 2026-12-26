//! Texts made from the finished minutes: a follow-up e-mail, a short summary,
//! a translation. Only the minutes are given, so what the user corrected in
//! them is what gets sent.

use meetingai_core::lang::{tr, writes_english};
use std::sync::atomic::AtomicBool;

use anyhow::{bail, Result};

use crate::{split, wrap, Llm, Run, SEED};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mail,
    Short,
    French,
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
            "fr" => Self::French,
            "en" => Self::English,
            "es" => Self::Spanish,
            "de" => Self::German,
            _ => return None,
        })
    }

    /// Shown above the text.
    pub fn title(self) -> &'static str {
        match self {
            Self::Mail => tr("E-mail de suivi", "Follow-up e-mail"),
            Self::Short => tr("Résumé court", "Short summary"),
            Self::French => tr("Compte-rendu en français", "Minutes in French"),
            Self::English => tr("Compte-rendu en anglais", "Minutes in English"),
            Self::Spanish => tr("Compte-rendu en espagnol", "Minutes in Spanish"),
            Self::German => tr("Compte-rendu en allemand", "Minutes in German"),
        }
    }

    fn language(self) -> Option<&'static str> {
        match self {
            Self::French => Some("français"),
            Self::English => Some("anglais"),
            Self::Spanish => Some("espagnol"),
            Self::German => Some("allemand"),
            _ => None,
        }
    }

    fn instruction(self) -> String {
        const ONLY: &str = "Utilise uniquement ce qui est écrit dans le compte-rendu : n'ajoute aucun fait, nom, date \
                            ni engagement.";
        const ONLY_EN: &str = "Use only what is written in the minutes: do not add any fact, name, date or commitment.";
        match self.language() {
            None if writes_english() && self == Self::Mail => format!(
                "Write the follow-up e-mail to send to the participants after this meeting, from its minutes. {ONLY_EN}\n\
                 - First line: \"Subject:\" followed by a short subject.\n\
                 - Then \"Hello everyone,\", one sentence of introduction, the decisions, then the actions as a list with \
                 the owner and the deadline when they are given.\n\
                 - End with \"Best regards,\" without a signature or a name.\n\
                 - Professional and direct tone, 200 words at most, in English, without headings or tables.\n\
                 Write only the e-mail."
            ),
            None if writes_english() => format!(
                "Summarise these meeting minutes in English, in 5 sentences at most, in a single paragraph: \
                 first the essential, then what is decided and what remains to be done. {ONLY_EN} \
                 Write only the summary."
            ),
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
        bail!(tr("Aucun compte-rendu à utiliser.", "No minutes to use."));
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
            bail!(tr("Contexte du modèle trop petit.", "The model's context is too small."));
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
            bail!(tr("Compte-rendu trop long pour ce texte.", "The minutes are too long for this text."));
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
