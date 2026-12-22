//! The real model: llama.cpp in the process, a GGUF file from the models
//! folder. All layers on the GPU in the CUDA build, the CPU otherwise.

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use anyhow::{anyhow, Context, Result};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;

use summary::{Generation, Llm, Stop, Visible};

/// Above this, memory grows for nothing: meetings are cut in parts.
pub const MAX_CONTEXT: usize = 32_768;
const BATCH: usize = 512;

fn backend() -> Result<&'static LlamaBackend> {
    static B: OnceLock<std::result::Result<LlamaBackend, String>> = OnceLock::new();
    B.get_or_init(|| {
        LlamaBackend::init()
            .map(|mut b| {
                b.void_logs();
                b
            })
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| anyhow!("llama.cpp: {e}"))
}

pub struct LlamaLlm {
    model: LlamaModel,
    name: String,
    limit: usize,
    threads: i32,
    temperature: f32,
    top_p: f32,
    /// Qwen3 thinks before answering unless told not to.
    no_think: bool,
    seed: u32,
}

impl LlamaLlm {
    pub fn load(path: &Path, temperature: f32, top_p: f32) -> Result<Self> {
        let b = backend()?;
        let gpu_layers = if cfg!(feature = "cuda") { 999 } else { 0 };
        let mp = LlamaModelParams::default().with_n_gpu_layers(gpu_layers);
        let model = LlamaModel::load_from_file(b, path, &mp).with_context(|| format!("modèle {}", path.display()))?;
        model.chat_template(None).context("ce modèle n'a pas de modèle de conversation (chat template)")?;
        let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let arch = model.meta_val_str("general.architecture").unwrap_or_default();
        let limit = (model.n_ctx_train() as usize).clamp(2048, MAX_CONTEXT);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() as i32);
        Ok(Self {
            model,
            no_think: arch.starts_with("qwen3"),
            name,
            limit,
            threads,
            temperature,
            top_p,
            seed: summary::SEED,
        })
    }

    /// Uses less context than the model allows (tests, small GPUs).
    pub fn with_limit(mut self, tokens: usize) -> Self {
        self.limit = tokens.clamp(1024, self.limit);
        self
    }

    fn chat(&self, prompt: &str) -> Result<String> {
        let tmpl = self.model.chat_template(None)?;
        let start = answer_start(tmpl.to_str().unwrap_or(""));
        let mut user = prompt.to_string();
        if self.no_think && start.is_empty() {
            user.push_str("\n/no_think");
        }
        let mut p = self.model.apply_chat_template(&tmpl, &[LlamaChatMessage::new("user".into(), user)?], true)?;
        p.push_str(start);
        Ok(p)
    }
}

/// What the model's own template writes at the start of the answer when
/// thinking is off. llama.cpp does not run the template (it only recognises
/// its format, here ChatML) and leaves this out: Qwen3.5 then thinks, and
/// can spend the whole answer on it. Its template's default is an empty
/// thinking block, written here; `/no_think` (Qwen3) does not stop Qwen3.5.
pub fn answer_start(template: &str) -> &'static str {
    if template.contains("enable_thinking") && template.contains("</think>") {
        "<think>\n\n</think>\n\n"
    } else {
        ""
    }
}

impl Llm for LlamaLlm {
    /// The CUDA build also runs on a PC without a usable card (on the CPU).
    fn on_gpu(&self) -> bool {
        cfg!(feature = "cuda")
            && llama_cpp_2::list_llama_ggml_backend_devices()
                .iter()
                .any(|d| matches!(d.device_type, llama_cpp_2::LlamaBackendDeviceType::Gpu))
    }

    fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn context_limit(&self) -> usize {
        self.limit
    }

    fn count_tokens(&self, text: &str) -> usize {
        self.model.vocab().tokenize(text.as_bytes(), false, false).len()
    }

    fn generate(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generation> {
        let vocab = self.model.vocab();
        // the chat template already holds the special tokens: parse them, add none
        let tokens = vocab.tokenize(self.chat(prompt)?.as_bytes(), false, true);
        if tokens.len() + 16 >= self.limit {
            return Ok(Generation { text: String::new(), stop: Stop::Length });
        }
        // only the memory this call needs (automatic, no num_ctx setting)
        let n_ctx = (tokens.len() + max_tokens + 16).div_ceil(256) * 256;
        let n_ctx = n_ctx.min(self.limit);
        let cp = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx as u32))
            .with_n_batch(BATCH as u32)
            .with_n_threads(self.threads)
            .with_n_threads_batch(self.threads);
        let mut ctx = self.model.new_context(backend()?, cp).context("contexte llama.cpp")?;

        // read the prompt in batches, so Cancel works here too
        let mut batch = LlamaBatch::new(BATCH, 1);
        for (k, chunk) in tokens.chunks(BATCH).enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Ok(Generation { text: String::new(), stop: Stop::Cancelled });
            }
            batch.clear();
            let last = (k + 1) * BATCH >= tokens.len();
            for (j, &t) in chunk.iter().enumerate() {
                batch.add(t, (k * BATCH + j) as i32, &[0], last && j + 1 == chunk.len())?;
            }
            ctx.decode(&mut batch)?;
        }

        // Same order and defaults as Ollama (what the Python app uses): without the repeat
        // penalty, small models loop on the same heading until max_tokens.
        let mut sampler = LlamaSampler::chain_simple([
            LlamaSampler::penalties(self.model.n_vocab(), 64, 1.1, 0.0, 0.0),
            LlamaSampler::top_k(40),
            LlamaSampler::top_p(self.top_p, 1),
            LlamaSampler::temp(self.temperature),
            LlamaSampler::dist(self.seed),
        ]);
        let mut visible = Visible::default();
        let mut stop = Stop::End;
        for (n, pos) in (0..).zip(tokens.len() as i32..) {
            if cancel.load(Ordering::SeqCst) {
                stop = Stop::Cancelled;
                break;
            }
            if n >= max_tokens || pos as usize + 1 >= n_ctx {
                stop = Stop::Length;
                break;
            }
            // sample() also accepts the token into the chain (repeat penalty history).
            let tok = sampler.sample(&ctx, batch.n_tokens() - 1);
            if vocab.is_eog(tok) {
                break;
            }
            if let Some(piece) = visible.push(&vocab.token_to_piece(tok, false, None)) {
                on_text(&piece);
            }
            batch.clear();
            batch.add(tok, pos, &[0], true)?;
            ctx.decode(&mut batch)?;
        }
        Ok(Generation { text: visible.text(), stop })
    }
}
