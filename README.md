# Meeting AI (Rust)

Rewrite of Meeting AI in Rust: record a meeting (mic = "Moi", PC sound =
"Autres"), transcribe it and write the minutes, all on the PC, with the AI
built in (no Python, no Ollama). Windows, NVIDIA GPU (CUDA) or CPU.

The Python app stays the product until parity (milestone M7). Roadmap:
`docs/rust-roadmap.md` in the Python repo. Session folders use the same
format, so both apps read each other's meetings.

## Status

M0 (spikes) written, waiting for the measurements on the NVIDIA PC.
M1 (core) done here: `crates/core` lists, opens, edits and locks the
Python app's meetings, and the Tauri shell's meeting page runs on it.
M2 (recording) done here with test devices: `crates/recorder`; the real
devices (WASAPI) and a two-hour meeting are to be tried on the Windows PC.
M4 (minutes) done here on CPU: `crates/summary` runs llama.cpp in the app,
long meetings in parts, streamed, instant cancel; GPU timing on the PC.
M3 (transcription) waits for the M0 numbers (whisper.cpp or CTranslate2).

| path | what it is |
|---|---|
| `crates/core` | sessions, locks, settings, library, editing, disk, logs (port of `meetingai/core`) |
| `crates/recorder` | two-track recording: pause, marks, lost device, disk, auto-stop, crash-safe; import |
| `crates/summary` | minutes with llama.cpp: same prompts, parts + merge, streaming, cancel, exports |
| `crates/audio` | decode Opus/WAV/FLAC/MP3 to 16 kHz mono; crash-safe Opus writer |
| `spikes/asr-bench` | whisper.cpp transcription of a session, timed, same output as the baseline |
| `spikes/llm-bench` | llama.cpp summary in-process: streaming, speed, instant cancel |
| `spikes/capture` | command-line recording with the real recorder (`--tone` works on any OS) |
| `spikes/shell` | Tauri 2 window running today's pages (`ui/`): library and meeting page are real |
| `scripts/baseline_faster_whisper.py` | today's engine on the same meeting, for comparison |
| `scripts/run-m0.ps1` | runs every measurement on the Windows PC |
| `scripts/interop_check.py` | proves Rust and Python read, edit and lock each other's meetings |

Results and decisions: `docs/decisions.md`. Windows setup: `docs/setup-windows.md`.

## Build

```sh
cargo test                                   # CPU, any OS (shell excluded)
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings   # as CI
cargo build -r -p asr-bench -p llm-bench --features "asr-bench/cuda,llm-bench/cuda"
```

Models go in `models/` (not in git); results in `results/`.
