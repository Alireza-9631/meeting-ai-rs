//! Chapters of each long meeting of a folder, then what its next meeting
//! must know, from the real model (the folder is only read).
//!
//!   next <meetingai-llm.exe> <model.gguf> <recordings folder>

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use meetingai_core::{actions, editing, session::sessions};
use summary::{across::Source, chapters::chapters, prepare::prepare, remote::RemoteLlm};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(a.len() == 3, "next <meetingai-llm> <model> <recordings folder>");
    let mut all = sessions(Path::new(&a[2]));
    all.sort_by(|a, b| b.ts().cmp(a.ts()));
    let mut llm = RemoteLlm::spawn(Path::new(&a[0]), Path::new(&a[1]), 0.2, 0.9)?;
    let go = AtomicBool::new(false);
    for s in &all {
        let segs = editing::segments(s);
        if segs.last().is_none_or(|g| g.end < 600.0) {
            continue;
        }
        let t = Instant::now();
        let list = chapters(&mut llm, &segs, &go, &mut |i, n| println!("part {i} of {n}"));
        println!("\n### {} ({:.1} s)", s.id(), t.elapsed().as_secs_f64());
        match list {
            Ok(list) => {
                list.iter().for_each(|c| println!("{:02}:{:02}  {}", c.start as u32 / 60, c.start as u32 % 60, c.title))
            }
            Err(e) => println!("{e:#}"),
        }
    }
    let (mut list, mut tasks) = (Vec::new(), Vec::new());
    for s in all.iter().filter(|s| s.minutes_text().is_some()) {
        let Some(src) = Source::of(s) else { continue };
        tasks.extend(actions::of(s).into_iter().filter(|a| !a.done).map(|a| (list.len(), a.text)));
        list.push(src);
    }
    let t = Instant::now();
    let r = prepare(&mut llm, &list, &tasks, &go)?;
    println!("\n### Next meeting ({:.1} s, {} read)\n{}", t.elapsed().as_secs_f64(), r.read, r.text);
    r.cited.iter().for_each(|c| println!("[{}] {}", c.number, list[c.meeting].id));
    Ok(())
}
