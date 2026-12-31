# OpticBus release packaging: build the release host, run the gates, stage a folder with the
# exe + onnxruntime.dll + models + scripts + docs, zip it and print the SHA-256.
#
# Usage (from the repo root, pure ASCII for Windows PowerShell 5.1):
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1 -OutDir D:\dist -SkipTests
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1 -Version 1.0.0 -NoZip
#
# The version defaults to the newest `## vX.Y.Z` heading in CHANGELOG.md. Model weights and
# onnxruntime.dll are NOT in git: they must exist in models\ and next to the release exe
# (see models\README.md); the script fails early if any asset is missing.
param(
    [string]$OutDir = "",
    [string]$Version = "",
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$NoZip
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
if ($OutDir -eq "") { $OutDir = Join-Path $root "dist" }
if ($Version -eq "") {
    $hit = Select-String -Path (Join-Path $root "CHANGELOG.md") -Pattern "^## v([0-9]+\.[0-9]+\.[0-9]+)" | Select-Object -First 1
    if (-not $hit) { throw "could not read a version from CHANGELOG.md (pass -Version)" }
    $Version = $hit.Matches[0].Groups[1].Value
}
$tag = "v$Version"
$name = "OpticBus-$tag"

$cargo = "cargo"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $candidate = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (Test-Path $candidate) { $cargo = $candidate } else { throw "cargo not found (add %USERPROFILE%\.cargo\bin to PATH)" }
}

Push-Location $root
try {
    $exe = Join-Path $root "target\release\optic-host.exe"
    $calibrate = Join-Path $root "target\release\optic-gaze-calibrate.exe"
    $demo = Join-Path $root "target\release\optic-parallax-demo.exe"
    if (-not $SkipBuild) {
        Write-Output "== cargo build --release -p optic-host -p optic-gaze-calibrate -p optic-parallax-demo -p optic-ffi =="
        & $cargo build --release -p optic-host -p optic-gaze-calibrate -p optic-parallax-demo -p optic-ffi
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }
    if (-not (Test-Path $exe)) { throw "missing $exe (run without -SkipBuild)" }
    if (-not (Test-Path $calibrate)) { throw "missing $calibrate (run without -SkipBuild)" }
    if (-not (Test-Path $demo)) { throw "missing $demo (run without -SkipBuild)" }
    $ffi = Join-Path $root "target\release\opticbus.dll"
    if (-not (Test-Path $ffi)) { throw "missing $ffi (run without -SkipBuild)" }
    $header = Join-Path $root "include\opticbus.h"
    if (-not (Test-Path $header)) { throw "missing $header" }

    if (-not $SkipTests) {
        Write-Output "== cargo test --workspace =="
        & $cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw "workspace tests failed" }
        Write-Output "== audit gates against the release binary =="
        & $cargo test -p opticbus-audit
        if ($LASTEXITCODE -ne 0) { throw "audit gates failed" }
        Write-Output "== host selftest =="
        & $exe --selftest
        if ($LASTEXITCODE -ne 0) { throw "host selftest failed" }
    }

    $dll = Join-Path $root "target\release\onnxruntime.dll"
    if (-not (Test-Path $dll)) { $dll = Join-Path $root "onnxruntime.dll" }
    if (-not (Test-Path $dll)) { throw "onnxruntime.dll not found next to optic-host.exe or in $root" }

    $models = Join-Path $root "models"
    $required = @(
        "face_detection_yunet_2026may.onnx",
        "face_mesh_192.onnx",
    "face_landmarker_v2.onnx",
        "face_blendshapes.onnx",
        "palm_detection.onnx",
        "hand_landmarker.onnx"
    )
    foreach ($m in $required) {
        if (-not (Test-Path (Join-Path $models $m))) { throw "missing model $m in $models" }
    }

    $stage = Join-Path $OutDir $name
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "models") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "scripts") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "include") | Out-Null

    Copy-Item -Force $exe (Join-Path $stage "optic-host.exe")
    Copy-Item -Force $calibrate (Join-Path $stage "optic-gaze-calibrate.exe")
    Copy-Item -Force $demo (Join-Path $stage "optic-parallax-demo.exe")
    Copy-Item -Force $dll (Join-Path $stage "onnxruntime.dll")
    Copy-Item -Force $ffi (Join-Path $stage "opticbus.dll")
    Copy-Item -Force $header (Join-Path $stage "include\opticbus.h")
    foreach ($m in $required) {
        Copy-Item -Force (Join-Path $models $m) (Join-Path $stage "models\$m")
    }
    Get-ChildItem -Path $models -Filter "*.ort" -ErrorAction SilentlyContinue | ForEach-Object {
        Copy-Item -Force $_.FullName (Join-Path $stage "models\$($_.Name)")
    }
    if (Test-Path (Join-Path $models "README.md")) {
        Copy-Item -Force (Join-Path $models "README.md") (Join-Path $stage "models\README.md")
    }
    foreach ($s in @("install.ps1", "uninstall.ps1", "soak.ps1", "check.sh", "eval_gaze.py")) {
        $src = Join-Path $root "scripts\$s"
        if (Test-Path $src) { Copy-Item -Force $src (Join-Path $stage "scripts\$s") }
    }
    foreach ($d in @("README.md", "RELEASE_NOTES.md", "CHANGELOG.md", "VERIFICATION.md", "OPTIMIZATION.md", "LICENSE")) {
        $src = Join-Path $root $d
        if (Test-Path $src) { Copy-Item -Force $src (Join-Path $stage $d) }
    }

    $files = Get-ChildItem -Recurse -File $stage
    $bytes = ($files | Measure-Object -Property Length -Sum).Sum
    Write-Output ("staged {0} files, {1:N1} MB in {2}" -f $files.Count, ($bytes / 1MB), $stage)

    if ($NoZip) { exit 0 }

    $zip = Join-Path $OutDir "$name.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal
    $hash = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
    $line = "$hash  $name.zip"
    Set-Content -Path "$zip.sha256" -Value $line -Encoding ASCII
    Write-Output ("zip: {0} ({1:N1} MB)" -f $zip, ((Get-Item $zip).Length / 1MB))
    Write-Output ("sha256: {0}" -f $hash)
    Write-Output ("sha256 file: {0}.sha256" -f $zip)
} finally {
    Pop-Location
}
