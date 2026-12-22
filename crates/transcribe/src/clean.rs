//! Removes what Whisper invents (todo Q7): subtitle credits written over
//! silence or noise, lines of dots, and loops.
//!
//! Removing real words is worse than leaving an invented line, so: a piece
//! goes only when it is NOTHING BUT known invented phrases, never because it
//! contains one; and loops are looked for inside one utterance only ("Oui."
//! said four times during a meeting is four answers).

use crate::Piece;

/// Without accents, case or punctuation. The first two were seen with
/// large-v3-turbo on silence and key clicks; the others are known from
/// Whisper's training on subtitles.
const INVENTED: &[&str] = &[
    "sous titrage societe radio canada",
    "sous titrage st 501",
    "sous titres realises par la communaute d amara org",
    "sous titres realises para la communaute d amara org",
    "sous titres par la communaute d amara org",
    "merci d avoir regarde cette video",
    "merci d avoir regarde la video",
    "merci d avoir regarde",
    "subtitles by the amara org community",
    "thank you for watching",
    "thanks for watching",
];

/// How many pieces were removed or shortened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Removed {
    pub invented: usize,
    pub repeats: usize,
}

/// Lower case words only: "Sous-titrage ST' 501" → "sous titrage st 501".
fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        let c = match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Only dots or signs, or only invented phrases (one or several).
fn invented(text: &str) -> bool {
    let plain = plain(text);
    let mut rest = plain.as_str();
    while !rest.is_empty() {
        match INVENTED.iter().find_map(|p| rest.strip_prefix(p)) {
            Some(after) => rest = after.trim_start(),
            None => return false,
        }
    }
    true
}

/// Finds `longest` or fewer items repeated in a row at least `times(length)`
/// times, and returns the items to keep as (first copy, last copy) indices.
/// Numbers are never touched ("00 00 00 00" can be a phone number).
fn unloop(keys: &[String], longest: usize, times: fn(usize) -> usize) -> Vec<(usize, usize)> {
    let mut keep = Vec::new();
    let mut i = 0;
    'next: while i < keys.len() {
        for len in 1..=longest.min(keys.len() - i) {
            let one = &keys[i..i + len];
            if one.iter().all(|k| k.is_empty()) || one.iter().any(|k| k.contains(|c: char| c.is_numeric())) {
                continue;
            }
            let copies = keys[i..].chunks_exact(len).take_while(|c| *c == one).count();
            if copies >= times(len) {
                let last = i + (copies - 1) * len;
                keep.extend((0..len).map(|k| (i + k, last + k)));
                i += copies * len;
                continue 'next;
            }
        }
        keep.push((i, i));
        i += 1;
    }
    keep
}

/// A phrase said 4 times in a row, or a word 6 times, is written once.
fn unloop_words(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let keys: Vec<String> = words.iter().map(|w| plain(w)).collect();
    let keep = unloop(&keys, 12, |len| if len == 1 { 6 } else { 4 });
    if keep.len() == words.len() {
        return None;
    }
    let mut out: Vec<&str> = keep.iter().map(|&(first, _)| words[first]).collect();
    // the last copy may carry the full stop
    if let (Some(w), Some(&(_, last))) = (out.last_mut(), keep.last()) {
        *w = words[last];
    }
    Some(out.join(" "))
}

