# Regression for the watcher's stall rule (d3v.ps1). No VM used.
# 2026-12-04: a VM-wide NEM stall (timer lag 72 s at its start, about 32 min at
# the reset) made the watcher reset the VM at 30 minutes of silence, which
# ended a 309-minute pool. With -StallMinutes the watcher must ride through
# such a stall and still reset a guest that hangs with a small timer lag.
$ErrorActionPreference = 'Stop'
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot 'd3v.ps1'), [ref]$null, [ref]$null)
$failures = 0
function Check([string] $Name, [bool] $Passed) {
    if ($Passed) { Write-Host "PASS $Name" } else { Write-Host "FAIL $Name"; $script:failures++ }
}
foreach ($name in 'Resolve-StopAt', 'Get-CatchUp', 'Get-SilenceAction', 'Test-KickDue') {
    $fn = $ast.Find({ param($n)
        $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name
    }, $true)
    . ([scriptblock]::Create($fn.Extent.Text))
}

$start = [datetime]'2026-12-20T11:00:00'
$deadline = [datetime]'2026-12-21T14:00:00'
Check 'absolute deadline permits a full day plus teardown' ((Resolve-StopAt $start '14:30' $deadline) -eq $deadline)
Check 'clock deadline stays on the same day when ahead' ((Resolve-StopAt $start '14:30' ([datetime]::MinValue)) -eq [datetime]'2026-12-20T14:30:00')
Check 'clock deadline rolls forward when already passed' ((Resolve-StopAt $start '10:30' ([datetime]::MinValue)) -eq [datetime]'2026-12-21T10:30:00')
Check 'clock deadline rolls forward at the exact start' ((Resolve-StopAt $start '11:00' ([datetime]::MinValue)) -eq [datetime]'2026-12-21T11:00:00')
$rejected = $false
try { Resolve-StopAt $start '14:30' $start | Out-Null } catch { $rejected = $true }
Check 'expired absolute deadline is refused' $rejected

# The two catch-up entries of the 2026-12-03/04 night, VBox.log lines 2113 and 2140.
$vboxLog = Join-Path ([IO.Path]::GetTempPath()) "d3v-test-$PID.log"
Set-Content -LiteralPath $vboxLog -Encoding ascii -Value @(
    '00:00:01.000000 VMSetError: something unrelated',
    '05:18:12.040298 TM: Giving up catch-up attempt at a 72 190 719 957 ns lag; new total: 72 190 719 957 ns',
    '05:20:00.000000 VUSB: unrelated',
    '05:50:29.314362 TM: Giving up catch-up attempt at a 1 937 168 560 554 ns lag; new total: 2 009 359 280 511 ns'
)
try {
    $all = Get-CatchUp
    Check 'counts both catch-up entries' ($all.Count -eq 2)
    Check 'reads the largest lag with digit groups' ([int]$all.MaxLagSeconds -eq 1937)
    Check 'reads only entries after the last alive point' ([int](Get-CatchUp 1).MaxLagSeconds -eq 1937)
    Check 'no new entries means no lag' ((Get-CatchUp 2).MaxLagSeconds -eq 0)
    # At 30 minutes of silence only the first entry existed (the second came with the reset).
    Set-Content -LiteralPath $vboxLog -Encoding ascii -Value '05:18:12.040298 TM: Giving up catch-up attempt at a 72 190 719 957 ns lag; new total: 72 190 719 957 ns'
    Check 'the entry at the stall''s start reads as 72 s' ([int](Get-CatchUp).MaxLagSeconds -eq 72)
} finally { Remove-Item -LiteralPath $vboxLog -ErrorAction SilentlyContinue }
$vboxLog = Join-Path ([IO.Path]::GetTempPath()) "d3v-missing-$PID.log"
Check 'a missing log has no entries' ((Get-CatchUp).Count -eq 0)

# Old rule (no -StallMinutes): reset at the silence limit whatever the lag.
$SilenceMinutes = 30; $StallMinutes = 0; $StallLagSeconds = 60
Check 'old rule waits before the limit' ((Get-SilenceAction 29 1937) -eq 'wait')
Check 'old rule resets at the limit even in a stall' ((Get-SilenceAction 30 1937) -eq 'reset')

