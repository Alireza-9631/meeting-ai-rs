//! M0 spike: write the meeting summary with llama.cpp inside the app (no Ollama).
//!
//! Uses the Python app's prompt ("Compte-rendu complet"), streams the text as
//! it is written, and measures what users feel: time to the first word, words
//! per second, and how fast "Cancel" stops it.
//!
//! Example (Windows, NVIDIA):
//!   llm-bench --model models\Qwen3.5-9B-Q4_K_M.gguf --transcript results\asr-turbo-gpu.txt --no-think --out results\llm-qwen3.5-9b

use std::io::Write;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::Parser;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use serde::Serialize;

/// The Python app's default prompt (meetingai/core/settings.py).
const PROMPT: &str = "Analyse ce dialogue de réunion et rédige un compte-rendu professionnel :
1. Sujets principaux abordés
2. Décisions techniques et opérationnelles
3. Tâches à accomplir, responsables et échéances
4. Points en suspens

Rédige en français, de façon concise et factuelle. N'invente aucune information absente du dialogue.";

#[derive(Parser)]
#[command(about = "Meeting summary with llama.cpp (GGUF), streamed, with cancel")]
struct Args {
    /// GGUF model, e.g. Qwen3.5-9B-Q4_K_M.gguf
    #[arg(long)]
    model: PathBuf,
    /// Transcript in the app's format ("[mm:ss] Speaker: text" per line)
    #[arg(long)]
    transcript: PathBuf,
    /// Context size in tokens (the Python app uses 16384)
    #[arg(long, default_value_t = 16384)]
    ctx: u32,
    /// Layers on the GPU (CUDA build only; 999 = all)
    #[arg(long, default_value_t = 999)]
    gpu_layers: u32,
    #[arg(long, default_value_t = 0.2)]
    temperature: f32,
    #[arg(long, default_value_t = 0.9)]
    top_p: f32,
    /// Most tokens to write
    #[arg(long, default_value_t = 2048)]
    max_tokens: i32,
    /// Press "Cancel" after this many seconds, to measure how fast it stops
    #[arg(long)]
    cancel_after: Option<f64>,
    /// CPU threads (default: all cores)
    #[arg(long)]
    threads: Option<i32>,
    /// Ask Qwen3-style models to answer without a "thinking" phase
    #[arg(long)]
    no_think: bool,
    /// Output path without extension
    #[arg(long, default_value = "results/llm")]
    out: PathBuf,
}

#[derive(Serialize)]
struct Report {
    engine: &'static str,
    gpu_build: bool,
    model: String,
    model_size_mb: u64,
    ctx: u32,
    load_seconds: f64,
    prompt_tokens: usize,
    prompt_seconds: f64,
    prompt_tokens_per_second: f64,
    first_token_seconds: f64,
    generated_tokens: usize,
    generate_seconds: f64,
    tokens_per_second: f64,
    total_seconds: f64,
    stopped_by: &'static str,
    cancel_latency_ms: Option<f64>,
}

