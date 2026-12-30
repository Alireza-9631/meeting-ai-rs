<#
  Builds meetingai-turns (Nemotron 3 Diarization, processor only) in the
  current build folder. Dot-source after build-env.ps1; $LASTEXITCODE tells.
  Its library needs a plain folder for %LOCALAPPDATA%: see build-asr.ps1.
#>
$turnsTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "target" }
$turnsLocal = Join-Path $turnsTarget "la"
New-Item -ItemType Directory -Force $turnsLocal | Out-Null
$oldLocal = $env:LOCALAPPDATA
$env:LOCALAPPDATA = $turnsLocal
try { cargo build --release -p turns }
finally { $env:LOCALAPPDATA = $oldLocal }