/// The pieces of ONE utterance, without what Whisper invented.
pub fn clean(pieces: Vec<Piece>) -> (Vec<Piece>, Removed) {
    let mut removed = Removed::default();
    let mut kept: Vec<Piece> = Vec::new();
    for mut p in pieces {
        if p.text.trim().is_empty() {
            continue;
        }
        if invented(&p.text) {
            removed.invented += 1;
            continue;
        }
        if let Some(t) = unloop_words(&p.text) {
            p.text = t;
            removed.repeats += 1;
        }
        kept.push(p);
    }
    let keys: Vec<String> = kept.iter().map(|p| plain(&p.text)).collect();
    let keep = unloop(&keys, 3, |_| 4);
    removed.repeats += kept.len() - keep.len();
    (keep.into_iter().map(|(first, _)| kept[first].clone()).collect(), removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(texts: &[&str]) -> Vec<Piece> {
        texts
            .iter()
            .enumerate()
            .map(|(i, t)| Piece { start: i as f64, end: i as f64 + 1.0, text: t.to_string() })
            .collect()
    }

    fn texts(t: &[&str]) -> Vec<String> {
        clean(pieces(t)).0.into_iter().map(|p| p.text).collect()
    }

    #[test]
    fn invented_phrases_are_removed() {
        for t in [
            " Sous-titrage Société Radio-Canada",
            "Sous-titrage ST' 501",
            "Sous-titrage ST’ 501 Sous-titrage ST' 501.",
            "Sous-titres réalisés par la communauté d'Amara.org",
            "Merci d'avoir regardé cette vidéo !",
            "Merci d'avoir regardé !",
            "Thanks for watching!",
            "...",
            " … ",
            "♪♪",
        ] {
            assert_eq!(texts(&[t]), [""; 0], "{t}");
        }
        let (kept, r) = clean(pieces(&["Bonjour.", "...", "Sous-titrage ST' 501", "On commence."]));
        assert_eq!(
            kept.iter().map(|p| (p.start, p.text.as_str())).collect::<Vec<_>>(),
            [(0.0, "Bonjour."), (3.0, "On commence.")]
        );
        assert_eq!(r, Removed { invented: 2, repeats: 0 });
    }

    #[test]
    fn real_sentences_with_the_same_words_stay() {
        for t in [
            "Le sous-titrage de la vidéo est prévu en mars.",
            "Sous-titrage ST' 5012",
            "Merci d'avoir regardé le dossier avant la réunion.",
            "Merci d'avoir regardé cette vidéo, on passe aux questions.",
            "Nicolas a dit merci d'avoir regardé",
            "Merci.",
            "Oui...",
            "20 %",
        ] {
            let (kept, r) = clean(pieces(&[t]));
            assert_eq!((kept[0].text.as_str(), r), (t, Removed::default()));
        }
    }

    #[test]
    fn loops_inside_a_piece_are_written_once() {
        assert_eq!(
            texts(&["Donc, je pense que, je pense que, je pense que, je pense que. Voilà"]),
            ["Donc, je pense que, Voilà"]
        );
        assert_eq!(texts(&["Je ne sais pas, je ne sais pas, je ne sais pas, je ne sais pas."]), ["Je ne sais pas."]);
        assert_eq!(texts(&["non non non non non non"]), ["non"]);
        assert_eq!(clean(pieces(&["non non non non non non"])).1, Removed { invented: 0, repeats: 1 });
    }

    #[test]
    fn people_do_repeat_themselves() {
        for t in [
            "Non, non, non, non, non.",
            "Je sais, je sais, je sais.",
            "C'est le 06 00 00 00 00 00 00 00.",
            "- - - - - - oui",
        ] {
            assert_eq!(texts(&[t]), [t]);
        }
        assert_eq!(texts(&["Oui.", "Oui.", "Oui."]), ["Oui.", "Oui.", "Oui."]);
        assert_eq!(texts(&["Lot 7.", "Lot 7.", "Lot 7.", "Lot 7."]).len(), 4);
    }

    #[test]
    fn looping_pieces_are_written_once() {
        let (kept, r) = clean(pieces(&["Bon.", "On y va.", "on y va", "On y va !", "On y va.", "Merci."]));
        assert_eq!(
            kept.iter().map(|p| (p.start, p.text.as_str())).collect::<Vec<_>>(),
            [(0.0, "Bon."), (1.0, "On y va."), (5.0, "Merci.")]
        );
        assert_eq!(r, Removed { invented: 0, repeats: 3 });
        assert_eq!(
            texts(&["Oui.", "D'accord.", "Oui.", "D'accord.", "Oui.", "D'accord.", "Oui.", "D'accord."]),
            ["Oui.", "D'accord."]
        );
    }
}
