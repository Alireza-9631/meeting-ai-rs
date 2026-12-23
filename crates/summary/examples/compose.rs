//! Texts made by the real model from a meeting's minutes (only read).
//!
//!   compose <meetingai-llm.exe> <model.gguf> <meeting folder> <mail|short|en|es|de>...

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use meetingai_core::Session;
use summary::compose::{compose, Kind};
use summary::remote::RemoteLlm;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(a.len() > 3, "compose <meetingai-llm> <model> <meeting folder> <kind>...");
    let s = Session::load(Path::new(&a[2])).ok_or_else(|| anyhow::anyhow!("no meeting there"))?;
    let minutes = s.minutes_text().unwrap_or_default();
    let facts = summary::About::of(&s, "").facts;
    let mut llm = RemoteLlm::spawn(Path::new(&a[0]), Path::new(&a[1]), 0.2, 0.9)?;
    for k in &a[3..] {
        let kind = Kind::of(k).ok_or_else(|| anyhow::anyhow!("unknown kind {k}"))?;
        let t = Instant::now();
        let r =
            compose(&mut llm, kind, &minutes, &facts, &AtomicBool::new(false), &mut |i, n| println!("part {i}/{n}"))?;
        println!("\n### {} ({:.1} s, cut: {})\n{}", kind.title(), t.elapsed().as_secs_f64(), r.truncated, r.text);
    }
    Ok(())
}
