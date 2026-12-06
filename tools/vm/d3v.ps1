# Stage A round-2 runner on the host, unattended (fresh restore of 04-signed-in, launch in the guest, watch).
# Liveness: the guest is alive if ANY of these changes or answers: screen hash (a failed
# screenshot is "no information", never "unchanged"), guest-control echo, the guest's state
# file on the share. Reset only after -SilenceMinutes continuous minutes with none of them; log
# the VBox timer lag at each reset so a NEM stall can be told from a guest hang.
# Restart hang (2026-11-27): Windows finished shutting down (VBox.log "main     Ended." from
# VBoxService) but VirtualBox never logged "Reset initiated by ACPI" / RESETTING. A normal
# restart resets about 4 s after "Ended."; after -RestartHangMinutes the runner resets the VM
# itself. These resets do not count toward -MaxResets (the guest was restarting anyway).
param(
    [string] $Bundle = 'rc-0.2.5-r9', [string] $Blocks = 'verifier', [string] $HardStop = '14:30', [string] $Extra = '',
    [int] $SilenceMinutes = 30, [int] $MaxResets = 2, [int] $RestartHangMinutes = 5, [int] $MaxHangResets = 8,
    # Ride through a VM-wide stall (2026-12-04: a reset ended a 309-minute pool).
    # When the guest is silent past -SilenceMinutes but VirtualBox has logged a
    # timer catch-up of at least -StallLagSeconds since it was last alive, the
    # whole VM stopped running (NEM), not the guest: wait up to -StallMinutes of
    # silence before resetting. 0 keeps the old rule (reset at -SilenceMinutes).
    [int] $StallMinutes = 0, [int] $StallLagSeconds = 60,
    # Restore and start again when the guest never answers after a restore.
    [ValidateRange(1, 5)][int] $BootTries = 1,
    # Kick a frozen VM: after this many silent minutes (and again every as many
    # minutes while it stays silent) read the last vCPU's registers, then pause
    # and resume the VM. VirtualBox bug #1003 (NEM on Windows): the last vCPU
    # runs every timer, and while it runs guest code without exits no timer
    # fires, so the whole guest freezes until something cancels its run. A pause
    # and resume does. 0 turns kicking off.
    [int] $KickMinutes = 0
)
$ErrorActionPreference = 'Continue'
$vbox = 'C:\Program Files\Oracle\VirtualBox\VBoxManage.exe'
$vm = 'AR-DriverTest'
$pw = 'C:\VMs\artest-password.txt'
$vboxLog = 'C:\VMs\AR-DriverTest\Logs\VBox.log'
$startedAt = Get-Date
$out = 'C:\VMs\ar-share\results-' + (Get-Date -Format 'yyyyMMdd-HHmm') + '-' + ($Blocks -replace ',', '-')
New-Item -ItemType Directory -Force $out | Out-Null
$log = Join-Path $out 'host.log'
$stopAt = [datetime]::ParseExact($HardStop, 'HH:mm', $null)
if ($stopAt -lt $startedAt) { $stopAt = $stopAt.AddDays(1) }
$shot = Join-Path $env:TEMP 'd3v-shot.png'
$peerDir = Join-Path 'C:\VMs\ar-share' $Bundle
$statePeer = Join-Path $peerDir 'round2-state.json'
Copy-Item $PSCommandPath (Join-Path $out 'd3v.ps1') -ErrorAction SilentlyContinue
function Log($m) {
    $line = (Get-Date -Format 'HH:mm:ss') + ' ' + (([string]$m) -replace "`0", '') + "`r`n"
    for ($i = 0; $i -lt 5; $i++) { try { [IO.File]::AppendAllText($log, $line); break } catch { Start-Sleep -Milliseconds 300 } }
}
function VB { $r = & $vbox @args 2>&1 | ForEach-Object { "$_" } | Out-String; return $r }
function Invoke-Guest([string[]] $cmd, [int] $t = 30000) {
    $r = & $vbox guestcontrol $vm run --username artest --passwordfile $pw --timeout $t --exe 'C:\Windows\System32\cmd.exe' -- cmd.exe /c @cmd 2>&1 | ForEach-Object { "$_" } | Out-String
    [pscustomobject]@{ Code = $LASTEXITCODE; Text = ($r -replace "`0", '') }
}
function Wait-Guest([int] $min) { $u = (Get-Date).AddMinutes($min); while ((Get-Date) -lt $u) { $r = Invoke-Guest @('echo', 'ready') 20000; if ($r.Code -eq 0 -and $r.Text -match 'ready') { return $true }; Start-Sleep 10 }; $false }
function Get-ShotHash { Remove-Item $shot -ErrorAction SilentlyContinue; & $vbox controlvm $vm screenshotpng $shot 2>&1 | Out-Null; if (Test-Path $shot) { (Get-FileHash $shot).Hash } else { 'none' } }
function Get-StateHash { if (Test-Path $statePeer) { try { (Get-FileHash $statePeer -ErrorAction Stop).Hash } catch { 'busy' } } else { 'missing' } }
function Get-LagLines { if (Test-Path $vboxLog) { @(Select-String -Path $vboxLog -Pattern 'catch-up' | Select-Object -Last 2 | ForEach-Object { $_.Line }) -join ' | ' } }
# Timer catch-up entries in VBox.log: their count, and the largest lag in
# seconds among those after entry number $After.
function Get-CatchUp([int] $After = 0) {
    $lines = if (Test-Path $vboxLog) { @(Select-String -Path $vboxLog -Pattern 'Giving up catch-up attempt at a ([\d ]+) ns lag' -ErrorAction SilentlyContinue) } else { @() }
    $max = 0.0
    foreach ($l in @($lines | Select-Object -Skip $After)) {
        $s = [double](($l.Matches[0].Groups[1].Value -replace ' ', '')) / 1e9
        if ($s -gt $max) { $max = $s }
    }
    [pscustomobject]@{ Count = $lines.Count; MaxLagSeconds = $max }
}
# 'wait' (keep watching), 'ride' (VM-wide stall, keep waiting) or 'reset'.
function Get-SilenceAction([int] $Silent, [double] $LagSeconds) {
    if ($Silent -lt $SilenceMinutes) { return 'wait' }
    if ($StallMinutes -gt $SilenceMinutes -and $Silent -lt $StallMinutes -and $LagSeconds -ge $StallLagSeconds) { return 'ride' }
    'reset'
}
# True when a kick is due: kicking is on, the guest has been silent at least
# -KickMinutes, and the previous kick of this silence was -KickMinutes ago.
function Test-KickDue([int] $Silent, [int] $LastKickAt) {
    $KickMinutes -gt 0 -and $Silent -ge $KickMinutes -and ($Silent - $LastKickAt) -ge $KickMinutes
}
function Get-VmCpuCount { $m = (& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cpus='); if ($m) { [int](([string]$m) -replace '^cpus=', '') } else { 1 } }
function Get-VmState { $m = (& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^VMState=') ; if ($m) { ([string]$m) -replace '^VMState="?([^"]*)"?$', '$1' } else { 'unknown' } }
# Resume the VM until VirtualBox reports it running. A kick pauses the VM; a
# resume that does not take would leave it paused, which the loop would read as
# a stopped VM and end the run. Returns the try that worked, or -1.
$ResumeRetrySeconds = 3
function Resume-Vm([int] $Tries = 5) {
    for ($i = 1; $i -le $Tries; $i++) {
        $null = VB controlvm $vm resume
        $st = Get-VmState
        if ($st -eq 'running') { return $i }
        Log "resume try $i of $Tries left the VM '$st'"
        Start-Sleep -Seconds $ResumeRetrySeconds
    }
    -1
}
# Line number of a "VBoxService ended" entry that no reset followed yet, else $null.
function Get-PendingRestart {
    if (-not (Test-Path $vboxLog)) { return $null }
    $last = @(Select-String -Path $vboxLog -Pattern "main     Ended\.|to 'RESETTING'|Reset initiated by ACPI" -ErrorAction SilentlyContinue | Select-Object -Last 1)
    if ($last.Count -and $last[0].Line -match 'main     Ended\.') { return $last[0].LineNumber }
    return $null
}
function Reset-Vm([string] $why) {
    $t = Get-Date -Format 'HHmm'
    Log "$why : keeping evidence, then reset"
    Copy-Item $shot (Join-Path $out "freeze-$t.png") -ErrorAction SilentlyContinue
    & $vbox debugvm $vm info cpumguest 2>&1 | Out-File (Join-Path $out "cpumguest-$t.txt")
    & $vbox debugvm $vm stack 2>&1 | Out-File (Join-Path $out "stack-$t.txt")
    & $vbox controlvm $vm reset 2>&1 | Out-Null
    Start-Sleep 5
    Copy-Item $vboxLog (Join-Path $out "VBox-reset-$t.log") -ErrorAction SilentlyContinue
    Copy-Item 'C:\VMs\ar-share\host-load.csv' (Join-Path $out "host-load-reset-$t.csv") -ErrorAction SilentlyContinue
    Log ('timer lag at the reset (large = NEM stall, seconds = guest hang): ' + (Get-LagLines))
}

$cmdLine = "-Session round2 -Blocks $Blocks $Extra".Trim()
Log "start: $Bundle, run-stage-a.ps1 $cmdLine; silence limit $SilenceMinutes min, restart-hang limit $RestartHangMinutes min, hard stop $($stopAt.ToString('ddd HH:mm')); WSL on (owner decision 2026-11-26)"
$ready = $false
for ($try = 1; $try -le $BootTries -and -not $ready; $try++) {
    $null = VB controlvm $vm poweroff; Start-Sleep 8
    Log (VB snapshot $vm restore '04-signed-in')
    Log (VB startvm $vm --type headless)
    $ready = Wait-Guest 15
    if (-not $ready) { Log "guest never ready (try $try of $BootTries); timer lag: $(Get-LagLines)" }
}
if (-not $ready) { Log (VB controlvm $vm poweroff); exit 1 }
Start-Sleep 60
$job = @'
$ErrorActionPreference = 'Continue'
$o = 'C:\ar\run-launch.txt'
& {
  powercfg /change monitor-timeout-ac 0
  powercfg /change standby-timeout-ac 0
  if (-not (Test-Path Z:\)) { net use Z: \\VBoxSvr\ar-share }
  "Z: present: $(Test-Path Z:\__BUNDLE__)"
  robocopy \\VBoxSvr\ar-share\__BUNDLE__ C:\ar\__BUNDLE__ /MIR /NFL /NDL /NP /NJH /XF *.zip round2-state.json round2-ab-rows.jsonl
  $p = Start-Process -FilePath powershell.exe -WorkingDirectory C:\ar\__BUNDLE__ -PassThru -ArgumentList '-NoProfile -ExecutionPolicy Bypass -NoExit -File C:\ar\__BUNDLE__\run-stage-a.ps1 __ARGS__'
  "launched pid $($p.Id)"
} *> $o
Set-Content C:\ar\run-launched.txt 'ok'
'@
$job = $job.Replace('__BUNDLE__', $Bundle).Replace('__ARGS__', $cmdLine)
$f = Join-Path $env:TEMP 'admin-job.ps1'
[IO.File]::WriteAllText($f, $job, (New-Object Text.UTF8Encoding($true)))
& $vbox guestcontrol $vm copyto --username artest --passwordfile $pw --target-directory 'C:\ar\' $f 2>&1 | Out-Null
$null = Invoke-Guest @('schtasks', '/run', '/tn', 'ArAdmin')
$u = (Get-Date).AddMinutes(10)
while ((Get-Date) -lt $u) { Start-Sleep 15; if ((Invoke-Guest @('type', 'C:\ar\run-launched.txt')).Text -match 'ok') { break } }
Log ('launch: ' + (Invoke-Guest @('type', 'C:\ar\run-launch.txt')).Text)

$lastHash = Get-ShotHash; $lastState = Get-StateHash; $lastAlive = Get-Date; $resets = 0; $hangResets = 0; $n = 0
$pendLine = $null; $pendSince = $null; $stallSince = $null; $aliveCatchUps = (Get-CatchUp).Count; $lastKickAt = 0; $kicks = 0
while ((Get-Date) -lt $stopAt) {
    Start-Sleep 60; $n++
    $zip = Get-ChildItem -Path $peerDir -Filter 'stage-a-round2-*.zip' -ErrorAction SilentlyContinue | Where-Object LastWriteTime -gt $startedAt
    if ($zip) { Log ('finished: ' + $zip[0].Name); Start-Sleep 30; Copy-Item $zip[0].FullName $out; break }
    $vmState = Get-VmState
    # Only the kick pauses this VM; resume it rather than end the run.
    if ($vmState -eq 'paused' -and $KickMinutes -gt 0) {
        Log 'VM found paused; resuming'
        if ((Resume-Vm) -gt 0) { $vmState = 'running' }
    }
    if ($vmState -ne 'running') { Log "VM state is '$vmState', not running; stopping"; break }
    $pend = Get-PendingRestart
    if ($pend) {
        if ($pend -ne $pendLine) { $pendLine = $pend; $pendSince = Get-Date; Log "guest shut down (VBoxService ended, VBox.log line $pend); waiting for the VM reset" }
    } elseif ($pendLine) { Log ('VM reset after ' + [int]((Get-Date) - $pendSince).TotalSeconds + ' s'); $pendLine = $null }
    if ($pendLine -and ((Get-Date) - $pendSince).TotalMinutes -ge $RestartHangMinutes) {
        Get-ShotHash | Out-Null
        Reset-Vm "restart hang: Windows shut down $RestartHangMinutes min ago and VirtualBox has not reset the VM"
        $hangResets++; $pendLine = $null; $lastAlive = Get-Date; $aliveCatchUps = (Get-CatchUp).Count
        if ($hangResets -ge $MaxHangResets) { Log "restart-hang reset $hangResets; stopping"; break }
        continue
    }
    $h = Get-ShotHash; $s = Get-StateHash; $why = @()
    if ($h -ne 'none' -and $h -ne $lastHash) { $why += 'screen'; $lastHash = $h }
    if ($s -ne 'busy' -and $s -ne $lastState) { $why += 'state'; $lastState = $s }
    if ($why.Count -eq 0) { $g = Invoke-Guest @('echo', 'ok') 30000; if ($g.Code -eq 0 -and $g.Text -match 'ok') { $why += 'echo' } }
    if ($why -contains 'state') { Copy-Item $statePeer (Join-Path $out 'round2-state-live.json') -ErrorAction SilentlyContinue }
    if ($n % 15 -eq 0) { Log ('heartbeat: shot=' + $(if ($h -eq 'none') { 'failed' } else { 'ok' }) + ' alive-by=' + ($why -join '+') + ' lag: ' + (Get-LagLines)) }
    if ($why.Count -gt 0) {
        if ($stallSince) { Log ("guest alive again after a VM-wide stall of " + [int]((Get-Date) - $stallSince).TotalMinutes + " min; timer lag: $(Get-LagLines)"); $stallSince = $null }
        if ($lastKickAt -gt 0) { Log "guest alive again after kick $kicks ($lastKickAt silent min)"; $lastKickAt = 0 }
        $lastAlive = Get-Date; $aliveCatchUps = (Get-CatchUp).Count; continue
    }
    $silent = [int]((Get-Date) - $lastAlive).TotalMinutes
    if ($silent -le 5 -or $silent % 10 -eq 0) { Log ("no sign of life for $silent min (screenshot " + $(if ($h -eq 'none') { 'failed' } else { 'same' }) + ', state unchanged, echo failed)') }
    if (Test-KickDue $silent $lastKickAt) {
        $lastKickAt = $silent; $kicks++
        $last = [int]((Get-VmCpuCount) - 1)
        $rip = (& $vbox debugvm $vm getregisters --cpu=$last rip cs 2>&1 | Out-String) -replace '\s+', ' '
        Log "kick $kicks after $silent silent min: vCPU $last $($rip.Trim()); timer lag: $(Get-LagLines); pause and resume"
        $null = VB controlvm $vm pause; Start-Sleep 2
        if ((Resume-Vm) -lt 0) { Log "kick $kicks : the VM did not resume" }
        continue
    }
    $lag = if ($silent -ge $SilenceMinutes) { (Get-CatchUp $aliveCatchUps).MaxLagSeconds } else { 0 }
    $action = Get-SilenceAction $silent $lag
    if ($action -eq 'ride') {
        if (-not $stallSince) { $stallSince = $lastAlive; Log "VM-wide stall: timer lag $([int]$lag) s since the guest was last alive; riding through up to $StallMinutes min of silence" }
        continue
    }
    if ($action -eq 'reset') {
        Reset-Vm "no sign of life for $silent min"
        $resets++; $lastAlive = Get-Date; $stallSince = $null; $aliveCatchUps = (Get-CatchUp).Count; $lastKickAt = 0
        if ($resets -ge $MaxResets) { Log "reset $resets of $MaxResets; stopping"; break }
    }
}
if ((Get-Date) -ge $stopAt) { Log "hard stop $HardStop reached" }
Copy-Item $statePeer (Join-Path $out 'round2-state-final.json') -ErrorAction SilentlyContinue
Copy-Item 'C:\VMs\ar-share\host-load.csv' (Join-Path $out 'host-load.csv') -ErrorAction SilentlyContinue
Copy-Item $vboxLog (Join-Path $out 'VBox.log') -ErrorAction SilentlyContinue
Log (VB controlvm $vm poweroff)
Log 'runner done'
