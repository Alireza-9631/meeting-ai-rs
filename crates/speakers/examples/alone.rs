//! One person alone must be one voice: the passages of each person of a
//! `quality/*.speakers.json`, clean, in noise, muffled halfway, and short.
//!
//! ```text
//! alone <folder of the two models> <audio> <speakers.json>
//! ```

use std::path::Path;

use transcribe::voices::{threads, turns, Known, Work};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let models = speakers::Models::in_dir(Path::new(&a[0])).expect("the two models");
    let w = Work { voices: &models, known: &Known::new(), threads: threads(), book: None };
    let pcm = audio::decode_16k_mono(Path::new(&a[1]))?;
    let truth: serde_json::Value = serde_json::from_slice(&std::fs::read(&a[2])?)?;
    let (mut one, mut all) = (0, 0);
    let mut check = |what: String, p: &[f32]| -> anyhow::Result<()> {
        let n = turns(&w, &[p], &|| false)?[0].iter().map(|t| t.voice + 1).max().unwrap_or(0);
        println!("{what}: {:.0} s, {n} voice(s)", p.len() as f64 / 16e3);
        all += 1;
        one += usize::from(n == 1);
        Ok(())
    };
    for who in ["P", "M", "N"] {
        let mut p: Vec<f32> = Vec::new();
        for t in truth["turns"].as_array().into_iter().flatten().filter(|t| t[2] == who) {
            let at = |i: usize| (t[i].as_f64().unwrap_or(0.0) * 16e3) as usize;
            p.extend(&pcm[at(0)..at(1).min(pcm.len())]);
            p.extend(vec![0.0; 16_000]);
        }
        check(format!("{who} clean"), &p)?;
        let rms = (p.iter().map(|x| x * x).sum::<f32>() / p.len() as f32).sqrt();
        for db in [20.0f32, 10.0] {
            let level = rms * 10f32.powf(-db / 20.0) * 3f32.sqrt();
            let mut s = 1u32;
            let noisy: Vec<f32> = p
                .iter()
                .map(|x| {
                    s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    x + level * (s as f32 / 2f32.powi(31) - 1.0)
                })
                .collect();
            check(format!("{who} noise {db} dB"), &noisy)?;
        }
        let mut low = 0.0;
        let half = p.len() / 2;
        let muffled: Vec<f32> = p
            .iter()
            .enumerate()
            .map(|(i, x)| {
                low += 0.25 * (x - low);
                if i > half {
                    low
                } else {
                    *x
                }
            })
            .collect();
        check(format!("{who} muffled halfway"), &muffled)?;
        for s in [15, 30, 60, 90] {
            check(format!("{who} first {s} s"), &p[..(s * 16_000).min(p.len())])?;
        }
    }
    println!("one voice: {one} of {all}");
    Ok(())
}
