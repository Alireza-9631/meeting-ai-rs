# Windows setup (M0, NVIDIA)

One-time installs on the PC with the NVIDIA card. All are free; none needs to
stay installed after M0 except what you want for development.

1. **Rust** — https://rustup.rs, default toolchain `stable-x86_64-pc-windows-msvc`.
2. **Visual Studio 2022 or 2026** (Build Tools, or Community with the editor)
   — workload "Desktop development with C++" (MSVC + Windows SDK), and let
   the install finish: an incomplete one breaks the build. Needed by Rust
   (msvc), whisper.cpp and llama.cpp. 2022 is the tested one; with 2026, if
   CUDA says "unsupported Microsoft Visual Studio version", add the 2022
   Build Tools: the M0 script then prefers 2022.
3. **CMake** ≥ 3.24 — `winget install Kitware.CMake`.
4. **LLVM** (for `libclang`, used by bindgen) — `winget install LLVM.LLVM`,
   then set `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.
5. **CUDA Toolkit 13.x** (latest), installed **after** step 2 so it adds its
   Visual Studio support (otherwise CMake says "No CUDA toolset found") — https://developer.nvidia.com/cuda-downloads.
   After install, `nvcc --version` must work in a new terminal. CUDA 13
   needs an NVIDIA driver **580 or newer** (`nvidia-smi` shows the version;
   update it with the NVIDIA app if older).
6. **Tauri CLI** (only to make an installer later) — `cargo install tauri-cli --version "^2"`.
   WebView2 is already part of Windows 10/11.

Open a **new** "x64 Native Tools Command Prompt for VS 2022" (or a PowerShell
where `cl` works), then:

```powershell
cd meeting-ai-rs
powershell -ExecutionPolicy Bypass -File scripts\run-m0.ps1 `
    -Session "$env:USERPROFILE\MeetingAI\Enregistrements\<a real meeting folder>" `
    -PythonApp "C:\path\to\meeting-ai"
```

The script builds with CUDA for your card only (it reads the GPU generation
from `nvidia-smi`: RTX 4070 Laptop = 89), downloads the two chosen models
(~6.5 GB: **Whisper large-v3-turbo** and **Qwen3.5-9B**;
+1.6 GB with `-PythonApp` for the comparison), runs the tests and writes
`results\summary.md`. The app's own transcription (M3) then summary (M4)
run on a copy of the meeting (`results\m4-meeting`); your meeting itself
is not changed. The transcript is in `results\m3-transcript.txt`, the
minutes in `results\m4-minutes.md`.

Models from earlier versions of the script are no longer used and can be
deleted from `models\`: `ggml-small.bin`, `Qwen3-4B-Q4_K_M.gguf`,
`Qwen3-8B-Q4_K_M.gguf`, `Mistral-7B-Instruct-v0.3-Q4_K_M.gguf` (~12 GB).

## Manual parts

**Recording** (M2 recorder; devices and folder come from the Python app's settings):

```powershell
cargo run -r -p capture -- list
cargo run -r -p capture -- record                 # Enter = stop, p = pause, m = mark
```

To try during the test: play a video, stay silent for minutes, press `p`
then `p` again, press `m`, unplug the headset and plug it back (the track
must come back by itself), and once let it run **two hours**. Also kill it
from Task Manager mid-recording: the meeting must then be offered for
resumption, with at most a couple of seconds lost. Open each recording in
the Python app and in the Rust window (`cargo tauri dev`).

**The app** (M5: the window, the engine, WASAPI, Whisper, and the summary
model in its helper `meetingai-llm`):

```powershell
.\scripts\run-app.ps1              # builds with CUDA, places the models, starts the app
.\scripts\run-app.ps1 -SkipBuild   # starts what is built
```

It builds `target\release\meetingai.exe`, `meetingai-llm.exe` and
`meetingai-asr.exe` (Cohere Transcribe) (the helpers must stay next to the app), copies the models downloaded by `run-m0.ps1`
from `models\` to `%LOCALAPPDATA%\MeetingAI\models\whisper` and `...\llm`,
and starts the app. It uses the Python app's settings and meetings; the log
is `%LOCALAPPDATA%\MeetingAI\logs\app.log`. To try: record a short meeting
(Moi + Autres), let it transcribe and summarise, open it, play it, rename a
speaker; import an audio file; close the window during a recording (it must
ask first, and the meeting must be offered again at the next start). The
Python app must show the same meetings.

`cargo build -p asr` (or the whole workspace) can fail in CMake with "Could not
find a part of the path ... AppData\Local\tcs" when it runs inside a packaged
program (the Claude app): its build makes a link in `%LOCALAPPDATA%`, which is
then a private copy. Set `LOCALAPPDATA` to an ordinary folder for the build, as
`scripts\build-asr.ps1` does.

**Minutes** (M4, llama.cpp on the GPU; work on a COPY of a meeting folder,
the minutes and the state are rewritten):

```powershell
$env:CMAKE_CUDA_ARCHITECTURES = "89"     # your card only: much shorter build
cargo build -r -p llama --features cuda --example minutes
target\release\examples\minutes.exe models\Qwen3.5-9B-Q4_K_M.gguf C:\copie\meeting_... --out C:\copie
target\release\examples\minutes.exe models\Qwen3.5-9B-Q4_K_M.gguf C:\copie\meeting_... --cancel-after 5
```

Note the time to the first word and the total time against Ollama on the
same meeting, and that cancel stops in well under a second. Then open the
meeting in the Python app: same minutes, state "résumé".

**Interop with the Python app** (temporary folder only; proves on Windows
that the two lock styles see each other):

```powershell
cargo build -p meetingai-core --example core_cli
C:\path\to\meeting-ai\.venv\Scripts\python.exe scripts\interop_check.py `
    --python-app C:\path\to\meeting-ai --cli target\debug\examples\core_cli.exe
```

