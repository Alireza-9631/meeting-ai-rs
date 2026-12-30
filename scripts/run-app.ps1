<#
  Meeting AI (Rust) on this PC, before there is an installer:
    1. builds the app and the summary helper with CUDA (target\release),
    2. puts the models where the app looks for them, copied from models\
       (downloaded there by run-m0.ps1): %LOCALAPPDATA%\MeetingAI\models,
    3. starts the app.

  The app uses the same settings and meetings as the Python app
  (%LOCALAPPDATA%\MeetingAI\config.json, %USERPROFILE%\MeetingAI).
  Its log: %LOCALAPPDATA%\MeetingAI\logs\app.log.

  .\scripts\run-app.ps1              build if needed, then start
  .\scripts\run-app.ps1 -SkipBuild   start what is built
#>
param(
    [switch]$SkipBuild,
    [string]$CudaArch = ""
)

$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
$Bin = Join-Path $Root "target\release"

if (-not $SkipBuild) {
    . (Join-Path $PSScriptRoot "build-env.ps1")
    Write-Host "`n>> Building the app with CUDA (first time: 10-30 min)" -ForegroundColor Cyan
    cargo build --release -p meetingai --features cuda
    if ($LASTEXITCODE -ne 0) { Write-Host "Build failed (app)." -ForegroundColor Red; exit 1 }
    Write-Host "`n>> Building the summary helper with CUDA" -ForegroundColor Cyan
    cargo build --release -p llama --features cuda --bin meetingai-llm
    if ($LASTEXITCODE -ne 0) { Write-Host "Build failed (meetingai-llm)." -ForegroundColor Red; exit 1 }
    . (Join-Path $PSScriptRoot "build-asr.ps1")
    if ($LASTEXITCODE -ne 0) { Write-Host "Build failed (meetingai-asr)." -ForegroundColor Red; exit 1 }
    cargo build --release -p speakers
    if ($LASTEXITCODE -ne 0) { Write-Host "Build failed (meetingai-voices)." -ForegroundColor Red; exit 1 }
    . (Join-Path $PSScriptRoot "build-turns.ps1")
    if ($LASTEXITCODE -ne 0) { Write-Host "Build failed (meetingai-turns)." -ForegroundColor Red; exit 1 }
}
foreach ($exe in "meetingai.exe", "meetingai-asr.exe", "meetingai-llm.exe") {
    if (-not (Test-Path (Join-Path $Bin $exe))) {
        Write-Host "$exe is not built: run without -SkipBuild." -ForegroundColor Red
        exit 1
    }
}

Write-Host "`n>> Models" -ForegroundColor Cyan
$Data = Join-Path $env:LOCALAPPDATA "MeetingAI\models"
$Want = [ordered]@{
    "ggml-large-v3-turbo-q8_0.bin" = "whisper"
    "ggml-silero-v5.1.2.bin"       = "whisper"
    "Qwen3.5-9B-Q4_K_M.gguf"       = "llm"
}
foreach ($f in $Want.Keys) {
    $dir = Join-Path $Data $Want[$f]
    $dest = Join-Path $dir $f
    $src = Join-Path $Root "models\$f"
    if (Test-Path $dest) {
        Write-Host "   ok      $dest"
    } elseif (Test-Path $src) {
        New-Item -ItemType Directory -Force $dir | Out-Null
        Write-Host "   copying $f -> $dir"
        Copy-Item $src $dest
    } else {
        Write-Host "   MISSING $f (run .\scripts\run-m0.ps1 once: it downloads the models)" -ForegroundColor Yellow
    }
}

. (Join-Path $PSScriptRoot "voice-models.ps1")
if (Get-VoiceModels $Root) {
    New-Item -ItemType Directory -Force (Join-Path $Bin "voices") | Out-Null
    Copy-Item (Join-Path $Root "models\voices\*") -Include *.onnx, *.gguf (Join-Path $Bin "voices")
}

Write-Host "`n>> Starting Meeting AI" -ForegroundColor Cyan
Write-Host "   log: $(Join-Path $env:LOCALAPPDATA 'MeetingAI\logs\app.log')"
Start-Process (Join-Path $Bin "meetingai.exe") -WorkingDirectory $Bin