# Ride-through rule: the night's stall (72 s logged at its start) is ridden through.
$StallMinutes = 120
Check 'rides through the night''s stall at 30 min' ((Get-SilenceAction 30 72) -eq 'ride')
Check 'still rides at 119 min' ((Get-SilenceAction 119 1937) -eq 'ride')
Check 'resets once the stall limit is reached' ((Get-SilenceAction 120 1937) -eq 'reset')
Check 'resets a guest hang (lag of seconds)' ((Get-SilenceAction 30 5) -eq 'reset')
Check 'resets with no catch-up entry at all' ((Get-SilenceAction 30 0) -eq 'reset')
Check 'a stall limit below the silence limit keeps the old rule' (& { $StallMinutes = 20; (Get-SilenceAction 30 1937) -eq 'reset' })

# Kicks (VirtualBox bug #1003): pause and resume after -KickMinutes of silence,
# then again every -KickMinutes while the guest stays silent.
$KickMinutes = 0
Check 'no kick when kicking is off' (-not (Test-KickDue 45 0))
$KickMinutes = 3
Check 'no kick before the kick time' (-not (Test-KickDue 2 0))
Check 'first kick at the kick time' (Test-KickDue 3 0)
Check 'no second kick right after the first' (-not (Test-KickDue 5 3))
Check 'second kick one kick time later' (Test-KickDue 6 3)
Check 'kicks continue past the silence limit' (Test-KickDue 33 30)

# A kick's resume must leave the VM running: a VM left paused reads as a
# stopped VM and ends the run (2026-12-04, found before the first kick run).
$fn = $ast.Find({ param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Resume-Vm'
}, $true)
. ([scriptblock]::Create($fn.Extent.Text))
$ResumeRetrySeconds = 0; $vm = 'test'
$script:logged = @()
function Log($m) { $script:logged += $m }
function VB { $script:calls += , ($args -join ' ') }
$script:states = @('running'); $script:calls = @()
function Get-VmState { $s = $script:states[0]; if ($script:states.Count -gt 1) { $script:states = $script:states[1..($script:states.Count - 1)] }; $s }
Check 'resume that takes returns try 1' ((Resume-Vm) -eq 1 -and $script:calls.Count -eq 1 -and $script:calls[0] -eq 'controlvm test resume')
$script:states = @('paused', 'paused', 'running'); $script:calls = @()
Check 'resume is retried until the VM runs' ((Resume-Vm) -eq 3 -and $script:calls.Count -eq 3)
$script:states = @('paused'); $script:calls = @()
Check 'a VM that never resumes is reported, after a bounded number of tries' ((Resume-Vm 4) -eq -1 -and $script:calls.Count -eq 4)

# -KernelDump (verifier-02, 2026-12-22): the launch job must turn on kernel dumps before
# the run's first restart, and a run without the switch must keep the snapshot's setting.
$fn = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-KernelDumpSetup' }, $true)
. ([scriptblock]::Create($fn.Extent.Text))
$setup = Get-KernelDumpSetup
Check 'kernel dump setup selects a kernel memory dump' ($setup -match "CrashDumpEnabled 2 -Type DWord" -and $setup -match 'AlwaysKeepMemoryDump 1')
Check 'kernel dump setup clears old dumps so the harvest is this run only' ($setup -match 'Remove-Item C:\\Windows\\Minidump')
Check 'kernel dump setup writes to a dedicated dump file, not the small page file' ($setup -match "DedicatedDumpFile 'C:\\ar-dedicated-dump\.sys' -Type String" -and $setup -match 'DumpFileSize 4096 -Type DWord')
Check 'kernel dump setup allows a host-forced Ctrl+Scroll dump of a hang (injectnmi is unsupported under NEM)' ($setup -match 'i8042prt\\Parameters'' CrashOnCtrlScroll 1 -Type DWord')
Check 'kernel dump setup never recreates the i8042prt key over its values' ($setup -notmatch 'New-Item -Force' -and $setup -match "if \(-not \(Test-Path 'HKLM:\\SYSTEM\\CurrentControlSet\\Services\\i8042prt\\Parameters'\)\)")
$jobText = $ast.Extent.Text
Check 'launch job has the dump placeholder before run-stage-a starts' ($jobText.IndexOf('__DUMP__') -gt 0 -and $jobText.IndexOf('__DUMP__') -lt $jobText.IndexOf('run-stage-a.ps1 __ARGS__'))
Check 'the placeholder is always replaced' ($jobText.Contains('.Replace(''__DUMP__'', $dumpSetup)'))
$parsed = $null; $errs = $null
[void][Management.Automation.Language.Parser]::ParseInput("& {`n$setup`n}", [ref]$null, [ref]$errs)
Check 'kernel dump setup is valid PowerShell' ($errs.Count -eq 0)

