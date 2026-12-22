//! The helper-process protocol: the real client against the real server,
//! joined by pipes, with a fake model (no llama.cpp, no process).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use summary::remote::{serve, RemoteLlm};
use summary::{summarize, Event, Generation, Llm, Options, Stop};

/// Words of the prompt, written one by one; `slow` waits for cancel.
struct Echo {
    slow: bool,
    seed: u32,
    prompts: Arc<Mutex<Vec<String>>>,
}

impl Llm for Echo {
    fn name(&self) -> String {
        "echo-9b".into()
    }
    fn on_gpu(&self) -> bool {
        !self.slow
    }
    fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }
    fn context_limit(&self) -> usize {
        4096
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
    fn generate(
        &mut self,
        prompt: &str,
        max: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generation> {
        self.prompts.lock().unwrap().push(prompt.to_string());
        if prompt == "boom" {
            bail!("plus de mémoire GPU");
        }
        // "silence:<ms> …" says nothing for a while first (a long prompt on
        // the CPU); "deaf …" then works 10 s without looking at cancel
        if let Some(ms) = prompt.strip_prefix("silence:").and_then(|r| r.split_whitespace().next()) {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
        }
        if prompt == "tirage" {
            return Ok(Generation { text: self.seed.to_string(), stop: Stop::End });
        }
        let mut text = String::new();
        for w in prompt.split_whitespace().take(max) {
            let piece = format!("{w} ");
            on_text(&piece);
            text.push_str(&piece);
        }
        if prompt.starts_with("deaf") {
            std::thread::sleep(Duration::from_secs(10));
        }
        if self.slow {
            while !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            return Ok(Generation { text, stop: Stop::Cancelled });
        }
        let stop = if prompt.split_whitespace().count() > max { Stop::Length } else { Stop::End };
        Ok(Generation { text, stop })
    }
}

struct Pair {
    llm: RemoteLlm,
    server: JoinHandle<Result<()>>,
    prompts: Arc<Mutex<Vec<String>>>,
    loaded: Arc<Mutex<Vec<(String, f32, f32)>>>,
}

fn pair(slow: bool) -> Result<Pair> {
    let (from_client, to_server) = std::io::pipe()?;
    let (from_server, to_client) = std::io::pipe()?;
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let loaded = Arc::new(Mutex::new(Vec::new()));
    let (p, l) = (prompts.clone(), loaded.clone());
    let server = std::thread::spawn(move || {
        serve(from_client, to_client, &mut |model: &Path, t, top| {
            l.lock().unwrap().push((model.to_string_lossy().into_owned(), t, top));
            if model.ends_with("absent.gguf") {
                bail!("Modèle introuvable : absent.gguf");
            }
            Ok(Box::new(Echo { slow, seed: 0, prompts: p.clone() }) as Box<dyn Llm>)
        })
    });
    let llm = RemoteLlm::connect(Box::new(to_server), Box::new(from_server), Path::new("models/qwen.gguf"), 0.35, 0.8)?;
    Ok(Pair { llm, server, prompts, loaded })
}

#[test]
fn load_count_and_generate_go_through() {
    let mut p = pair(false).unwrap();
    assert_eq!(p.loaded.lock().unwrap().as_slice(), [("models/qwen.gguf".to_string(), 0.35, 0.8)]);
    assert_eq!((p.llm.name(), p.llm.context_limit()), ("echo-9b".to_string(), 4096));
    assert_eq!(p.llm.count_tokens("un deux trois"), 3);
    let mut seen = String::new();
    let g = p.llm.generate("Bonjour à tous", 10, &AtomicBool::new(false), &mut |t| seen.push_str(t)).unwrap();
    assert_eq!(g, Generation { text: "Bonjour à tous ".into(), stop: Stop::End });
    assert_eq!(seen, "Bonjour à tous ", "the pieces arrive as they are written");
    let g = p.llm.generate("a b c d", 2, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(g.stop, Stop::Length);
    // accents, quotes and new lines survive the trip
    let tricky = "« Réunion » \"ok\"\nligne 2\t\\";
    p.llm.generate(tricky, 50, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(p.prompts.lock().unwrap().last().unwrap(), tricky);
    drop(p.llm); // sends quit
    p.server.join().unwrap().unwrap();
}

#[test]
fn cancel_reaches_the_model_at_once() {
    let mut p = pair(true).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let t0 = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        c.store(true, Ordering::SeqCst);
    });
    let g = p.llm.generate("un deux", 10, &cancel, &mut |_| {}).unwrap();
    assert_eq!(g.stop, Stop::Cancelled);
    assert!(t0.elapsed() < Duration::from_millis(600), "{:?}", t0.elapsed());
    // the next generation is not cancelled by the old request
    p.prompts.lock().unwrap().clear();
    let mut fast = pair(false).unwrap();
    let g = fast.llm.generate("encore", 10, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(g.stop, Stop::End);
}

#[test]
fn a_long_silence_before_the_first_word_is_not_an_error() {
    let mut p = pair(false).unwrap();
    let t0 = Instant::now();
    let g = p.llm.generate("silence:3500 Bonjour", 10, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(g, Generation { text: "silence:3500 Bonjour ".into(), stop: Stop::End });
    assert!(t0.elapsed() >= Duration::from_millis(3500));
}

#[test]
fn a_model_that_does_not_hear_cancel_is_left_after_a_few_seconds() {
    let mut p = pair(false).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        c.store(true, Ordering::SeqCst);
    });
    let t0 = Instant::now();
    let mut seen = String::new();
    let g = p.llm.generate("deaf un deux", 10, &cancel, &mut |t| seen.push_str(t)).unwrap();
    let took = t0.elapsed();
    assert_eq!(g, Generation { text: "deaf un deux ".into(), stop: Stop::Cancelled }, "what was written is kept");
    assert_eq!(seen, "deaf un deux ");
    assert!(took >= Duration::from_secs(3) && took < Duration::from_secs(5), "{took:?}");
}

#[test]
fn a_cancel_sent_right_after_generate_is_not_lost() {
    let mut p = pair(true).unwrap();
    // already raised before the request leaves: the server must still see it
    let g = p.llm.generate("vite", 10, &AtomicBool::new(true), &mut |_| {}).unwrap();
    assert_eq!(g.stop, Stop::Cancelled);
    // and it does not stick: the next generation runs until its own cancel
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        c.store(true, Ordering::SeqCst);
    });
    let t0 = Instant::now();
    p.llm.generate("encore", 10, &cancel, &mut |_| {}).unwrap();
    assert!(t0.elapsed() >= Duration::from_millis(150), "stopped by the old cancel: {:?}", t0.elapsed());
}

