<#
  Host runner for the 2026-12-01/02 driver night (owner authorized 16 h; no
  host driver install, no PR). Order:
    1. driver-matrix-guest.ps1 phases on one fresh 04-signed-in restore:
       install, matrix (16 cables, product route layout), then the exit-5
       attribution removals (none, WASAPI client, product route) with a
       reinstall between them. Guest restarts happen only when a phase asks.
    2. Driver Verifier, 2 x 30 min fuzz (d3v.ps1, silence limit 150 min).
    3. Tagged pool with 16 cables enabled for the time left (d3v.ps1).
  The STOP file in the results folder ends the run between steps.
  -ContinueOnError (2026-12-26, 16-cable audio run) moves on to the next phase
  when a phase finished with an 'error: ...' marker, so one failed audio check
  does not end a long unattended run. A timeout, a silent guest or a failed
  restart still ends the matrix. A phase whose wait cannot end before
  -Deadline is skipped, and a later, shorter phase may still run.
#>
param(
    [string] $Bundle = 'rc-0.2.9-p12-r4',
    [string] $Deadline = '2026-12-02 14:00',
    [string] $Results = 'C:\VMs\ar-share\results-20261201-night',
    [string] $Tools = 'C:\VMs\ar-share\night-tools',
    [string] $Repo = 'C:\code\ar-drv-1201',
    [string] $Skip = '',
    # Guest phases with their wait in minutes, run in order on one restore.
    [string] $Phases = 'install:30,cables:20,high:30,routes:20,rm-wasapi:15,reinstall:25,rm-route:15,reinstall:25,rm-none:15',
    [string] $OutName = 'matrix',
    # run-stage-a.ps1 arguments for the verifier block (2026-12-02: '-FuzzSeconds 1800 -FuzzCables 16').
    [string] $VerifierExtra = '-FuzzSeconds 1800',
    [switch] $ContinueOnError,
    # vCPUs to set after the snapshot restore, which brings back the
    # snapshot's 4 (2026-12-27: both 16-cable trials ran on 4 and the second
    # wedged under NEM). 0 keeps the restored count.
    [ValidateRange(0, 8)][int] $Cpus = 0,
    # Unplug the guest's virtual network cable after the restore (d3v.ps1,
    # 2026-12-23: Windows Update installed and restarted the guest mid-run).
    # The guest needs no network: guest control and the VBoxSvr share are HGCM.
    [switch] $Offline
)
$ErrorActionPreference = 'Continue'
$vbox = 'C:\Program Files\Oracle\VirtualBox\VBoxManage.exe'
$vm = 'AR-DriverTest'
$pw = 'C:\VMs\artest-password.txt'
$vboxLog = 'C:\VMs\AR-DriverTest\Logs\VBox.log'
$deadlineAt = [datetime]::ParseExact($Deadline, 'yyyy-MM-dd HH:mm', $null)
New-Item -ItemType Directory -Force $Results | Out-Null
$log = Join-Path $Results 'host.log'
$stopFile = Join-Path $Results 'STOP'
# The guest writes under \\VBoxSvr\ar-share, so the results folder must be inside it.
$shareRoot = 'C:\VMs\ar-share\'
if (-not $Results.StartsWith($shareRoot, [StringComparison]::OrdinalIgnoreCase)) { throw "Results must be under $shareRoot" }
$outRel = Join-Path $Results.Substring($shareRoot.Length) $OutName
$outDir = Join-Path 'C:\VMs\ar-share' $outRel
New-Item -ItemType Directory -Force $outDir | Out-Null
function Log($m) { $line = (Get-Date -Format 'MM-dd HH:mm:ss') + ' ' + (([string]$m) -replace "`0", ''); for ($i = 0; $i -lt 5; $i++) { try { [IO.File]::AppendAllText($log, $line + "`r`n"); break } catch { Start-Sleep -Milliseconds 300 } } }
function VB { (& $vbox @args 2>&1 | ForEach-Object { "$_" } | Out-String).Trim() }
function Invoke-Guest([string[]] $cmd, [int] $t = 30000) {
    $r = & $vbox guestcontrol $vm run --username artest --passwordfile $pw --timeout $t --exe 'C:\Windows\System32\cmd.exe' -- cmd.exe /c @cmd 2>&1 | ForEach-Object { "$_" } | Out-String
    [pscustomobject]@{ Code = $LASTEXITCODE; Text = ($r -replace "`0", '') }
}
function Test-Echo { $r = Invoke-Guest @('echo', 'ready') 20000; ($r.Code -eq 0 -and $r.Text -match 'ready') }
function Wait-Guest([int] $min) { $u = (Get-Date).AddMinutes($min); while ((Get-Date) -lt $u) { if (Test-Echo) { return $true }; Start-Sleep 10 }; $false }
function Stop-Requested { (Test-Path $stopFile) -or ((Get-Date) -ge $deadlineAt.AddMinutes(-10)) }
function Get-VmState { $m = (& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^VMState='); if ($m) { ([string]$m) -replace '^VMState="?([^"]*)"?$', '$1' } else { 'unknown' } }
function Keep-Evidence([string] $why) {
    $t = Get-Date -Format 'HHmmss'
    Log "evidence before action: $why"
    & $vbox controlvm $vm screenshotpng (Join-Path $outDir "shot-$t.png") 2>&1 | Out-Null
    & $vbox debugvm $vm info cpumguest 2>&1 | Out-File (Join-Path $outDir "cpumguest-$t.txt")
    & $vbox debugvm $vm stack 2>&1 | Out-File (Join-Path $outDir "stack-$t.txt")
    Copy-Item $vboxLog (Join-Path $outDir "VBox-$t.log") -ErrorAction SilentlyContinue
    Log ('lag: ' + (@(Select-String -Path $vboxLog -Pattern 'catch-up' -ErrorAction SilentlyContinue | Select-Object -Last 2 | ForEach-Object { $_.Line }) -join ' | '))
}
function Start-AdminJob([string] $body) {
    $d = Join-Path $env:TEMP 'dm1201'; New-Item -ItemType Directory -Force $d | Out-Null
    $f = Join-Path $d 'admin-job.ps1'
    [IO.File]::WriteAllText($f, $body, (New-Object Text.UTF8Encoding($true)))
    $null = & $vbox guestcontrol $vm copyto --username artest --passwordfile $pw --target-directory 'C:\ar\' $f 2>&1
    # 2026-12-01: one start returned exit 1 right after a phase and the phase
    # never ran. Retry, then end a still-running instance before the last tries.
    for ($i = 1; $i -le 8; $i++) {
        $r = Invoke-Guest @('schtasks', '/run', '/tn', 'ArAdmin')
        Log "ArAdmin start try $i exit $($r.Code) $(($r.Text -replace '\s+', ' ').Trim())"
        # 2026-12-27: a start 2 s after a marker met the previous phase's task
        # still finishing; schtasks said 'currently running' with exit 0 and
        # dropped the start. That is not a start: wait and try again.
        if ($r.Code -eq 0 -and $r.Text -notmatch 'currently running') { return }
        if ($i -eq 4) { $q = Invoke-Guest @('schtasks', '/query', '/tn', 'ArAdmin', '/v', '/fo', 'list'); Log ('ArAdmin state: ' + (($q.Text -split "`n" | Select-String 'Status|Last Result') -join ' | ')); $null = Invoke-Guest @('schtasks', '/end', '/tn', 'ArAdmin') }
        Start-Sleep 30
    }
}
# 'done', 'stop' or 'dead' (guest silent 45 min: evidence kept, VM reset).
function Wait-Marker([string] $marker, [int] $minutes) {
    $until = (Get-Date).AddMinutes($minutes); $lastAlive = Get-Date
    while ((Get-Date) -lt $until) {
        if (Test-Path $marker) { return 'done' }
        if (Stop-Requested) { return 'stop' }
        Start-Sleep 30
        if (Test-Echo) { $lastAlive = Get-Date; continue }
        if (((Get-Date) - $lastAlive).TotalMinutes -ge 45) { Keep-Evidence 'guest silent 45 min'; & $vbox controlvm $vm reset 2>&1 | Out-Null; return 'dead' }
    }
    'timeout'
}
function Restart-Guest {
    $null = Invoke-Guest @('shutdown', '/r', '/t', '5')
    Start-Sleep 90
    if (Wait-Guest 12) { Start-Sleep 60; return $true }
    Keep-Evidence 'guest not back 12 min after a planned restart'
    & $vbox controlvm $vm reset 2>&1 | Out-Null
    Log 'restart-hang reset'
    if (Wait-Guest 15) { Start-Sleep 60; return $true }
    $false
}
function Invoke-Phase([string] $phase, [int] $minutes) {
    $marker = Join-Path $outDir "done-$phase.txt"
    Remove-Item $marker -ErrorAction SilentlyContinue
    $cmd = "& powershell.exe -NoProfile -ExecutionPolicy Bypass -File \\VBoxSvr\ar-share\$Bundle\driver-matrix-guest.ps1 -Bundle $Bundle -Out $outRel -Phase $phase *> C:\ar\matrix-$phase-console.txt"
    Start-AdminJob $cmd
    $w = Wait-Marker $marker $minutes
    if ($w -ne 'done') { Log "phase $phase wait: $w"; return $w }
    $res = (Get-Content $marker -Raw).Trim()
    Log "phase $phase -> $res"
    if ($res -eq 'ok restart') { if (-not (Restart-Guest)) { return 'restart-failed' } }
    if ($res -like 'error*') { return $res }
    'ok'
}
function Run-D3v([string] $blocks, [string] $extra, [string] $hard, [int] $silence, [int] $maxResets) {
    foreach ($f in 'round2-state.json', 'pool-tags.csv', 'round2-ab-rows.jsonl') {
        $src = Join-Path "C:\VMs\ar-share\$Bundle" $f
        if (Test-Path $src) { Move-Item $src (Join-Path $Results "before-$blocks-$f") -Force; Log "moved peer $f aside" }
    }
    Log "d3v $blocks $extra, hard stop $hard, silence $silence min, MaxResets $maxResets"
    $p = Start-Process powershell.exe -PassThru -WindowStyle Hidden -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Tools 'd3v.ps1'),
        '-Bundle', $Bundle, '-Blocks', $blocks, '-HardStop', $hard, '-Extra', "`"$extra`"", '-MaxResets', [string]$maxResets, '-SilenceMinutes', [string]$silence)
    Log "d3v pid $($p.Id)"
    $p.WaitForExit()
    $d = Get-ChildItem 'C:\VMs\ar-share' -Directory -Filter "results-*-$($blocks -replace ',', '-')" | Sort-Object LastWriteTime | Select-Object -Last 1
    $zip = [bool]($d -and (Get-ChildItem $d.FullName -Filter 'stage-a-round2-*.zip'))
    Log "d3v $blocks done: folder $($d.Name), archive $zip"
}

Log "start; bundle $Bundle; deadline $deadlineAt; pid $PID"
$mins = [int][Math]::Ceiling(($deadlineAt - (Get-Date)).TotalMinutes) + 10
Copy-Item 'C:\VMs\ar-share\host-load.csv' (Join-Path $Results 'host-load-before.csv') -ErrorAction SilentlyContinue
$sp = Start-Process powershell.exe -PassThru -WindowStyle Hidden -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Repo 'tools\vm\host-load.ps1'), '-Minutes', [string]$mins, '-IntervalSeconds', '20', '-Truncate')
Log "host-load sampler pid $($sp.Id) for $mins min"
try {
    if ($Skip -notmatch 'matrix') {
        Log (VB controlvm $vm poweroff); Start-Sleep 8
        Log (VB snapshot $vm restore '04-signed-in')
        if ($Offline) { Log (VB modifyvm $vm --cableconnected1 off); Log ('network: ' + [string](& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cableconnected1=')) }
        if ($Cpus -gt 0) { Log (VB modifyvm $vm --cpus $Cpus); Log ("vCPUs requested $Cpus : " + [string](& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cpus=')) }
        Log (VB startvm $vm --type headless)
        if (-not (Wait-Guest 15)) { Keep-Evidence 'guest never ready' }
        else {
            Start-Sleep 60
            foreach ($step in @($Phases -split ',' | ForEach-Object { , @(($_ -split ':')[0], [int](($_ -split ':')[1])) })) {
                if (Stop-Requested) { Log 'stop requested'; break }
                if ((Get-Date).AddMinutes($step[1]) -gt $deadlineAt) { Log "deadline: $($step[0]) ($($step[1]) min) would end after $deadlineAt; skipped"; continue }
                $r = Invoke-Phase $step[0] $step[1]
                if ($r -like 'error*' -and $ContinueOnError) { Log "phase $($step[0]) failed ($r); continuing (-ContinueOnError)"; continue }
                if ($r -ne 'ok') { Log "matrix stage ends at $($step[0]): $r"; break }
            }
        }
        Copy-Item $vboxLog (Join-Path $outDir 'VBox.log') -ErrorAction SilentlyContinue
        Log (VB controlvm $vm poweroff); Start-Sleep 8
    }
    if (-not (Stop-Requested) -and $Skip -notmatch 'verifier') {
        Run-D3v 'verifier' $VerifierExtra $deadlineAt.AddMinutes(-60).ToString('HH:mm') 150 1
    }
    $left = ($deadlineAt - (Get-Date)).TotalMinutes
    if (-not (Stop-Requested) -and $left -ge 120 -and $Skip -notmatch 'pool') {
        $pool = [int][Math]::Min(1440, $left - 15 - 50)
        Run-D3v 'pool' "-PoolMinutes $pool -PoolCables 16" $deadlineAt.AddMinutes(-10).ToString('HH:mm') 30 1
    } else { Log "pool skipped: $([int]$left) min left" }
} catch { Log "runner error: $($_.Exception.Message)" }
finally {
    if ((Get-VmState) -eq 'running') { Log 'final: VM running; powering off'; Log (VB controlvm $vm poweroff) }
    Log 'runner done'
}
