//! Questions to the real model about a meeting folder (only read).
//!
//!   ask <meetingai-llm.exe> <model.gguf> <meeting folder> <question>...

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use meetingai_core::{editing, Session};
use summary::remote::RemoteLlm;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(a.len() > 3, "ask <meetingai-llm> <model> <meeting folder> <question>...");
    let s = Session::load(Path::new(&a[2])).ok_or_else(|| anyhow::anyhow!("no meeting there"))?;
    let segs = editing::segments(&s);
    let t = Instant::now();
    let mut llm = RemoteLlm::spawn(Path::new(&a[0]), Path::new(&a[1]), 0.2, 0.9)?;
    println!("model loaded in {:.1} s, {} lines", t.elapsed().as_secs_f64(), segs.len());
    let facts = summary::About::of(&s, "").facts;
    for q in &a[3..] {
        let t = Instant::now();
        let r = summary::ask::ask(&mut llm, &segs, q, &facts, &AtomicBool::new(false), &mut |i, n| {
            println!("   part {i} of {n}")
        })?;
        println!("\n### {q}  ({:.1} s)\n{}", t.elapsed().as_secs_f64(), r.text);
        for n in r.lines {
            let g = &segs[n - 1];
            println!("   [{n}] {:.0} s {} : {}", g.start, g.speaker, g.text);
        }
    }
    Ok(())
}
