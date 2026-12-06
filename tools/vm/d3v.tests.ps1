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
foreach ($name in 'Get-CatchUp', 'Get-SilenceAction', 'Test-KickDue') {
    $fn = $ast.Find({ param($n)
        $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name
    }, $true)
    . ([scriptblock]::Create($fn.Extent.Text))
}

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

if ($failures) { Write-Host "$failures failure(s)"; exit 1 }
Write-Host 'all passed'