It must end with `ALL OK`.

## Troubleshooting

- `CUDA_PATH not set` / `nvcc not found`: open a new terminal after the CUDA install.
- `Unable to find libclang`: set `LIBCLANG_PATH` (step 4).
- `LNK1136 fichier non valide ou endommagé` on a `.obj` of ggml-cuda: too many
  CUDA compiles at once. Delete `target\release\build\llama-cpp-sys-2` and build
  with `$env:NUM_JOBS = "8"` (the M0 script does this).
- whisper-rs-sys: `'stdbool.h' file not found`, then `attempt to compute
  12_usize - 16_usize`: libclang does not find its own headers. Set
  `$env:BINDGEN_EXTRA_CLANG_ARGS = '-I"C:/Program Files/LLVM/lib/clang/<version>/include"'`
  (the M0 script does this).
- whisper-rs-sys: `'stdio.h' file not found`: clang looked in a broken Visual
  Studio. Run the build in the good one's developer environment:
  `& "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation`
  (the M0 script does this).
- `cublas64_12.dll is not found` in the Python comparison: the Python app's
  venv needs `requirements-gpu.txt` (torch with CUDA 12), as for the app itself.
- `linker link.exe not found`: the C++ part of Build Tools is missing (step 2).
- `Generator Visual Studio 18 2026 could not find any instance`: an
  incomplete Visual Studio is installed next to a good one. The M0 script
  picks the complete one; for your own builds set
  `$env:CMAKE_GENERATOR = "Visual Studio 17 2022"`, or repair/uninstall the
  broken one in Visual Studio Installer.
- Build very slow the first time: whisper.cpp and llama.cpp compile CUDA
  kernels for every GPU generation unless `CMAKE_CUDA_ARCHITECTURES` is set
  (the M0 script sets it; for your own builds: `$env:CMAKE_CUDA_ARCHITECTURES = "89"`).
  Never set it for a build you give to others: it would only run on your
  card's generation. Later builds are incremental.
- Out of GPU memory with the 7B model on a 6-8 GB card: re-run llm-bench
  with `--gpu-layers 20` (part of the model then runs on the CPU).
