<#
  Builds a version of Meeting AI (Rust): the app for every NVIDIA generation
  (RTX 20 / GTX 16 and newer), its signed update and the installer.

    .\scripts\build-release.ps1                  next version, update + installer
    .\scripts\build-release.ps1 -Version 0.2.0   this version
    .\scripts\build-release.ps1 -UpdateOnly      the update only (no installer)

  Result in -Out (default %USERPROFILE%\MeetingAI-Releases-rs): the update
  (MeetingAI-x.y.z.zip + latest.json, read by installed apps) and the
  installer (MeetingAI-rs-Setup-x.y.z.exe). latest.json is written last.

  models.json is the list of AI models, signed. Every release needs it. To
  offer a new model without a new version: edit crates\engine\src\models.json
  with a higher "number", then `cargo run -p release -- models --out <folder>
  --key <key>` and replace the file in the latest release.

  Once, before the first version: a signing key, kept OUTSIDE the repository
  (losing it means installed apps no longer accept updates):
    cargo run -p release -- keygen --key "$env:USERPROFILE\.meetingai\update-key"
  It writes the public half to crates\update\src\key.rs: commit that file.

  Needs Inno Setup 6 for the installer (https://jrsoftware.org/isinfo.php).
#>
param(
    [string]$Version = "",
    [switch]$UpdateOnly,
    [string]$Out = (Join-Path $env:USERPROFILE "MeetingAI-Releases-rs"),
    [string]$Key = (Join-Path $env:USERPROFILE ".meetingai\update-key"),
    # where installed apps look for versions (source.txt): a folder or an address
    [string]$Source = "https://github.com/Alireza-9631/meeting-ai-rs/releases/latest/download",
    # every generation the app supports (CUDA 13: Turing and newer)
    [string]$CudaArch = "75-real;80-virtual;86-real;89-real;120a-real"
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

function Fail($m) { Write-Host $m -ForegroundColor Red; exit 1 }

if (-not (Test-Path $Key)) {
    Fail "Pas de clé de signature ($Key). Une seule fois :`n  cargo run -p release -- keygen --key `"$Key`"`npuis validez crates\update\src\key.rs et relancez."
}
if ((Get-Content crates\update\src\key.rs -Raw) -match '\[0; 32\]') {
    Fail "crates\update\src\key.rs n'a pas de clé publique : lancez d'abord release keygen."
}

$Iscc = @(
    (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
    (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
    (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe")
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $UpdateOnly -and -not $Iscc) { Fail "Inno Setup 6 est introuvable (https://jrsoftware.org/isinfo.php)." }

$cudaBin = @(Get-ChildItem "$env:ProgramFiles\NVIDIA GPU Computing Toolkit\CUDA\v13.*\bin\x64\cublasLt64_13.dll", "$env:ProgramFiles\NVIDIA GPU Computing Toolkit\CUDA\v13.*\bin\cublasLt64_13.dll" -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1)
if (-not $UpdateOnly -and -not $cudaBin) { Fail "Bibliothèques CUDA 13 introuvables (cublasLt64_13.dll)." }

# a separate build folder: the release builds every GPU generation, the
# test builds (run-app.ps1) only this PC's card
$env:CARGO_TARGET_DIR = Join-Path $Root "target\dist"
$ErrorActionPreference = "Continue"

if ($Version -and $Version -notmatch '^\d+\.\d+\.\d+$') { Fail "Numéro de version invalide : $Version" }

. (Join-Path $PSScriptRoot "build-env.ps1")
. (Join-Path $PSScriptRoot "voice-models.ps1")
# after the build environment: the release tool needs the C++ tools too
if (-not $Version) {
    $Version = (cargo run -q -p release -- next --out $Out)
    if ($LASTEXITCODE -ne 0 -or $Version -notmatch '^\d+\.\d+\.\d+$') { Fail "Impossible de trouver le numéro suivant ($Version)." }
}
Write-Host "`n>> Meeting AI $Version" -ForegroundColor Cyan
$env:MEETINGAI_VERSION = $Version
$Bin = Join-Path $env:CARGO_TARGET_DIR "release"
# linked again each time, so the version number inside is always this one
Remove-Item (Join-Path $Bin "meetingai.exe") -Force -ErrorAction SilentlyContinue
Write-Host "`n>> Building the app (every GPU generation: long)" -ForegroundColor Cyan
cargo build --release -p meetingai --features cuda
if ($LASTEXITCODE -ne 0) { Fail "Build failed (app)." }
cargo build --release -p llama --features cuda --bin meetingai-llm
if ($LASTEXITCODE -ne 0) { Fail "Build failed (meetingai-llm)." }
. (Join-Path $PSScriptRoot "build-asr.ps1")
if ($LASTEXITCODE -ne 0) { Fail "Build failed (meetingai-asr)." }
cargo build --release -p meetingai-launcher
if ($LASTEXITCODE -ne 0) { Fail "Build failed (launcher)." }
# the app is over 50 MB (Whisper, CUDA); the launcher well under 1 MB
foreach ($exe in "meetingai.exe", "meetingai-asr.exe", "meetingai-llm.exe") {
    $f = Get-Item (Join-Path $Bin $exe) -ErrorAction SilentlyContinue
    if (-not $f -or $f.Length -lt 10MB) { Fail "$exe absent ou trop petit : ce n'est pas le bon programme." }
}

cargo build --release -p speakers
if ($LASTEXITCODE -ne 0) { Fail "Build failed (meetingai-voices)." }
. (Join-Path $PSScriptRoot "build-turns.ps1")
if ($LASTEXITCODE -ne 0) { Fail "Build failed (meetingai-turns)." }
if (-not (Get-VoiceModels $Root)) { Fail "Voice models missing." }

Write-Host "`n>> Licences" -ForegroundColor Cyan
$Notices = Join-Path $env:CARGO_TARGET_DIR "THIRD-PARTY-NOTICES.txt"
cargo run -q -p release -- licences --version $Version --to $Notices
if ($LASTEXITCODE -ne 0) { Fail "Licences failed." }

Write-Host "`n>> Signed update" -ForegroundColor Cyan
$Stage = Join-Path $env:CARGO_TARGET_DIR "stage\$Version"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
cargo run -q -p release -- pack --version $Version --bin $Bin --notices $Notices --stage $Stage --out $Out --key $Key
if ($LASTEXITCODE -ne 0) { Fail "Nothing was published." }

Write-Host "`n>> List of models" -ForegroundColor Cyan
cargo run -q -p release -- models --out $Out --key $Key
if ($LASTEXITCODE -ne 0) { Fail "The list of models was not signed." }

if (-not $UpdateOnly) {
    Write-Host "`n>> Installer" -ForegroundColor Cyan
    & $Iscc /Q "/DAppVersion=$Version" "/DStage=$Stage" "/DLauncher=$(Join-Path $Bin 'meetingai-launcher.exe')" `
        "/DCuda=$($cudaBin.DirectoryName)" "/DSource=$Source" "/DOutDir=$Out" `
        "/DIcon=$(Join-Path $Root 'crates\app\icons\icon.ico')" (Join-Path $Root "installer\MeetingAI.iss")
    if ($LASTEXITCODE -ne 0) { Fail "Installer failed (the update is published)." }
}
Write-Host "`nDone: $Out" -ForegroundColor Green
Get-ChildItem $Out -Filter "*$Version*" | ForEach-Object { "   {0}  {1:N0} MB" -f $_.Name, ($_.Length / 1MB) }
