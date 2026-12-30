//! The transcription models Whisper's library cannot read, in a program of
//! their own (see `transcribe::remote`): whisper.cpp in the app and
//! llama.cpp in `meetingai-llm` each have another copy of ggml. Started by
//! the app; reads requests on stdin, answers on stdout.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let r = transcribe::remote::serve(std::io::stdin(), std::io::stdout(), &mut |model| asr::load(model, true));
    if let Err(e) = r {
        eprintln!("meetingai-asr: {e:#}");
        std::process::exit(1);
    }
}
