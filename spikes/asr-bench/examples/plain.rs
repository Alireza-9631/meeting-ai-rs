// Debug: whisper.cpp defaults on one file, mode from argv[3].
use whisper_rs::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let pcm = audio::decode_16k_mono(std::path::Path::new(&a[2])).unwrap();
    let ctx = WhisperContext::new_with_params(&a[1], WhisperContextParameters::default()).unwrap();
    let mode = a.get(3).map(|s| s.as_str()).unwrap_or("greedy");
    let mut p = if mode == "beam" {
        FullParams::new(SamplingStrategy::BeamSearch { beam_size: 2, patience: -1.0 })
    } else {
        FullParams::new(SamplingStrategy::Greedy { best_of: 1 })
    };
    p.set_language(Some("fr"));
    if mode == "nocontext" {
        p.set_no_context(true);
    }
    if mode == "vad" {
        p.set_vad_model_path(Some("/home/user/models/ggml-silero-v5.1.2.bin"));
        let mut v = WhisperVadParams::new();
        v.set_threshold(0.5);
        v.set_min_silence_duration(500);
        v.set_speech_pad(200);
        p.set_vad_params(v);
        p.enable_vad(true);
    }
    let mut st = ctx.create_state().unwrap();
    st.full(p, &pcm).unwrap();
    for s in st.as_iter() {
        println!(
            "{:>6.1}-{:>6.1} {}",
            s.start_timestamp() as f64 / 100.0,
            s.end_timestamp() as f64 / 100.0,
            s.to_str_lossy().unwrap()
        );
    }
}
