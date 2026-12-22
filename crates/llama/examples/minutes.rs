//! Writes the minutes of a meeting folder with a GGUF model, streamed.
//!
//!   minutes <model.gguf> <meeting folder> [--limit 4096] [--max-tokens 512] [--cancel-after 3] [--out DIR]
//!           [--seed 1234] [--two] [--prompt "…"]   (participants, words and title: from its session.json)

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use llama::LlamaLlm;
use summary::{summarize_session, Event, Llm, Options};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let flag =
        |name: &str| a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).and_then(|v| v.parse::<f64>().ok());
    let t0 = Instant::now();
    let mut llm = LlamaLlm::load(Path::new(&a[0]), 0.2, 0.9)?;
    if let Some(l) = flag("--limit") {
        llm = llm.with_limit(l as usize);
    }
    let mut opts = Options { two_drafts: a.iter().any(|x| x == "--two") && llm.on_gpu(), ..Default::default() };
    if let Some(n) = flag("--seed") {
        opts.seed = n as u32;
    }
    eprintln!("model loaded in {:.1}s", t0.elapsed().as_secs_f64());
    let mut s = meetingai_core::Session::load(Path::new(&a[1])).expect("not a meeting folder");
    assert!(s.claim(), "meeting in use");
    let cancel = Arc::new(AtomicBool::new(false));
    let cancelled_at = Arc::new(std::sync::Mutex::new(None));
    if let Some(secs) = flag("--cancel-after") {
        let (c, at) = (cancel.clone(), cancelled_at.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs_f64(secs));
            *at.lock().unwrap() = Some(Instant::now());
            c.store(true, Ordering::SeqCst);
        });
    }
    if let Some(m) = flag("--max-tokens") {
        opts.max_tokens = m as usize;
    }
    let prompt = a.iter().position(|x| x == "--prompt").and_then(|i| a.get(i + 1)).cloned().unwrap_or_default();
    let out = a.iter().position(|x| x == "--out").and_then(|i| a.get(i + 1)).map(Path::new);
    let t1 = Instant::now();
    let mut first: Option<f64> = None;
    let r =
        summarize_session(&mut s, &mut llm, &prompt, "", &opts, out.map(|d| (d, "meeting", true)), &cancel, &mut |e| {
            match e {
                Event::Text(t) => {
                    first.get_or_insert(t1.elapsed().as_secs_f64());
                    print!("{t}");
                    std::io::stdout().flush().ok();
                }
                other => eprintln!("[{other:?}]"),
            }
        });
    println!();
    match r {
        Ok(saved) => {
            eprintln!(
                "done in {:.1}s, {} call(s), first word after {:.1}s, truncated: {}",
                t1.elapsed().as_secs_f64(),
                saved.minutes.calls,
                first.unwrap_or(0.0),
                saved.minutes.truncated
            );
            eprintln!("exports: {:?}", saved.exports);
        }
        Err(e) => {
            let ms = cancelled_at.lock().unwrap().map(|at: Instant| at.elapsed().as_secs_f64() * 1000.0);
            eprintln!("stopped: {e:#}{}", ms.map(|m| format!(" ({m:.0} ms after Cancel)")).unwrap_or_default());
        }
    }
    Ok(())
}
