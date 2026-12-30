<#
  Builds meetingai-asr (Cohere Transcribe) with CUDA in the current build
  folder. Dot-source after build-env.ps1; $LASTEXITCODE tells.

  Its library makes a short link in %LOCALAPPDATA%\tcs, which does not work
  when a packaged program gives us a private AppData folder: a plain folder
  is used for this build only.
#>
$asrTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "target" }
$asrLocal = Join-Path $asrTarget "la"
New-Item -ItemType Directory -Force $asrLocal | Out-Null
$oldLocal = $env:LOCALAPPDATA
$env:LOCALAPPDATA = $asrLocal
# (build-turns.ps1 does the same for the processor alone)
try { cargo build --release -p asr --features cuda --bin meetingai-asr }
finally { $env:LOCALAPPDATA = $oldLocal }