#[test]
fn quit_ends_the_helper_even_with_the_pipe_open() {
    use std::io::Write;
    let (from_client, mut to_server) = std::io::pipe().unwrap();
    let (_from_server, to_client) = std::io::pipe().unwrap();
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = serve(from_client, to_client, &mut |_m: &Path, _t, _p| bail!("pas de modèle"));
        done.send(r.is_ok()).unwrap();
    });
    writeln!(to_server, r#"{{"op":"quit"}}"#).unwrap();
    assert_eq!(ended.recv_timeout(Duration::from_secs(2)), Ok(true), "the helper must exit on quit");
    drop(to_server);
}

#[test]
fn errors_come_back_as_errors() {
    let mut p = pair(false).unwrap();
    let e = p.llm.generate("boom", 10, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
    assert_eq!(e.to_string(), "plus de mémoire GPU");
    // the server keeps going after a failed generation
    assert_eq!(p.llm.count_tokens("a b"), 2);
    // a model that cannot load: the error text reaches the user
    let (from_client, to_server) = std::io::pipe().unwrap();
    let (from_server, to_client) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        serve(from_client, to_client, &mut |_m: &Path, _t, _p| bail!("Modèle introuvable : absent.gguf"))
    });
    let e = RemoteLlm::connect(Box::new(to_server), Box::new(from_server), Path::new("absent.gguf"), 0.2, 0.9)
        .err()
        .expect("no model");
    assert_eq!(e.to_string(), "Modèle introuvable : absent.gguf");
}

