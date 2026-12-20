<#
  The build environment for the CUDA programs, shared by run-m0.ps1 and
  run-app.ps1 (dot-sourced: `. "$PSScriptRoot\build-env.ps1"`). Expects
  $Root (the repository) and $CudaArch (may be empty) from the caller.
  Checks the tools, loads a complete Visual Studio's environment, gives
  libclang its header folders and builds CUDA for this card only.
#>
Write-Host "`n>> Checking tools" -ForegroundColor Cyan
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
