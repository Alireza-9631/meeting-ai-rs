# Windows setup (M0, NVIDIA)

One-time installs on the PC with the NVIDIA card. All are free; none needs to
stay installed after M0 except what you want for development.

1. **Rust** — https://rustup.rs, default toolchain `stable-x86_64-pc-windows-msvc`.
2. **Visual Studio 2022 Build Tools** — workload "Desktop development with C++"
   (MSVC + Windows SDK). Needed by Rust (msvc), whisper.cpp and llama.cpp.
3. **CMake** ≥ 3.24 — `winget install Kitware.CMake`.
4. **LLVM** (for `libclang`, used by bindgen) — `winget install LLVM.LLVM`,
   then set `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.
5. **CUDA Toolkit 12.x** — https://developer.nvidia.com/cuda-downloads.
   After install, `nvcc --version` must work in a new terminal. The NVIDIA
   driver must be recent enough for that toolkit (`nvidia-smi` shows it).
6. **Tauri CLI** (only for the shell spike) — `cargo install tauri-cli --version "^2"`.
   WebView2 is already part of Windows 10/11.

Open a **new** "x64 Native Tools Command Prompt for VS 2022" (or a PowerShell
where `cl` works), then:

```powershell
cd meeting-ai-rs
powershell -ExecutionPolicy Bypass -File scripts\run-m0.ps1 `
    -Session "$env:USERPROFILE\MeetingAI\Enregistrements\<a real meeting folder>" `
    -PythonApp "C:\path\to\meeting-ai"
```

The script builds with CUDA, downloads ~11 GB of models into `models\`
(`-Quick`: ~3 GB), runs every test and writes `results\summary.md`.

## Manual parts

**Capture** (records 60 s of mic + PC sound into a Python-compatible session):

```powershell
cargo run -r -p capture -- list
cargo run -r -p capture -- record --out "$env:USERPROFILE\MeetingAI\Enregistrements" --seconds 60
```

Play a video during the test, then: unplug/replug the headset mid-run (the
track must recover), and open the new meeting in today's Python app (it must
list and play it).

**Shell** (Tauri window with today's pages):

```powershell
cd spikes\shell
cargo tauri dev            # opens the window, lists your meetings
cargo tauri build          # installer in target\release\bundle\nsis
```

Note the installer size, the startup time and the memory in Task Manager.
Open a meeting: play it, rename a speaker, edit a line. The Python app must
then show the same changes (and the original stays in `transcript.original.json`).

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
- Build very slow the first time: whisper.cpp and llama.cpp compile CUDA
  kernels for several GPU generations; later builds are incremental.
- Out of GPU memory with the 7-8B models on a 6-8 GB card: re-run llm-bench
  with `--gpu-layers 20` (part of the model then runs on the CPU).