# Dump harvest (2026-12-22): both runners copy the same files, including the dedicated dump file
# when Windows left no MEMORY.DMP after a bugcheck.
$copyFn = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-DumpCopyText' }, $true)
. ([scriptblock]::Create($copyFn.Extent.Text))
$copy = Get-DumpCopyText '\\VBoxSvr\ar-share\results-x\guest-dumps'
Check 'dump copy fills every destination' ($copy -notmatch '__DEST__' -and $copy -match [regex]::Escape("Copy-Item C:\Windows\MEMORY.DMP '\\VBoxSvr\ar-share\results-x\guest-dumps'"))
Check 'dump copy falls back to the dedicated file only without MEMORY.DMP after a bugcheck' ($copy -match "if \(-not \(Test-Path C:\\Windows\\MEMORY\.DMP\) -and \`$bugchecks\.Count -and \(Test-Path C:\\ar-dedicated-dump\.sys\)\)")
$errs = $null
[void][Management.Automation.Language.Parser]::ParseInput("& {`n$copy`n}", [ref]$null, [ref]$errs)
Check 'dump copy is valid PowerShell' ($errs.Count -eq 0)
$saveFn = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Save-GuestDumps' }, $true)
Check 'Save-GuestDumps replaces its dump-copy placeholder' ($saveFn.Extent.Text.Contains(".Replace('__DUMPCOPY__', (Get-DumpCopyText `$guestOut))"))
$churnAst = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'thread-churn-control.ps1'), [ref]$null, [ref]$null)
$churnCopy = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-DumpCopyText' }, $true)
Check 'thread-churn-control.ps1 copies dumps with the identical text' ($churnCopy -and $churnCopy.Body.Extent.Text -eq $copyFn.Body.Extent.Text)
Check 'thread-churn-control.ps1 harvest uses it' ($churnAst.Extent.Text.Contains("`$harvest.Replace('__DUMPCOPY__', (Get-DumpCopyText `$guestOut))"))

