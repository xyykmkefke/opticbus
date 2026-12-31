# OpticBus soak harness: runs `optic-host --sla <Frames>` (live camera) or `optic-host --nv12 <file> W H <Frames>`
# (offline replay, no camera) while sampling memory/threads, writes a CSV time series and prints the verdict.
#
# Usage (from the repo root, pure ASCII for Windows PowerShell 5.1):
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1 -Frames 1800 -IntervalSec 2 -Modality head
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1 -Csv D:\tmp\soak.csv -RequirePass
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\soak.ps1 -Replay C:\tmp\frame.nv12 -Frames 4000 -IntervalSec 2
#
# Notes:
#   - Live mode opens the real camera: pause other camera apps and do not touch the mouse during the run
#     (desktop load raises e2e latency; the default 10800-frame run is ~3 minutes at 60 fps output or ~6 minutes at the camera's 30 unique fps).
#   - Replay mode (-Replay) never opens the camera: the host runs the full pipeline (crop, models, geometry,
#     calibration, publish) on the same raw NV12 frame `Frames` times and prints the `process:` summary.
#   - Any running optic-host is stopped first in live mode unless -KeepHost is passed.
#   - CSV columns: t_s,ws_mb,priv_mb,threads (one row every -IntervalSec seconds).
#   - Interpretation: ws_mb/priv_mb should stay flat (a leak shows as a steady rise of several MB
#     per minute); the host prints the latency report and `verdict: PASS|FAIL` at the end (live) or
#     `process: mean ... over N frames` (replay).
#     `-RequirePass` turns a FAIL verdict (live) or a missing summary (replay) into exit code 2.
param(
    [string]$Exe = "",
    [int]$Frames = 10800,
    [int]$IntervalSec = 5,
    [ValidateSet("", "head", "guard", "hand")][string]$Modality = "",
    [string]$WorkDir = "",
    [string]$Csv = "",
    [string]$Replay = "",
    [int]$Width = 1280,
    [int]$Height = 720,
    [switch]$KeepHost,
    [switch]$RequirePass
)

$ErrorActionPreference = "Stop"

if ($WorkDir -eq "") {
    $WorkDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
}
if ($Csv -eq "") {
    $Csv = Join-Path $env:TEMP "optic_soak.csv"
}
if ($Exe -eq "") {
    $Exe = Join-Path $WorkDir "target\release\optic-host.exe"
}
if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Error "host binary not found: $Exe (build with: cargo build --release -p optic-host)"
    exit 1
}
if ($IntervalSec -lt 1) { $IntervalSec = 1 }
$live = ($Replay -eq "")
if (-not $live -and -not (Test-Path -LiteralPath $Replay)) {
    Write-Error "replay file not found: $Replay"
    exit 1
}

if ($live -and -not $KeepHost) {
    Get-Process optic-host -ErrorAction SilentlyContinue | ForEach-Object {
        Stop-Process -Id $_.Id -Force
        Start-Sleep -Milliseconds 300
    }
}

$out = Join-Path $env:TEMP "optic_soak_out.txt"
$err = Join-Path $env:TEMP "optic_soak_err.txt"
Remove-Item -LiteralPath $out, $err -ErrorAction SilentlyContinue

if ($live) {
    $hostArgs = @("--sla", "$Frames")
} else {
    $hostArgs = @("--nv12", $Replay, "$Width", "$Height", "$Frames")
}
if ($Modality -ne "") { $hostArgs += @("--modality", $Modality) }
Write-Output ("soak: {0} {1} (cwd {2}, mode {3})" -f $Exe, ($hostArgs -join " "), $WorkDir, $(if ($live) { "live" } else { "replay" }))

$p = Start-Process -FilePath $Exe -ArgumentList $hostArgs -WorkingDirectory $WorkDir -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
$start = Get-Date
"t_s,ws_mb,priv_mb,threads" | Set-Content -Path $Csv
$maxWs = 0.0
$maxPriv = 0.0
$maxTh = 0
$firstWs = 0.0
$lastWs = 0.0
$firstPriv = 0.0
$lastPriv = 0.0
$firstSampleWs = 0.0
$firstSamplePriv = 0.0
$warmSet = $false
$samples = 0

while (-not $p.HasExited) {
    try {
        $p.Refresh()
        $t = [math]::Round(((Get-Date) - $start).TotalSeconds, 1)
        $ws = [math]::Round($p.WorkingSet64 / 1MB, 1)
        $priv = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
        $th = $p.Threads.Count
        Add-Content -Path $Csv -Value ("{0},{1},{2},{3}" -f $t, $ws, $priv, $th)
        if ($samples -eq 0) { $firstSampleWs = $ws; $firstSamplePriv = $priv }
        # Drift is measured from the first sample at or after 2 s (start-up model loading is not a leak).
        if (-not $warmSet -and $t -ge 2.0) { $firstWs = $ws; $firstPriv = $priv; $warmSet = $true }
        $lastWs = $ws
        $lastPriv = $priv
        if ($ws -gt $maxWs) { $maxWs = $ws }
        if ($priv -gt $maxPriv) { $maxPriv = $priv }
        if ($th -gt $maxTh) { $maxTh = $th }
        $samples++
    } catch { }
    Start-Sleep -Seconds $IntervalSec
}

$elapsed = [math]::Round(((Get-Date) - $start).TotalSeconds, 1)
if (-not $warmSet) { $firstWs = $firstSampleWs; $firstPriv = $firstSamplePriv }
try { $p.WaitForExit() } catch { }
$p.Refresh()
$exitCode = $p.ExitCode
if ($null -eq $exitCode) { $exitCode = 0 }
Write-Output ("soak finished in {0}s exit={1} samples={2}" -f $elapsed, $exitCode, $samples)
Write-Output ("memory: maxWS={0}MB maxPrivate={1}MB maxThreads={2}" -f $maxWs, $maxPriv, $maxTh)
Write-Output ("drift:  ws {0} -> {1} MB, private {2} -> {3} MB" -f $firstWs, $lastWs, $firstPriv, $lastPriv)
Write-Output ("csv:    {0}" -f $Csv)

Write-Output "stdout tail:"
$stdoutLines = @(Get-Content -LiteralPath $out -ErrorAction SilentlyContinue)
$stdoutLines | Select-Object -Last 14 | ForEach-Object { Write-Output ("  " + $_) }
$errLines = @(Get-Content -LiteralPath $err -ErrorAction SilentlyContinue)
if ($errLines.Count -gt 0) {
    Write-Output "stderr tail:"
    $errLines | Select-Object -Last 5 | ForEach-Object { Write-Output ("  " + $_) }
}

$verdictFail = @($stdoutLines | Where-Object { $_ -match "verdict:\s*FAIL" }).Count -gt 0
$verdictPass = @($stdoutLines | Where-Object { $_ -match "verdict:\s*PASS" }).Count -gt 0
$replayDone = @($stdoutLines | Where-Object { $_ -match "over \d+ frames" }).Count -gt 0
if ($live) {
    if ($verdictPass) { Write-Output "sla verdict: PASS" }
    elseif ($verdictFail) { Write-Output "sla verdict: FAIL" }
    else { Write-Output "sla verdict: (not printed)" }
} else {
    if ($replayDone) { Write-Output "replay verdict: DONE" }
    else { Write-Output "replay verdict: (summary not printed)" }
}

if ($exitCode -ne 0) { exit $exitCode }
if ($RequirePass) {
    if ($live -and -not $verdictPass) { exit 2 }
    if (-not $live -and -not $replayDone) { exit 2 }
}
exit 0
