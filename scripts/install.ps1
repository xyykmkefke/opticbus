param(
    [string]$SourceDir = "",
    [string]$Dest = "",
    [switch]$Autostart,
    [switch]$NoShortcut
)

$ErrorActionPreference = "Stop"

if ($SourceDir -eq "") { $SourceDir = Split-Path -Parent $PSScriptRoot }
if ($Dest -eq "") { $Dest = Join-Path $env:LOCALAPPDATA "OpticBus\app" }

$exe = Join-Path $SourceDir "target\release\optic-host.exe"
if (-not (Test-Path $exe)) { $exe = Join-Path $SourceDir "optic-host.exe" }
if (-not (Test-Path $exe)) {
    throw "optic-host.exe not found at $SourceDir\target\release or $SourceDir - run: cargo build --release --workspace"
}
$calibrate = Join-Path $SourceDir "target\release\optic-gaze-calibrate.exe"
if (-not (Test-Path $calibrate)) { $calibrate = Join-Path $SourceDir "optic-gaze-calibrate.exe" }
$demo = Join-Path $SourceDir "target\release\optic-parallax-demo.exe"
if (-not (Test-Path $demo)) { $demo = Join-Path $SourceDir "optic-parallax-demo.exe" }

$dll = Join-Path $SourceDir "target\release\onnxruntime.dll"
if (-not (Test-Path $dll)) { $dll = Join-Path $SourceDir "onnxruntime.dll" }
if (-not (Test-Path $dll)) {
    throw "onnxruntime.dll not found next to optic-host.exe or in $SourceDir (see models/README.md)"
}

$models = Join-Path $SourceDir "models"
$required = @(
    "face_detection_yunet_2026may.onnx",
    "face_mesh_192.onnx",
    "face_landmarker_v2.onnx",
    "face_blendshapes.onnx",
    "palm_detection.onnx",
    "hand_landmarker.onnx"
)
foreach ($name in $required) {
    if (-not (Test-Path (Join-Path $models $name))) {
        throw "missing model $name in $models (see models/README.md)"
    }
}

New-Item -ItemType Directory -Force -Path $Dest | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $Dest "models") | Out-Null

Copy-Item -Force $exe (Join-Path $Dest "optic-host.exe")
if (Test-Path $calibrate) {
    Copy-Item -Force $calibrate (Join-Path $Dest "optic-gaze-calibrate.exe")
} else {
    Write-Output "warning: optic-gaze-calibrate.exe not found (tray calibrate menu will not launch)"
}
if (Test-Path $demo) {
    Copy-Item -Force $demo (Join-Path $Dest "optic-parallax-demo.exe")
}
Copy-Item -Force $dll (Join-Path $Dest "onnxruntime.dll")
$ffi = Join-Path $SourceDir "target\release\opticbus.dll"
if (-not (Test-Path $ffi)) { $ffi = Join-Path $SourceDir "opticbus.dll" }
if (Test-Path $ffi) {
    Copy-Item -Force $ffi (Join-Path $Dest "opticbus.dll")
}
$header = Join-Path $SourceDir "include\opticbus.h"
if (-not (Test-Path $header)) { $header = Join-Path $SourceDir "opticbus.h" }
if (Test-Path $header) {
    New-Item -ItemType Directory -Force -Path (Join-Path $Dest "include") | Out-Null
    Copy-Item -Force $header (Join-Path $Dest "include\opticbus.h")
}
foreach ($name in $required) {
    Copy-Item -Force (Join-Path $models $name) (Join-Path $Dest "models\$name")
}
Get-ChildItem -Path $models -Filter "*.ort" -ErrorAction SilentlyContinue | ForEach-Object {
    Copy-Item -Force $_.FullName (Join-Path $Dest "models\$($_.Name)")
}
Write-Output "installed files to $Dest"

$destExe = Join-Path $Dest "optic-host.exe"

if (-not $NoShortcut) {
    $programs = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
    if (Test-Path $programs) {
        $lnk = Join-Path $programs "OpticBus.lnk"
        $shell = New-Object -ComObject WScript.Shell
        $sc = $shell.CreateShortcut($lnk)
        $sc.TargetPath = $destExe
        $sc.WorkingDirectory = $Dest
        $sc.Description = "OpticBus tray host"
        $sc.Save()
        Write-Output "start menu shortcut: $lnk"
    } else {
        Write-Output "start menu folder not found, skipped shortcut"
    }
}

$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if ($Autostart) {
    New-Item -Path $runKey -Force | Out-Null
    Set-ItemProperty -Path $runKey -Name "OpticBus" -Value "`"$destExe`""
    Write-Output "autostart enabled (HKCU Run\OpticBus)"
} else {
    $existing = $null
    try { $existing = Get-ItemProperty -Path $runKey -Name "OpticBus" -ErrorAction Stop } catch { }
    if ($existing) {
        Write-Output "autostart already registered: $($existing.OpticBus)"
    } else {
        Write-Output "autostart not enabled (pass -Autostart to register HKCU Run)"
    }
}

& $destExe --check-models
if ($LASTEXITCODE -ne 0) { throw "installed host failed --check-models" }
& $destExe --selftest
if ($LASTEXITCODE -ne 0) { throw "installed host failed --selftest" }
Write-Output "install ok: $destExe"
