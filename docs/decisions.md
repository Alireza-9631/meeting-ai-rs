# M0 decisions

M0 answers one question per spike: can Rust do this part at least as well as
the Python app? Each line is filled in from measurements, not opinions.
"Linux" rows were measured in the cloud dev box (4-core CPU, no GPU, no audio
device); "Windows" rows come from `scripts/run-m0.ps1` on the user's PC.

Already decided by the user: separate repo `meeting-ai-rs`; NVIDIA (CUDA) only.

## 1. Transcription — whisper.cpp (whisper-rs) vs today's faster-whisper

| test | whisper.cpp | faster-whisper | where |
|---|---|---|---|
| base, 50 s synthetic meeting, CPU | 5.8–7.3 s | 2.8 s (int8) | Linux |
| timestamps on that meeting | 5/5 lines right | 5/5 lines right | Linux |
| small / large-v3-turbo, real meeting, GPU | _pending_ | _pending_ | Windows |
| small, real meeting, CPU | _pending_ | _pending_ | Windows |
| text quality (read both) | _pending_ | _pending_ | Windows |

Findings so far:
- On CPU, whisper.cpp is ~2–2.5× slower than CTranslate2 int8. If the GPU
  numbers are also worse, the fallback is CTranslate2 from Rust (`ct2rs`).
- whisper-rs `WhisperState::full` ignores the VAD settings (only
  `whisper_full` applies them). We run Silero VAD ourselves
  (`WhisperVadContext`) and transcribe each utterance separately.
- Transcribing the concatenated speech gives wrong timestamps (also with
  DTW). Per-utterance transcription (parts merged when the gap < 1.5 s,
  capped at 28 s) gives correct times.

Decision: _pending GPU results_.

## 2. Summary — llama.cpp in-process vs Ollama

| test | result | where |
|---|---|---|
| Qwen2.5-0.5B q4, CPU | 36 tok/s, 1st token 0.9 s | Linux |
| cancel latency | 10 ms | Linux |
| Qwen3-8B / Mistral-7B / Qwen3-4B, GPU | _pending_ | Windows |
| summary quality (read the .md files) | _pending_ | Windows |

Licenses checked: Qwen3-4B/8B and Mistral-7B-Instruct-v0.3 are Apache-2.0
(fine to ship or download in a paid product); Qwen2.5-3B is not (Qwen
license) and is excluded; Whisper is MIT.

Decision: _pending — default model, and bundled vs downloaded on first run_.

## 3. Capture — WASAPI (wasapi crate)

- Mic + loopback in two threads, 16 kHz mono Opus written directly
  (no temporary WAV); the file stays readable after a crash (page flushed
  every ~1 s, torn tail tolerated by the reader).
- Loopback delivers nothing while the PC is silent: silence is padded by the
  clock so both tracks stay aligned.
- `read_from_device_to_deque` reads one packet per call: the loop drains all.
- Device loss: track marked lost, reopened when the device comes back.
- Compiles for `x86_64-pc-windows-msvc`; **not yet run on real hardware**.

Decision: _pending the Windows run (drift over 60 min, device unplug)_.

## 4. Shell — Tauri 2

- Today's HTML/CSS/JS pages run unchanged; `ui/bridge.js` maps
  `pywebview.api.X(...)` to Tauri `invoke("X", {args})`.
- Home page lists existing Python meetings (same session format).
- Linux debug build: 167 MB memory (WebKitGTK; Windows uses WebView2).
- Installer size and startup time: _pending (Windows)_.

Decision: _pending installer size_.

## Still open (from the roadmap)

- Minimum PC (GPU VRAM, RAM) — from the Windows numbers above.
- Models in the installer or downloaded at first run.
- Commercial timeline.
