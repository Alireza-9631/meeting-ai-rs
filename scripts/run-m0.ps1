<#
  Meeting AI (Rust) - M0 measurements on the Windows PC with the NVIDIA card.

  What it does (each step keeps going if an earlier one fails):
    1. checks the tools (cargo, cmake, nvcc, nvidia-smi)
    2. builds asr-bench and llm-bench with CUDA
    3. downloads the models into .\models (resumable; skip with -SkipDownload)
    4. transcription with THE model (Whisper large-v3-turbo) on the GPU, with
       whisper.cpp and with today's engine (faster-whisper): this decides M3
    5. summary with THE model (Qwen3.5-9B) on the GPU,
       a cancel test, and the real M4 minutes code on a COPY of the meeting
    6. the real M3 transcription then M4 minutes code, on a COPY of the meeting
       (and a cancel test of each)
    7. with -Facts: the quality test (facts found / missing / wrong) on both
       minutes, see quality\*.facts.json
    8. writes results\summary.md - send that file (and results\*.txt / *.md) back

  Usage (PowerShell, from the meeting-ai-rs folder):
    powershell -ExecutionPolicy Bypass -File scripts\run-m0.ps1
    ... -Session "C:\Users\me\MeetingAI\Enregistrements\meeting_2026-12-04_14-30-00"
    ... -PythonApp "C:\path\to\meeting-ai"     (for the faster-whisper baseline)
    ... -CudaArch 89                            (GPU generation; found by itself)
    ... -Facts quality\reunion-lerian-nti-25min.facts.json   (quality test)

  Pick a REAL meeting of 20-60 minutes: short tests say little about speed.
  Nothing is installed or sent anywhere; models come from huggingface.co.
#>
param(
    [string]$Session = "",
    [string]$PythonApp = "",
    [switch]$SkipDownload,
    [switch]$SkipBuild,
    [string]$CudaArch = "",
    [string]$Facts = ""
)

