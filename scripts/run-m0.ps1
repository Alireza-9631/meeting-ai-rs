<#
  Meeting AI (Rust) - M0 measurements on the Windows PC with the NVIDIA card.

  What it does (each step keeps going if an earlier one fails):
    1. checks the tools (cargo, cmake, nvcc, nvidia-smi)
    2. builds asr-bench and llm-bench with CUDA
    3. downloads the models into .\models (resumable; skip with -SkipDownload)
    4. transcription: whisper.cpp large-v3-turbo and small on GPU, small on CPU,
       and today's Python engine (faster-whisper) with the same models
    5. summary: Qwen2.5-7B (today's Ollama model), Qwen3-8B, Mistral-7B,
       Qwen3-4B on GPU, a cancel test, and the real M4 minutes code on a COPY
       of the meeting
    6. writes results\summary.md - send that file (and results\*.txt / *.md) back

  Usage (PowerShell, from the meeting-ai-rs folder):
    powershell -ExecutionPolicy Bypass -File scripts\run-m0.ps1
    ... -Session "C:\Users\me\MeetingAI\Enregistrements\meeting_2026-12-04_14-30-00"
    ... -PythonApp "C:\path\to\meeting-ai"     (for the faster-whisper baseline)
    ... -Quick                                  (small models only, ~3 GB instead of ~20 GB)
    ... -CudaArch 89                            (GPU generation; found by itself)

  Pick a REAL meeting of 20-60 minutes: short tests say little about speed.
  Nothing is installed or sent anywhere; models come from huggingface.co.
#>
param(
    [string]$Session = "",
    [string]$PythonApp = "",
    [switch]$SkipDownload,
    [switch]$SkipBuild,
    [switch]$Quick,
    [string]$CudaArch = ""
)

$ErrorActionPreference = "Continue"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
$Models = Join-Path $Root "models"
$Results = Join-Path $Root "results"
New-Item -ItemType Directory -Force $Models, $Results | Out-Null

# A wrong -PythonApp only shows up after the downloads: check it now.
if ($PythonApp -and -not (Test-Path "$PythonApp\.venv\Scripts\python.exe")) {
    Write-Host "-PythonApp `"$PythonApp`" has no .venv\Scripts\python.exe." -ForegroundColor Red
    Write-Host "Give the folder of the Python app's development copy (made by Setup_Dev.bat)," -ForegroundColor Red
    Write-Host "or leave -PythonApp out to skip the comparison with today's engine." -ForegroundColor Red
    exit 1
}
$Log = Join-Path $Results "run-m0.log"
"=== run-m0 $(Get-Date -Format s) ===" | Out-File $Log -Encoding utf8
$Failed = @()

function Say($msg) { Write-Host "`n>> $msg" -ForegroundColor Cyan; ">> $msg" | Out-File $Log -Append -Encoding utf8 }

# Shows each line and appends it to a file in UTF-8. (Tee-Object in Windows
# PowerShell 5.1 writes UTF-16, which made the build errors unreadable in the log.)
function Keep($file) {
    process { $line = "$_"; Write-Host $line; Add-Content -Path $file -Value $line -Encoding UTF8 }
}

function Step($name, [scriptblock]$body) {
    Say $name
    try {
        & $body 2>&1 | Keep $Log
        if ($LASTEXITCODE -ne 0) { throw "exit code $LASTEXITCODE" }
    } catch {
        Write-Host "   FAILED: $name ($_)" -ForegroundColor Red
        "FAILED: $name ($_)" | Out-File $Log -Append -Encoding utf8
        $script:Failed += $name
    }
}

# ---------------------------------------------------------------- 1. tools
Say "Checking tools"
foreach ($t in "cargo", "cmake", "nvcc", "nvidia-smi", "curl.exe") {
    $c = Get-Command $t -ErrorAction SilentlyContinue
    if ($c) { Write-Host "   ok  $t" } else { Write-Host "   MISSING $t (see docs\setup-windows.md)" -ForegroundColor Yellow }
}
if (-not $env:LIBCLANG_PATH -and -not (Get-Command clang -ErrorAction SilentlyContinue)) {
    Write-Host "   MISSING LLVM/libclang (needed by bindgen) - see docs\setup-windows.md" -ForegroundColor Yellow
}
$gpu = (& nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv,noheader 2>$null) -join "; "
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
$ram = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
Write-Host "   GPU: $gpu`n   CPU: $cpu`n   RAM: $ram GB"
# At most 8 CUDA compiles at a time. With 22 (one per CPU thread) on the
# user's laptop, llama.cpp's heaviest GPU file came out damaged (LNK1136);
# with 8 it built in 8 minutes.
if (-not $env:NUM_JOBS) { $env:NUM_JOBS = "8" }

# Use a COMPLETE Visual Studio that has the C++ tools. Without this, the build
# picks the newest one even when it is a broken install (seen: VS 2026
# Community incomplete next to a good Build Tools 2022): CMake fails, and
# libclang (whisper.cpp bindings) does not find stdio.h.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path $vswhere) {
    # -latest skips incomplete installs
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -format json | ConvertFrom-Json | Select-Object -First 1
    if ($vs) {
        $gen = @{ "16" = "Visual Studio 16 2019"; "17" = "Visual Studio 17 2022"; "18" = "Visual Studio 18 2026" }["$($vs.installationVersion)".Split('.')[0]]
        if ($gen -and -not $env:CMAKE_GENERATOR) { $env:CMAKE_GENERATOR = $gen }
        Write-Host "   C++ tools: $($vs.displayName) ($($vs.installationVersion))"
        # its developer environment (INCLUDE, LIB, PATH) for every tool, clang included
        $devShell = Join-Path $vs.installationPath "Common7\Tools\Launch-VsDevShell.ps1"
        if (-not $env:INCLUDE -and (Test-Path $devShell)) {
            & $devShell -Arch amd64 -HostArch amd64 -SkipAutomaticLocation | Out-Null
            Set-Location $Root
        }
    } else {
        Write-Host "   MISSING Visual Studio C++ tools (see docs\setup-windows.md)" -ForegroundColor Yellow
    }
}
# whisper-rs-sys reads the C headers with libclang. On the user's PC it found
# neither its own headers (stdbool.h) nor Microsoft's (stdio.h: it looked in a
# broken VS 2026) and fell back to Linux bindings that fail on Windows. Give
# it the folders explicitly: LLVM's headers, then the developer environment's.
if (-not $env:BINDGEN_EXTRA_CLANG_ARGS) {
    $llvm = if ($env:LIBCLANG_PATH) { Split-Path -Parent $env:LIBCLANG_PATH } else { Join-Path $env:ProgramFiles "LLVM" }
    $hdr = Get-ChildItem (Join-Path $llvm "lib\clang\*\include\stdbool.h") -ErrorAction SilentlyContinue |
        Sort-Object { [int]($_.Directory.Parent.Name -replace '\D.*$', '') } | Select-Object -Last 1
    $dirs = @()
    if ($hdr) { $dirs += $hdr.DirectoryName }
    else { Write-Host "   clang headers not found under $llvm" -ForegroundColor Yellow }
    if ($env:INCLUDE) { $dirs += $env:INCLUDE -split ';' | Where-Object { $_ } }
    else { Write-Host "   no Visual Studio INCLUDE folders: whisper.cpp bindings may fail" -ForegroundColor Yellow }
    $env:BINDGEN_EXTRA_CLANG_ARGS = ($dirs | ForEach-Object { "-I`"$($_.TrimEnd('\') -replace '\\', '/')`"" }) -join ' '
    Write-Host "   clang include folders: $($dirs.Count)"
}

# Build the CUDA code for this card only (e.g. RTX 4070 = 8.9 -> 89): much
# faster to compile than every GPU generation. Test builds only: the app we
# ship must keep all generations.
if (-not $CudaArch) {
    $cap = (& nvidia-smi --query-gpu=compute_cap --format=csv,noheader 2>$null | Select-Object -First 1)
    if ($cap -match '^\s*(\d+)\.(\d+)') { $CudaArch = "$($Matches[1])$($Matches[2])" }
}
if ($CudaArch) {
    $env:CMAKE_CUDA_ARCHITECTURES = $CudaArch
    Write-Host "   CUDA code built for this GPU only: sm_$CudaArch"
} else {
    Write-Host "   GPU generation unknown: CUDA code built for all generations (slower build)" -ForegroundColor Yellow
}

# ---------------------------------------------------------------- 2. build
$Bin = Join-Path $Root "target\release"
$Programs = "asr-bench.exe", "llm-bench.exe", "examples\minutes.exe"
$Missing = $Programs | Where-Object { -not (Test-Path (Join-Path $Bin $_)) }
if ($SkipBuild -and $Missing) {
    Write-Host "   -SkipBuild ignored, not built yet: $($Missing -join ', ')" -ForegroundColor Yellow
}
if (-not $SkipBuild -or $Missing) {
    Step "Building asr-bench + llm-bench with CUDA (first time: 10-30 min)" {
        cargo build --release -p asr-bench -p llm-bench --features "asr-bench/cuda,llm-bench/cuda"
    }
    Step "Building the M4 minutes program with CUDA" {
        cargo build --release -p summary --features cuda --example minutes
    }
}

# a program the build could not make would otherwise fail every test below unclearly
foreach ($exe in $Programs) {
    if (-not (Test-Path (Join-Path $Bin $exe))) {
        Write-Host "   NOT BUILT: $exe - see the build errors above (results\run-m0.log)" -ForegroundColor Red
        $Failed += "not built: $exe"
    }
}

# ---------------------------------------------------------------- 3. models
$HF = "https://huggingface.co"
$Files = [ordered]@{
    "ggml-small.bin"                   = "$HF/ggerganov/whisper.cpp/resolve/main/ggml-small.bin"
    "ggml-silero-v5.1.2.bin"           = "$HF/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin"
    "Qwen3-4B-Q4_K_M.gguf"             = "$HF/Qwen/Qwen3-4B-GGUF/resolve/main/Qwen3-4B-Q4_K_M.gguf"
}
if (-not $Quick) {
    $Files["ggml-large-v3-turbo-q8_0.bin"] = "$HF/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin"
    $Files["Qwen3-8B-Q4_K_M.gguf"] = "$HF/Qwen/Qwen3-8B-GGUF/resolve/main/Qwen3-8B-Q4_K_M.gguf"
    $Files["Qwen2.5-7B-Instruct-Q4_K_M.gguf"] = "$HF/bartowski/Qwen2.5-7B-Instruct-GGUF/resolve/main/Qwen2.5-7B-Instruct-Q4_K_M.gguf"
    $Files["Mistral-7B-Instruct-v0.3-Q4_K_M.gguf"] = "$HF/bartowski/Mistral-7B-Instruct-v0.3-GGUF/resolve/main/Mistral-7B-Instruct-v0.3-Q4_K_M.gguf"
}
# today's engine with large-v3-turbo (CTranslate2 format), for the same-model comparison
if ($PythonApp -and -not $Quick) {
    New-Item -ItemType Directory -Force (Join-Path $Models "fw-large-v3-turbo") | Out-Null
    foreach ($f in "model.bin", "config.json", "tokenizer.json", "vocabulary.json", "preprocessor_config.json") {
        $Files["fw-large-v3-turbo\$f"] = "$HF/mobiuslabsgmbh/faster-whisper-large-v3-turbo/resolve/main/$f"
    }
}
if (-not $SkipDownload) {
    foreach ($f in $Files.Keys) {
        $dest = Join-Path $Models $f
        Step "Downloading $f" { curl.exe -L --fail --retry 3 -C - -o $dest $Files[$f] }
    }
}
function M($f) { Join-Path $Models $f }

# ---------------------------------------------------------------- 4. session
if (-not $Session) {
    # where the Python app records: its setting, else the installed default
    $bases = @()
    $cfg = Join-Path $env:LOCALAPPDATA "MeetingAI\config.json"
    if (Test-Path $cfg) {
        try { $rd = (Get-Content $cfg -Raw -Encoding utf8 | ConvertFrom-Json).record_dir
              if ($rd -and [IO.Path]::IsPathRooted($rd)) { $bases += $rd } } catch {}
    }
    $bases += (Join-Path $env:USERPROFILE "MeetingAI\Enregistrements")
    if ($PythonApp) { $bases += (Join-Path $PythonApp "recordings") }
    $Session = Get-ChildItem $bases -Directory -ErrorAction SilentlyContinue |
        Where-Object { Get-ChildItem $_.FullName -Filter "*_speaker.*" -ErrorAction SilentlyContinue } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (-not $Session -or -not (Test-Path $Session)) {
    Write-Host "No meeting found. Pass -Session <meeting folder>." -ForegroundColor Red
    exit 1
}
Say "Meeting: $Session"

# ---------------------------------------------------------------- 5. transcription
$Asr = Join-Path $Bin "asr-bench.exe"
$Vad = M "ggml-silero-v5.1.2.bin"
if (-not $Quick) {
    Step "whisper.cpp large-v3-turbo q8, GPU" {
        & $Asr --model (M "ggml-large-v3-turbo-q8_0.bin") --session $Session --vad-model $Vad --out "$Results\asr-turbo-gpu"
    }
}
Step "whisper.cpp small, GPU" {
    & $Asr --model (M "ggml-small.bin") --session $Session --vad-model $Vad --out "$Results\asr-small-gpu"
}
Step "whisper.cpp small, CPU" {
    & $Asr --model (M "ggml-small.bin") --session $Session --vad-model $Vad --cpu --out "$Results\asr-small-cpu"
}

if ($PythonApp) {
    $py = Join-Path $PythonApp ".venv\Scripts\python.exe"
    $fw = Join-Path $PythonApp "models\whisper\small"
    if (-not $Quick) {
        Step "Python faster-whisper large-v3-turbo, GPU (today's engine, same model)" {
            & $py -X utf8 scripts\baseline_faster_whisper.py --model (M "fw-large-v3-turbo") --session $Session --out "$Results\fw-turbo-gpu"
        }
    }
    Step "Python faster-whisper small, GPU (today's engine)" {
        & $py -X utf8 scripts\baseline_faster_whisper.py --model $fw --session $Session --out "$Results\fw-small-gpu"
    }
    Step "Python faster-whisper small, CPU" {
        & $py -X utf8 scripts\baseline_faster_whisper.py --model $fw --session $Session --cpu --out "$Results\fw-small-cpu"
    }
} else {
    Write-Host "   (no -PythonApp: skipping the faster-whisper baseline)" -ForegroundColor Yellow
}

# ---------------------------------------------------------------- 6. summary (LLM)
$Transcript = @("$Results\asr-turbo-gpu.txt", "$Results\asr-small-gpu.txt", "$Results\asr-small-cpu.txt") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
$Llm = Join-Path $Bin "llm-bench.exe"
if ($Transcript) {
    Say "Summaries from $Transcript"
    if (-not $Quick) {
        Step "Qwen2.5-7B (today's Ollama model)" { & $Llm --model (M "Qwen2.5-7B-Instruct-Q4_K_M.gguf") --transcript $Transcript --out "$Results\llm-qwen2.5-7b" }
        Step "Qwen3-8B" { & $Llm --model (M "Qwen3-8B-Q4_K_M.gguf") --transcript $Transcript --no-think --out "$Results\llm-qwen3-8b" }
        Step "Mistral-7B" { & $Llm --model (M "Mistral-7B-Instruct-v0.3-Q4_K_M.gguf") --transcript $Transcript --out "$Results\llm-mistral-7b" }
    }
    Step "Qwen3-4B" { & $Llm --model (M "Qwen3-4B-Q4_K_M.gguf") --transcript $Transcript --no-think --out "$Results\llm-qwen3-4b" }
    Step "Cancel test (stop after 5 s)" {
        & $Llm --model (M "Qwen3-4B-Q4_K_M.gguf") --transcript $Transcript --no-think --cancel-after 5 --out "$Results\llm-cancel"
    }
} else {
    Write-Host "   No transcript produced: skipping the LLM tests." -ForegroundColor Red
    $Failed += "LLM (no transcript)"
}

# The real M4 code, on a COPY of the meeting (minutes and state are rewritten).
# It uses the meeting's own transcript from the Python app.
$Minutes = Join-Path $Bin "examples\minutes.exe"
$Copy = Join-Path $Results "m4-meeting"
$M4Model = if ($Quick) { M "Qwen3-4B-Q4_K_M.gguf" } else { M "Qwen2.5-7B-Instruct-Q4_K_M.gguf" }
if (Test-Path (Join-Path $Session "transcript.json")) {
    Remove-Item -Recurse -Force $Copy -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $Copy | Out-Null
    $Copy = Join-Path $Copy (Split-Path -Leaf $Session)
    Copy-Item -Recurse $Session $Copy
    Step "M4 minutes (real code, copy of the meeting)" {
        Remove-Item "$Results\m4-minutes.log" -ErrorAction SilentlyContinue
        & $Minutes $M4Model $Copy --out $Results 2>&1 | Keep "$Results\m4-minutes.log"
    }
    Step "M4 cancel after 3 s" {
        Remove-Item "$Results\m4-cancel.log" -ErrorAction SilentlyContinue
        & $Minutes $M4Model $Copy --cancel-after 3 2>&1 | Keep "$Results\m4-cancel.log"
        $global:LASTEXITCODE = 0
    }
} else {
    Write-Host "   The meeting has no transcript.json: skipping the M4 minutes test." -ForegroundColor Yellow
}

# ---------------------------------------------------------------- 7. report
Say "Writing results\summary.md"
$md = @("# M0 results - $(Get-Date -Format 'yyyy-MM-dd HH:mm')", "",
        "- GPU: $gpu", "- CPU: $cpu", "- RAM: $ram GB", "- Meeting: $(Split-Path -Leaf $Session)", "",
        "## Transcription", "",
        "| run | engine | GPU | load s | total s | audio s | x realtime |",
        "|---|---|---|---|---|---|---|")
foreach ($j in Get-ChildItem $Results -Filter "*.json" | Where-Object { $_.Name -match '^(asr|fw)-' }) {
    $r = (Get-Content $j.FullName -Raw -Encoding utf8 | ConvertFrom-Json).report
    $md += "| $($j.BaseName) | $($r.engine) | $($r.gpu_used) | {0:N1} | {1:N1} | {2:N0} | {3:N1} |" -f $r.load_seconds, $r.total_seconds, $r.audio_seconds, $r.realtime_factor
}
$md += "", "## Summary (LLM)", "",
       "| run | model MB | prompt tok | prompt tok/s | 1st token s | tok/s | total s | stop | cancel ms |",
       "|---|---|---|---|---|---|---|---|---|"
foreach ($j in Get-ChildItem $Results -Filter "llm-*.json") {
    $r = Get-Content $j.FullName -Raw -Encoding utf8 | ConvertFrom-Json
    $md += "| $($j.BaseName) | $($r.model_size_mb) | $($r.prompt_tokens) | {0:N0} | {1:N1} | {2:N1} | {3:N1} | $($r.stopped_by) | {4} |" -f $r.prompt_tokens_per_second, $r.first_token_seconds, $r.tokens_per_second, $r.total_seconds, $(if ($null -ne $r.cancel_latency_ms) { [math]::Round($r.cancel_latency_ms) } else { "" })
}
$md += "", "## M4 minutes (real code)", ""
foreach ($l in "m4-minutes.log", "m4-cancel.log") {
    $f = Join-Path $Results $l
    if (Test-Path $f) { $md += Get-Content $f -Encoding utf8 | Where-Object { $_ -match '^(model loaded|done in|stopped|exports|\[)' } | ForEach-Object { "- $_" } }
}
$md += "", "## Failed steps", ""
if ($Failed.Count) { $md += $Failed | ForEach-Object { "- $_" } } else { $md += "- none" }
$md += "", "Read and compare the texts too: results\asr-*.txt, fw-*.txt, llm-*.md, *_minutes.md."
$md | Out-File (Join-Path $Results "summary.md") -Encoding utf8
Get-Content (Join-Path $Results "summary.md")