# Verifier-on churn arm (2026-12-22): same Verifier scope as the fuzzer arm, driver installed, never opened.
foreach ($name in 'Get-VerifierSetupText', 'Get-VerifierLaunchText', 'Test-VerifierLive') {
    $fn = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
    Check "thread-churn-control.ps1 defines $name" ([bool]$fn)
    if ($fn) { . ([scriptblock]::Create($fn.Extent.Text)) }
}
$vSetup = Get-VerifierSetupText 'rc-0.2.9-p12-r10'
$vLaunch = Get-VerifierLaunchText 'rc-0.2.9-p12-r10'
Check 'Verifier arm uses the fuzzer arm''s scope' ($vSetup.Contains('verifier.exe /standard /driver audioroutervirtual.sys'))
Check 'Verifier arm installs the bundle''s own package' ($vSetup.Contains('audiorouter-driver-helper.exe install --package C:\ar\rc-0.2.9-p12-r10\driver'))
Check 'Verifier arm enables 16 cables after the restart' ($vLaunch.Contains('set-cables --count 16'))
foreach ($t in @($vSetup, $vLaunch)) {
    $errs = $null
    [void][Management.Automation.Language.Parser]::ParseInput("& {`n$t`n}", [ref]$null, [ref]$errs)
    Check 'Verifier arm job text is valid PowerShell' ($errs.Count -eq 0)
}
$churnText = $churnAst.Extent.Text
$setupAt = $churnText.IndexOf(").Replace('__VERIFIER__', `$verifierSetup)")
$restartAt = $churnText.IndexOf("Invoke-Guest @('shutdown', '/r', '/t', '5')")
Check 'Verifier is turned on before the restart that activates it' ($setupAt -gt 0 -and $restartAt -gt $setupAt)
Check 'the launch job carries the Verifier evidence' ($churnText.Contains(").Replace('__VERIFIER__', `$verifierLaunch)"))
$d3vPend = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-PendingRestart' }, $true)
$churnPend = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-PendingRestart' }, $true)
Check 'churn control detects a restart hang exactly as d3v.ps1 does' ($churnPend -and $d3vPend -and $churnPend.Body.Extent.Text -eq $d3vPend.Body.Extent.Text)
Check 'the post-restart wait resets a restart hang' ($churnText.Contains("Wait-GuestAfterRestart 20 `$resetsBeforeRestart)) { Log 'guest never ready after the dump-setting restart'"))
Check 'the reset count is taken just before shutdown /r' ($churnText.Contains("`$resetsBeforeRestart = Get-ResetCount`n`$null = Invoke-Guest @('shutdown', '/r', '/t', '5')"))
Check 'the exe copy is verified and retried' ($churnText.Contains("'exe-present')).Text -match 'exe-present') { break }"))
$hangFn = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Wait-GuestAfterRestart' }, $true)
# churn-control-04: an echo before the VM reset must not count as the guest being back.
. ([scriptblock]::Create($hangFn.Extent.Text))
function Get-PendingRestart { $null }
function Start-Sleep { }
function Get-ResetCount { $script:resetPolls++; if ($script:resetPolls -gt 3) { 6 } else { 5 } }
function Wait-Guest { $script:echoAt += $script:resetPolls; $true }
$script:resetPolls = 0; $script:echoAt = @()
$back = Wait-GuestAfterRestart 1 5
Check 'an echo before the reset is not accepted' ($back -and $script:echoAt.Count -eq 1 -and $script:echoAt[0] -gt 3)
Remove-Item Function:\Start-Sleep, Function:\Get-ResetCount, Function:\Wait-Guest, Function:\Get-PendingRestart
Check 'the restart-hang rule resets through VBoxManage and caps resets' ($hangFn -and $hangFn.Extent.Text.Contains('controlvm $vm reset') -and $hangFn.Extent.Text.Contains('$hangResets -ge 2'))
$resetsAt = $churnText.IndexOf('$resets0 = Get-ResetCount')
Check 'bugcheck reset count is taken after the setup restart and launch' ($resetsAt -gt $churnText.IndexOf("Invoke-AdminJob 'launch'"))
$live = "service state: Running`r`n{ `"cableCount`": 16 }`r`nverifier settings:`r`n  Verified drivers:`r`n  audioroutervirtual.sys`r`nverifier live counters (evidence only):`r`n"
Check 'live Verifier evidence is accepted' (Test-VerifierLive $live)
Check 'Verifier not listed is refused' (-not (Test-VerifierLive ($live -replace '  audioroutervirtual\.sys', '  None')))
Check 'a driver named only in the live counters is refused' (-not (Test-VerifierLive ($live.Replace('  audioroutervirtual.sys', '  None') + 'Name: audioroutervirtual.sys')))
Check 'driver not running is refused' (-not (Test-VerifierLive ($live -replace 'Running', 'Stopped')))
Check 'two cables are refused' (-not (Test-VerifierLive ($live -replace '16', '2')))
Check 'a driver named only before the verifier list is refused' (-not (Test-VerifierLive "service state: Running`r`n{ `"cableCount`": 16 } audioroutervirtual.sys`r`nverifier settings:`r`n  None`r`nverifier live counters (evidence only):"))

