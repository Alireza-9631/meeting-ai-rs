//! The summary model's helper process (see `summary::remote`): llama.cpp
//! in its own program, because whisper.cpp in the app bundles another copy
//! of ggml. Started by the app; reads requests on stdin, answers on stdout.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use llama::LlamaLlm;
use summary::Llm;

fn main() {
    let r = summary::remote::serve(std::io::stdin(), std::io::stdout(), &mut |model, temperature, top_p| {
        Ok(Box::new(LlamaLlm::load(model, temperature, top_p)?) as Box<dyn Llm>)
    });
    if let Err(e) = r {
        eprintln!("meetingai-llm: {e:#}");
        std::process::exit(1);
    }
}
