//! Text layout and parsing, as the Python app does it.

use crate::lang::english;
use serde::{Deserialize, Serialize};

/// One line of a transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub speaker: String,
    pub text: String,
}

/// `1.5 Mo`, as the Python app shows sizes; `1.5 MB` in English.
pub fn human_size(n: Option<u64>) -> String {
    let Some(n) = n else { return "—".into() };
    let mut v = n as f64;
    let units = if english() { ["B", "KB", "MB", "GB"] } else { ["o", "Ko", "Mo", "Go"] };
    for (i, u) in units.into_iter().enumerate() {
        if v < 1024.0 || i == 3 {
            return if i == 0 { format!("{v:.0} {u}") } else { format!("{v:.1} {u}") };
        }
        v /= 1024.0;
    }
    unreachable!()
}

/// `00:01:02,500` for SRT files.
pub fn srt_time(s: f64) -> String {
    let h = (s / 3600.0).floor() as u64;
    let m = ((s % 3600.0) / 60.0).floor() as u64;
    let ms = ((s - s.trunc()) * 1000.0) as u64;
    format!("{h:02}:{m:02}:{:02},{ms:03}", (s % 60.0) as u64)
}

/// Transcript text: `[mm:ss] Speaker: text` per line. Read back by
/// [`parse_transcript`]; the minutes are written from it.
pub fn render_segments(segs: &[Segment], timestamps: bool) -> String {
    let mut out = String::new();
    for s in segs {
        if timestamps {
            let st = s.start.max(0.0);
            out += &format!("[{:02}:{:02}] ", (st / 60.0).floor() as u64, (st % 60.0).floor() as u64);
        }
        out += &format!("{}: {}\n", s.speaker, s.text);
    }
    out
}

/// Python's `str.splitlines()`: every line break Python knows, `\r\n` as one.
pub fn split_lines(text: &str) -> Vec<&str> {
    let breaks = |c: char| {
        matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}')
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if breaks(c) {
            out.push(&text[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && it.peek().is_some_and(|&(_, n)| n == '\n') {
                it.next();
                start += 1;
            }
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

fn parse_time(inside: &str) -> Option<f64> {
    let parts: Vec<&str> = inside.trim().split(':').collect();
    let int = |s: &str| s.trim().parse::<i64>().ok().map(|v| v as f64);
    let flt = |s: &str| s.trim().parse::<f64>().ok();
    match parts.as_slice() {
        [m, s] => Some(int(m)? * 60.0 + flt(s)?),
        [h, m, s] => Some(int(h)? * 3600.0 + int(m)? * 60.0 + flt(s)?),
        _ => None,
    }
}

/// Lines `[mm:ss] Speaker: text` back to segments (lenient: any text works).
pub fn parse_transcript(text: &str, default_speaker: &str) -> Vec<Segment> {
    let mut segs = Vec::new();
    for line in split_lines(text) {
        let line = line.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let (mut start, mut body) = (0.0, line);
        if let Some(rest) = line.strip_prefix('[') {
            // not a time: the whole line stays the body
            if let Some(close) = rest.find(']') {
                if let Some(t) = parse_time(&rest[..close]) {
                    start = t;
                    body = rest[close + 1..].trim();
                }
            }
        }
        let (mut spk, mut txt) = (default_speaker.to_string(), body.to_string());
        if let Some((head, rest)) = body.split_once(':') {
            let n = head.chars().count();
            if n > 0 && n <= 40 && !head.contains('\t') {
                spk = head.trim().to_string();
                txt = rest.trim().to_string();
            }
        }
        segs.push(Segment { start, end: start, speaker: spk, text: txt });
    }
    segs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, speaker: &str, text: &str) -> Segment {
        Segment { start, end: start, speaker: speaker.into(), text: text.into() }
    }

    #[test]
    fn render_then_parse_round_trips() {
        let segs = vec![seg(5.0, "Moi", "Bonjour"), seg(3725.0, "Autres", "Oui: d'accord")];
        let t = render_segments(&segs, true);
        assert_eq!(t, "[00:05] Moi: Bonjour\n[62:05] Autres: Oui: d'accord\n");
        assert_eq!(parse_transcript(&t, "Inconnu"), segs);
        assert_eq!(render_segments(&segs, false), "Moi: Bonjour\nAutres: Oui: d'accord\n");
        assert_eq!(render_segments(&[], true), "");
    }

    #[test]
    fn parse_is_lenient() {
        let p = parse_transcript("[1:02:03] A: x\r\n\n  \nno speaker here\n[bad] B: y\n[00:07]Moi:z", "?");
        assert_eq!(p[0], seg(3723.0, "A", "x"));
        assert_eq!(p[1], seg(0.0, "?", "no speaker here"));
        assert_eq!(p[2], seg(0.0, "[bad] B", "y"));
        assert_eq!(p[3], seg(7.0, "Moi", "z"));
        assert_eq!(p.len(), 4);
        let long = format!("{}: t", "x".repeat(41));
        assert_eq!(parse_transcript(&long, "?")[0].speaker, "?");
    }

    #[test]
    fn splitlines_like_python() {
        assert_eq!(split_lines("a\r\nb\rc\u{2028}d\n"), ["a", "b", "c", "d"]);
        assert_eq!(split_lines(""), Vec::<&str>::new());
        assert_eq!(split_lines("a\n\nb"), ["a", "", "b"]);
    }

    #[test]
    fn sizes_and_srt() {
        assert_eq!(human_size(None), "—");
        assert_eq!(human_size(Some(512)), "512 o");
        assert_eq!(human_size(Some(1536)), "1.5 Ko");
        assert_eq!(human_size(Some(5 << 40)), "5120.0 Go");
        assert_eq!(srt_time(3723.5), "01:02:03,500");
    }
}