$ErrorActionPreference = "Continue"
# The programs print UTF-8: read it as UTF-8, or accents come out as "r├®union"
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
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
    process {
        # a program's stderr arrives as error records; a blank one prints as
        # "System.Management.Automation.RemoteException"
        $line = if ($_ -is [System.Management.Automation.ErrorRecord]) { $_.Exception.Message } else { "$_" }
        if ($line -eq "System.Management.Automation.RemoteException") { $line = "" }
        Write-Host $line; Add-Content -Path $file -Value $line -Encoding UTF8
    }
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
    # complete installs only (vswhere skips incomplete ones without -all); prefer
    # 2022, the version tested with CUDA, else the newest
    $all = @(& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -format json | ConvertFrom-Json)
    $vs = @($all | Where-Object { "$($_.installationVersion)".StartsWith("17.") }) + @($all | Sort-Object { [version]$_.installationVersion } -Descending) | Select-Object -First 1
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
$Programs = "asr-bench.exe", "llm-bench.exe", "examples\minutes.exe", "examples\transcribe.exe", "score.exe"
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
    Step "Building the M3 transcription program with CUDA" {
        cargo build --release -p transcribe --features cuda --example transcribe
    }
    Step "Building the quality test (score)" { cargo build --release -p score }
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
    "ggml-silero-v5.1.2.bin"           = "$HF/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin"
    "ggml-large-v3-turbo-q8_0.bin"     = "$HF/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin"
    "Qwen3.5-9B-Q4_K_M.gguf"           = "$HF/unsloth/Qwen3.5-9B-GGUF/resolve/main/Qwen3.5-9B-Q4_K_M.gguf"
}
# the same Whisper model in CTranslate2 format, for today's engine
if ($PythonApp) {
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
Step "whisper.cpp large-v3-turbo, GPU" {
    & $Asr --model (M "ggml-large-v3-turbo-q8_0.bin") --session $Session --vad-model $Vad --out "$Results\asr-turbo-gpu"
}

if ($PythonApp) {
    $py = Join-Path $PythonApp ".venv\Scripts\python.exe"
    Step "faster-whisper large-v3-turbo, GPU (today's engine, same model)" {
        & $py -X utf8 scripts\baseline_faster_whisper.py --model (M "fw-large-v3-turbo") --session $Session --out "$Results\fw-turbo-gpu"
    }
} else {
    Write-Host "   (no -PythonApp: skipping the faster-whisper baseline)" -ForegroundColor Yellow
}

# ---------------------------------------------------------------- 6. summary (LLM)
$Transcript = @("$Results\asr-turbo-gpu.txt", "$Results\fw-turbo-gpu.txt") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
$Llm = Join-Path $Bin "llm-bench.exe"
if ($Transcript) {
    Say "Summaries from $Transcript"
    # --no-think: like the app (crates/summary), Qwen3.x answers without a thinking phase
    $Qwen = M "Qwen3.5-9B-Q4_K_M.gguf"
    Step "Qwen3.5-9B, GPU" { & $Llm --model $Qwen --transcript $Transcript --no-think --out "$Results\llm-qwen35-9b" }
    Step "Cancel test (stop after 1 s)" {
        & $Llm --model $Qwen --transcript $Transcript --no-think --cancel-after 1 --out "$Results\llm-cancel"
    }
} else {
    Write-Host "   No transcript produced: skipping the LLM tests." -ForegroundColor Red
    $Failed += "LLM (no transcript)"
}

# The real M3 then M4 code, on a COPY of the meeting (transcript, minutes and
# state are rewritten there; the meeting itself is never touched).
$Tx = Join-Path $Bin "examples\transcribe.exe"
$Minutes = Join-Path $Bin "examples\minutes.exe"
$M4Model = M "Qwen3.5-9B-Q4_K_M.gguf"
$Copy = Join-Path $Results "m4-meeting"
Remove-Item -Recurse -Force $Copy -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Copy | Out-Null
$Copy = Join-Path $Copy (Split-Path -Leaf $Session)
Copy-Item -Recurse $Session $Copy
Remove-Item "$Results\m3-*.log", "$Results\m3-transcript.txt" -ErrorAction SilentlyContinue
# an old recording copied by hand has no session.json: give the copy one
# (same format as the Python app), or it is not a meeting folder
if (-not (Test-Path (Join-Path $Copy "session.json"))) {
    $ts = if ((Split-Path -Leaf $Copy) -match '\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2}') { $Matches[0] } else { Get-Date -Format "yyyy-MM-dd_HH-mm-ss" }
    $manifest = [ordered]@{ version = 1; ts = $ts; created = $null; state = "recorded"; active = $null;
                            dismissed = $false; title = ""; marks = @(); imported = $false } | ConvertTo-Json
    [IO.File]::WriteAllText((Join-Path $Copy "session.json"), $manifest, (New-Object Text.UTF8Encoding $false))
}
Step "M3 transcription (real code, copy of the meeting)" {
    & $Tx $Copy --model (M "ggml-large-v3-turbo-q8_0.bin") --vad $Vad 2>&1 | Keep "$Results\m3-transcribe.log"
}
$M3Ok = (Test-Path "$Results\m3-transcribe.log") -and (Select-String -Path "$Results\m3-transcribe.log" -Pattern '^done in' -Quiet)
if ($M3Ok) {
    $t = ([IO.File]::ReadAllText((Join-Path $Copy "transcript.json"), [Text.Encoding]::UTF8) | ConvertFrom-Json).text
    [IO.File]::WriteAllText("$Results\m3-transcript.txt", $t, (New-Object Text.UTF8Encoding $false))
    Write-Host "   M4 uses the transcript from M3 (results\m3-transcript.txt)"
} elseif ($Transcript) {
    # M3 failed: M4 still runs, on the benchmark's transcript
    # (not Get-Content: Windows PowerShell's ConvertTo-Json then writes its
    # hidden properties too, and "text" is no longer a string)
    $json = @{ text = [IO.File]::ReadAllText($Transcript, [Text.Encoding]::UTF8); segments = @(); edited = $false } | ConvertTo-Json
    # UTF-8 WITHOUT BOM: Windows PowerShell's utf8 adds one, which JSON readers refuse
    [IO.File]::WriteAllText((Join-Path $Copy "transcript.json"), $json, (New-Object Text.UTF8Encoding $false))
    Write-Host "   M3 failed: M4 uses the transcript from $(Split-Path -Leaf $Transcript)" -ForegroundColor Yellow
}
if (Test-Path (Join-Path $Copy "transcript.json")) {
    Step "M4 minutes (real code, copy of the meeting)" {
        Remove-Item "$Results\m4-minutes.log" -ErrorAction SilentlyContinue
        & $Minutes $M4Model $Copy --out $Results 2>&1 | Keep "$Results\m4-minutes.log"
    }
    Step "M4 cancel after 1 s" {
        Remove-Item "$Results\m4-cancel.log" -ErrorAction SilentlyContinue
        & $Minutes $M4Model $Copy --cancel-after 1 2>&1 | Keep "$Results\m4-cancel.log"
        $global:LASTEXITCODE = 0
    }
} else {
    Write-Host "   No transcript at all: skipping the M4 minutes test." -ForegroundColor Yellow
}
if ($M3Ok) {
    # last: a cancel leaves the transcript and the minutes as they are
    Step "M3 cancel after 3 s" {
        & $Tx $Copy --model (M "ggml-large-v3-turbo-q8_0.bin") --vad $Vad --cancel-after 3 2>&1 | Keep "$Results\m3-cancel.log"
        $global:LASTEXITCODE = 0
    }
}

# ---------------------------------------------------------------- 6. quality
Remove-Item "$Results\quality.json", "$Results\quality.log", "$Results\m4-minutes.md" -ErrorAction SilentlyContinue
if ($Facts -and -not (Test-Path $Facts)) {
    Write-Host "   -Facts `"$Facts`" not found: skipping the quality test." -ForegroundColor Yellow
} elseif ($Facts) {
    # this run's M4 minutes, as saved in the copy (the exports get _2, _3... names)
    $mj = if ($Copy) { Join-Path $Copy "minutes.json" } else { "" }
    if ($mj -and (Test-Path $mj)) {
        $text = ([IO.File]::ReadAllText($mj, [Text.Encoding]::UTF8) | ConvertFrom-Json).text
        [IO.File]::WriteAllText("$Results\m4-minutes.md", $text, (New-Object Text.UTF8Encoding $false))
    }
    # @(...) around the filter: with one file left PowerShell would hand
    # score.exe a bare string, which @texts splats letter by letter ("C", ":"...)
    $texts = @(@("$Results\llm-qwen35-9b.md", "$Results\m4-minutes.md") | Where-Object { Test-Path $_ })
    if ($texts) {
        Step "Quality test (facts from $(Split-Path -Leaf $Facts))" {
            & (Join-Path $Bin "score.exe") $Facts @texts --json "$Results\quality.json" 2>&1 | Keep "$Results\quality.log"
        }
    } else {
        Write-Host "   No minutes written: nothing to score." -ForegroundColor Yellow
    }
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
$md += "", "## M3 transcription (real code)", ""
foreach ($l in "m3-transcribe.log", "m3-cancel.log") {
    $f = Join-Path $Results $l
    if (Test-Path $f) { $md += Get-Content $f -Encoding utf8 | Where-Object { $_ -match '^(model loaded|done in|stopped|GPU|\S+: \d+s of audio)' } | ForEach-Object { "- $_" } }
}
$md += "", "## M4 minutes (real code)", ""
foreach ($l in "m4-minutes.log", "m4-cancel.log") {
    $f = Join-Path $Results $l
    if (Test-Path $f) { $md += Get-Content $f -Encoding utf8 | Where-Object { $_ -match '^(model loaded|done in|stopped|exports|\[)' } | ForEach-Object { "- $_" } }
}
if (Test-Path "$Results\quality.json") {
    $md += "", "## Quality ($(Split-Path -Leaf $Facts))", "",
           "| minutes | facts found | score | wrong | missing | wrong facts |", "|---|---|---|---|---|---|"
    foreach ($q in (Get-Content "$Results\quality.json" -Raw -Encoding utf8 | ConvertFrom-Json)) {
        $r = $q.report
        $miss = ($r.facts | Where-Object { -not $_.found } | ForEach-Object { $_.id }) -join " "
        $bad = ($r.forbidden | Where-Object { $_.found } | ForEach-Object { $_.id }) -join " "
        $md += "| $($q.file) | $($r.found)/$($r.total) | {0:N0} % | $($r.wrong) | $miss | $bad |" -f $r.score
    }
    $md += "", "Details: results\quality.log"
}
$md += "", "## Failed steps", ""
if ($Failed.Count) { $md += $Failed | ForEach-Object { "- $_" } } else { $md += "- none" }
$md += "", "Read and compare the texts too: results\m3-transcript.txt, asr-*.txt, fw-*.txt, llm-*.md, m4-minutes.md."
$md | Out-File (Join-Path $Results "summary.md") -Encoding utf8
Get-Content (Join-Path $Results "summary.md")
