# Control run for the verifier-02 bugcheck (2026-12-21): thread churn only, AudioRouter driver never opened.
# Restores 04-signed-in, records whether the driver is present, turns on kernel memory dumps, restarts,
# runs thread-churn.exe and watches for a guest-initiated reset (a bugcheck). On a reset or at the
# deadline it harvests dumps, bugcheck events, the churn log and VBox.log, then powers the VM off.
[CmdletBinding()]
param(
    [ValidatePattern('^[a-z0-9-]+$')][string] $Name = 'churn-control-01',
    [ValidateRange(10, 1440)][int] $Minutes = 240,
    [ValidateRange(1, 16)][int] $Workers = 4,
    # Driver-free IPI arm (thread-churn.exe --ipi-workers): stands in for the TLB shootdowns of the fuzzer's OPEN/CLOSE.
    [ValidateRange(0, 16)][int] $IpiWorkers = 0,
    [string] $Exe = '',
    # Verifier-on arm (2026-12-22): install the bundle's driver, enable 16 cables and run Driver Verifier /standard
    # on audioroutervirtual.sys, as the fuzzer arm does, but never open the device. Closes the Verifier-off confound.
    [switch] $Verifier,
    [ValidatePattern('^[A-Za-z0-9.-]+$')][string] $Bundle = 'rc-0.2.9-p12-r10',
    # Driver-free Verifier arm (2026-12-23): no AudioRouter package; Driver Verifier /standard on this loaded
    # inbox driver instead, so Verifier's own working-set trims (IPI load) stay in the comparison.
    [ValidatePattern('^$|^[A-Za-z0-9_]+\.sys$')][string] $VerifyInbox = '',
    [int] $KickMinutes = 3,
    [int] $SilenceMinutes = 30,
    # vCPU count after every restore (Set-VmCpus); 0 keeps the snapshot's. 1 is the NEM test-rig mitigation (2026-12-23).
    [ValidateRange(0, 4)][int] $Cpus = 0
)
$ErrorActionPreference = 'Continue'
# PowerShell 5.1 leaves $PSScriptRoot empty in parameter defaults.
if (-not $Exe) { $Exe = Join-Path $PSScriptRoot '..\..\target\thread-churn\thread-churn.exe' }
$vbox = 'C:\Program Files\Oracle\VirtualBox\VBoxManage.exe'
$vm = 'AR-DriverTest'
$pw = 'C:\VMs\artest-password.txt'
$vboxLog = 'C:\VMs\AR-DriverTest\Logs\VBox.log'
$root = 'C:\VMs\ar-share\vacation-20261220'
$out = Join-Path $root $Name
if (Test-Path -LiteralPath $out) { throw 'Use a new name; evidence must never be overwritten.' }
$others = @(Get-CimInstance Win32_Process | Where-Object {
    $_.ProcessId -ne $PID -and $_.Name -eq 'powershell.exe' -and
    $_.CommandLine -match '(?:d3v|vacation-phase|host-load|thread-churn-control)\.ps1'
})
if ($others.Count) { throw 'Another VM runner exists; inspect it first.' }
if ($Verifier -and $VerifyInbox) { throw 'Use -Verifier (AudioRouter driver) or -VerifyInbox (driver-free), not both.' }
if (-not (Test-Path -LiteralPath $Exe)) { throw "Build $Exe first (tools/vm/thread-churn/build.ps1)." }
New-Item -ItemType Directory -Path $out -Force | Out-Null
$log = Join-Path $out 'host.log'
$guestOut = "\\VBoxSvr\ar-share\vacation-20261220\$Name\guest"
function Log($m) { $line = (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + ' ' + (([string]$m) -replace "`0", '').Trim() + "`r`n"; [IO.File]::AppendAllText($log, $line) }
function VB { (& $vbox @args 2>&1 | ForEach-Object { "$_" } | Out-String) -replace "`0", '' }
# Same rule as d3v.ps1 (2026-12-23 verifier-05 Windows Update restart): unplug the virtual cable
# after every restore and before every start, so no update downloads and reboots the guest mid-arm.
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
function Get-ResetCount { if (Test-Path $vboxLog) { @(Select-String -Path $vboxLog -Pattern "to 'RESETTING'" -ErrorAction SilentlyContinue).Count } else { 0 } }
function Get-VmState { $m = (& $vbox showvminfo $vm --machinereadable 2>$null | Select-String '^VMState='); if ($m) { ([string]$m) -replace '^VMState="?([^"]*)"?$', '$1' } else { 'unknown' } }
# Line number of a "VBoxService ended" entry that no reset followed yet, else $null.
# Keep identical to Get-PendingRestart in d3v.ps1 (d3v.tests.ps1 compares them).
function Get-PendingRestart {
    if (-not (Test-Path $vboxLog)) { return $null }
    $last = @(Select-String -Path $vboxLog -Pattern "main     Ended\.|to 'RESETTING'|Reset initiated by ACPI" -ErrorAction SilentlyContinue | Select-Object -Last 1)
    if ($last.Count -and $last[0].Line -match 'main     Ended\.') { return $last[0].LineNumber }
    return $null
}
# After a planned restart: NEM often leaves the VM shut down and never resets it (every Verifier restart of the
# 2026-12-21/22 phases). Same rule as d3v.ps1 -RestartHangMinutes: reset after $hangMinutes, at most twice.
# churn-control-04 (2026-12-23): an NEM stall delayed the shutdown, the still-running guest answered the echo
# before its reset, and the exe and launch-job copies then failed against the booting guest. So an echo counts
# only after VBox.log shows a reset newer than $resetsBefore (the count taken before shutdown /r).
function Wait-GuestAfterRestart([int] $minutes, [int] $resetsBefore, [int] $hangMinutes = 5) {
    $until = (Get-Date).AddMinutes($minutes); $pendLine = $null; $pendSince = $null; $hangResets = 0
    while ((Get-Date) -lt $until) {
        if ((Get-ResetCount) -gt $resetsBefore -and (Wait-Guest 1)) { return $true }
        if ((Get-ResetCount) -le $resetsBefore) { Start-Sleep 10 }
        $pend = Get-PendingRestart
        if ($pend -and $pend -ne $pendLine) { $pendLine = $pend; $pendSince = Get-Date; Log "guest shut down (VBox.log line $pend); waiting for the VM reset" }
        if ($pendLine -and ((Get-Date) - $pendSince).TotalMinutes -ge $hangMinutes) {
            if ($hangResets -ge 2) { Log 'restart hang after two resets; giving up'; return $false }
            $hangResets++; $t = Get-Date -Format 'HHmm'
            Log "restart hang: shut down $hangMinutes min ago and not reset; reset $hangResets (planned restart, not a bugcheck)"
            & $vbox debugvm $vm stack 2>&1 | Out-File (Join-Path $out "restart-hang-stack-$t.txt")
            $null = VB controlvm $vm reset
            $pendLine = $null; $until = (Get-Date).AddMinutes($minutes)
        }
    }
    $false
}
# Run a PowerShell job elevated through the ArAdmin task; returns its output file's text.
function Invoke-AdminJob([string] $tag, [string] $body, [int] $waitMinutes = 10) {
    $marker = "C:\ar\job-$tag.done"
    $job = "`$ErrorActionPreference = 'Continue'`r`n& {`r`n$body`r`n} *> C:\ar\job-$tag.txt`r`nSet-Content $marker 'ok'`r`n"
    $f = Join-Path $env:TEMP 'admin-job.ps1'
    [IO.File]::WriteAllText($f, $job, (New-Object Text.UTF8Encoding($true)))
    $null = VB guestcontrol $vm copyto --username artest --passwordfile $pw --target-directory 'C:\ar\' $f
    $null = Invoke-Guest @('schtasks', '/run', '/tn', 'ArAdmin')
    $u = (Get-Date).AddMinutes($waitMinutes)
    while ((Get-Date) -lt $u) { Start-Sleep 10; if ((Invoke-Guest @('type', $marker)).Text -match 'ok') { break } }
    $text = (Invoke-Guest @('type', "C:\ar\job-$tag.txt")).Text
    Log "job $tag :`r`n$text"
    $text
}
# Guest-side dump copy: keep identical to Get-DumpCopyText in d3v.ps1 (d3v.tests.ps1 compares them).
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
# -Verifier, setup job (before the restart): copy the bundle, install its driver, turn Verifier on for the next boot.
function Get-VerifierSetupText([string] $Bundle) {
    @'
  if (-not (Test-Path Z:\)) { net use Z: \\VBoxSvr\ar-share }
  robocopy \\VBoxSvr\ar-share\__BUNDLE__ C:\ar\__BUNDLE__ /MIR /NFL /NDL /NP /NJH /XF *.zip round2-state.json round2-ab-rows.jsonl
  'expected driver SHA-256: ' + (Get-FileHash C:\ar\__BUNDLE__\driver\audioroutervirtual.sys).Hash
  $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
  & C:\ar\__BUNDLE__\tools\audiorouter-driver-helper.exe install --package C:\ar\__BUNDLE__\driver --result C:\ar\churn-install.json
  'helper install exit ' + $LASTEXITCODE
  Get-Content C:\ar\churn-install.json -ErrorAction SilentlyContinue
  verifier.exe /standard /driver audioroutervirtual.sys
  'verifier settings for the next boot:'; verifier.exe /querysettings
'@.Replace('__BUNDLE__', $Bundle)
}
# The launch job's output must show the driver Running, 16 cables, and Verifier listing it. Same test as
# run-stage-a's "Driver Verifier active": verifier /querysettings names audioroutervirtual.sys.
function Test-VerifierLive([string] $Text) {
    ($Text -match 'service state: Running') -and ($Text -match '"cableCount"\s*:\s*16\b') -and
    ($Text -match '(?ms)verifier settings:.*audioroutervirtual\.sys.*verifier live counters')
}
# -Verifier, launch job (after the restart): 16 cables, then evidence that Verifier and the expected image are live.
function Get-VerifierLaunchText([string] $Bundle) {
    @'
  $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
  & C:\ar\__BUNDLE__\tools\audiorouter-driver-helper.exe set-cables --count 16 --result C:\ar\churn-cables.json
  'set-cables exit ' + $LASTEXITCODE
  & C:\ar\__BUNDLE__\tools\audiorouter-driver-helper.exe status --result C:\ar\churn-status.json
  Get-Content C:\ar\churn-status.json -ErrorAction SilentlyContinue
  'service state: ' + (Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'").State
  $imagePath = [string](Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'").PathName
  $imagePath = $imagePath -replace '^\\\?\?\\', '' -replace '^\\SystemRoot', $env:SystemRoot
  if ($imagePath -and -not [IO.Path]::IsPathRooted($imagePath)) { $imagePath = Join-Path $env:SystemRoot $imagePath }
  'loaded image: ' + $imagePath
  'loaded image SHA-256: ' + (Get-FileHash -LiteralPath $imagePath -ErrorAction SilentlyContinue).Hash
  'verifier settings:'; verifier.exe /querysettings
  'verifier live counters (evidence only):'; verifier.exe /query
'@.Replace('__BUNDLE__', $Bundle)
}
# -VerifyInbox, setup job: record that no AudioRouter driver is present, then Verifier on the inbox driver.
function Get-InboxVerifierSetupText([string] $Driver) {
    @'
  'audiorouter service: ' + [string](Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'").State
  'audiorouter packages:'; pnputil /enum-drivers | Select-String -Context 0,2 'audiorouter'
  verifier.exe /standard /driver __DRV__
  'verifier settings for the next boot:'; verifier.exe /querysettings
'@.Replace('__DRV__', $Driver)
}
function Get-InboxVerifierLaunchText([string] $Driver) {
    @'
  'audiorouter service: ' + [string](Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'").State
  'inbox driver state: ' + [string](Get-CimInstance Win32_SystemDriver | Where-Object { $_.PathName -match ('\\' + [regex]::Escape('__DRV__') + '$') } | Select-Object -First 1).State
  'verifier settings:'; verifier.exe /querysettings
  'verifier live counters (evidence only):'; verifier.exe /query
'@.Replace('__DRV__', $Driver)
}
# The driver-free launch must show no AudioRouter service, the inbox driver Running and Verifier listing it.
function Test-InboxVerifierLive([string] $Text, [string] $Driver) {
    ($Text -match '(?m)^audiorouter service: *\r?$') -and ($Text -match 'inbox driver state: Running') -and
    ($Text -match ('(?ms)verifier settings:.*' + [regex]::Escape($Driver) + '.*verifier live counters'))
}

Log "start $Name : $Minutes min, $Workers workers, $IpiWorkers IPI workers, Verifier $([bool]$Verifier) (bundle $Bundle), inbox Verifier '$VerifyInbox', exe SHA-256 $((Get-FileHash $Exe).Hash); WSL on, VirtualBox NEM"
$null = VB controlvm $vm poweroff; Start-Sleep 8
Log (VB snapshot $vm restore '04-signed-in')
Log (Disconnect-VmNetwork)
Log (Set-VmCpus $Cpus)
Log (VB startvm $vm --type headless)
Log (Confirm-VmNetworkOff)
if (-not (Test-VmCpus $Cpus)) { Log "vCPU count is not $Cpus after start; refusing the run"; Log (VB controlvm $vm poweroff); exit 1 }
if (-not (Wait-Guest 20)) { Log 'guest never ready'; Log (VB controlvm $vm poweroff); exit 1 }
Start-Sleep 30
$cc = 'HKLM:\SYSTEM\CurrentControlSet\Control\CrashControl'
$verifierSetup = if ($Verifier) { Get-VerifierSetupText $Bundle } elseif ($VerifyInbox) { Get-InboxVerifierSetupText $VerifyInbox } else { '' }
$verifierLaunch = if ($Verifier) { Get-VerifierLaunchText $Bundle } elseif ($VerifyInbox) { Get-InboxVerifierLaunchText $VerifyInbox } else { '' }
$null = Invoke-AdminJob 'setup' (@"
__VERIFIER__
  'driver packages:'; pnputil /enum-drivers | Select-String -Context 0,6 'audiorouter'
  'service:'; sc.exe query audioroutervirtual
  'verifier:'; verifier.exe /querysettings
  'crash control before:'; Get-ItemProperty '$cc' | Format-List CrashDumpEnabled, AlwaysKeepMemoryDump, Overwrite, AutoReboot, DumpFile
  'page file:'; Get-CimInstance Win32_PageFileUsage | Format-List Name, AllocatedBaseSize
  Set-ItemProperty '$cc' CrashDumpEnabled 2 -Type DWord
  Set-ItemProperty '$cc' AlwaysKeepMemoryDump 1 -Type DWord
  Set-ItemProperty '$cc' Overwrite 1 -Type DWord
  Set-ItemProperty '$cc' AutoReboot 1 -Type DWord
  # Same capture as d3v.ps1 -KernelDump: dedicated dump file (created at the next boot) and a Ctrl+Scroll forced dump.
  'disk free GB: ' + [int]((Get-PSDrive C).Free / 1GB)
  Set-ItemProperty '$cc' DedicatedDumpFile 'C:\ar-dedicated-dump.sys' -Type String
  Set-ItemProperty '$cc' DumpFileSize 4096 -Type DWord
  if (-not (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\i8042prt\Parameters')) { New-Item 'HKLM:\SYSTEM\CurrentControlSet\Services\i8042prt\Parameters' | Out-Null }
  Set-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\i8042prt\Parameters' CrashOnCtrlScroll 1 -Type DWord
  Remove-Item C:\Windows\Minidump\*.dmp, C:\Windows\MEMORY.DMP -ErrorAction SilentlyContinue
  'crash control after:'; Get-ItemProperty '$cc' | Format-List CrashDumpEnabled, AlwaysKeepMemoryDump, DedicatedDumpFile, DumpFileSize, DumpFile
  powercfg /change standby-timeout-ac 0
"@).Replace('__VERIFIER__', $verifierSetup) 20
$resetsBeforeRestart = Get-ResetCount
$null = Invoke-Guest @('shutdown', '/r', '/t', '5')
Start-Sleep 90
if (-not (Wait-GuestAfterRestart 20 $resetsBeforeRestart)) { Log 'guest never ready after the dump-setting restart'; Log (VB controlvm $vm poweroff); exit 1 }
Start-Sleep 30
# Verify the copy (churn-control-04: a copy into a booting guest failed silently).
for ($i = 1; $i -le 3; $i++) {
    $null = VB guestcontrol $vm copyto --username artest --passwordfile $pw --target-directory 'C:\ar\' $Exe
    if ((Invoke-Guest @('if', 'exist', 'C:\ar\thread-churn.exe', 'echo', 'exe-present')).Text -match 'exe-present') { break }
    Log "thread-churn.exe copy $i did not arrive; retrying"; Start-Sleep 20
}
$seconds = $Minutes * 60
$launch = Invoke-AdminJob 'launch' (@"
__VERIFIER__
  'kernel dump: ' + (Get-ItemProperty '$cc').CrashDumpEnabled
  'driver loaded: ' + [bool](Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'" | Where-Object State -eq 'Running')
  'audiorouter handles: none opened by this tool'
  'logical processors: ' + (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors
  Remove-Item C:\ar\churn.log -ErrorAction SilentlyContinue
  `$p = Start-Process C:\ar\thread-churn.exe -ArgumentList '--seconds $seconds --workers $Workers --ipi-workers $IpiWorkers --log C:\ar\churn.log' -PassThru -WindowStyle Hidden
  'churn pid ' + `$p.Id
"@).Replace('__VERIFIER__', $verifierLaunch) 15
$churnPid = if ($launch -match 'churn pid (\d+)') { $Matches[1] } else { '' }
if (-not $churnPid) { Log 'churn did not start'; Log (VB controlvm $vm poweroff); exit 1 }
if ($Cpus -gt 0 -and $launch -notmatch "logical processors: $Cpus\b") {
    Log "the guest does not report $Cpus logical processor(s); stopping the churn"
    $null = Invoke-Guest @('taskkill', '/f', '/pid', $churnPid)
    Log (VB controlvm $vm poweroff); exit 1
}
if ($VerifyInbox -and -not (Test-InboxVerifierLive $launch $VerifyInbox)) {
    Log "driver-free arm refused: an AudioRouter service exists, or $VerifyInbox is not Running and verified; stopping the churn"
    $null = Invoke-Guest @('taskkill', '/f', '/pid', $churnPid)
    Log (VB controlvm $vm poweroff); exit 1
}
if ($Verifier -and -not (Test-VerifierLive $launch)) {
    Log 'Verifier arm refused: audioroutervirtual.sys is not verified and Running with 16 cables; stopping the churn'
    $null = Invoke-Guest @('taskkill', '/f', '/pid', $churnPid)
    Log (VB controlvm $vm poweroff); exit 1
}
$started = Get-Date
$resets0 = Get-ResetCount
$deadline = $started.AddMinutes($Minutes + 5)
$outcome = 'deadline'; $silentSince = $null; $kicks = 0; $lastKick = $null; $n = 0
while ((Get-Date) -lt $deadline) {
    Start-Sleep 60; $n++
    $state = Get-VmState
    if ($state -eq 'paused') { $null = VB controlvm $vm resume; $state = Get-VmState }
    if ($state -ne 'running') { $outcome = "vm-$state"; Log "VM state '$state'"; break }
    if ((Get-ResetCount) -gt $resets0) { $outcome = 'guest-reset'; Log "guest-initiated reset after $([int]((Get-Date) - $started).TotalMinutes) min: probable bugcheck"; break }
    $g = Invoke-Guest @('tasklist', '/fi', "PID eq $churnPid", '/nh') 30000
    if ($g.Code -eq 0) {
        $silentSince = $null; $lastKick = $null
        if ($g.Text -notmatch 'thread-churn') { $outcome = 'churn-exited'; Log "churn process gone: $($g.Text.Trim())"; break }
        if ($n % 15 -eq 0) { Log ('alive: ' + (Invoke-Guest @('powershell', '-NoProfile', '-Command', 'Get-Content C:\ar\churn.log -Tail 1')).Text.Trim()) }
        # Does the idle verified driver run at all? Flat Raise IRQLs / Acquire Spin Locks counters say it does not.
        if (($Verifier -or $VerifyInbox) -and $n % 20 -eq 0) { $null = Invoke-AdminJob "vq$n" "  verifier.exe /query | Select-String 'Raise IRQLs|Acquire Spin Locks|Synchronize Executions|Trims|Pool Allocations Attempted|Current Pool Allocations'" 3 }
        continue
    }
    if (-not $silentSince) { $silentSince = Get-Date }
    $silent = ((Get-Date) - $silentSince).TotalMinutes
    if ($silent -ge $KickMinutes -and (-not $lastKick -or ((Get-Date) - $lastKick).TotalMinutes -ge $KickMinutes)) {
        $kicks++; $lastKick = Get-Date
        Log "kick $kicks after $([int]$silent) silent min (NEM bug #1003): pause and resume"
        $null = VB controlvm $vm pause; Start-Sleep 2; $null = VB controlvm $vm resume
    }
    if ($silent -ge $SilenceMinutes) {
        $outcome = 'silent'
        Log "no answer for $([int]$silent) min; keeping evidence"
        # No dumpvmcore: host Defender removes the core (churn-control-03). Force a Windows dump instead.
        if (Invoke-WedgeDump 'silent') { $outcome = 'wedge-dumped' }
        break
    }
}
$elapsed = [int]((Get-Date) - $started).TotalMinutes
Log "outcome $outcome after $elapsed min; $kicks kick(s)"
if ($outcome -in @('guest-reset', 'wedge-dumped')) {
    Start-Sleep 60
    if (-not (Wait-Guest 30)) { Log 'guest never came back after the reset' }
}
if ($outcome -in @('guest-reset', 'wedge-dumped', 'deadline', 'churn-exited')) {
    $harvest = @"
  New-Item -ItemType Directory -Force '$guestOut' | Out-Null
  Copy-Item C:\ar\churn.log '$guestOut' -ErrorAction SilentlyContinue
__DUMPCOPY__
  Get-ChildItem '$guestOut' | Format-Table Name, Length
"@
    $null = Invoke-AdminJob 'harvest' $harvest.Replace('__DUMPCOPY__', (Get-DumpCopyText $guestOut)) 40
}
Log (VB controlvm $vm poweroff)
Start-Sleep 5
Copy-Item $vboxLog (Join-Path $out 'VBox.log') -ErrorAction SilentlyContinue
Get-ChildItem $out -Recurse -File | Where-Object Name -ne 'sha256.txt' | Get-FileHash | ForEach-Object { "$($_.Hash)  $($_.Path)" } | Set-Content (Join-Path $out 'sha256.txt')
Log "runner done: $outcome"