fn main() -> Result<()> {
    let a = Args::parse();
    let transcript =
        std::fs::read_to_string(&a.transcript).with_context(|| format!("read {}", a.transcript.display()))?;
    if transcript.trim().is_empty() {
        bail!("empty transcript");
    }
    let threads = a.threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get() as i32));

    // Cancel = a flag checked between batches and between tokens, as the app
    // will do when the user clicks "Annuler".
    let cancel = Arc::new(AtomicBool::new(false));
    let cancelled_at: Arc<std::sync::Mutex<Option<Instant>>> = Default::default();

    let t0 = Instant::now();
    let mut backend = LlamaBackend::init()?;
    backend.void_logs();
    let mp = LlamaModelParams::default().with_n_gpu_layers(if cfg!(feature = "cuda") { a.gpu_layers } else { 0 });
    let model =
        LlamaModel::load_from_file(&backend, &a.model, &mp).with_context(|| format!("load {}", a.model.display()))?;
    let cp = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(a.ctx))
        .with_n_batch(512)
        .with_n_threads(threads)
        .with_n_threads_batch(threads);
    let mut ctx = model.new_context(&backend, cp).context("create context")?;
    let load_seconds = t0.elapsed().as_secs_f64();
    eprintln!("model loaded in {load_seconds:.1}s");
    // the Cancel timer starts once the model is loaded, as in the app, where
    // the user can only click "Annuler" on a summary that has started
    if let Some(secs) = a.cancel_after {
        let (c, at) = (cancel.clone(), cancelled_at.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs_f64(secs));
            *at.lock().unwrap() = Some(Instant::now());
            c.store(true, Ordering::SeqCst);
        });
    }

    // Same single-call prompt as the Python app, through the model's own chat template.
    let mut user = format!("{PROMPT}\n\n\"\"\"\n{}\n\"\"\"", transcript.trim());
    if a.no_think {
        user.push_str("\n/no_think");
    }
    let tmpl = model.chat_template(None).context("model has no chat template")?;
    let prompt = model.apply_chat_template(&tmpl, &[LlamaChatMessage::new("user".into(), user)?], true)?;
    let vocab = model.vocab();
    // the chat template already holds the special tokens: parse them, add none
    let tokens = vocab.tokenize(prompt.as_bytes(), false, true);
    let room = a.ctx as usize;
    if tokens.len() + 256 > room {
        bail!(
            "transcript too long: {} tokens for a context of {room} (long meetings will be summarised in parts)",
            tokens.len()
        );
    }

    // 1) read the transcript (prompt evaluation), in batches so Cancel works here too
    let tp = Instant::now();
    let mut batch = LlamaBatch::new(512, 1);
    let mut stopped_by = "end";
    let mut read = 0usize;
    for (k, chunk) in tokens.chunks(512).enumerate() {
        if cancel.load(Ordering::SeqCst) {
            stopped_by = "cancel";
            break;
        }
        batch.clear();
        let last_chunk = (k + 1) * 512 >= tokens.len();
        for (j, &t) in chunk.iter().enumerate() {
            let pos = (k * 512 + j) as i32;
            batch.add(t, pos, &[0], last_chunk && j + 1 == chunk.len())?;
        }
        ctx.decode(&mut batch)?;
        read += chunk.len();
    }
    let prompt_seconds = tp.elapsed().as_secs_f64();
    eprintln!("transcript read: {read} of {} tokens in {prompt_seconds:.1}s", tokens.len());

    // 2) write the summary, streamed
    let mut sampler = LlamaSampler::chain_simple([
        LlamaSampler::temp(a.temperature),
        LlamaSampler::top_p(a.top_p, 1),
        LlamaSampler::dist(1234),
    ]);
    let tg = Instant::now();
    let mut first_token_seconds = 0.0;
    let mut out_bytes = Vec::new();
    let mut n_gen = 0usize;
    let mut pos = tokens.len() as i32;
    let mut stdout = std::io::stdout();
    if stopped_by == "end" {
        loop {
            if cancel.load(Ordering::SeqCst) {
                stopped_by = "cancel";
                break;
            }
            if n_gen as i32 >= a.max_tokens {
                stopped_by = "max_tokens";
                break;
            }
            if pos as u32 >= a.ctx {
                stopped_by = "context_full";
                break;
            }
            let tok = sampler.sample(&ctx, batch.n_tokens() - 1);
            sampler.accept(tok);
            if vocab.is_eog(tok) {
                break;
            }
            if n_gen == 0 {
                first_token_seconds = t0.elapsed().as_secs_f64() - load_seconds;
            }
            let piece = vocab.token_to_piece(tok, false, None);
            stdout.write_all(&piece)?;
            stdout.flush()?;
            out_bytes.extend_from_slice(&piece);
            n_gen += 1;
            batch.clear();
            batch.add(tok, pos, &[0], true)?;
            pos += 1;
            ctx.decode(&mut batch)?;
        }
    }
    let generate_seconds = tg.elapsed().as_secs_f64();
    let cancel_latency_ms =
        cancelled_at.lock().unwrap().filter(|_| stopped_by == "cancel").map(|at| at.elapsed().as_secs_f64() * 1000.0);
    println!();

    let text = strip_thinking(&String::from_utf8_lossy(&out_bytes));
    let report = Report {
        engine: "llama.cpp (llama-cpp-2 0.1.161)",
        gpu_build: cfg!(feature = "cuda"),
        model: a.model.display().to_string(),
        model_size_mb: std::fs::metadata(&a.model).map(|m| m.len() / 1_000_000).unwrap_or(0),
        ctx: a.ctx,
        load_seconds,
        prompt_tokens: tokens.len(),
        prompt_seconds,
        // tokens actually read: a Cancel can stop the reading early
        prompt_tokens_per_second: read as f64 / prompt_seconds.max(1e-9),
        first_token_seconds,
        generated_tokens: n_gen,
        generate_seconds,
        tokens_per_second: n_gen as f64 / generate_seconds.max(1e-9),
        total_seconds: t0.elapsed().as_secs_f64(),
        stopped_by,
        cancel_latency_ms,
    };
    if let Some(dir) = a.out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(a.out.with_extension("md"), &text)?;
    std::fs::write(a.out.with_extension("json"), serde_json::to_string_pretty(&report)?)?;
    eprintln!(
        "\n{} tokens in {:.1}s ({:.1} tokens/s), first word after {:.1}s, stopped by {}{}",
        n_gen,
        generate_seconds,
        report.tokens_per_second,
        first_token_seconds,
        stopped_by,
        cancel_latency_ms.map(|ms| format!(" ({ms:.0} ms after Cancel)")).unwrap_or_default()
    );
    Ok(())
}

/// "Thinking" models write a <think>…</think> block first: it is not the summary.
fn strip_thinking(s: &str) -> String {
    let mut out = s.to_string();
    while let Some(a) = out.find("<think>") {
        match out[a..].find("</think>") {
            Some(b) => out.replace_range(a..a + b + "</think>".len(), ""),
            None => out.truncate(a),
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::strip_thinking;

    #[test]
    fn thinking_is_not_the_summary() {
        assert_eq!(strip_thinking("<think>hmm</think>\n# CR\nok"), "# CR\nok");
        assert_eq!(strip_thinking("# CR<think>unfinished"), "# CR");
        assert_eq!(strip_thinking("plain"), "plain");
    }
}
