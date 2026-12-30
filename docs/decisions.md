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
| large-v3-turbo, 25 min French meeting (m4a), RTX 5070 Ti | 20.8 s in all (73×): decode 1.2 s, VAD 2.8 s, transcription 16.2 s (94×), load 0.6 s | _pending_ | Windows, 19 Dec |
| text quality (read both) | good enough for the summary: names, dates, decisions found (one name misspelled) | _pending_ | Windows |

Findings so far:
- On CPU, whisper.cpp is ~2–2.5× slower than CTranslate2 int8. If the GPU
  numbers are also worse, the fallback is CTranslate2 from Rust (`ct2rs`).
- whisper-rs `WhisperState::full` ignores the VAD settings (only
  `whisper_full` applies them). We run Silero VAD ourselves
  (`WhisperVadContext`) and transcribe each utterance separately.
- The Silero VAD must run on the CPU: on CUDA (RTX 4070, CUDA 13.4) ggml
  aborts with "pre-allocated tensor (leaf_0) in a buffer (CUDA0) that cannot
  run the operation". It is tiny, but must run on ONE thread: it runs one
  small step per 32 ms of audio and more threads only add waiting. With all
  24 cores of a Core Ultra 7 270K it took 131 s for 25 min (87% of the run);
  with 1 thread, 2.8 s.
- Transcribing the concatenated speech gives wrong timestamps (also with
  DTW). Per-utterance transcription (parts merged when the gap < 1.5 s,
  capped at 28 s) gives correct times.

Decision (with the user, 19 December): **whisper.cpp (whisper-rs) for M3**,
without the faster-whisper run on the desktop. Reasons: both engines run the
same model (large-v3-turbo), so the text should be close; whisper.cpp
already does 25 min in 21 s on the RTX 5070 Ti; it needs no Python (the
point of the rewrite); faster-whisper's CUDA 12 libraries predate the RTX 50
cards. M3's exit test "at least as good as the Python app" is replaced by
the quality test (docs/todo.md, Q1) on the 25 min meeting. If whisper.cpp
falls short there, CTranslate2 from Rust (`ct2rs`) stays the fallback.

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

## 5. M1 core — same files as the Python app

Done in `crates/core` (65 tests, every one checked by an injected bug;
two missed bugs got new tests). `scripts/interop_check.py` passes on Linux:
each app lists, opens and edits the other's meetings, the revision hash is
identical, settings survive a round trip with unknown keys kept, and each
sees the other's session lock. The Tauri meeting page was driven for real
(list, open, play, rename speaker, rename blocked while locked, then allowed).

Choices made:
- Same settings file as the installed Python app
  (`%LOCALAPPDATA%\MeetingAI\config.json`), same defaults and type rules.
  Meetings in `%USERPROFILE%\MeetingAI\Enregistrements` unless `record_dir`
  is absolute. (M0 tools first used `MeetingAI` itself: fixed.)
- Locks: Rust `File::try_lock` (LockFileEx, whole file) vs Python
  `msvcrt.locking` (byte 0). They overlap, so they exclude each other;
  **to confirm on Windows** with `interop_check.py`.
- A session we hold ourselves shows as "working" (Python's `describe`
  would claim our own lock and show "interrupted").
- Python's `str.isprintable` is approximated (controls, separators other
  than space, invisible format marks, private use).

Not yet in M1: CI only runs once the GitHub repo exists
(`.github/workflows/ci.yml`, Windows runner).

## 6. M2 recording

`crates/recorder`, tested here with fake devices and a hand-driven clock
(17 tests; 22 injected bugs, all caught but one that cannot fail in Rust),
plus a real crash test: the test kills a recording process and checks that
the meeting is offered for resumption with at most ~2 s lost.
`capture record --tone` made a recording that the Python app lists and
decodes (5.0 s, mark kept) and that the Rust window plays.

Changes from the Python app:
- A lost device comes back by itself (Python: stop and restart). Its gap
  is silence, so the tracks stay aligned.
- Both tracks end at the same length (padded to the clock at stop).
- The watchdog stops the tracks itself when the disk is full or at
  auto-stop, then tells the app; slow UI cannot let the disk fill up.
- Import copies the file as is (like Python). WebM is accepted by
  extension but not decodable by symphonia: refused as "pas d'audio".
- Windows resamples to 16 kHz mono (WASAPI autoconvert); no own resampler.

Not done in M2: the "Enregistrer" page is not wired to the recorder yet
(engine + page = M5). **To do on the PC**: real devices, unplugging, two
hours, Task-Manager kill (see `docs/setup-windows.md`).

## 7. M4 built-in summary

