# The three models that tell voices apart, shipped inside the app (141 MB):
# models\voices, downloaded once and checked. Dot-sourced by run-app.ps1 and
# build-release.ps1; true when all are there.
function Get-VoiceModels([string]$Root) {
    $dir = Join-Path $Root "models\voices"
    New-Item -ItemType Directory -Force $dir | Out-Null
    $base = "https://github.com/k2-fsa/sherpa-onnx/releases/download"
    $want = @(
        @("segmentation.onnx", "220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079",
          "$base/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2",
          "sherpa-onnx-pyannote-segmentation-3-0/model.onnx"),
        @("fingerprint.onnx", "ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b",
          "$base/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx", ""),
        # NVIDIA Nemotron 3 Diarization, converted by the authors of transcribe.cpp
        @("nemotron.gguf", "8bb6dbb3de10c94f2b413e83e0219f6a7c4a86e3a9be3074e2b46e17b9770028",
          "https://huggingface.co/handy-computer/Nemotron-3-Diarization-gguf/resolve/dfb4385f5adcd8a108821404b787dbf3835b4590/Nemotron-3-Diarization-Q8_0.gguf", "")
    )
    foreach ($w in $want) {
        $to = Join-Path $dir $w[0]
        if (-not (Test-Path $to)) {
            Write-Host "   downloading $($w[0])"
            $tmp = Join-Path $dir "download.tmp"
            curl.exe -sSfL -o $tmp $w[2]
            if ($LASTEXITCODE -ne 0) { return $false }
            if ($w[3]) {
                tar.exe -xjf $tmp -C $dir $w[3]
                if ($LASTEXITCODE -ne 0) { return $false }
                Move-Item (Join-Path $dir $w[3]) $to
                Remove-Item (Join-Path $dir (Split-Path $w[3]))
                Remove-Item $tmp
            } else {
                Move-Item $tmp $to
            }
        }
        if ((Get-FileHash $to -Algorithm SHA256).Hash -ne $w[1]) {
            Write-Host "   $to is not the expected file: delete it and run again." -ForegroundColor Red
            return $false
        }
    }
    return $true
}