# 2026-12-23 verifier-05: Windows Update installed KB5143579 and restarted the guest mid-fuzz.
# Both runners unplug the virtual cable after every restore and before every start.
$d3vText = $ast.Extent.Text
foreach ($pair in @(@('d3v.ps1', $d3vText, $ast), @('thread-churn-control.ps1', $churnText, $churnAst))) {
    $label, $text, $tree = $pair
    $net = $tree.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Disconnect-VmNetwork' }, $true)
    $linkFn = $tree.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-VmLink' }, $true)
    Check "$label unplugs the network with modifyvm (the VM is off)" ($net -and $net.Extent.Text.Contains('modifyvm $vm --cableconnected1 off') -and $linkFn -and $linkFn.Extent.Text.Contains("'^cableconnected1='"))
    $restores = [regex]::Matches($text, "snapshot \`$vm restore")
    $starts = [regex]::Matches($text, 'startvm \$vm')
    $ordered = $restores.Count -gt 0 -and $starts.Count -eq $restores.Count
    for ($i = 0; $ordered -and $i -lt $starts.Count; $i++) {
        $unplug = $text.IndexOf('Log (Disconnect-VmNetwork)', $restores[$i].Index)
        $ordered = $unplug -gt $restores[$i].Index -and $unplug -lt $starts[$i].Index
    }
    Check "$label unplugs after every restore and before every start" $ordered
    $guarded = $starts.Count -gt 0
    for ($i = 0; $guarded -and $i -lt $starts.Count; $i++) {
        $confirm = $text.IndexOf('Log (Confirm-VmNetworkOff)', $starts[$i].Index)
        $next = if ($i + 1 -lt $restores.Count) { $restores[$i + 1].Index } else { $text.Length }
        $guarded = $confirm -gt $starts[$i].Index -and $confirm -lt $next
    }
    Check "$label checks the link after every start" $guarded
}
foreach ($name in 'Get-VmLink', 'Disconnect-VmNetwork', 'Confirm-VmNetworkOff') {
    $a = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
    $b = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
    Check "$name is identical in both runners" ($a -and $b -and $a.Body.Extent.Text -eq $b.Body.Extent.Text)
    . ([scriptblock]::Create($a.Extent.Text))
}
# Stub VBoxManage: $script:link is the VM's setting; modifyvm fails (session lock) $script:lockedTries times.
$vm = 'test'; $vbox = { param() $a = @($args); $script:calls += ($a -join ' ')
    if ($a[0] -eq 'showvminfo') { "cableconnected1=`"$script:link`"" }
    elseif ($a[0] -eq 'modifyvm') { if ($script:lockedTries -gt 0) { $script:lockedTries--; 'error: locked' } else { $script:link = 'off' } }
    elseif ($a[0] -eq 'controlvm') { $script:link = 'off' } }
function VB { (& $vbox @args) -join ' ' }
function Start-Sleep { }
$script:calls = @(); $script:link = 'on'; $script:lockedTries = 0
Check 'an unlocked VM is unplugged on the first try' ((Disconnect-VmNetwork) -match 'cableconnected1="off"' -and @($script:calls -match '^modifyvm').Count -eq 1)
$script:calls = @(); $script:link = 'on'; $script:lockedTries = 2
Check 'a briefly locked VM is unplugged on a retry' ((Disconnect-VmNetwork) -match 'cableconnected1="off"' -and @($script:calls -match '^modifyvm').Count -eq 3)
$script:calls = @(); $script:link = 'on'; $script:lockedTries = 9
$null = Disconnect-VmNetwork
Check 'modifyvm retries are bounded' (@($script:calls -match '^modifyvm').Count -eq 3 -and $script:link -eq 'on')
Check 'a link still on after start is unplugged live' ((Confirm-VmNetworkOff) -match 'setlinkstate1 off' -and $script:link -eq 'off' -and @($script:calls -match '^controlvm test setlinkstate1 off').Count -eq 1)
$script:calls = @()
Check 'a link already off is left alone' ((Confirm-VmNetworkOff) -eq 'network link after start: off' -and @($script:calls -match '^controlvm').Count -eq 0)
Remove-Item Function:\Start-Sleep
$copyText = $copyFn.Body.Extent.Text
Check 'the harvest labels planned restarts (event 1074), newest first' ($copyText.Contains('EventID=1074)]]" /f:text /rd:true') -and $copyText.Contains('restart-events.txt'))
Check 'the bugcheck event list is newest first' ($copyText.Contains('EventID=1005)]]" /f:text /rd:true /c:20'))


# 2026-12-23 churn-control-03: the guest wedged with no bugcheck, and host Defender deleted the dumpvmcore
# file. A wedge now gets register snapshots and a host-forced Windows kernel dump (Ctrl+Scroll x2).
$wedgeA = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Invoke-WedgeDump' }, $true)
$wedgeB = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Invoke-WedgeDump' }, $true)
Check 'Invoke-WedgeDump is identical in both runners' ($wedgeA -and $wedgeB -and $wedgeA.Body.Extent.Text -eq $wedgeB.Body.Extent.Text)
Check 'neither runner writes a dumpvmcore file (Defender removes it)' (-not $d3vText.Contains('debugvm $vm dumpvmcore') -and -not $churnText.Contains('debugvm $vm dumpvmcore'))
$silentAt = $churnText.IndexOf("`$outcome = 'silent'")
Check 'the churn runner forces a dump on silence' ($silentAt -gt 0 -and $churnText.IndexOf("Invoke-WedgeDump 'silent'", $silentAt) -gt $silentAt)
Check 'the churn runner harvests after a forced dump' ($churnText.Contains("if (`$outcome -in @('guest-reset', 'wedge-dumped', 'deadline', 'churn-exited'))") -and $churnText.Contains("if (`$outcome -in @('guest-reset', 'wedge-dumped')) {"))
$resetAt = $d3vText.IndexOf("if (`$action -eq 'reset') {")
$forceAt = $d3vText.IndexOf("if (`$KernelDump -and (Invoke-WedgeDump", $resetAt)
Check 'd3v forces a dump before a silence reset, only with -KernelDump' ($resetAt -gt 0 -and $forceAt -gt $resetAt -and $d3vText.IndexOf('else { Reset-Vm "no sign of life', $forceAt) -gt $forceAt)
Check 'the churn runner samples the idle driver''s Verifier counters' ($churnText.Contains("if ((`$Verifier -or `$VerifyInbox) -and `$n % 20 -eq 0) { `$null = Invoke-AdminJob `"vq`$n`"") -and $churnText.Contains("'Raise IRQLs|Acquire Spin Locks"))
. ([scriptblock]::Create($wedgeA.Extent.Text))
$out = Join-Path ([IO.Path]::GetTempPath()) ('wedge-test-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $out | Out-Null
$vboxLog = Join-Path $out 'VBox.log'; Set-Content $vboxLog "00:00:01 Changing the VM state from 'RUNNING' to 'RESETTING'"
$script:logged = @()
function Log($m) { $script:logged += $m }
function Start-Sleep { }
# Stub VBoxManage: the keys make the guest reset itself when $script:resetOnKeys is set.
$vbox = { param() $a = @($args); $script:calls += ($a -join ' ')
    if ($a -contains 'keyboardputscancode' -and $script:resetOnKeys) { Add-Content $vboxLog "00:09:00 Changing the VM state from 'RUNNING' to 'RESETTING'" }
    if ($a -contains 'cpumguest') { 'rip=fffff80181a3d540' } }
$script:calls = @(); $script:resetOnKeys = $true
$landed = Invoke-WedgeDump 't1' 1
Check 'a forced dump that resets the guest is reported' ($landed -eq $true)
Check 'the forced dump sends right-Ctrl + Scroll Lock twice' (@($script:calls -eq 'controlvm test keyboardputscancode e0 1d 46 c6 46 c6 e0 9d').Count -eq 1)
Check 'three register snapshots and a stack precede the keys' (@(Get-ChildItem $out -Filter 'wedge-t1-cpumguest-*.txt').Count -eq 3 -and (Test-Path (Join-Path $out 'wedge-t1-stack.txt')) -and [array]::IndexOf($script:calls, 'debugvm test stack') -lt [array]::IndexOf($script:calls, 'controlvm test keyboardputscancode e0 1d 46 c6 46 c6 e0 9d'))
Check 'the deliberate crash is written down' ((Get-Content (Join-Path $out 'DELIBERATE-CRASH.txt') -Raw) -match 'DELIBERATE forced dump of a wedged guest \(t1\)')
Check 'an older reset in VBox.log does not count' (-not (Invoke-WedgeDump 't2' 0))
$script:resetOnKeys = $false
Check 'no reset after the keys is reported as not landed' (-not (Invoke-WedgeDump 't3' 0) -and ($script:logged -match 'did not land').Count -ge 1)
Remove-Item Function:\Start-Sleep
Remove-Item -Recurse -Force -LiteralPath $out

# 2026-12-23 test-rig mitigation: -Cpus sets the vCPU count after every restore, before every start.
$cpusA = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Set-VmCpus' }, $true)
$cpusB = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Set-VmCpus' }, $true)
Check 'Set-VmCpus is identical in both runners' ($cpusA -and $cpusB -and $cpusA.Body.Extent.Text -eq $cpusB.Body.Extent.Text)
foreach ($pair in @(@('d3v.ps1', $d3vText), @('thread-churn-control.ps1', $churnText))) {
    $label, $text = $pair
    $restores = [regex]::Matches($text, "snapshot \`$vm restore")
    $starts = [regex]::Matches($text, 'startvm \$vm')
    $ordered = $restores.Count -gt 0 -and $starts.Count -eq $restores.Count
    for ($i = 0; $ordered -and $i -lt $starts.Count; $i++) {
        $set = $text.IndexOf('Log (Set-VmCpus $Cpus)', $restores[$i].Index)
        $ordered = $set -gt $restores[$i].Index -and $set -lt $starts[$i].Index
    }
    Check "$label sets the vCPU count after every restore and before every start" $ordered
    Check "$label accepts -Cpus 0 to 4, default 0" ($text.Contains('[ValidateRange(0, 4)][int] $Cpus = 0'))
}
. ([scriptblock]::Create($cpusA.Extent.Text))
$vbox = { param() $a = @($args); $script:calls += ($a -join ' ')
    if ($a[0] -eq 'showvminfo') { "cpus=$script:cpus" } elseif ($a[0] -eq 'modifyvm') { $script:cpus = [int]$a[-1] } }
$script:calls = @(); $script:cpus = 4
Check '-Cpus 1 sets one vCPU and logs it' ((Set-VmCpus 1) -match 'vCPUs requested 1 : cpus=1' -and @($script:calls -eq 'modifyvm test --cpus 1').Count -eq 1)
$script:calls = @(); $script:cpus = 4
Check '-Cpus 0 keeps the snapshot count' ((Set-VmCpus 0) -match 'snapshot count cpus=4' -and @($script:calls -match '^modifyvm').Count -eq 0)
# Fail closed: a refused modifyvm must not let a "1 vCPU" run start at 4.
$testA = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Test-VmCpus' }, $true)
$testB = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Test-VmCpus' }, $true)
Check 'Test-VmCpus is identical in both runners' ($testA -and $testB -and $testA.Body.Extent.Text -eq $testB.Body.Extent.Text)
. ([scriptblock]::Create($testA.Extent.Text))
$script:cpus = 4
Check 'a VM still at 4 vCPUs fails a 1-vCPU request' (-not (Test-VmCpus 1))
Check '-Cpus 0 always passes' (Test-VmCpus 0)
$script:cpus = 1
Check 'a VM at 1 vCPU passes a 1-vCPU request' (Test-VmCpus 1)
$guard = 'if (-not (Test-VmCpus $Cpus)) { Log "vCPU count is not $Cpus after start; refusing the run"; Log (VB controlvm $vm poweroff); exit 1 }'
foreach ($pair in @(@('d3v.ps1', $d3vText), @('thread-churn-control.ps1', $churnText))) {
    $label, $text = $pair
    $starts = [regex]::Matches($text, 'Log \(Confirm-VmNetworkOff\)')
    $ok = $starts.Count -gt 0
    foreach ($s in $starts) { $g = $text.IndexOf($guard, $s.Index); $ok = $ok -and $g -gt $s.Index -and $g -lt $s.Index + 120 }
    Check "$label refuses a wrong vCPU count right after every start" $ok
}
Check 'the churn launch refuses a guest with the wrong processor count' ($churnText.Contains("'logical processors: ' + (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors") -and $churnText.Contains('if ($Cpus -gt 0 -and $launch -notmatch "logical processors: $Cpus\b") {'))
Check 'd3v refuses a guest with the wrong processor count' ($d3vText.Contains('"logical processors: $((Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors)"') -and $d3vText.Contains('if ($Cpus -gt 0 -and $launchText -notmatch "logical processors: $Cpus\b") {'))
$phaseText = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'vacation-phase.ps1'))
Check 'vacation-phase passes -Cpus to d3v and records it' ($phaseText.Contains('-KernelDump:$KernelDump -Cpus $Cpus') -and $phaseText.Contains('cpus = $Cpus;') -and $phaseText.Contains('[ValidateRange(0, 4)][int] $Cpus = 0'))
$errs = $null; [void][Management.Automation.Language.Parser]::ParseInput($phaseText, [ref]$null, [ref]$errs)
Check 'vacation-phase.ps1 parses' ($errs.Count -eq 0)

# 2026-12-23 driver-free Verifier arm (-VerifyInbox): no AudioRouter package, Verifier on an inbox driver.
foreach ($name in 'Get-InboxVerifierSetupText', 'Get-InboxVerifierLaunchText', 'Test-InboxVerifierLive') {
    $fn = $churnAst.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
    Check "thread-churn-control.ps1 defines $name" ([bool]$fn)
    if ($fn) { . ([scriptblock]::Create($fn.Extent.Text)) }
}
foreach ($t in (Get-InboxVerifierSetupText 'null.sys'), (Get-InboxVerifierLaunchText 'null.sys')) {
    $errs = $null
    [void][Management.Automation.Language.Parser]::ParseInput("& {`n$t`n}", [ref]$null, [ref]$errs)
    Check 'driver-free job text is valid PowerShell' ($errs.Count -eq 0)
}
$setupText = Get-InboxVerifierSetupText 'null.sys'
Check 'the driver-free setup verifies only the inbox driver and installs nothing' ($setupText.Contains('verifier.exe /standard /driver null.sys') -and -not $setupText.Contains('driver-helper') -and -not $setupText.Contains('audioroutervirtual.sys'))
$freeLive = "audiorouter service: `r`ninbox driver state: Running`r`nverifier settings:`r`n  Verified Drivers:`r`n    null.sys`r`nverifier live counters (evidence only):`r`n"
Check 'driver-free live evidence is accepted' (Test-InboxVerifierLive $freeLive 'null.sys')
Check 'an AudioRouter service present is refused' (-not (Test-InboxVerifierLive ($freeLive -replace 'audiorouter service: ', 'audiorouter service: Running') 'null.sys'))
Check 'an inbox driver not running is refused' (-not (Test-InboxVerifierLive ($freeLive -replace 'state: Running', 'state: Stopped') 'null.sys'))
Check 'an inbox driver missing from the Verifier list is refused' (-not (Test-InboxVerifierLive ($freeLive -replace '    null\.sys', '    None') 'null.sys'))
Check 'both Verifier modes at once are refused' ($churnText.Contains("if (`$Verifier -and `$VerifyInbox) { throw"))
Check 'the driver-free arm refuses before the churn counts' ($churnText.IndexOf('if ($VerifyInbox -and -not (Test-InboxVerifierLive $launch $VerifyInbox))') -gt 0 -and $churnText.IndexOf('if ($VerifyInbox -and -not (Test-InboxVerifierLive $launch $VerifyInbox))') -lt $churnText.IndexOf('$resets0 = Get-ResetCount'))
Check 'both Verifier arms sample counters' ($churnText.Contains('if (($Verifier -or $VerifyInbox) -and $n % 20 -eq 0)'))

if ($failures) { Write-Host "$failures failure(s)"; exit 1 }
Write-Host 'all passed'
