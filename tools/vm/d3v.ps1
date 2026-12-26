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
    [int] $KickMinutes = 0,
    # An absolute local deadline permits a full 24-hour pool plus setup/teardown.
    [datetime] $StopAt = [datetime]::MinValue,
    # Kernel memory dumps (verifier-02 investigation, 2026-12-22): 04-signed-in keeps small dumps
    # (CrashDumpEnabled=3), which cannot show the Verifier list or pool. Set before the run's first
    # restart (Driver Verifier on), and harvest C:\Windows\MEMORY.DMP before powering off.
    [switch] $KernelDump,
    # vCPU count after every restore (Set-VmCpus); 0 keeps the snapshot's. 1 is the NEM test-rig mitigation (2026-12-23).
    [ValidateRange(0, 4)][int] $Cpus = 0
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
function Resolve-StopAt([datetime] $Started, [string] $Clock, [datetime] $Deadline) {
    if ($Deadline -ne [datetime]::MinValue) {
        if ($Deadline -le $Started) { throw 'StopAt must be in the future.' }
        return $Deadline
    }
    $end = $Started.Date.Add([datetime]::ParseExact($Clock, 'HH:mm', $null).TimeOfDay)
    if ($end -le $Started) { $end = $end.AddDays(1) }
    return $end
}
$stopAt = Resolve-StopAt $startedAt $HardStop $StopAt
$shot = Join-Path $env:TEMP 'd3v-shot.png'
$peerDir = Join-Path 'C:\VMs\ar-share' $Bundle
$statePeer = Join-Path $peerDir 'round2-state.json'
Copy-Item $PSCommandPath (Join-Path $out 'd3v.ps1') -ErrorAction SilentlyContinue
function Log($m) {
    $line = (Get-Date -Format 'HH:mm:ss') + ' ' + (([string]$m) -replace "`0", '') + "`r`n"
    for ($i = 0; $i -lt 5; $i++) { try { [IO.File]::AppendAllText($log, $line); break } catch { Start-Sleep -Milliseconds 300 } }
}
function VB { $r = & $vbox @args 2>&1 | ForEach-Object { "$_" } | Out-String; return $r }
# Guest wedge (churn-control-03, 2026-12-23): no bugcheck, kicks never recovered it, and host Defender deleted
# the dumpvmcore file (false positive on raw guest memory), so keep several register snapshots and force a Windows
# kernel dump with right-Ctrl + Scroll Lock twice (CrashOnCtrlScroll, PS/2 keyboard; proven by churn-control-02).
# Returns $true when the guest reset itself (the dump was written). Keep identical in d3v.ps1 (d3v.tests.ps1).
function Invoke-WedgeDump([string] $tag, [int] $waitMinutes = 15) {
    for ($i = 1; $i -le 3; $i++) {
        & $vbox debugvm $vm info cpumguest 2>&1 | Out-File (Join-Path $out "wedge-$tag-cpumguest-$i.txt")
        Start-Sleep 5
    }
    & $vbox debugvm $vm stack 2>&1 | Out-File (Join-Path $out "wedge-$tag-stack.txt")
    $before = @(Select-String -Path $vboxLog -Pattern "to 'RESETTING'" -ErrorAction SilentlyContinue).Count
    "$(Get-Date -Format o) DELIBERATE forced dump of a wedged guest ($tag): host sent right-Ctrl + Scroll Lock x2. A bugcheck 0xE2 MANUALLY_INITIATED_CRASH after this time was requested by the host; the wedge is the evidence, not the 0xE2." | Add-Content (Join-Path $out 'DELIBERATE-CRASH.txt')
    Log ("wedge $tag : forced dump keys: " + (VB controlvm $vm keyboardputscancode e0 1d 46 c6 46 c6 e0 9d).Trim())
    $until = (Get-Date).AddMinutes($waitMinutes)
    while ((Get-Date) -lt $until) {
        Start-Sleep 20
        if (@(Select-String -Path $vboxLog -Pattern "to 'RESETTING'" -ErrorAction SilentlyContinue).Count -gt $before) { Log "wedge $tag : the guest reset itself after the keys (dump written)"; return $true }
    }
    Log "wedge $tag : no guest reset $waitMinutes min after the keys (the keyboard interrupt did not land)"
    $false
}
# 2026-12-23 verifier-05: after a restore, Windows Update downloaded KB5143579 before quiet-guest
# paused updates, installed it during fuzz round 1 and restarted the guest (event 1074 from
# MoUsoCoreWorker); a pause cannot stop an install already under way. The guest needs no network
# (guest control and \\VBoxSvr are HGCM), so unplug the virtual cable after every restore and
# before every start. A restore brings back the snapshot's NIC setting, so this repeats each time.
function Get-VmLink { [string](& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cableconnected1=') }
function Disconnect-VmNetwork {
    $r = ''
    for ($i = 1; $i -le 3; $i++) {
        $r = VB modifyvm $vm --cableconnected1 off
        if ((Get-VmLink) -eq 'cableconnected1="off"') { break }
        Start-Sleep 5
    }
    return "network link before start: $(Get-VmLink) $r".Trim()
}
# Test-rig mitigation of the NEM delivery fault (2026-12-23, churn-control-03 and verifier-02): with one vCPU
# there are no cross-vCPU IPIs. A restore brings back the snapshot's CPU count, so set it after every restore,
# before every start. 0 keeps the snapshot's count. Keep identical in both runners (d3v.tests.ps1).
function Set-VmCpus([int] $n) {
    if ($n -gt 0) { $r = VB modifyvm $vm --cpus $n; return "vCPUs requested $n : $([string](& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cpus=')) $r".Trim() }
    "vCPUs: snapshot count $([string](& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cpus='))"
}
# Fail closed (2026-12-23): a run labelled 1 vCPU must not start at 4 if modifyvm did not take.
function Test-VmCpus([int] $n) { $n -le 0 -or [string](& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^cpus=') -eq "cpus=$n" }
# After startvm: if the settings change did not take (a session lock), unplug the running VM.
function Confirm-VmNetworkOff {
    if ((Get-VmLink) -eq 'cableconnected1="off"') { return 'network link after start: off' }
    $r = VB controlvm $vm setlinkstate1 off
    return "network link was still on after start; setlinkstate1 off: $(Get-VmLink) $r".Trim()
}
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

function Get-KernelDumpSetup {
    $cc = 'HKLM:\SYSTEM\CurrentControlSet\Control\CrashControl'
    @"
  'crash control before:'; Get-ItemProperty '$cc' | Format-List CrashDumpEnabled, AlwaysKeepMemoryDump, Overwrite, AutoReboot
  'page file:'; Get-CimInstance Win32_PageFileUsage | Format-List Name, AllocatedBaseSize
  Set-ItemProperty '$cc' CrashDumpEnabled 2 -Type DWord
  Set-ItemProperty '$cc' AlwaysKeepMemoryDump 1 -Type DWord
  Set-ItemProperty '$cc' Overwrite 1 -Type DWord
  Set-ItemProperty '$cc' AutoReboot 1 -Type DWord
  # The 1,920 MB page file is marginal for a kernel dump under Verifier: write it to a dedicated
  # file instead (created at the next boot). Ctrl+Scroll twice (PS/2 i8042prt) forces a dump
  # of a hang; VBoxManage debugvm injectnmi fails under NEM (VERR_NOT_SUP_BY_NEM, 2026-12-22).
  'disk free GB: ' + [int]((Get-PSDrive C).Free / 1GB)
  Set-ItemProperty '$cc' DedicatedDumpFile 'C:\ar-dedicated-dump.sys' -Type String
  Set-ItemProperty '$cc' DumpFileSize 4096 -Type DWord
  if (-not (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\i8042prt\Parameters')) { New-Item 'HKLM:\SYSTEM\CurrentControlSet\Services\i8042prt\Parameters' | Out-Null }
  Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\i8042prt\Parameters' CrashOnCtrlScroll 1 -Type DWord
  Remove-Item C:\Windows\Minidump\*.dmp, C:\Windows\MEMORY.DMP -ErrorAction SilentlyContinue
  'crash control after:'; Get-ItemProperty '$cc' | Format-List CrashDumpEnabled, AlwaysKeepMemoryDump, DedicatedDumpFile, DumpFileSize, DumpFile
"@
}
# Guest-side text that copies this run's dumps to __DEST__ (keep identical in thread-churn-control.ps1).
# Windows may leave a dedicated-file dump unextracted: copy that 4 GB file only when there is no
# MEMORY.DMP and a bugcheck (WER 1001) was logged in the last day.
function Get-DumpCopyText([string] $Dest) {
    @'
  'dump files:'; Get-Item C:\Windows\MEMORY.DMP, C:\ar-dedicated-dump.sys -ErrorAction SilentlyContinue | Format-Table Name, Length, LastWriteTime | Out-String
  Copy-Item C:\Windows\MEMORY.DMP '__DEST__' -ErrorAction SilentlyContinue
  Copy-Item C:\Windows\Minidump\*.dmp '__DEST__' -ErrorAction SilentlyContinue
  $bugchecks = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 1001; StartTime = (Get-Date).AddDays(-1) } -ErrorAction SilentlyContinue | Where-Object ProviderName -match 'SystemErrorReporting')
  'bugcheck events in the last day: ' + $bugchecks.Count
  if (-not (Test-Path C:\Windows\MEMORY.DMP) -and $bugchecks.Count -and (Test-Path C:\ar-dedicated-dump.sys)) { 'no MEMORY.DMP after a bugcheck: copying the dedicated dump file'; Copy-Item C:\ar-dedicated-dump.sys '__DEST__' }
  wevtutil qe System /q:"*[System[(EventID=1001 or EventID=41 or EventID=6008 or EventID=161 or EventID=1005)]]" /f:text /rd:true /c:20 | Out-File '__DEST__\bugcheck-events.txt'
  wevtutil qe System /q:"*[System[(EventID=1074)]]" /f:text /rd:true /c:20 | Out-File '__DEST__\restart-events.txt'
'@.Replace('__DEST__', $Dest)
}
# Copies every dump the guest kept into this run's results through an elevated guest job.
function Save-GuestDumps {
    $guestOut = '\\VBoxSvr\ar-share\' + (Split-Path -Leaf $out) + '\guest-dumps'
    $body = @"
`$ErrorActionPreference = 'Continue'
& {
  New-Item -ItemType Directory -Force '$guestOut' | Out-Null
__DUMPCOPY__
  Get-ChildItem '$guestOut' | Format-Table Name, Length | Out-String
} *> C:\ar\dump-harvest.txt
Set-Content C:\ar\dump-harvested.txt 'ok'
"@
    $body = $body.Replace('__DUMPCOPY__', (Get-DumpCopyText $guestOut))
    $f = Join-Path $env:TEMP 'admin-job.ps1'
    [IO.File]::WriteAllText($f, $body, (New-Object Text.UTF8Encoding($true)))
    $null = Invoke-Guest @('del', '/q', 'C:\ar\dump-harvested.txt')
    & $vbox guestcontrol $vm copyto --username artest --passwordfile $pw --target-directory 'C:\ar\' $f 2>&1 | Out-Null
    $null = Invoke-Guest @('schtasks', '/run', '/tn', 'ArAdmin')
    $u = (Get-Date).AddMinutes(30)
    while ((Get-Date) -lt $u) { Start-Sleep 15; if ((Invoke-Guest @('type', 'C:\ar\dump-harvested.txt')).Text -match 'ok') { break } }
    Log ('dump harvest: ' + (Invoke-Guest @('type', 'C:\ar\dump-harvest.txt')).Text)
}

$cmdLine = "-Session round2 -Blocks $Blocks $Extra".Trim()
Log "start: $Bundle, run-stage-a.ps1 $cmdLine; silence limit $SilenceMinutes min, restart-hang limit $RestartHangMinutes min, hard stop $($stopAt.ToString('ddd HH:mm')); WSL on (owner decision 2026-11-26)"
$ready = $false
for ($try = 1; $try -le $BootTries -and -not $ready; $try++) {
    $null = VB controlvm $vm poweroff; Start-Sleep 8
    Log (VB snapshot $vm restore '04-signed-in')
    Log (Disconnect-VmNetwork)
    Log (Set-VmCpus $Cpus)
    Log (VB startvm $vm --type headless)
    Log (Confirm-VmNetworkOff)
    if (-not (Test-VmCpus $Cpus)) { Log "vCPU count is not $Cpus after start; refusing the run"; Log (VB controlvm $vm poweroff); exit 1 }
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
__DUMP__
  "Z: present: $(Test-Path Z:\__BUNDLE__)"
  "logical processors: $((Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors)"
  robocopy \\VBoxSvr\ar-share\__BUNDLE__ C:\ar\__BUNDLE__ /MIR /NFL /NDL /NP /NJH /XF *.zip round2-state.json round2-ab-rows.jsonl
  $p = Start-Process -FilePath powershell.exe -WorkingDirectory C:\ar\__BUNDLE__ -PassThru -ArgumentList '-NoProfile -ExecutionPolicy Bypass -NoExit -File C:\ar\__BUNDLE__\run-stage-a.ps1 __ARGS__'
  "launched pid $($p.Id)"
} *> $o
Set-Content C:\ar\run-launched.txt 'ok'
'@
$dumpSetup = if ($KernelDump) { Get-KernelDumpSetup } else { '' }
$job = $job.Replace('__DUMP__', $dumpSetup).Replace('__BUNDLE__', $Bundle).Replace('__ARGS__', $cmdLine)
$f = Join-Path $env:TEMP 'admin-job.ps1'
[IO.File]::WriteAllText($f, $job, (New-Object Text.UTF8Encoding($true)))
& $vbox guestcontrol $vm copyto --username artest --passwordfile $pw --target-directory 'C:\ar\' $f 2>&1 | Out-Null
$null = Invoke-Guest @('schtasks', '/run', '/tn', 'ArAdmin')
$u = (Get-Date).AddMinutes(10)
while ((Get-Date) -lt $u) { Start-Sleep 15; if ((Invoke-Guest @('type', 'C:\ar\run-launched.txt')).Text -match 'ok') { break } }
$launchText = (Invoke-Guest @('type', 'C:\ar\run-launch.txt')).Text
Log ('launch: ' + $launchText)
if ($Cpus -gt 0 -and $launchText -notmatch "logical processors: $Cpus\b") { Log "the guest does not report $Cpus logical processor(s); refusing the run"; Log (VB controlvm $vm poweroff); exit 1 }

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
        # A wedge with -KernelDump: force a Windows kernel dump before any host reset (churn-control-03).
        if ($KernelDump -and (Invoke-WedgeDump ('silent-' + (Get-Date -Format 'HHmm')))) { Log "no sign of life for $silent min; the forced dump restarted the guest" }
        else { Reset-Vm "no sign of life for $silent min" }
        $resets++; $lastAlive = Get-Date; $stallSince = $null; $aliveCatchUps = (Get-CatchUp).Count; $lastKickAt = 0
        if ($resets -ge $MaxResets) { Log "reset $resets of $MaxResets; stopping"; break }
    }
}
if ((Get-Date) -ge $stopAt) { Log "hard stop $($stopAt.ToString('o')) reached" }
Copy-Item $statePeer (Join-Path $out 'round2-state-final.json') -ErrorAction SilentlyContinue
Copy-Item 'C:\VMs\ar-share\host-load.csv' (Join-Path $out 'host-load.csv') -ErrorAction SilentlyContinue
Copy-Item $vboxLog (Join-Path $out 'VBox.log') -ErrorAction SilentlyContinue
if ($KernelDump -and (Get-VmState) -eq 'running') { Save-GuestDumps }
Log (VB controlvm $vm poweroff)
Log 'runner done'
