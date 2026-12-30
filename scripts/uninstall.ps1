param(
    [string]$Dest = "",
    [switch]$All
)

$ErrorActionPreference = "Stop"

if ($Dest -eq "") { $Dest = Join-Path $env:LOCALAPPDATA "OpticBus\app" }

Get-Process optic-host -ErrorAction SilentlyContinue | ForEach-Object {
    Stop-Process -Id $_.Id -Force
    Write-Output "stopped optic-host pid $($_.Id)"
}

$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
try {
    Remove-ItemProperty -Path $runKey -Name "OpticBus" -ErrorAction Stop
    Write-Output "removed autostart entry"
} catch { }

$lnk = Join-Path (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs") "OpticBus.lnk"
if (Test-Path $lnk) {
    Remove-Item -Force $lnk
    Write-Output "removed start menu shortcut"
}

if (Test-Path $Dest) {
    Remove-Item -Recurse -Force $Dest
    Write-Output "removed $Dest"
}

if ($All) {
    $data = Join-Path $env:LOCALAPPDATA "OpticBus"
    if (Test-Path $data) {
        Remove-Item -Recurse -Force $data
        Write-Output "removed $data (including saved calibration)"
    }
} else {
    $calib = Join-Path $env:LOCALAPPDATA "OpticBus\calibration.bin"
    if (Test-Path $calib) { Write-Output "kept saved calibration: $calib (pass -All to delete)" }
}

Write-Output "uninstall ok"
