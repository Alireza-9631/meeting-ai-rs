//! Questions to the real model about every meeting of a folder (only read).
//!
//!   across <meetingai-llm.exe> <model.gguf> <recordings folder> <question>...

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use summary::across::{ask_all, Source};
use summary::remote::RemoteLlm;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(a.len() > 3, "across <meetingai-llm> <model> <recordings folder> <question>...");
    let mut sessions = meetingai_core::session::sessions(Path::new(&a[2]));
    sessions.sort_by(|a, b| b.ts().cmp(a.ts()));
    let list: Vec<Source> = sessions.iter().filter_map(Source::of).collect();
    let mut llm = RemoteLlm::spawn(Path::new(&a[0]), Path::new(&a[1]), 0.2, 0.9)?;
    for q in &a[3..] {
        let t = Instant::now();
        let r = ask_all(&mut llm, &list, q, &AtomicBool::new(false))?;
        println!(
            "\n### {q} ({:.1} s, {} of {} meetings read)\n{}",
            t.elapsed().as_secs_f64(),
            r.read,
            list.len(),
            r.text
        );
        for c in r.cited {
            let m = &list[c.meeting];
            let said = c.line.map_or("minutes".into(), |l| format!("{} : {}", m.segs[l].speaker, m.segs[l].text));
            println!("   [{}] {} — {said}", c.number, m.id);
        }
    }
    Ok(())
}
