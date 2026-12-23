//! Who speaks when in audio files, and how much of it is right when a
//! `quality/*.speakers.json` file is given:
//!
//! ```text
//! voices <folder of the two models> <audio or .speakers.json>...
//! ```
//! (a .speakers.json is for the audio just before it)

use std::collections::BTreeMap;
use std::path::Path;

use transcribe::voices::{threads, turns, Known, Turn, Work};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let models = speakers::Models::in_dir(Path::new(&a[0])).expect("the two models");
    let w = Work { voices: &models, known: &Known::new(), threads: threads(), book: None };
    let mut found: Vec<Turn> = Vec::new();
    for f in &a[1..] {
        if f.ends_with(".json") {
            score(&found, &serde_json::from_slice(&std::fs::read(f)?)?);
            continue;
        }
        let pcm = audio::decode_16k_mono(Path::new(f))?;
        let t = std::time::Instant::now();
        found = turns(&w, &[&pcm], &|| false)?.remove(0);
        let mut by: BTreeMap<usize, f64> = BTreeMap::new();
        found.iter().for_each(|t| *by.entry(t.voice).or_default() += t.end - t.start);
        let by: Vec<String> = by.values().map(|s| format!("{s:.0}")).collect();
        println!(
            "{f}\n  {:.0} s in {:.1} s: {} voice(s) [{}]",
            pcm.len() as f64 / transcribe::RATE,
            t.elapsed().as_secs_f64(),
            by.len(),
            by.join(" ")
        );
    }
    Ok(())
}

/// Each voice is the person it covers most; right = seconds of the marked
/// passages where that person's voice is found.
fn score(turns: &[Turn], truth: &serde_json::Value) {
    let marked: Vec<(f64, f64, &str)> = truth["turns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t[0].as_f64()?, t[1].as_f64()?, t[2].as_str()?)))
        .collect();
    let mut seen: BTreeMap<(usize, &str), f64> = BTreeMap::new();
    let mut lines = (0, 0);
    let mut kept = Vec::new();
    for &(a, b, who) in &marked {
        let mut here: BTreeMap<usize, f64> = BTreeMap::new();
        for t in turns {
            let s = t.end.min(b) - t.start.max(a);
            if s > 0.0 {
                *seen.entry((t.voice, who)).or_default() += s;
                *here.entry(t.voice).or_default() += s;
            }
        }
        kept.push((a, who, here.into_iter().max_by(|x, y| x.1.total_cmp(&y.1)).map(|x| x.0)));
    }
    let mut person: BTreeMap<usize, (&str, f64)> = BTreeMap::new();
    for (&(v, who), &s) in &seen {
        let p = person.entry(v).or_insert((who, s));
        if s > p.1 {
            *p = (who, s);
        }
    }
    let total: f64 = seen.values().sum();
    let right: f64 = seen.iter().filter(|((v, w), _)| person[v].0 == *w).map(|x| x.1).sum();
    for (a, who, v) in kept {
        lines.1 += 1;
        match v {
            Some(v) if person[&v].0 == who => lines.0 += 1,
            _ => println!("  wrong at {a:.0} s ({who})"),
        }
    }
    println!("  right: {:.1} % of the speech, {} of {} passages; {person:?}", 100.0 * right / total, lines.0, lines.1);
}
