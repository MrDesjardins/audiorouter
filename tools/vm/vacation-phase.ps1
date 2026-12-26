# One bounded phase; the scheduled agent reviews evidence before the next phase.
[CmdletBinding()]
param(
    [ValidatePattern('^[a-z0-9-]+$')][string] $Name = 'pool-24h-01',
    [string] $Blocks = 'pool',
    [string] $Extra = '-PoolMinutes 1440 -PoolCables 16',
    [ValidateRange(30, 1800)][int] $Minutes = 1620,
    # Kernel memory dumps (d3v.ps1 -KernelDump). A bugcheck resets the guest itself after the dump
    # is written; the restart-hang rule fires only on planned restarts (verifier-02 host.log).
    [switch] $KernelDump,
    # vCPU count for d3v.ps1 -Cpus; 0 keeps the snapshot's 4. 1 is the NEM test-rig mitigation (2026-12-23).
    [ValidateRange(0, 4)][int] $Cpus = 0
)
$ErrorActionPreference = 'Stop'
$root = 'C:\VMs\ar-share\vacation-20261220'
$phase = Join-Path $root $Name
if (Test-Path -LiteralPath $phase) { throw 'Use a new phase name; evidence must never be overwritten.' }
$others = @(Get-CimInstance Win32_Process | Where-Object {
    $_.ProcessId -ne $PID -and $_.Name -eq 'powershell.exe' -and
    $_.CommandLine -match '(?:-File\s+\S*|\\)(?:d3v|vacation-phase|host-load|thread-churn-control)\.ps1'
})
if ($others.Count) { throw 'A watcher, phase or sampler already exists; inspect it before starting another.' }
if ((Get-PSDrive C).Free -lt 15GB) { throw 'Less than 15 GB free; preserve evidence and investigate disk use.' }
New-Item -ItemType Directory -Path $phase -Force | Out-Null
Start-Transcript -Path (Join-Path $phase 'launcher.log') | Out-Null
$sampler = $null
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class VacationPower {
    [DllImport("kernel32.dll")]
    public static extern uint SetThreadExecutionState(uint flags);
}
'@
try {
    if ([VacationPower]::SetThreadExecutionState([uint32]2147483649) -eq 0) { throw 'Cannot hold the host awake.' }
    if (Test-Path 'C:\VMs\ar-share\host-load.csv') {
        Copy-Item 'C:\VMs\ar-share\host-load.csv' (Join-Path $phase 'host-load-before.csv')
    }
    $started = Get-Date
    $deadline = $started.AddMinutes($Minutes)
    [ordered]@{ name = $Name; pid = $PID; started = $started.ToString('o'); deadline = $deadline.ToString('o'); blocks = $Blocks; extra = $Extra; kernelDump = [bool]$KernelDump; cpus = $Cpus; bundle = 'rc-0.2.9-p12-r10' } |
        ConvertTo-Json | Set-Content (Join-Path $phase 'phase.json') -Encoding ASCII
    $sampler = Start-Process powershell.exe -WindowStyle Hidden -PassThru -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'host-load.ps1'),
        '-Minutes', [string]($Minutes + 10), '-Truncate'
    )
    $sampler.Id | Set-Content (Join-Path $phase 'sampler-pid.txt') -Encoding ASCII
    Start-Sleep -Seconds 5
    & (Join-Path $PSScriptRoot 'd3v.ps1') -Bundle rc-0.2.9-p12-r10 -Blocks $Blocks -Extra $Extra `
        -StopAt $deadline -SilenceMinutes 30 -MaxResets 1 -KickMinutes 3 -StallMinutes 120 -BootTries 2 -KernelDump:$KernelDump -Cpus $Cpus
} finally {
    if ($sampler -and -not $sampler.HasExited) { Stop-Process -Id $sampler.Id }
    if (Test-Path 'C:\VMs\ar-share\host-load.csv') {
        Copy-Item 'C:\VMs\ar-share\host-load.csv' (Join-Path $phase 'host-load.csv')
    }
    [VacationPower]::SetThreadExecutionState([uint32]2147483648) | Out-Null
    Stop-Transcript | Out-Null
}