#[test]
fn a_helper_that_dies_is_an_error_not_a_hang() {
    let (from_client, to_server) = std::io::pipe().unwrap();
    let (from_server, to_client) = std::io::pipe().unwrap();
    let server = std::thread::spawn(move || {
        // answers the load, then dies as the generation starts
        use std::io::{BufRead, BufReader, Write};
        let mut out = to_client;
        let mut lines = BufReader::new(from_client).lines();
        lines.next();
        writeln!(out, r#"{{"ok":true,"name":"x","limit":100}}"#).unwrap();
        lines.next();
        writeln!(out, r#"{{"text":"début "}}"#).unwrap();
    });
    let mut llm = RemoteLlm::connect(Box::new(to_server), Box::new(from_server), Path::new("m"), 0.2, 0.9).unwrap();
    assert_eq!((llm.name(), llm.context_limit()), ("x".to_string(), 100), "from the load answer");
    let mut seen = String::new();
    let t0 = Instant::now();
    let e = llm.generate("x", 10, &AtomicBool::new(false), &mut |t| seen.push_str(t)).unwrap_err();
    assert_eq!(e.to_string(), "Le moteur de compte-rendu s'est arrêté.");
    assert_eq!(seen, "début ");
    assert!(t0.elapsed() < Duration::from_secs(2));
    server.join().unwrap();
    // a dead helper counts high instead of failing: parts stay small enough
    assert_eq!(llm.count_tokens("abcd"), 3);
}

#[test]
fn the_whole_summary_runs_through_the_helper() {
    let mut p = pair(false).unwrap();
    let mut events = Vec::new();
    let m = summarize(
        &mut p.llm,
        "[00:00] Autres: on valide le budget",
        "Résume.",
        &Options::default(),
        &AtomicBool::new(false),
        &mut |e| events.push(e),
    )
    .unwrap();
    assert!(m.text.contains("budget"), "{}", m.text);
    assert_eq!(m.calls, 1);
    assert_eq!(events.first(), Some(&Event::Writing));
    assert!(events.iter().any(|e| matches!(e, Event::Text(_))));
}

/// The real helper with a real model: MEETINGAI_LLM_EXE (the built
/// `meetingai-llm`) and MEETINGAI_LLM_MODEL (a GGUF file).
#[test]
#[ignore]
fn real_helper_with_a_real_model() {
    let exe = std::env::var_os("MEETINGAI_LLM_EXE").expect("MEETINGAI_LLM_EXE");
    let model = std::env::var_os("MEETINGAI_LLM_MODEL").expect("MEETINGAI_LLM_MODEL");
    let t0 = Instant::now();
    let mut llm = RemoteLlm::spawn(Path::new(&exe), Path::new(&model), 0.2, 0.9).unwrap();
    eprintln!("loaded {} (limit {}) in {:.1}s", llm.name(), llm.context_limit(), t0.elapsed().as_secs_f64());
    assert!(llm.count_tokens("Bonjour à tous") > 0);
    let text = "[00:00] Autres: Bonjour. Nous validons le budget de 20 000 euros.\n[00:10] Moi: Marc envoie le compte-rendu vendredi.";
    let mut pieces = 0;
    let t0 = Instant::now();
    let m = summarize(
        &mut llm,
        text,
        "",
        &Options { max_tokens: 200, part_tokens: 100, ..Default::default() },
        &AtomicBool::new(false),
        &mut |e| {
            if matches!(e, Event::Text(_)) {
                pieces += 1
            }
        },
    )
    .unwrap();
    eprintln!("minutes in {:.1}s, {pieces} pieces:\n{}", t0.elapsed().as_secs_f64(), m.text);
    assert!(pieces > 5 && !m.text.trim().is_empty());
    // on a card: two drafts and one text, through the real program
    eprintln!("on a card: {}", llm.on_gpu());
    let t0 = Instant::now();
    let opts = Options { two_drafts: llm.on_gpu(), ..Default::default() };
    let text = std::env::var_os("MEETINGAI_LLM_TEXT").map_or(text.to_string(), |p| std::fs::read_to_string(p).unwrap());
    let mut steps = Vec::new();
    let two = summarize(&mut llm, &text, "", &opts, &AtomicBool::new(false), &mut |e| {
        if !matches!(e, Event::Text(_)) {
            steps.push(e)
        }
    })
    .unwrap();
    eprintln!("{steps:?} in {:.1}s, {} calls, {} characters", t0.elapsed().as_secs_f64(), two.calls, two.text.len());
    assert_eq!(two.calls, if opts.two_drafts { 3 } else { 1 });
    std::fs::write(std::env::temp_dir().join("meetingai-real-minutes.md"), &two.text).unwrap();
    // cancel stops the real model quickly
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        c.store(true, Ordering::SeqCst);
    });
    let t0 = Instant::now();
    let g = llm.generate("Écris une très longue histoire.", 2000, &cancel, &mut |_| {}).unwrap();
    eprintln!("cancelled after {:.2}s: {:?}", t0.elapsed().as_secs_f64(), g.stop);
    assert_eq!(g.stop, Stop::Cancelled);
    assert!(t0.elapsed() < Duration::from_secs(4));
}

#[test]
fn the_card_and_the_draw_go_through() {
    let mut p = pair(false).unwrap();
    assert!(p.llm.on_gpu());
    assert!(!pair(true).unwrap().llm.on_gpu());
    let draw = |llm: &mut RemoteLlm| llm.generate("tirage", 10, &AtomicBool::new(false), &mut |_| {}).unwrap().text;
    assert_eq!(draw(&mut p.llm), summary::SEED.to_string(), "the usual one unless told otherwise");
    p.llm.set_seed(7);
    assert_eq!(draw(&mut p.llm), "7");
}