`crates/summary`: the same prompts as the Python app (preset or custom), a
whole call when the transcript fits, else parts → merge rounds → final call;
the final call is streamed to the page; the session gets `minutes.json`,
`state: summarized` and the same `.txt`/`.md` exports (header identical to
Python's). 19 tests with a fake model; 27 injected bugs, all caught.
Real runs here (CPU, Qwen2.5 1.5B Q4): a 25-line meeting in 23 s, first
word after 6 s; the same meeting ×4 with the context forced to 2048 went
through 3 parts + merge in 78 s; cancel stopped in 11 ms while writing and
in 0.85 s while reading the prompt (one 512-token batch on CPU, a few ms
on a GPU). The Python app lists the result as summarized.

Findings:
- **Repeat penalty is needed.** Without it small models loop on the same
  heading until the token limit. The sampler now follows Ollama's defaults
  (last 64 tokens ×1.1, top-k 40, top-p, temperature), which is what the
  Python app gets today.
- **Bug found by mutation testing and fixed:** if merging never got the
  summaries short enough (very verbose model), the final call overflowed
  the context and the whole summary failed. Merging now stops when a round
  no longer shortens, at most 3 rounds, and what still does not fit is cut
  and the minutes flagged `truncated` (saved in minutes.json; the page
  should say so in M5).
- Context size is chosen per call (prompt + answer), so a short meeting
  does not reserve a 32k-token cache on the GPU.
- Qwen 0.5B is only a smoke test: it loops even with the penalty. The
  model to ship is decided with the M0 numbers (7B-class expected, as now).
- Hand-edited minutes are never lost: they are copied to
  `minutes.edited.json` before a new summary replaces them.
- `cargo check` for Windows is not possible here for this crate (llama.cpp
  needs MSVC); its own code has nothing platform-specific.

Real run on the desktop (RTX 5070 Ti, Qwen3.5-9B Q4_K_M, 19 Dec): the
25 min meeting (7,714 tokens) fits in one call; prompt read in 1.5 s,
86 tokens/s, minutes written in 9.6 s, model loaded in 2.5 s; cancel 113 ms.
The minutes are right (decisions, task table with owners and deadlines,
dates). Small slips: a name misspelled once, roles mixed up in one run, the
next meeting's date filed under open points.

Not done in M4: the page's "Régénérer" button and progress display (M5),
model download (M3/M6).

## 8. Default models on NVIDIA (decided with the user, 14 December)

Reference PC: the user's **RTX 4070 Laptop, 8 GB**. Defaults for NVIDIA
cards with 8 GB or more:
- transcription: **Whisper large-v3-turbo** (Python app today: `small`);
- minutes: **Qwen3.5-9B Q4_K_M** (Apache 2.0, March 2026), 5.7 GB file.
  Chosen by the user on 19 December over Qwen2.5-7B (today's Ollama
  model): on the same French test meeting with our minutes code, Qwen3.5
  kept the budget figures and the recruitment decision that Qwen2.5 lost
  or misfiled, and wrote a task table with owners and deadlines. On CPU
  it took 133 s vs 79 s (bigger model); GPU speed: from M0. The bundled
  llama.cpp supports it (`qwen35`); like Qwen3 it gets `/no_think`.
The two run one after the other, never loaded together (M3/M5 must unload
Whisper before the summary). Cards under 8 GB: smaller models, to be set
from the M0 numbers. Laptops: full speed only on the charger.
`run-m0.ps1` measures exactly this pair, each against today's engine with
the same model, so the whisper.cpp / CTranslate2 choice compares like with
like. The Rust `config.json` defaults stay identical to Python's while both
apps share the file; the new defaults apply when the Rust app picks models
(M3/M6).

Dev builds compile CUDA for the local card only (`CMAKE_CUDA_ARCHITECTURES`,
read by both whisper-rs-sys and llama-cpp-sys-2); release builds keep all
generations.

**19 December:** the user chose to focus on these two models only. The
M0 script no longer measures other models (small, Qwen3, Mistral); the
only comparison left is the transcription ENGINE on the same model.

## 9. CUDA 13 (decided by the user, 14 December)

The Rust app is built with the latest CUDA Toolkit (13.x). Consequences:
- Supported cards: compute capability 7.5 and newer, i.e. **RTX 20 / GTX 16
  series and later** (CUDA 13 dropped GTX 900/10 series and older). Those
  older cards would use the CPU path.
- Users need an NVIDIA driver **580 or newer**; the app must check the
  driver at start and explain the update instead of failing.
- The bundled ggml (whisper.cpp and llama.cpp) already supports CUDA 13
  (its default GPU list drops the old generations under 13).
- CTranslate2 is built for CUDA 12 today: if it cannot use CUDA 13, that
  counts against it in the M3 choice. The Python app stays on CUDA 12.

## 10. M3 transcription in the app

`crates/transcribe`, the same behaviour as the Python app's
`pipeline/transcription.py`:
- Each track is cut by Silero VAD (CPU, one thread) into utterances of at
  most 28 s, each sent to whisper.cpp; without VAD, fixed 28 s windows.
  Pieces closer than `gap_split_sec` (1.5 s) join one line; "Autres"
  (`_speaker`) and "Moi" (`_mic`) are merged by start time.
- **Lines differ from Python on purpose:** a line also ends at the end of a
  sentence and never passes 30 s. With the pause rule alone (Python's), the
  25 min meeting gave 8 lines, the longest 7 minutes / 8,162 characters:
  fluent speech has few 1.5 s pauses. With both rules, on the same Whisper
  output: 162 lines, typically one sentence (79 characters, 6 s), longest
  30 s. The files are the same format; Python reads them as before.
- The same settings from `config.json`: language, temperature (beam size: section 24),
  previous-text conditioning, no-speech, log-prob and
  compression-ratio thresholds, VAD threshold/silence/padding. One setting
  has no whisper.cpp equivalent: `repetition_penalty`. `model_size` is
  ignored: the app always uses large-v3-turbo (q8_0). `initial_prompt` goes
  to the minutes only (section 20).
- GPU (CUDA) when available, else CPU with a message ("GPU indisponible
  … Repli CPU").
- The result is `transcript.json` in Python's format, `state: transcribed`,
  and the same exports (merged text, one file per speaker, JSON, SRT;
  never overwriting). A hand-edited transcript is first copied to
  `transcript.edited*.json`. `active: "asr"` while working, cleared on
  cancel; a failed run leaves it set like Python does.
- Cancel and pause between utterances (cancel also works while paused).
- Model download: resume after a cut (`Range` into a `.part` file), size
  and SHA-256 checked, cancel keeps the `.part`, free disk space checked
  first, proxy from the environment, French error messages.

Tests: 20 with a fake engine and VAD, 10 download tests against a local
server, plus one real download from Hugging Face (`--ignored`); 44
injected bugs, all caught. Real run here (CPU, whisper base q8_0, the
50 s two-track meeting): 3 + 3 lines in 6 s; cancel stopped in 226 ms
and left the old transcript as it was; the Python app reads the result.

Real run on the desktop (RTX 5070 Ti, large-v3-turbo q8_0, 20 Dec, the
25 min meeting, through `run-m0.ps1`): model loaded in 0.5 s, whole
transcription in 19.9 s (76× real time, same as the M0 bench); cancel
stopped in 993 ms (it waits for the utterance being transcribed, up to
28 s of audio). The M4 minutes written from this transcript took 9.2 s.
That run still had the 8 long lines. Run again with the sentence rule
(same day): 165 lines (98 characters typical, longest 471), 20.3 s;
cancel 1,004 ms. Minutes from this transcript scored **20/22 facts (91 %),
0 wrong** on the quality test, the best score so far (the llm-bench
minutes from the benchmark transcript: 18/22, 2 wrong). Missing: T6 (Marc
makes proposals for the client side) and F5 (system in use for 6 months).

Not done in M3: the "Transcrire" page and progress display (M5).
Diarization (several people per track) is Q4 in `docs/todo.md`.

## 11. M5 engine, and the summary model in a helper process

`crates/engine`: the Python app's `Engine` (phases idle → starting →
recording → finishing → busy, commands, events polled by the page, run
modes manual / ask / auto, the question between steps, cancel, pause,
marks, resume, dismiss, import, closing). Same rules as Python: one job at
a time, enforced by the engine; a cancelled recording keeps its audio; a
failed step leaves the meeting `active` (offered again); a cancelled
*resumed* or *imported* meeting stays offered; closing the window is not
cancelling. Devices and models come through a `Backends` trait, so the 21
tests run with tone devices (real recordings) and fake models. 39 injected
bugs: 37 caught; the 2 others only change timing (cancel answers the
question at once instead of within 0.2 s; the lock is dropped explicitly
before idle, which dropping the meeting also does).

**whisper.cpp and llama.cpp cannot be in one program.** Each bundles its
own copy of ggml; linked together they collide (hundreds of duplicate
symbols, and the copies are different versions, so forcing the link would
crash). Decision:
- The engine and its tests link neither: the model code moved out of the
  logic crates into `crates/whisper` (whisper.cpp + Silero VAD) and
  `crates/llama` (llama.cpp).
- The app links Whisper. The summary model runs in a helper program,
  `meetingai-llm` (in `crates/llama`), started by the app and driven over
  a pipe, one JSON object per line (`summary::remote`). All the minutes
  logic (parts, merge, prompts, sessions) stays in the app and tested;
  only the model calls cross the pipe.
- Gains besides the fix: quitting the helper frees all its GPU memory
  before the next transcription, and a crash in it cannot stop the app or
  a recording.
- Protocol tests: the real client against the real server over pipes, 7
  tests; 14 injected bugs, all caught (cancel reaching the model at once,
  a cancel not sticking to the next request, errors and a dead helper
  reported instead of hanging).

## 12. M5 the app window

`crates/app` (package `meetingai`) replaces the shell spike: Tauri around
the engine, with the real devices (WASAPI) and Whisper; the minutes model
runs in `meetingai-llm`, which must sit next to `meetingai.exe`.
- The page (`ui/`, the Python app's, unchanged but for the Ollama wording)
  reaches Rust through ONE Tauri command, `call(name, args)`;
  `engine::api` accepts only the 23 names of the Python app's `COMMANDS`
  and checks every argument (only a real `true` answers yes, options must
  be text, the import path comes from the file dialog, never the page).
  The command runs off the window's thread, so a dialog never freezes it.
- Closing during work asks first (`confirm_close`, as in Python); once the
  user agrees, the engine closes (the meeting stays offered) and then the
  window.
- Device labels are the Python app's (`Name   ·a1b2c3`, mics with
  `(mono)` / `(2ch)`), so a shared `config.json` keeps its devices.
- Models: `%LOCALAPPDATA%\MeetingAI\models\whisper` (Whisper, Silero)
  and `...\models\llm` (Qwen3.5-9B); a file counts only at its full size.
  Download comes with the Settings page and the first-run wizard.
- Tests: 12 for the page commands (19 of 20 injected bugs caught; the last
  one is equivalent: the editor already refuses a wrong line count). The
  real page was driven in Chromium on the real engine with demo devices and
  models (`cargo run -p engine --example page`): record, mark, both
  questions, minutes written live, the meeting page; no page error. The
  real Tauri window starts on Linux and answers through `call`.
- The real backends end to end (`crates/app/tests/real.rs`, ignored: a
  recorded two-track meeting resumed, whisper.cpp large-v3-turbo in the
  app, Qwen3.5-9B in `meetingai-llm`, here on the CPU) found a bug the
  fakes could not: the client gave up when the helper was silent for 120 s,
  and on the CPU the 9B model reads a long prompt for longer than that
  before its first word, so a PC without a working GPU would never get
  minutes. Now a generation has no time limit (a helper that dies closes
  its pipe, which is seen at once); only after a cancel does the client
  stop waiting, 3 s later, keeping the text written so far, and the helper
  is then ended. 2 more protocol tests; 5 injected bugs, all caught.
- The same run then found that **Qwen3.5 thinks despite `/no_think`**: its
  answer was cut at the length limit with nothing left once the thinking
  block was removed. Its template turns thinking off by default by writing
  an empty `<think></think>` block at the start of the answer, but
  llama.cpp does not run the template (it recognises ChatML and leaves the
  block out), and `/no_think` is a Qwen3 switch. The block is now written
  by us when the template has the `enable_thinking` switch
  (`llama::answer_start`, 2 tests, 4 injected bugs caught). After the fix
  the whole run (1 min meeting, 2 tracks, CPU only) took 150 s and gave good
  minutes. **The M0 and M4 figures for Qwen3.5 (9.6 s, 11.2 s, 20/22 facts)
  were probably made with thinking on**: re-run the quality test on the PC.

- **First run on the desktop PC** (21 December): `scripts/run-app.ps1` built
  the app and `meetingai-llm` with CUDA and started the app. The device
  labels matched the Python app's. A WASAPI test with `capture` played a
  sentence through the speakers (Windows' French voice) while recording:
  Whisper (CUDA, 0.4 s) found the same sentence word for word on both
  tracks, a tenth of a second apart. The webcam mic heard the speakers,
  which is the echo of todo Q8.
- **A PC with no microphone records the PC sound only** (the user's
  choice): the desktop PC has no mic until one is plugged in. The recorder
  then has one track (`*_speaker.*` only, like an import, which both apps
  already read), no "track lost" for the mic, and the page says « Aucun
  micro trouvé : seul le son du PC sera enregistré » in place of the mic
  list. The saved mic is kept in `config.json`, so it is used again once it
  is plugged back in. A chosen mic that is missing while others are there
  is still refused. Tests: 2 recorder, 2 engine, page checked in Chromium
  (`MEETINGAI_DEMO_NO_MIC=1`); 6 injected bugs, all caught.

## 13. M5 the Settings page

- **Page « Réglages »** (21 December): the models, the names of the two
  tracks, auto-stop, the same-headset warning, the language, what happens
  after the meeting, the summary prompt (the 6 presets of the Python app or
  free text) and the two folders. Saved in the same `config.json` with the
  Python app's values (`run_mode` keeps its French text), so each app reads
  what the other wrote. The devices stay on the Enregistrer page.
- **The engine checks everything again** (`save_settings`): only known keys,
  right types and limits (names 1 to 40 characters on one line and not the
  same, prompt 1 to 8 000 characters, auto-stop 0 to 720 min); one bad value
  and nothing is saved. Refused while a recording or a job runs.
- **Folders come from the Windows folder dialog only** (`pick_folder`): the
  page cannot send a path. Meetings already recorded stay where they are.
- **Models: install, cancel, remove; no choice** (one model per task). The
  download uses `transcribe::models::download` (resume from `.part`,
  SHA-256 check, cancel), one at a time, never while the engine works;
  progress every 200 ms at most. A cancelled download keeps its piece; the
  next one asks for the rest only. Closing the window cancels it. The
  « modèle de compte-rendu non installé » notice now leads to Réglages.
- Tests: 12 in `crates/engine/tests/settings.rs` with a local HTTP server
  (resume, damaged file, cancel, busy, dialog); 24 injected bugs, all
  caught. Page checked in Chromium with the demo (`cargo run -p engine
  --example page`, fake models served by the demo itself).
- **Tried in the real app on the PC** (21 December): the Whisper model
  deleted and downloaded again from Réglages (874 MB in 15 s); the prompt
  set to the « Actions uniquement » preset, saved in `config.json` with
  all the Python app's keys kept; a short recording then gave a task table
  as asked (no task in that speech, so « non précisé »).

## 14. M5 the first-launch assistant and readable minutes

- **The assistant opens at start while a model is missing** (no new key in
  `config.json`, which the Python app shares): welcome, devices (the same
  choices as the Enregistrer page, with the no-mic and same-headset
  notices), the two models (« Tout télécharger » fetches Whisper then Qwen;
  cancel and resume as in Réglages), then an 8-second test. « Plus tard »
  closes it until the next start. Réglages can open it again at the devices
  step (« Refaire l'essai des périphériques »).
- **The test records nothing in the library** (`Engine::trial`): the two
  tracks go to a folder in the system's temporary folder, are transcribed
  with Whisper, and the folder is deleted. The page shows the levels live,
  then per track whether something was heard (peak ≥ 0.02) and the words
  Whisper found, so a muted mic or a wrong output is seen before a real
  meeting. It takes the busy phase (no recording meanwhile, cancel stops
  it) and is refused while a model downloads (it needs Whisper).
- **Readable minutes** (`ui/markdown.js`): the Markdown the model writes
  (headings, lists with nesting and check boxes, tables, bold, italics,
  code, quotes) becomes page elements built with `createElement` and
  `textContent` only, so the model's text never becomes HTML (checked with
  `<img onerror>` and `<script>` typed into the minutes). « Modifier » still
  edits the raw text; the files on disk do not change.
- Tests: 4 engine tests for the trial (+1 in the settings tests), 15
  injected bugs, 14 caught (the survivor, no audio at all, ends in the
  transcription's own « Aucun enregistrement » error); 7 node tests for the
  Markdown parser (run by the CI), 23 injected bugs, all caught. Page
  checked in Chromium with the demo (fresh start, no mic, cancel, minutes).

## 15. Echo cancellation (todo Q8)

- **The problem** (seen on the desktop PC, 21 December): on speakers, the mic
  also hears the others, about 0.1 s later, so Whisper writes their words
  twice, once under « Autres » and once under « Moi ». With a headset there
  is no echo. The user chose real echo cancellation over deleting look-alike
  lines in the transcript.
- **WebRTC's AEC3, in pure Rust** (`sonora` 0.3, BSD-3-Clause, a port of
  the WebRTC audio processing module): no C++ to build, unlike
  `webrtc-audio-processing`. It runs after the recording, before Whisper,
  on the two tracks decoded at 16 kHz, in 10 ms frames, with the PC track as
  the reference (`audio::remove_echo`). Only the copy given to Whisper is
  cleaned: the files stay as recorded, so playback still has the echo and
  both apps read the same files.
- **Headset: AEC3 first lowers the mic** until it learns there is no echo
  (about 8 s with the default « Legacy » transparent mode, up to 20 dB
  lower in a test). The « HMM » mode learns it in about 2 s, and since the
  whole recording is there, AEC3 first learns on the first 10 s, then the
  track is processed from the start: the voice is unchanged from 0 s.
- Measured on made-up tracks (noise bursts as speech, 100 ms echo): echo
  alone -30 dB or more; your voice alone unchanged (±1.5 dB); your voice
  over the others kept (> -6 dB). 20 s take 80 ms (release build), so a
  25-minute meeting about 6 s. The page shows « Suppression de l'écho dans
  le micro… » meanwhile; cancel stops it.
- Tests: 7 in `crates/audio/tests/echo.rs`, 3 in the transcription tests
  (Whisper gets the mic without the echo, one track is left alone, cancel);
  14 injected bugs, 13 caught (the survivor: a cancel during the echo step
  returning early still stops before Whisper).
- The device test no longer ends in an error when nothing is said: « no
  words » is an answer (`transcribe::NoSpeech`).
- **Tried on the PC** (21 December, CUDA build):
  - copies of the two meetings recorded on speakers that afternoon: « Moi »
    went from 3 echoed lines to 0 (9 s meeting) and from 12 to 2
    (27 s meeting; the two left are « Salut ! », heard on the mic only);
  - new recordings in the app, on speakers (the mic 3 dB lower after the
    echo step) and with a headset (0.3 dB): the user's own words stay under
    « Moi », no sentence of the video comes out twice. The echo step takes
    0.1 s for 25 s of audio.

## 16. M6 installer and updates

- **Same organisation as the Python app** (its `installer/MeetingAI.iss`,
  `launcher.cs`, `core/update.py`), proven there: each version in
  `versions\x.y.z`, a tiny launcher `MeetingAI.exe` at the top (never
  updated), `current.txt` / `pending.txt` / `trying.txt` / `started.txt` /
  `bad.txt`. A new version is prepared next to the one in use while
  nothing runs, offered on the home page (« Redémarrer maintenant », refused
  during a recording, a work or a model download), tried at the next start
  and kept only once its page has answered; otherwise the launcher goes
  back to the previous version and never tries it again. Tauri's own
  updater was not used: it replaces the app in place and cannot go back.
- **Signed versions.** `latest.json` carries the version, the archive's
  SHA-256 and size, and an Ed25519 signature of them. The private key stays
  on the publisher's PC (`%USERPROFILE%\.meetingai\update-key`, made once
  by `release keygen`); the app has only the public key
  (`crates/update/src/key.rs`, all zeros until then: no update accepted).
  The archive is checked on our own copy, unpacked into a hidden folder
  (no path may leave it), and appears only whole. Because of the
  signature, a source may be a folder or an http(s) address (the Python
  app allows folders only, as it has no signature). Where versions are
  published is still open; by default the releases folder on the PC.
- **Crates:** `crates/update` (the updater; its `launch` part is the
  launcher's choice and needs nothing else), `crates/launcher`
  (`MeetingAI.exe`, no window, no CUDA: it puts `components\cuda` first in
  the app's PATH, checks that an NVIDIA driver is there, shows a French
  message if the installation is broken), `tools/release` (key, signed
  archive, next number, licence notices).
- **Installer:** Inno Setup 6 (the Python app's, ported), per user, no
  admin, French. Refuses a PC without an NVIDIA driver 580+ (read on
  nvcuda.dll) or without WebView2. Installed apart from the Python app
  until M7 (`%LOCALAPPDATA%\Programs\MeetingAI-rs`, « Meeting AI (Rust) »,
  its own mutexes) so both can be on one PC; settings and meetings are
  already shared.
- **NVIDIA libraries** (cudart, cuBLAS, cuBLASLt: 510 MB, cuBLASLt 462 MB)
  are in the installer only, in `components\cuda`, not in updates. The
  release is built for every supported generation
  (`75-real;80-virtual;86-real;89-real;120a-real`), in `target\dist` so
  the test builds for this PC's card are not rebuilt each time.
- **Migration from the Python app:** nothing to copy. Settings
  (`config.json`) and meetings are the same files; its Whisper model is a
  faster-whisper (CTranslate2) model, which whisper.cpp cannot read, so the
  first-launch assistant downloads ours.
- **Licences:** `release licences` lists every crate built into the three
  programs for Windows (308) with its licence text (its own files, else
  those of a crate from the same repository, else the standard text), the
  C++ projects inside (`whisper.cpp/LICENSE`, `llama.cpp/LICENSE`), NVIDIA's
  and the models' notices (`licences/notices`). `THIRD-PARTY-NOTICES.txt`
  is in each version and in the installation folder.
- **Found in the first build** (0.1.0, 21 December): the launcher was built
  as `MeetingAI.exe` next to the app's `meetingai.exe`; Windows names
  ignore case, so it overwrote the app (291 KB « app »). It is now built as
  `meetingai-launcher.exe` (the installer names it `MeetingAI.exe`), and
  the build script refuses an app or helper under 10 MB.
- **Tried on the PC** (21 December, versions in the releases folder):
  - Install of 0.1.0 with `MeetingAI-rs-Setup-0.1.0.exe` (564 MB; the
    update archive is 193 MB): `current.txt` and `started.txt` 0.1.0,
    `source.txt` the releases folder, the three CUDA DLLs in
    `components\cuda`, models and settings already there (no assistant).
  - Update to 0.1.1 (`build-release.ps1 -Version 0.1.1 -UpdateOnly`): found
    at the next start, ready 6 s later, « Redémarrer maintenant » opened
    0.1.1, which was confirmed; 0.1.0 kept as the fallback.
  - Rollback: a 0.1.2 signed like a real one but whose app exits at once
    (`whoami.exe` renamed). After the restart the launcher wrote 0.1.2 in
    `bad.txt`, reopened 0.1.1 by itself and removed `versions\0.1.2`; at
    the following starts 0.1.2 was not offered again. The broken archive
    was then taken out of the releases folder and `latest.json` put back
    to 0.1.1; the next real version is 0.1.3 (this PC refuses 0.1.2).
  - The app looks for a version at start and every 6 h: a version
    published while it is open is offered at the latest 6 h later.
- **Code signing** needs a certificate (paid): not done; the installer
  script takes a `SignTool` when there is one.
- Tests: 15 updater, 8 launcher choice, 3 with the real launcher program
  (scripts standing in for versions), 5 release (what the tool publishes,
  installed apps accept), 2 page (restart refused while busy). 59 injected
  bugs, 56 caught; the 3 survivors are covered otherwise (size by the hash,
  `..` by the trailing-dot rule, the over-size download stop by the hash).

## 17. M7 parity and beta

- **No side-by-side run with the Python app** (the user's choice, 21
  December): the Rust app is judged on its own, against the M0 figures
  (section 1), the quality checklist (Q1: 82–86 %) and real use.
- **Start-up** of the installed 0.1.1 on the desktop PC (launcher
  `MeetingAI.exe` → app → page answering its first call), three starts:
  0.43 s, 0.37 s, 0.39 s; the app process logs after 0.10–0.16 s. Target
  < 1 s met.
- **Idle memory** after 20 s, window open, models not loaded: the app 195 MB
  working set (265 MB private), WebView2 six processes about 320 MB; in all
  516 MB working set, 445 MB private. No CUDA context while idle (not in
  `nvidia-smi`), but cuBLAS / cuBLASLt are loaded at start because the app
  links them; loading them only at the first transcription would lower the
  app's part.
- **Transcription time:** the M0 figure stands (25 min in 20.8 s, 73× real
  time, RTX 5070 Ti); the summary 9.6 s.
- **Beta:** two weeks of real meetings with the installed app (from 22
  December). Problems go in `docs/todo.md`; fixes ship as signed updates
  (0.1.3 and up). At the end the user decides whether the Rust app replaces
  the Python one; then the Python app is frozen.

## 18. Thinking stays off (todo Q6)

Measured on 22 December: RTX 5070 Ti, Qwen3.5-9B Q4_K_M, the 25 min
reference meeting, one transcript for all runs, the app's own minutes code
with temporary switches for the seed and for an open `<think>` block.

| seed | off: facts | off: wrong | off: time | on: facts | on: wrong | on: time |
|---|---|---|---|---|---|---|
| 1234 (the app's) | 18/22 | 0 | 9.8 s | 11/22 | 0 | 29.4 s |
| 1 | 17/22 | 2 | 9.6 s | 14/22 | 1 | 51.7 s |
| 2 | 21/22 | 0 | 10.9 s | 12/22 | 1 | 31.0 s |
| 3 | 19/22 | 0 | 9.4 s | 11/22 | 0 | 43.7 s |
| 4 | 16/22 | 2 | 9.0 s | 13/22 | 0 | 40.3 s |
| mean | 83 % | 0.8 | 9.7 s | 55 % | 0.4 | 39.2 s |

- **Off on every card:** the worst run without thinking finds more facts
  than the best one with it, four times faster.
- The app's 2,048-token limit is too short for thinking (cut before the
  answer): these runs had 12,288. The app's sampling (temperature 0.2,
  repeat penalty 1.1) was kept and not tuned for thinking.
- **Seeds matter:** the app's seed is fixed (1234), so the same transcript
  and prompt give the same minutes; but another seed moves the score from
  73 to 95 %. A change is judged over several seeds, not one run.
- One meeting only, scored by the patterns of `quality/`.

## 19. What Whisper invents (todo Q7)

Tried on 22 December with large-v3-turbo on 60 s of generated sound without
speech (silence, noise, hum, music, key clicks). With the VAD on, nothing
is written. Without it (what happens when the VAD lets a noise through),
« Sous-titrage Société Radio-Canada » on silence, « Sous-titrage ST' 501 »
on clicks, « ... » on noise, hum and music.

`transcribe::clean` runs on each utterance after Whisper. Removing real
words is worse than leaving an invented line, so:
- a piece is removed only when it is NOTHING BUT signs or known invented
  phrases (a fixed list), never because it contains one: « Merci d'avoir
  regardé le dossier » stays. A genuine « Merci d'avoir regardé cette
  vidéo » alone in its piece is lost: accepted;
- loops, inside one utterance only: a phrase 4 times in a row, a word 6
  times or up to 3 pieces 4 times are written once. Numbers are never
  touched, and « Oui. » said through the meeting stays;
- `app.log` gets the counts, not the text.

After it, the five sounds give « Aucune parole détectée » and the 25 min
transcript is unchanged, character for character. The loops were only seen
in tests, not from the real model.

## 20. Participants and names (todo Q2 and Q3)

Typed by the user: « Participants » and « Autres noms et mots » for each
meeting (before the recording, or on its page with « Enregistrer et refaire
le compte-rendu »), and « Noms et mots habituels » in Réglages. Stored in
`session.json` (`participants`, `words`) and in the Python app's glossary,
`initial_prompt`.

**Whisper does not get them.** Tried on 22 December on the 25 min meeting
with three wordings: « Hilde Gerhards » is then written right, but Whisper
skips whole passages (97, 122 and 160 lines instead of 165) and invents
others (« Pierre Valéry Wolfs Pierre Valéry Dougal Joseph Chris »). So the
Rust app ignores `initial_prompt` for the transcription, unlike Python.

**The summary model does**, with the date (not for an import) and the title.
Five seeds, same transcript:

| | Facts of 22 | Of the 19 the user did not type | Wrong |
|---|---|---|---|
| nothing typed | 18, 17, 21, 19, 16 (83 %) | 83 % | 4 |
| participants typed | 20, 20, 19, 17, 18 (85 %) | 83 % | 0 |

- It does not find more facts: it stops the mistakes about people (Nicolas
  « directeur commercial », Marc « DRH », « Josphine »).
- The app writes the « Participants : » line itself, as typed. Asked to
  write it, the model listed people who were only mentioned, or left roles
  out; it is told to start with the content, else it repeated the line and
  took the next meeting's date for this one's.
- `About::fix_names` puts back a listed name one letter wrong (7 letters or
  more, capitalised, same first and last two letters). « Kildkirard » for
  Gerhards is too far: correct it in the text.
- Minutes redone keep the old ones until the new are finished; edited ones
  are set aside as before.

Two mistakes of the scorer were corrected: a phrase could go over a table
cell, a comma or a slash (« informer Marc | Président » counted as « Marc
président »), and « fin de cette semaine » was not accepted.

Only one meeting was measured, with a list written knowing it.

## 21. A second pass for the minutes (todo Q5)

Tried on 22 December on the 25 min meeting, against the minutes written in
one call (about 8 s).

**Checking the minutes after writing them does little.** Asked for
corrected minutes, the model mostly copies the draft: ten drafts went from
185 to 190 facts of 220 and from 4 to 5 mistakes, for about 9 s more. Asked
for a list of the problems, it invents them (the next meeting's date
« absent » when it is there) and 3 lists of 10 never ended.

**Notes on each third of the meeting, then the minutes**: worse, 79 %
without participants and 74 % with them (five seeds each).

**Two drafts with different seeds, merged by a third call**: better, about
15 s more. Ten seeds, first draft against merged:

| | One draft | Merged | Mistakes |
|---|---|---|---|
| nothing typed (merge rereads the transcript) | 87 % | 93 % | 8, then 7 |
| participants typed (same merge) | 85 % | 86 % | 1, then 1 |
| participants typed (merge of the two drafts only) | 85 % | 88 % | 1, then 0 |

The two drafts do not forget the same things; a mistake made by both stays.
Temperature is already 0.2 with a fixed seed: two runs give the same minutes.

**In the app** (user's choice): on a graphics card, a meeting that fits in
one call is written twice (seeds 1234 and 1334), then a third call combines
both from the user's own instruction, so a short summary stays short and
English stays English. It does not reread the transcript. Measured with this
final wording, same meeting, ten seeds, against the first draft alone:

| | One draft | In the app | Mistakes | Total time |
|---|---|---|---|---|
| nothing typed | 87 % | 90 % | 8, then 5 | 27 to 33 s |
| participants typed | 85 % | 86 % | 1, then 0 | 21 to 27 s |

Less than in the trials above: 3 points at most, on one meeting. With the
app's own seed this meeting gains nothing (18 facts both ways; 20 then 19
with participants). The wording was not tuned further on a single meeting.

The first draft is kept if the second or the merge fails, is cut or does not
fit, and no second one is written when the first took over a minute (a card
short of memory). On the CPU, and for a meeting long enough to be cut in
parts, the minutes are written once as before.

## 22. Flash attention (todo S2)

It was already on in both engines: asked for in `crates/whisper` on a
graphics card, automatic in llama.cpp (forcing it gives the same text and
the same speed). Nothing to change. Measured on 22 December on the
5070 Ti, by turning it off:

| | On (the app) | Off |
|---|---|---|
| Transcription, 25 min meeting | 21.0 to 22.4 s | 28.2 to 29.1 s |
| its peak memory | about 1450 MiB | about 1620 MiB |
| Minutes, one draft, 6 200 tokens | read 1.3 s, write 9.1 s | read 1.5 s, write 9.7 s |
| Minutes, one draft, 24 500 tokens | read 5.0 s, write 10.0 s | read 6.5 s, write 10.4 s |

(24 500 tokens: the same transcript four times, about 1 h 40. Memory with
the long one: 800 to 950 MiB less with it on.)

Reading the transcript in larger batches (1024 or 2048 instead of 512) gains
0.3 s at most, for 0.5 to 1.7 GB more memory: left at 512. The time goes
into writing, about 100 tokens a second, nearly all of it the card's own work.
The 8 GB laptop is not measured.

## 23. Loading the summary model early (todo S3)

Measured on 22 December on the 5070 Ti, not built: it would save about
2.5 s per meeting.

| | Time |
|---|---|
| Loading the model, file still in Windows' memory | 2.2 to 2.4 s |
| Loading it from the disk (5.3 GB really read) | 2.4 to 2.5 s |
| Once, the first run of a program just built | 13.4 s (cause not checked) |

Loading it while Whisper works is possible (8.1 GB of 16 used in all) and
does not slow the transcription (21.8 and 22.0 s, against 21.8 and 22.4 s).
But it would only run on cards with room for both, the PCs where loading is
short, and not on the 8 GB laptop. It would also hold 5 GB of the card while
the app waits for the answer to « Générer le compte-rendu ? ».
For the 25 min meeting, the wait is about 22 s of transcription, 2.5 s of
loading and 21 to 33 s of writing: S1 (transcribing during the recording) is
what would shorten it.

## 24. Transcribing during the recording, without beam search (todo S1, S4)

Done on 22 December, measured on the 5070 Ti. While a meeting is recorded, a
helper (the app's own program, low priority) reads the files every minute and
transcribes the utterances that are finished. Its models are loaded for each
look only. At the end the usual transcription runs on the finished files, and
takes from the helper's memory the utterances whose sound is **identical to
the sample**, with the same settings and engine. So the transcript is the one
the usual way gives, and a helper that fails only costs the time saved. No
helper without a graphics card, in manual mode, or when turned off in Réglages
(`transcribe_ahead`).

Two tracks of 25 min, written 5 times faster than real time:

| | Transcription after the recording |
|---|---|
| Before (beam 2) | 47 s (42 s in an earlier run) |
| Beam 1 | 33 s |
| Beam 1 and the helper, 108 of 120 utterances known | **13 s** |

The rest is decoding, finding speech, the echo and the last utterances. The
transcripts are the same with and without the helper. Whole chain with the
real models at real speed, 200 s recorded: 14 of 18 utterances known, minutes
21.6 s after Stop (24.7 s without the helper); most of that is writing them.

**Beam search is gone.** whisper.cpp draws the candidates of a beam at random
and never resets its first generator: the same sound gave another text
depending on what came before (64 of 68 utterances). A new state for each
utterance makes it repeatable, but the draw stays a matter of luck. Minutes
of the 25 min meeting, one draft, ten seeds for each transcript:

| Transcript | Facts found | Mistakes in ten |
|---|---|---|
| Beam 2, old way | 87 % | 8 |
| Beam 2, new state, four draws | 80, 84, 81, 82 % | 15, 7, 14, 7 |
| Beam 5, new state | 84 % | 2 |
| Beam 1 (now) | 85 % | 8 |

The old transcript is one draw too, and scored a little above the four others:
beam 1 may cost 2 points on this meeting. Beam 1 has no luck in it and is
the fastest (17 s for the 25 min file, against 22 s and 24 s). Beam 5 made
fewer mistakes, but that is one draw on one meeting: to look at again with a
second scored meeting. `beam_size` in `config.json` is kept for the Python app
and not used here. Nothing invented was kept on silence, noise, hum, music
and clicks.

Not measured: the 8 GB laptop, and a game or another program using the card
during the meeting.

## 25. Another program fills the graphics card (todo S5)

Done on 22 December. The app reads the card's free memory from NVIDIA's own
library (`core::card`, 32 ms, nothing loaded on the card) before loading each
model. Under 2 GB for Whisper (1.4 to 1.8 used) or 6.5 GB for the summary
model (5.9 used on the 25 min meeting), the processing page says that another
program holds the card and that closing it gives the speed back. The notice
goes with the next check that finds room, or at the end. No notice on a card
smaller than the need: closing programs would not help. During a recording,
the helper of section 24 puts its look off while the card is full.

Measured on the 5070 Ti (16 GB) with a program holding part of the card and
writing to all of it sixty times a second (`core/examples/fill.rs`), 25 min
meeting:

| Held by the other program | Minutes | Transcription |
|---|---|---|
| nothing | 31 s | 19 s |
| 4 GB | 47 s | |
| 7 GB | 58 s | 41 s |
| 9 GB | 65 s | |
| 11 GB | 96 s | over 150 s, stopped |
| 11 GB, closed after about 25 s | 46 s | 35 s |

Up to 7 GB there is room for both: that part is the card's work being shared,
which the notice does not cover. A real game was worse (450 s instead of 9 s
in December). One run each; 13 GB gave 42 s for the transcription, not
understood. The last line is why the notice asks to close the program and not
to start again: a model already loaded gets its speed back.

## 26. Playback without echo (todo Q9)

Done on 22 December. On speakers, the transcription step also writes
`<prefix>_<ts>_mic_clean.opus`: the mic track Whisper got, without the
others' echo. The player reads it in place of the mic track
(`Session::playback`). The recording itself is never changed, and the name
does not end like a track, so neither app transcribes the copy.

- **Only when there is echo**: the tenths of a second one can hear and that
  came out at least 6 dB lower must be 3 % of the meeting. On copies of the
  four meetings of 21 December: 14.4 s of 28, 8.1 of 9 and 18.9 of 23 on
  speakers, 0.1 of 22 with the headset (no copy).
- **No wait**: written beside Whisper's work, about 5 s for 25 min, without
  forcing each second to the disk as the recorder does. About 11 MB an hour.
- Meetings transcribed before this version keep their echo until they are
  transcribed again.
- Not checked: how it sounds, by ear.

## 27. Telling the voices apart (todo Q4)

Done on 22 December. The transcript says « Intervenant 1 », « Intervenant 2 »…
in the order they are first heard, instead of « Autres » for everyone on the
call; the page renames and merges them as it did for « Moi » and « Autres ».

- **Both tracks, each on its own.** A track with one voice keeps its name
  (« Moi », « Autres »). Several people around the microphone are
  « Intervenant 4 (salle) » when there is also someone on the PC's side. Voices
  are not compared between the tracks: what is left of the echo gave no extra
  voice on copies of the four meetings of 21 December (always one « Moi »).
- **Models**: pyannote segmentation 3.0 (MIT) finds the turns, WeSpeaker
  ResNet34-LM (CC-BY-4.0: credit in the notices) takes the fingerprints, through
  sherpa-onnx, on the processor. 32 MB, shipped inside the app: nothing to
  install, and nothing leaves the PC.
- **How**: blocks of a minute, several at once; in each, sherpa-onnx makes
  groups, set to split rather than to mix; groups are then joined over the whole
  track by fingerprints taken on up to 40 s of speech. One pass over the whole
  track found 4 to 12 voices for 3 people depending on the threshold, or mixed
  two of them. A voice needs 8 s of speech in all (3 s or a tenth of the speech
  in a short recording) to count as one more person.
- **Measured** on the 25 min meeting against 45 passages marked by hand from
  what is said (`quality/reunion-lerian-nti-25min.speakers.json`): 3 voices
  for 3 people, 98.5 % of the speech right, 44 passages of 45. The same for
  joining thresholds of 0.45, 0.55 (kept) and 0.65. Right number of
  voices on sherpa-onnx's four samples (4, 2, 2, 2 people). Each of the three
  people alone, clean, in noise (20 and 10 dB), muffled halfway, and only the
  first 15 to 90 s: one voice in 24 cases of 24. 3D-Speaker's CAM++ is twice as
  fast but its result depended on the threshold.
- **Time**: 16 s for 25 min on this PC, beside Whisper, and most of it is done
  during the recording by the helper of section 24. Real chain, 5 min on two
  tracks of three people: transcription and voices 7 s after Stop.
- **Minutes**, ten seeds: 88.2 % of the facts and 1 mistake in ten, against
  84.5 % and 8 mistakes with « Autres » everywhere; 85.0 % and 1 mistake once
  the people are renamed. The minutes name who does what.
- **A program of its own**, `meetingai-voices.exe`: sherpa-onnx's library cannot
  be linked in the app with Whisper (same symbols twice, LNK1169). If it fails,
  the transcript is kept with « Moi » and « Autres ».
- Can be turned off in Réglages (`separate_voices`). Older meetings stay as they
  are until they are transcribed again.
- **Limits**: very short answers can go to the wrong person, and so does a
  sentence where someone cuts in (a line has one speaker). Only one long
  meeting was measured. Not measured on the 8 GB laptop.

## 28. Two people under one name (beta, 23 December)

The user's first long recording with 0.1.4 (8 min, a filmed sketch: five
people, quick replies) put two men under « Intervenant 2 », and the fifth
person inside another. The fingerprints told them apart (each man's turns are
0.7 to 0.9 like his own voice, about 0.3 like the other's), but sherpa-onnx's
groups in a block of a minute mixed them before the fingerprints were compared,
and nothing undid it.

Now **each turn has its own fingerprint**, and turns are joined over the whole
track. A turn under 1.5 s does not count when voices are told apart: it goes to
the nearest one. sherpa-onnx only decides where a turn ends (its threshold went
from 0.6 to 0.5, which cut one more turn between two people).

| | Before | Now |
|---|---|---|
| Sketch, 38 passages marked from the words (`quality/orchestre-8min.speakers.json`) | 33 (88.6 %) | 37 (92.8 %) |
| 25 min meeting, 45 passages | 44 (98.5 %) | 44 (99.2 %) |
| sherpa-onnx's four samples (4, 2, 2, 2 people) | right | right |
| One person alone, 24 cases | 24 | 24 |

- Joining thresholds of 0.5, 0.55 (kept) and 0.6 give the same result on both
  meetings; 0.4 mixes the two men again.
- 20 s for the 25 min meeting (16 s before, section 27).
- Still wrong: very short replies, a line where two people speak, some lines of
  the fifth person. Music counts as a sixth voice, with no line of its own.
- The settings were chosen on these two recordings: a real meeting with several
  people is still to be checked.

## 29. Voices known from one meeting to the next (23 December)

Asked by the user: be named automatically, and have someone renamed
« Nicolas » recognised next time.

- **How it learns.** Each meeting folder keeps the fingerprints of its voices
  (`voices.json`, about 8 KB a voice). Renaming someone copies theirs to the
  voice book (`voices.json` next to `config.json`), unless the box
  « Reconnaître cette voix… » is unticked. Correcting a name moves the voice to
  the right person. The five latest recordings of a person are kept, and a voice
  is compared with the closest. A recognised voice teaches nothing by itself, so
  a mistake does not spread. Names that say nothing (« Intervenant 7 »,
  « Autres ») are not learned.
- **The user** reads aloud for 16 s in Réglages (« Enregistrer ma voix »); the
  recording is deleted, the fingerprint kept. Alone at the microphone is « Moi »
  as before, whoever it sounds like; the recording serves when several people
  are around it, and in an imported file.
- **A wrong name is worse than « Intervenant 2 »**: a name needs 5 s of speech,
  0.6 alike, and the next best person 0.1 further. One person is one voice.
- **Measured** on the recordings of this PC: the same person in two recordings
  0.71 to 0.87 (8 s or more), two people 0.5 at most on clean speech. Learning the
  voices of one recording and looking for them in others: 4 of 4 people found, 23
  other voices all left unnamed. With Whisper, Francis, named in the recording of
  22 December, is named in that of 21 December.
- **Privacy.** A voice fingerprint is personal data: it stays on this PC, the page
  says to tell the people concerned, each voice can be deleted, and turning
  `remember_voices` off keeps no fingerprint of new meetings. Deleting a voice
  leaves the fingerprints in the folders of past meetings.
- **Not checked:** the user's own voice (their microphone was almost silent in the
  0.1.4 tests; 0.63 between two recordings, one of 3 s: just above the limit), the
  same person on two different microphones, two people with very similar voices.
- Meetings transcribed before this version have no fingerprint: transcribe them
  again before renaming. 0.1.6 had no way to do it on a finished meeting (only
  importing its audio file as a new one), hence « Transcrire à nouveau » on the
  meeting's page: it asks first, the old transcript stays until the new one is
  saved, a corrected text is kept aside (`transcript.edited….json`), and the
  minutes follow the run mode. Names given by hand are lost, except known voices.

## 30. Copy and Word export (todo F1, 23 December)

- **« Copier »** on the minutes and on the transcript puts two versions in the
  clipboard: with headings, tables and bold (Word, Outlook), and plain text
  without Markdown marks (a chat). Through the page's `copy` event: no permission
  to ask, no plugin.
- **« Exporter en Word »** writes one `.docx` with the title, the date, the
  minutes and the transcript, where the user says. Written by `engine::word`
  (six small XML files in a zip, no new library): the page sends the minutes as
  the blocks it shows, so there is one Markdown parser. The transcript is read
  from the meeting. Real Word styles, so its navigation pane and contents work.
- The file is written beside, then renamed: if the old one is open in Word, it
  stays whole and the page says to close it.
- Opened in the real Word on this PC: styles, numbers, table and accents right.
- « Transcrire à nouveau » became « Retranscrire » on the button, for lack of room.

## 31. Deleting (todo F2, 23 December)

- **« Supprimer la réunion »** moves the whole folder to the Windows Recycle Bin,
  after a question. Never while someone works on it. The files exported to the
  minutes folder and the known voices stay, and the question says so.
- **Old audio** (`audio_days`, « Audio des réunions terminées »): never by
  default, or after 30, 90, 180 or 365 days. At the start of the app, the audio
  of meetings that have a transcript and nothing left to do goes to the Recycle
  Bin; the text stays. Any other number in `config.json` does nothing. Without
  audio the page has no player and no « Retranscrire ».
- `core::trash` uses Windows' own `SHFileOperationW`; with no Recycle Bin (a
  network drive) Windows is asked to warn before it destroys anything (not
  tried). It is a backend with no default, so a test cannot reach the real one;
  one test for the real one is run by hand (`--ignored`), done on this PC.

## 32. Search inside the meetings (todo F3, 23 December)

- The search box of the home page also looks in the transcripts and the minutes
  (`core::search`). Capitals and accents do not count, a word may be only begun,
  and every word must be somewhere in the meeting: text, speaker, title or date.
- Up to three passages per meeting, those with the most of the words, and the
  number of others. A click opens the meeting at that line, outlined.
- No index: the files are read at each search, 0.2 s after the last key. 200
  meetings of 1,000 lines take 0.6 s on this PC (release build, files already in
  the Windows cache).

## 33. Questions about a meeting (todo F4, 23 December)

- « Poser une question sur cette réunion » on the meeting page (`summary::ask`),
  with the summary model. It gets the transcript with numbered lines, must use
  nothing else, and puts the number of each line it used: `[12]`. The app drops
  numbers that do not exist; the page shows the others as times that lead to the
  line. A number proves that the line exists, not that it supports the answer.
- A meeting too long for one call is read in parts; the notes of the useful parts
  make the answer. Nothing useful: « La réunion n'en parle pas. »
- One question at a time, each on its own (no follow-up), cancellable. The
  meeting is only read. Answers stay until the app closes and are not saved.
- The model is loaded for each question and unloaded after: Whisper needs the
  memory of the card.
- Tried with the real model on a copy of the 22 December meeting (169 lines), 5
  questions: every line cited exists, and a price never mentioned was not
  invented. Two mistakes: a repeated phrase taken for a recognition error, and
  words of Intervenant 4 given to Intervenant 2 (the link leads to the right line).
- Speed on the RTX 5070 Ti, card free: 1.0 to 2.2 s an answer, plus 2.6 s to load
  the model. The same meeting ten times over (1,690 lines, two parts): 10 s, and
  a fact put once at line 1,501 was found. While a game held 11 of the 16 GB,
  47 s passed before the first word: the notice about the card is shown.
  `cargo run --release -p summary --example ask` measures it again.

## 34. The actions of every meeting (todo F5, 23 December)

- A page « Actions » lists the tasks of all the minutes, by meeting, with the
  person and the deadline; a box to tick, a choice by state and by person, and
  « Copier la liste ».
- Read by `core::actions` in the minutes, without a model: a table or a list
  under a heading about tasks or actions, or any table with such a column. So a
  task corrected in the minutes is corrected in the list. Minutes written in
  another form (« Résumé court ») give none.
- Ticks are in `actions.json` in the meeting's folder: `session.json` and
  `minutes.json`, shared with the Python app, do not change. The key is the words
  of the task: minutes written again keep the ticks of the tasks with the same
  words, and lose the others.
- Tried on the user's real minutes (only read): the 6 tasks of two meetings
  found, « Aucune tâche… » of a third left out.

## 35. Texts made from the minutes (todo F6, 23 December)

- « Préparer… » beside the minutes: follow-up e-mail, short summary, or the
  minutes in English, Spanish or German (`summary::compose`, the summary model).
  Only the minutes are given, so what the user corrected is what gets sent. The
  app sends nothing: the text is copied. Shown like an answer, not saved.
- Long minutes are translated in parts; a mail or a summary of minutes too long
  is refused rather than cut.
- Real model, minutes of 22 December (4,500 characters), after loading: mail
  4 s, summary 2 s, translations 9 to 11 s; figures, people and deadlines kept.
  Mistake seen: « intérimaires » became "interns" in English. Hence « Relisez
  avant d'envoyer » under each text.
  `cargo run --release -p summary --example compose` does it again.

## 36. A question to all the meetings (todo F7, 23 December)

- On the home page, to every meeting or to those of the folder chosen
  (`summary::across`). They do not fit in one call (16,384 tokens at most, for
  speed): the meetings that share words with the question come first, a rare word
  counting more, then the latest. Each gives its minutes (a third of the room at
  most) and up to 24 lines around those words.
- Each piece has a number, shown as a link to the meeting and the moment. The
  answer says how many meetings were read when not all were: with many meetings
  it can miss one that says it in other words.
- Real model, the 7 meetings of this PC: 0.7 to 2.2 s an answer after loading,
  sources right, a price never mentioned not invented.

## 37. Notes, templates and folders (todo F8 to F10, 23 December)

- Extra fields of `session.json`, like the participants: `notes`, `template`,
  `template_text`, `label`. All changed in « Détails » on the meeting page.
- **Notes** typed during the recording are saved 0.7 s after the last key and
  before the end, and given to the final minutes, not to each part of a long
  meeting. Given as plain lines, « Livraison par Morel » and « Zoé prévient
  jeudi » became a delivery on Thursday in 2 draws of 3; each in quotes, in 0 of 5
  (one sentence ambiguous).
- **Templates**: the instruction in Réglages can be kept under a name and chosen
  for each meeting. The meeting keeps the text: changing or deleting the template
  does not change it. In `config.json` as `templates`, unknown to the Python app,
  which keeps unknown keys.
- **Folders** (« Dossier ») are a name typed on the meeting, nothing moves on the
  disk; the home page filters on it.
- Found on the way: two settings saved at the same instant used the same
  temporary file, and one failed (« Réglages non enregistrés »). Now one after
  the other.

## 38. Outside the window: calls, shortcuts, notifications (todo F11 to F13, 24 December)

What to say and when is in `engine::desk` (tested without a window); showing it
is in `crates/app/src/desk.rs`.

- **Call reminder**: every 5 s, the programs with an active recording session on
  a microphone (WASAPI). A known call app or a browser that holds it for 8 s,
  with no recording: a notification with an « Enregistrer » button, once per
  call. Two minutes away from the microphone make a new call (some apps let it go
  when muted). A web view is named after its program (Teams). Nothing is ever
  recorded without the click. A browser is only « Votre navigateur »: Windows
  does not say which site.
- **Shortcuts**: Ctrl+Alt+R starts or ends, Ctrl+Alt+M marks. If another program
  holds one, the same with Shift; Réglages shows those in place. Found at once:
  Ctrl+Alt+M was taken on the desktop PC. A second press within 3 s of the start
  does not end the recording.
- **Icon near the clock**: menu, red dot while recording. « Rester ouvert près de
  l'horloge » is off by default: closing the window still closes the app, and
  then there is no reminder.
- **Notifications** only when the window is not in front: minutes ready, answer
  expected, problem, track lost or silent. Windows needs a name for them in
  `HKCU\Software\Classes\AppUserModelId\app.meetingai.desktop`, written at each
  start and removed by the uninstaller (from the next installer on).
- Settings in `config.json`, unknown to the Python app: `notifications`,
  `call_reminder`, `shortcuts`, `keep_in_tray`.
- Tried in the real window on temporary folders, with a small recorder renamed
  `zoom.exe` and simulated keys: reminder, start, mark, end, hidden window,
  second start. Windows received every notification, but showed none on screen
  that day (probably « Ne pas déranger »): **a click on one is not tried**, nor
  the menu near the clock, nor a real Teams or Zoom call.

## 39. Back-to-back meetings, and opening with Windows (todo F21 and F20, 24 December)

- **A new recording goes first.** Started while a meeting is processed (page,
  shortcut, menu, call reminder), it stops that work and takes the phase straight
  from it, never through idle (`Engine::take_over`). The meeting stays `active` on
  the disk, so closing or a crash loses nothing, and the engine goes on with it by
  itself when nothing runs. One thing at a time was kept on purpose: two at once
  would fight for an 8 GB card and for the sound of the call.
- The interrupted step starts again from its beginning (seconds, up to a minute
  for a long meeting). A file being imported is first copied whole. The device
  test and the recording of one's own voice (8 to 16 s) are not interrupted.
- A question left without an answer (« Passer à la transcription ? ») is not
  answered for the user: that meeting is « À reprendre » on the home page.
- A second press of the shortcut within 3 s of the end does not start another
  recording.
- **Opening with Windows**: off by default, only in the installed app. The `Run`
  key starts the launcher (`--silent`), so updates change nothing. Windows keeps
  the choice, not `config.json`; one turned off in the Task Manager is shown off.
  The window opens normally: the launcher, never updated, cannot tell the app to
  start hidden. The registry part is tested on a key of its own, not the real one:
  a real start of Windows is not tried.

## 40. Calendar file (todo F14, 24 December)

- An `.ics` file chosen on the Enregistrer page: title and participants of a
  meeting from two hours ago to two weeks ahead. The one on now is filled in by
  itself, never over what is typed. A recording started by the shortcut, the call
  reminder or during another work takes it too. With two at once, nothing is
  guessed.
- `meetingai_core::calendar` is ours, without a library: repeated meetings
  (days, weeks, months, years, « second Tuesday »), exceptions and moved ones,
  the time zones written in the file (Outlook names them its own way), else the
  zone of the PC. Left out: all-day events, cancelled ones, rooms. A rule it does
  not follow shows its first meeting only.
- The file is read on this PC each time and never written. No calendar address on
  the Internet: the app would have to contact a server. So **the file does not
  follow later changes** of the calendar, unless another program rewrites it.
- Tested on files written like those of Outlook and Google, not yet on a real
  export of the user.

## 41. Next meeting and chapters (todo F15, F16, 24 December)

- « Préparer la prochaine réunion », shown once a folder is chosen: last
  decisions, open points and questions to ask, from the minutes of its last 5
  meetings, each with a link. The open tasks are copied by the app from the
  « Actions » page (not ticked), never written by the model. Nothing is saved.
- Asked for « one sentence each », the model wrote long points and repeated them
  under « À aborder ». 4 points, 20 words, and questions ending with « ? » fixed it.
- Chapters: the model gives the first line of each subject and a title. Written
  with the minutes from 10 minutes of meeting, or with « Découper en chapitres »;
  kept in `session.json` (`chapters`: start, title). A failure there never loses
  the minutes.
- Asked before the text only, the model copied lines instead of writing titles:
  the rules come again after it, and a copied line is refused.
- One chapter for about 3 minutes. On the 25-minute meeting: 8 chapters in 2.3 s,
  on the points of its agenda; with one for 5 minutes, the new system was hidden
  in the chapter before.
- A long meeting is read half an hour at a time (10,000 tokens). Given 2 h 13 at
  once (our two test meetings, four times over), the model left 73 minutes
  without a chapter and misplaced subjects; in 5 parts (15 s) every restart was
  found.
- `cargo run -p summary --example next` does both on a folder, only read.

## 42. Speaking time, PDF, backup (todo F17 to F19, 24 December)

- « Temps de parole »: the length of the lines of each person, from two people
  on. Only as right as the voices told apart.
- PDF: the page lays the meeting out in `#paper` (`@media print`) and WebView2
  prints it (`PrintToPdf`, A4). No PDF library, and any alphabet works. Written
  beside, then renamed, as for Word.
- The save dialogs open in the reports folder, now made first: when it did not
  exist, Windows opened Documents.
- Backup (Réglages): meetings, settings and known voices to
  `Sauvegarde Meeting AI` in a chosen folder. A file is copied again when its
  size or time changed; nothing is deleted there, so a deleted meeting stays.
  Started by hand only; not encrypted; exported Word and PDF files are not in it.
- Only folders that are meetings are copied (the others are counted and said), and
  a meeting in use waits. Refused: a backup folder inside the meetings, or the
  other way round. Same disk as the meetings: said, not refused.
- « Restaurer » brings back the meetings missing here, with the known voices if
  there are none; it never changes a meeting that is here. The settings file is in
  the backup but is not put back over an existing one (its folders may differ).
- A recording started meanwhile stops it and says so; the next one goes on from
  there.

## 43. Public on GitHub (25 December)

- Source and releases: https://github.com/Alireza-9631/meeting-ai-rs. A release has
  three files: the installer, `MeetingAI-x.y.z.zip` and `latest.json`.
- Installed apps read `source.txt`, now
  `…/releases/latest/download` (GitHub sends it to the newest release). So EVERY
  release must carry the zip and `latest.json`, and never be a pre-release, or
  installed apps no longer find updates. The desktop PC installed from 0.1.0 keeps
  the releases folder as its source.
- The 0.4.0 installer holds the same programs as the signed 0.4.0 update.
- Commits use the GitHub no-reply address, not the personal one.
- Licence: AGPL 3 with an exception for CUDA and WebView2 (`COPYRIGHT.md`), and a
  paid licence for closed-source products (`LICENSE-COMMERCIAL.md`); chosen by the
  user on 25 December, after a few hours under PolyForm Noncommercial. All 368
  libraries are compatible. Code from others needs their written agreement
  (`CONTRIBUTING.md`). Installer not code-signed.

## 44. Licence in the app, icon (25 December, 0.4.1)

- Réglages, « À propos et licence »: version, copyright, no warranty, and buttons
  for the licence, the source code of this very version (`/tree/vX.Y.Z`, so every
  release needs its tag), the commercial licence and the notices. The page only
  names one of the four; the app knows the file or the address (command `open`).
- `LICENSE.txt` (copyright, exception, AGPL text) is in each version, so in the
  updates too, and in the installation folder.
- Icon: `ui/icon.svg` (speech bubble, sound wave, spark), and `icon.ico` in nine
  sizes, 32 first because Tauri shows the first one; up to 24 px a simpler drawing.
  `MeetingAI.exe` has it too. The installer's `MeetingAI.ico` was never changed by
  updates: each version now puts its own there at start.
- The README screenshot is the real page with made-up data, its texts translated by
  hand; the caption says so. The app has no English interface.

## 45. English interface (26 December, 0.5.0)

- Two settings, French or English: `ui_language` (page, messages, notifications,
  menu near the clock) and `minutes_language` (minutes, headings, exports,
  « Intervenant 1 » or "Speaker 1", e-mails). The spoken language stays a third one,
  for Whisper. A meeting in English can so have French minutes, and the reverse.
- An existing installation stays in French. A first launch follows Windows: French on
  a French Windows, else English. The assistant's first screen has the choice too.
- The names Moi / Autres and the instruction follow the language of the minutes unless
  the user changed them.
- French stays in the code with its English beside it (`tr`, `t!`, `w` in
  `core/src/lang.rs`); the page has a table, `ui/lang.js`, keyed by the French text.
  Tests refuse a text that has only one language. The language is one for the whole
  program, so tests in English have their own file (`tests/english.rs`).
- Kept as they are: names on disk and in `config.json` (shared with the Python app),
  the log, and the prompts of questions, which answer in the question's language.
- Found with the real models, on a made-up conversation read by a Windows voice: with
  the spoken language left on French, Whisper half translates English into French. So
  English chosen in the assistant also sets the spoken language to automatic detection,
  as on an English Windows. Then all 11 turns were right but for a missing comma, which
  made "We approve the stand, Mark" a "stand mark" in the minutes.
- A changed language reloads the page. Asking the engine for `state` empties the event
  queue: a test script that calls it takes the page's answers away.
- The installer speaks both; English for any Windows that is not in French.

## Still open (from the roadmap)

- Minimum PC (GPU VRAM, RAM) — from the Windows numbers above (8 GB reference).
- Models in the installer or downloaded at first run (Réglages can already
  download them, and so does the first-launch assistant).
- Commercial timeline.

## 46. New icon and new look (28 December, 0.6.0)

- Icon: five sound bars that draw an "M"; the white ones and the mint ones are the
  two tracks (you, the others). `ui/icon.svg`, and `icon.ico` in the same nine sizes;
  16, 20 and 24 px have their own drawing on whole pixels, sharp near the clock.
- The page keeps its features and its texts. What changed: subjects in cards, the
  date before each meeting, a colour per speaker also in the speaking time, small
  buttons with an icon instead of underlined links (icon alone, with its tooltip,
  when the column is narrow), switches in Settings, and « Enregistrer les réglages »
  always in sight.
- Colours are variables at the top of `ui/app.css`, light and dark. Texts have a
  contrast of at least 4.5 on their background, the edge of a field 3.
- `ui/tests/look.test.js`: every icon asked for is drawn, every picture exists,
  every colour is defined in both themes.

## 47. The choice of the AI models (29 December, 0.7.0)

- Replaces "one model per task" of 19 December: one RECOMMENDED model per task, others
  possible. The two of the app stay the default, and nothing changes on a PC that has them.
- `crates/engine/src/models.json` is the list: name, notes in both languages, licence,
  graphics memory, settings, files with size and SHA-256. Its order is the preference: the
  first that fits on the card is recommended. One mistake refuses the whole list; a model
  with a later `min_app`, or for an engine this version does not have, is only skipped.
- A newer list can come without a new version: `models.json` next to `latest.json`, signed
  with the same key (its own first line, so one signature never passes for the other). It
  is taken only if its `number` is higher, kept in the models folder, and its signature is
  checked at every start. EVERY release must now carry `models.json` (four files): the app
  reads it from the latest release. Never take a model out of the list: PCs have it.
- In use: the user's choice if installed, else another installed one (a lost file must not
  stop a meeting), else the one to install. Settings `asr_model` and `llm_model`.
- « Ajouter depuis un fichier… » (Réglages and the assistant), for a PC that cannot reach
  Hugging Face: a file of the list is known by its fingerprint, whatever its name, and goes
  where a download would put it, with the voice detection lying next to it. Any other `.bin`
  or `.gguf` is copied to `own/`, loaded once IN ANOTHER PROGRAM (`--check-model`, or the
  helper) and refused if it does not work; it is shown as not tested.
- Online AI was left out: everything stays on the PC.
- Tried in the real window: two damaged files refused, Qwen recognised under another name,
  an unknown Whisper file added, chosen, and used for a transcription and its minutes.
- Not done: the exam that a model must pass before it enters the list, and the first
  candidates (TheWhisper turbo, Whisper large-v3, Gemma 4 12B, a smaller Qwen). Going back
  by itself when a model stops loading is not done either.

## 48. Trial of Cohere Transcribe 2 (30 December, outside the app)

The 25 min French meeting, RTX 5070 Ti, the app's own rules (`transcribe`) with the engine
replaced: `transcribe-cpp` 0.6.0 (transcribe.cpp, MIT), Q8_0 files of handy-computer (Apache 2.0).

| | Whisper turbo | Cohere 2 | Cohere 2 nano |
|---|---|---|---|
| Whole transcription | 16.9 s | 19.4 s | 10.4 s |
| Graphics memory | 1.4 GB | 2.8 GB | 1.0 GB |
| Words without "euh" | 3,546 | 3,622 | 3,627 |
| Facts in the minutes, mean of 8 draws (of 22) | 17.8 | 16.6 ("clean" style: 17.4) | 16.1 |
| Wrong facts, in the 8 together | 2 | 0 ("clean": 4) | 0 |

- The transcription is better: about 70 words that Whisper dropped (a whole sentence of Marc
  at 16:20), and clear mistakes corrected (« les points sur les liens » / « sur les i »,
  « ton nom » / « tort », « ligne » / « réunion »). Judged by reading, not by listening: there
  is no checked transcript of this meeting. Whisper was better in a few places (« 20 % », lost).
- The minutes are NOT better: draws of one transcription differ (15 to 20) more than the
  models do. The facts file was written from a Whisper transcript.
- The style "clean" only removes the hesitations and repetitions: the one to use.
- Nano: « Valérie » for Valéry each time, « le léo » for layout, and a sentence invented on
  10 s of pure silence (the full model: nothing on silence, hiss, rumble, hum, keys).
- Cancel: 41 ms. Same result each time. Detecting the language: 0.2 % of the words change.
- No list of words or context can be given to it (`vocabulary` and `prompt` false).
- CUDA works on Windows, though its documentation only says Linux: build with LOCALAPPDATA set
  to an ordinary folder (it makes a junction there), and link `cudart_static`, `cuda`,
  `cublas`, `cublasLt` from a build.rs. First build: 8 min for one card generation.
- In the app it needs a program of its own (a third copy of ggml), like `meetingai-llm`.
- Not tried: English, two tracks, transcribing during the recording, the 8 GB laptop.
  The first three: section 49.

## 49. Cohere Transcribe 2 in the app (30 December, 0.7.0)

The user's choice: the full model as a second choice for the transcription. Whisper stays
the recommended one (the minutes are no better, and it needs less memory).

- `meetingai-asr` (`crates/asr`): a fourth program next to the app, with transcribe.cpp and
  its own ggml. The app talks to it by pipes (`transcribe::remote`): one JSON line, then the
  sound as raw f32. It has its own process also while recording: the helper that transcribes
  ahead starts it for each look. The voice detection stays whisper.cpp's Silero, so both
  models get the same utterances.
- The engine is told by the end of the file's name: `.bin` whisper.cpp, `.gguf`
  transcribe.cpp. The list refuses an entry where the two differ. A `.gguf` file the user
  adds is for the minutes, unless its size and fingerprint are those of a transcription
  model of the list.
- `codes` in the list: the languages a model knows. Cohere knows neither Persian, Russian
  nor Turkish: Réglages warns, and a transcription in one of these says why it stops.
- Versions up to 0.6.0 do not read the list; a later list with an unknown engine is skipped
  entry by entry, so nothing breaks in an older app.
- Found while trying: the times of the words leave out a « ? » written alone (French puts a
  space before it), so the questions lost it. The text is now the model's own, the words
  only give the times.
- Tried on the PC: 100 s and 35 s of the French meeting on two tracks with an echo,
  transcribed during the recording (4 of 11 utterances ready at the end, the same number as
  Whisper), voices told apart, minutes; an English talk made by a Windows voice, in the real
  window, model chosen in Réglages (names, sums and dates right on the PC track); without a
  graphics card (falls back to the processor with a warning).
- Not tried: a real English meeting, the 8 GB laptop.

## 50. Trial of Nemotron 3 for telling the voices apart (30 December, outside the app)

Asked by the user: can people be told apart better? `Nemotron-3-Diarization-Q8_0.gguf`
(NVIDIA, OpenMDW 1.1, 109 MB, converted by handy-computer) with `transcribe-cpp` 0.6.0, the
library of `meetingai-asr`, on the processor. Three ways compared: today's (section 28);
Nemotron alone; Nemotron's turns, then our fingerprints and our joining ("both").

Words given to the right person, line by line as the app does, Whisper's text:

| | Today | Both |
|---|---|---|
| Sketch, 8 min, 5 people (marked passages) | 91.3 % | 93.0 % |
| Meeting, 25 min, 3 people (marked passages) | 98.9 % | 99.1 % |
| Made-up dialogues, calm, 3 people (3 x 5 min) | 92.1 % | 94.9 % |
| calm, 5 people | 90.3 % | 93.0 % |
| quick replies and overlaps, 3 people | 59.3 % | 88.7 % |
| quick replies and overlaps, 5 people | 53.9 % | 87.8 % |

- The made-up dialogues are real sentences of the two recordings, cut and mixed in random
  order (quick: 40 % of the turns under 2 s, a quarter overlap). Harder than a real meeting,
  but the truth is known exactly. Today's way then takes three people for one or two: its
  turns mix two people, so their fingerprints do too.
- On the two real recordings the gain is small: 37 passages of 38 both ways for the sketch,
  44 then 45 of 45 for the meeting.
- Alone, Nemotron gives one person two numbers now and then (75 % of the speech right in one
  dialogue, 93 % with the fingerprints). The fingerprints also stay needed for the names.
- Eight people in five minutes: 75 % of the speech today, 77 % with both. Not solved.
- It leaves 3 to 10 % more of the speech without anyone; the nearest turn takes it, as now.
- One person alone: one voice in 3 cases of 3. sherpa-onnx's four samples: right number.
- Time: 18 s for 25 min on the processor, before the fingerprints (today: 20 s in all).
- **Cutting a line where the voice changes, by the times of the words: not kept.** Better on
  the made-up quick dialogues (87.8 to 92.8 % and 88.7 to 98.8 %), but not on the real ones
  (93.0 to 92.1 %, 99.1 to 98.8 %): Whisper's word times are not exact, and good sentences get
  cut (« Non mais je / rêve ! »).
- Not tried: a real meeting with many people, the microphone track with its echo, the work
  during the recording, the 8 GB laptop.

## 51. Nemotron 3 in the app (30 December, 0.8.0)

Asked by the user after the trial (section 50).

- **`meetingai-turns`** (`crates/turns`): Nemotron alone, on the processor, one thread.
  `meetingai-voices` starts it, asks it who speaks when in each block, and takes the
  fingerprints. They cannot be one program: sherpa-onnx's library is built with another C
  runtime than transcribe.cpp (LNK2038). The app, the joining (`join.rs`), the voice book and
  the work during the recording did not change.
- **Blocks of one minute**, as before, not the whole track as in the trial: about as good, and
  they can be done during the recording. Each person's turns stay together in a block, as the
  library gives them: a turn without a fingerprint goes with the one before, the same person's.
  A fingerprint is taken only where no one else speaks.
- **The way of section 28 is the fallback**: program or model missing, broken, stopped or
  unreadable answer → pyannote's turns from there on, and « without Nemotron: … » in the log.
  Tried with the real programs: model cut short, model missing, program missing, not a program.
- **Found by the real try only**: under 0.1 s of sound, the fingerprint model gives numbers
  that are not (NaN). One of them made the whole answer unreadable, so a whole track had no
  names; they count as no fingerprint now. The trial's own figures had them too.
- Shipped with the app, as the other two voice models: 109 MB more in the installer and in each
  update. Licence OpenMDW 1.1, text and notice in `licences/notices/nemotron.txt`.

Words given to the right person, in the transcript of the real chain (Whisper, `transcribe`):

| | Section 28 | Nemotron |
|---|---|---|
| Meeting, 25 min, 3 people | 98.9 % | 99.2 % |
| Sketch, 8 min, 5 people | 91.8 % | 93.6 % |
| One microphone in a room, 5 people, quick replies (made up) | 47.9 % | 94.3 % |

Seconds of speech given to the right person, made-up dialogues (three of 5 min each): calm, 3
people 92 → 98 %; calm, 5 people 90 → 92 %; quick, 3 people 57 → 97 %; quick, 5 people 53 → 91 %;
8 people 75 → 78 % (one better, one worse, one much better: not solved).

- One person alone: still one voice (3 of 3). Voices learned the old way are recognised (3 of
  3), and no one of another meeting is.
- Whole chain at real speed (`chain`, 200 s): both tracks told apart, echo in the microphone
  removed, 2 blocks of 6 done during the recording.
- Time for 25 min: 23 s instead of 20. Memory: 144 MB more for each block worked on at once.
- Not tried: a real meeting with many people, the 8 GB laptop, a processor much older than
  this one (the fallback should do).
