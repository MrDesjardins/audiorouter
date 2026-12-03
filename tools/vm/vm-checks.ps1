<#
.SYNOPSIS
  Run the AudioRouter cable tests inside the test VM, one named step at a time.

.DESCRIPTION
  Copy the prepared share into the VM as C:\ar, open PowerShell AS
  ADMINISTRATOR, then for example:

      cd C:\ar
      powershell -NoProfile -ExecutionPolicy Bypass -File .\vm-checks.ps1 -Step preflight

  Steps (see docs/operations/virtual-cable-vm-guide.md for the order):
    preflight     read-only: test mode, Secure Boot off, certificate, files
    smoke         A1-A3 + A14: install with the helper, check 4 endpoints, uninstall, compare baseline
    install       install and KEEP the driver (for the steps below)
    status        helper status + endpoint inventory (formats, low-latency period)
    tone          bridge tone tool, clean 10-minute run (A4 tool, A5)
    tone-stall    bridge tone tool with a deliberate stall (counters must rise)
    tone-8ch      8-channel 96 kHz lease
    cables        2 -> 8 -> 2 cables; Cable A/B endpoint IDs must not change (A15 count)
    rename        label cable B "Discord" for AudioRouter; Windows names and
                  endpoint IDs must not change (17 §5.5)
    update        A13: mark Cable B Output with a 96 kHz device format, then helper
                  update to driver-next\ (version N+1); restart if it says so
    update-verify A13 after update (and restart): same device instance, N+1
                  installed, cables present, 96 kHz format migrated; restores 48 kHz.
                  New endpoint IDs are expected (17 VCAB-05)
    repair        A13: helper repair with driver-next\ (same version reinstalled)
    verifier-on   enable Driver Verifier for audioroutervirtual.sys (then reboot)
    verifier-ms-on enable Driver Verifier for Microsoft's ks.sys and portcls.sys only (control run; then reboot)
    fuzz          30-minute IOCTL fuzz (run with Driver Verifier on) (A10, A11)
    fuzz-plain    the same fuzz with Driver Verifier NOT watching audioroutervirtual.sys (control run)
    verifier-off  disable Driver Verifier (then reboot)
    remove        uninstall with the helper
    collect       zip C:\ar\evidence for the developer

  Every step writes C:\ar\evidence\<time>-<step>\ (transcript + JSON) and
  prints PASS or FAIL at the end. The script refuses to run outside the
  test VM (computer name AR-DriverTest or the marker C:\ar\IS_TEST_VM).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('preflight', 'smoke', 'install', 'status', 'tone', 'tone-stall', 'tone-8ch', 'cables', 'rename',
        'update', 'update-verify', 'repair', 'verifier-on', 'verifier-ms-on', 'fuzz', 'fuzz-plain', 'verifier-off', 'remove', 'collect')]
    [string] $Step,
    [int] $FuzzSeconds = 1800,
    # fuzz/fuzz-plain: lease the first N cables (enable them first) with this many workers.
    [ValidateRange(1, 16)][int] $FuzzCables = 1,
    [ValidateRange(1, 16)][int] $FuzzWorkers = 4,
    [ValidateRange(1, 3600)][int] $ToneSeconds = 600,
    [switch] $TraceScheduling,
    # Package folder under the bundle for preflight/install (round 2 installs RC3 as 'driver-rc3').
    [ValidateSet('driver', 'driver-rc3')][string] $PackageName = 'driver'
)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
# Inside the VM the scripts sit under C:\ar\repo; in the repository they are
# two folders up. Either way the identity check below runs before anything else.
$support = Join-Path $root 'repo\tests\acceptance\m03-driver-vm-support.ps1'
if (-not (Test-Path -LiteralPath $support)) { $support = Join-Path $root '..\..\tests\acceptance\m03-driver-vm-support.ps1' }
. $support
# Same identity rule as the WP-03 runner: never on the developer's PC.
Assert-DriverTestVmIdentity $env:COMPUTERNAME (Test-Path -LiteralPath 'C:\ar\IS_TEST_VM' -PathType Leaf)
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Open PowerShell with "Run as administrator" inside the VM.'
}
if ($TraceScheduling -and ($Step -ne 'tone' -or $ToneSeconds -notin @(30,300))) {
    throw 'Scheduling trace requires the tone step for 30 or 300 seconds.'
}

$package = Join-Path $root $PackageName
# A13: the same source built as version N+1 (prepare-vm-share.ps1 -NextVersion).
$nextPackage = Join-Path $root 'driver-next'
$formatTool = Join-Path $root 'tools\m03_cable_format.exe'
$a13State = 'C:\ar\evidence\a13-before.json'
$helper = Join-Path $root 'tools\audiorouter-driver-helper.exe'
$tone = Join-Path $root 'tools\m03_bridge_tone.exe'
$inventoryTool = Join-Path $root 'tools\m03_cable_inventory.exe'
$fuzzer = Join-Path $root 'tools\m03-bridge-fuzz.exe'
$evidenceRoot = 'C:\ar\evidence'
$evidence = Join-Path $evidenceRoot ((Get-Date -Format 'yyyyMMdd-HHmmss') + "-$Step")
$collectZip = $null
New-Item -ItemType Directory -Path $evidence -Force | Out-Null
Start-Transcript -LiteralPath (Join-Path $evidence 'transcript.txt') | Out-Null
$results = [Collections.Generic.List[object]]::new()
function Check([string] $Name, [bool] $Passed, [string] $Detail = '') {
    $results.Add([pscustomobject]@{ check = $Name; passed = $Passed; detail = $Detail })
    $mark = if ($Passed) { 'PASS' } else { 'FAIL' }
    $color = if ($Passed) { 'Green' } else { 'Red' }
    Write-Host ("[{0}] {1} {2}" -f $mark, $Name, $Detail) -ForegroundColor $color
}
# Helper/test tools print JSON; keep it and parse it. The opt-in variable
# exists only in this PowerShell process (17 §9.1), never machine-wide.
function Invoke-Helper([string[]] $Arguments, [string] $Name) {
    $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
    $resultFile = Join-Path $evidence "$Name.json"
    $output = & $helper @Arguments '--result' $resultFile 2>&1 | Out-String
    $code = $LASTEXITCODE
    $output | Set-Content -LiteralPath (Join-Path $evidence "$Name.txt") -Encoding UTF8
    $json = $null
    if (Test-Path -LiteralPath $resultFile) { $json = Get-Content -LiteralPath $resultFile -Raw | ConvertFrom-Json }
    return [pscustomobject]@{ Code = $code; Json = $json; Text = $output }
}
function Invoke-Inventory([int] $Cables, [string] $Name) {
    $out = Join-Path $evidence "$Name.json"
    # Windows PowerShell 5.1 turns redirected native stderr (including the
    # tool's PASS summary) into errors. Preserve it and decide on exit code.
    $previousPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $text = & $inventoryTool --cables $Cables --out $out 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousPreference
    }
    $text | Set-Content -LiteralPath (Join-Path $evidence "$Name.txt") -Encoding UTF8
    $json = if (Test-Path -LiteralPath $out) { Get-Content -LiteralPath $out -Raw | ConvertFrom-Json } else { $null }
    return [pscustomobject]@{ Code = $code; Json = $json; Text = $text }
}
function Invoke-FormatTool([string[]] $Arguments, [string] $Name) {
    if (-not (Test-Path -LiteralPath $formatTool -PathType Leaf)) { throw 'This bundle has no m03_cable_format.exe.' }
    $previousPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $text = & $formatTool @Arguments 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousPreference
    }
    $text | Set-Content -LiteralPath (Join-Path $evidence "$Name.txt") -Encoding UTF8
    return [pscustomobject]@{ Code = $code; Text = $text }
}
# The "device format:" line that follows an endpoint's heading in m03_cable_format output.
function Get-DeviceFormat([string] $Text, [string] $Endpoint) {
    $match = [regex]::Match($Text, '(?ms)^' + [regex]::Escape($Endpoint) + '\b[^\r\n]*\r?\n(?:  [^\r\n]*\r?\n)*?  device format: ([^\r\n]*)')
    if ($match.Success) { return $match.Groups[1].Value.Trim() }
    return ''
}
function Invoke-ToneTool([string[]] $Arguments, [string] $Wav) {
    $secondsIndex = [Array]::IndexOf($Arguments, '--seconds')
    if ($secondsIndex -lt 0 -or $secondsIndex + 1 -ge $Arguments.Count) { throw 'Tone duration is required.' }
    $duration = [int]$Arguments[$secondsIndex + 1]
    $stallIndex = [Array]::IndexOf($Arguments, '--stall-ms')
    $stall = if ($stallIndex -ge 0) { [int]$Arguments[$stallIndex + 1] } else { 0 }
    $timeout = $duration + [int][Math]::Ceiling($stall / 1000.0) + 60
    $stdout = Join-Path $evidence 'tone-stdout.txt'
    $stderr = Join-Path $evidence 'tone-stderr.txt'
    # Native output goes straight to files. Console selection/output cannot
    # backpressure the tool, its heartbeats, or its deadline.
    Write-Host "Tone runs for ${duration}s; output is saved to files. Watchdog limit: ${timeout}s. Final results follow."
    $traceFailure = $null
    if ($TraceScheduling) {
        if ((Get-PSDrive -Name C).Free -lt 2GB) { throw 'Scheduling diagnostics require at least 2 GB free on guest C:; no traced tone was started.' }
        Write-Host 'A VM scheduling trace will be saved. This diagnostic adds overhead; it is not release qualification.'
        . (Join-Path $root 'vm-scheduling-trace.ps1')
        $holder = [pscustomobject]@{ Result = $null }
        try {
            Invoke-DriverVmSchedulingRun -Recorder (Join-Path $env:SystemRoot 'System32\wpr.exe') -Directory (Join-Path $evidence 'scheduling') -Run {
                # No console operations while WPR and audio leases are active.
                $holder.Result = Invoke-DriverVmProcess -Executable $tone -Arguments (@($Arguments) + @('--out', $Wav)) `
                    -Stdout $stdout -Stderr $stderr -TimeoutSeconds $timeout
                if ($holder.Result.Code -ne 0) { throw "Native tone exited $($holder.Result.Code); preserve its reports." }
            }
        } catch {
            if (-not $holder.Result) { throw }
            $traceFailure = $_
        }
        $run = $holder.Result
    } else {
        $run = Invoke-DriverVmProcess -Executable $tone -Arguments (@($Arguments) + @('--out', $Wav)) `
            -Stdout $stdout -Stderr $stderr -TimeoutSeconds $timeout
    }
    if ($traceFailure) {
        $run | Add-Member -NotePropertyName NativeCode -NotePropertyValue $run.Code
        if ($run.Code -eq 0) { $run.Code = 125 }
    }
    $run | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'tone-process.json') -Encoding UTF8
    $text = (Get-Content -LiteralPath $stdout -Raw) + "`r`n" + (Get-Content -LiteralPath $stderr -Raw)
    if ($run.TimedOut) { $text += "`r`nerror: tone process exceeded ${timeout}s watchdog; terminated. This run is invalid." }
    if ($traceFailure) { $text += "`r`nerror: scheduling diagnostic failed: $traceFailure" }
    return [pscustomobject]@{ Text = $text; Code = $run.Code }
}
function Get-CableIds($Inventory, [string[]] $Letters) {
    $map = @{}
    foreach ($endpoint in @($Inventory.Json.endpoints)) {
        foreach ($letter in $Letters) {
            foreach ($side in 'Input', 'Output') {
                if (Test-CableEndpointName $endpoint.name "AudioRouter Cable $letter $side") { $map["$letter $side"] = $endpoint.id }
            }
        }
    }
    return $map
}
function Show-ToneSummary($Text) {
    $counters = @($Text -split "`n" | Where-Object { $_ -match '^(capture-sink|render-source) counters \(' })
    $counters | ForEach-Object { Write-Host "  $_" }
    # Windows' SetWritePacket outcomes (display only; not an error counter).
    $Text -split "`n" | Where-Object { $_ -match '^render-source packet writes \(' } | ForEach-Object { Write-Host "  $_" }
    return $counters
}

function Get-ToneCounterResult($Lines) {
    $complete = @($Lines).Count -eq 2
    foreach ($direction in @('capture-sink', 'render-source')) {
        if (@($Lines | Where-Object { $_ -match "^$direction counters \(" }).Count -ne 1) { $complete = $false }
    }
    $sum = 0L
    foreach ($line in @($Lines)) {
        foreach ($field in @('underrun_frames', 'overrun_frames', 'sequence_gaps', 'non_finite_samples', 'format_mismatches')) {
            $matches = [regex]::Matches($line, "\b${field}: (\d+)")
            if ($matches.Count -ne 1) { $complete = $false } else { $sum += [long]$matches[0].Groups[1].Value }
        }
    }
    return [pscustomobject]@{ Complete = $complete; Sum = $sum }
}

try {
    switch ($Step) {
        'preflight' {
            $boot = (& bcdedit /enum '{current}') -join "`n"
            Check 'Test mode on (bcdedit testsigning Yes)' ($boot -match '(?im)^\s*testsigning\s+Yes\s*$')
            $secureBoot = $null
            try { $secureBoot = Confirm-SecureBootUEFI } catch { $secureBoot = $false }
            Check 'Secure Boot off in this VM' (-not $secureBoot)
            $cer = Join-Path $package 'AudioRouterTest.cer'
            $thumb = if (Test-Path $cer) { (New-Object Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint } else { '' }
            Check 'Test certificate file present' ([bool]$thumb) $cer
            Check 'Certificate trusted (Root)' ([bool](Get-ChildItem Cert:\LocalMachine\Root | Where-Object Thumbprint -eq $thumb))
            Check 'Certificate trusted (TrustedPublisher)' ([bool](Get-ChildItem Cert:\LocalMachine\TrustedPublisher | Where-Object Thumbprint -eq $thumb))
            foreach ($file in $helper, $tone, $inventoryTool, $fuzzer, (Join-Path $package 'audioroutervirtual.inf'),
                (Join-Path $package 'audioroutervirtual.sys'), (Join-Path $package 'audioroutervirtual.cat')) {
                Check "File present: $(Split-Path -Leaf $file)" (Test-Path -LiteralPath $file -PathType Leaf)
            }
            Check 'Windows audio service running' ((Get-Service Audiosrv).Status -eq 'Running')
            $existing = @(Get-PnpDevice -Class MEDIA -ErrorAction SilentlyContinue | Where-Object { $_.FriendlyName -like '*AudioRouter*' })
            Check 'No AudioRouter driver installed yet (clean snapshot)' ($existing.Count -eq 0) "$($existing.Count) found"
            Check 'Not running from a network path' (-not $root.StartsWith('\\')) $root
        }
        'smoke' {
            $runner = Join-Path $root 'repo\tests\acceptance\m03-driver-vm.ps1'
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $runner -Package $package -Helper $helper -Evidence (Join-Path $evidence 'runner')
            Check 'WP-03 runner (A1 baseline, A2 install, A3 endpoints, A14 uninstall + baseline)' ($LASTEXITCODE -eq 0) "evidence: $evidence\runner"
        }
        'install' {
            $r = Invoke-Helper @('install', '--package', $package) 'helper-install'
            Check 'helper install (exit 0, or 5 = restart required)' ($r.Code -eq 0 -or $r.Code -eq 5) "exit $($r.Code) $($r.Json.error)"
            if ($r.Code -eq 5) {
                Write-Host 'Restart the VM, then run -Step status; endpoints appear after the restart.' -ForegroundColor Yellow
            } elseif ($r.Json) {
                Check 'Four endpoints reported' (@($r.Json.endpoints).Count -eq 4) (@($r.Json.endpoints | ForEach-Object { $_.friendlyName }) -join '; ')
            }
            if ($r.Json.defaultsChanged) { Write-Host "Note: Windows changed default devices: $($r.Json.defaultsChanged -join ', ') (recorded, see 17 §9.4)" -ForegroundColor Yellow }
            # Until the restart completes the driver version is not live, so a
            # second install cannot report alreadyInstalled; check it only after exit 0.
            if ($r.Code -eq 0) {
                $again = Invoke-Helper @('install', '--package', $package) 'helper-install-again'
                Check 'Second install is a no-op (idempotent)' ($again.Code -eq 0 -and $again.Json.alreadyInstalled) "exit $($again.Code)"
            }
        }
        'status' {
            $r = Invoke-Helper @('status') 'helper-status'
            Check 'helper status = installed' ($r.Json.state -eq 'installed') "state=$($r.Json.state) protocol=$($r.Json.protocol) driver=$($r.Json.installedDriverVersion)"
            $count = if ($r.Json.cableCount) { [int]$r.Json.cableCount } else { 2 }
            $inventory = Invoke-Inventory $count 'inventory'
            foreach ($endpoint in @($inventory.Json.endpoints)) {
                Write-Host ("  {0}: periods {1} formats {2}/60" -f $endpoint.name, ($endpoint.enginePeriodFrames | ConvertTo-Json -Compress), $endpoint.formatsSupported)
            }
            Check 'Inventory: names, 60 formats, min period <= 128 frames (VCAB-11, VCAB-25)' ($inventory.Code -eq 0) 'details in inventory.txt'
        }
        { $_ -in 'tone', 'tone-stall', 'tone-8ch' } {
            $arguments = switch ($Step) {
                'tone' { @('--seconds', $ToneSeconds) }
                'tone-stall' { @('--seconds', 30, '--stall-ms', 500) }
                'tone-8ch' { @('--seconds', 60, '--channels', 8, '--rate', 96000, '--frames', 480) }
            }
            Write-Host 'While this runs: record "AudioRouter Cable B Output" (e.g. Audacity) to hear 997 Hz left / 47 Hz right,'
            Write-Host 'and play any sound into "AudioRouter Cable A Input" so it lands in the WAV.' -ForegroundColor Yellow
            $wav = Join-Path $evidence 'render-source.wav'
            $run = Invoke-ToneTool $arguments $wav
            $text = $run.Text
            $code = $run.Code
            $text | Set-Content -LiteralPath (Join-Path $evidence 'tone.txt') -Encoding UTF8
            Check 'Tone tool finished (driver compatible, leases opened and closed)' ($code -eq 0) "exit $code"
            $lines = Show-ToneSummary $text
            $counterResult = Get-ToneCounterResult $lines
            Check 'Both final counter reports complete' $counterResult.Complete 'five counters per direction required'
            if ($Step -eq 'tone-stall') {
                Check 'Counters rose during the deliberate stall' ($counterResult.Complete -and $counterResult.Sum -gt 0)
            } elseif ($Step -in @('tone', 'tone-8ch')) {
                Check 'All error counters zero in the clean run' ($counterResult.Complete -and $counterResult.Sum -eq 0) 'see tone.txt'
            }
            Check 'WAV written' (Test-Path -LiteralPath $wav) $wav
        }
        'cables' {
            $before = Invoke-Inventory 2 'inventory-2-before'
            $idsBefore = Get-CableIds $before @('A', 'B')
            $r = Invoke-Helper @('set-cables', '--count', '8') 'set-cables-8'
            Check 'set-cables 8' ($r.Code -eq 0) "exit $($r.Code) $($r.Json.error)"
            $eight = Invoke-Inventory 8 'inventory-8'
            Check '16 endpoints with all formats (A15 count)' ($eight.Code -eq 0) 'inventory-8.txt'
            $status = Invoke-Helper @('status') 'status-max'
            $maxCables = [int]$status.Json.maxCables
            Check 'helper reports the driver maximum' ($maxCables -in 8, 16) "maxCables $maxCables"
            if ($maxCables -eq 16) {
                # 16-cable driver (W2): the letter boundary, the maximum, a refused 17.
                $lettersAH = [string[]]('A', 'B', 'C', 'D', 'E', 'F', 'G', 'H')
                $idsEight = Get-CableIds $eight $lettersAH
                $r = Invoke-Helper @('set-cables', '--count', '9') 'set-cables-9'
                Check 'set-cables 9 (Cable I)' ($r.Code -eq 0) "exit $($r.Code) $($r.Json.error)"
                $nine = Invoke-Inventory 9 'inventory-9'
                Check '18 endpoints with all formats' ($nine.Code -eq 0) 'inventory-9.txt'
                $r = Invoke-Helper @('set-cables', '--count', '16') 'set-cables-16'
                Check 'set-cables 16' ($r.Code -eq 0) "exit $($r.Code) $($r.Json.error)"
                $sixteen = Invoke-Inventory 16 'inventory-16'
                Check '32 endpoints with all formats' ($sixteen.Code -eq 0) 'inventory-16.txt'
                $idsSixteen = Get-CableIds $sixteen $lettersAH
                Check 'Cable A-H endpoint IDs unchanged after 8 -> 16 (VCAB-05)' ($idsEight.Count -eq 16 -and
                    @($idsEight.Keys | Where-Object { $idsEight[$_] -ne $idsSixteen[$_] }).Count -eq 0)
                $r = Invoke-Helper @('set-cables', '--count', '17') 'set-cables-17'
                Check 'set-cables 17 refused' ($r.Code -eq 1) "exit $($r.Code)"
                $still = Invoke-Inventory 16 'inventory-16-after-17'
                Check 'still 16 cables after the refused 17' ($still.Code -eq 0) 'inventory-16-after-17.txt'
            }
            $r = Invoke-Helper @('set-cables', '--count', '2') 'set-cables-2'
            Check 'set-cables 2' ($r.Code -eq 0) "exit $($r.Code) $($r.Json.error)"
            $after = Invoke-Inventory 2 'inventory-2-after'
            $idsAfter = Get-CableIds $after @('A', 'B')
            $same = $idsBefore.Count -eq 4 -and @($idsBefore.Keys | Where-Object { $idsBefore[$_] -ne $idsAfter[$_] }).Count -eq 0
            Check "Cable A/B endpoint IDs unchanged after 2 -> $maxCables -> 2 (VCAB-05)" $same
            Check 'Cables C onward gone again' (@($after.Json.endpoints).Count -eq 4)
        }
        'rename' {
            $before = Get-CableIds (Invoke-Inventory 2 'inventory-before-rename') @('B')
            # 17 §5.5 (decision 2026-10-12): a name is AudioRouter's label; the
            # Windows names stay the driver's (users rename those in Sound settings).
            $r = Invoke-Helper @('configure', '--name', '2=Discord') 'configure-rename'
            Check 'configure --name 2=Discord' ($r.Code -eq 0) "exit $($r.Code) $($r.Json.error)"
            $status = Invoke-Helper @('status') 'helper-status-after-rename'
            Check 'Label stored for AudioRouter (status cableNames)' ($status.Json.cableNames.'1' -eq 'Discord') "$($status.Json.cableNames | ConvertTo-Json -Compress)"
            $inventory = Invoke-Inventory 2 'inventory-after-rename'
            $names = @($inventory.Json.endpoints | ForEach-Object { $_.name })
            Check 'Windows names unchanged' (@($names | Where-Object { $_ -like '*Discord*' }).Count -eq 0 -and $inventory.Code -eq 0) ($names -join '; ')
            $after = Get-CableIds $inventory @('B')
            Check 'Cable B endpoint IDs unchanged by the rename' ($before.Count -eq 2 -and $before['B Input'] -eq $after['B Input'] -and $before['B Output'] -eq $after['B Output'])
        }
        'update' {
            if (-not (Test-Path -LiteralPath (Join-Path $nextPackage 'package.json'))) { throw 'This bundle has no driver-next package (prepare-vm-share.ps1 -NextVersion).' }
            $next = Get-Content -LiteralPath (Join-Path $nextPackage 'package.json') -Raw | ConvertFrom-Json
            $status = Invoke-Helper @('status') 'helper-status-before'
            Check 'Driver installed before the update' ($status.Json.state -eq 'installed') "driver=$($status.Json.installedDriverVersion)"
            $inventory = Invoke-Inventory 2 'inventory-before-update'
            # Migration marker: a non-default device format on one cable (17 VCAB-05).
            $mark = Invoke-FormatTool @('set', '--channels', '2', '--rate', '96000', '--endpoint', 'AudioRouter Cable B Output') 'format-mark-96k'
            Check 'Cable B Output set to 96 kHz before the update' ($mark.Code -eq 0) 'format-mark-96k.txt'
            [ordered]@{
                deviceInstanceId = $status.Json.deviceInstanceId
                driverBefore = $status.Json.installedDriverVersion
                expectedDriver = $next.driverVersion
                ids = Get-CableIds $inventory @('A', 'B')
            } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $a13State -Encoding UTF8
            $r = Invoke-Helper @('update', '--package', $nextPackage) 'helper-update'
            Check "helper update to $($next.driverVersion) (exit 0, or 5 = restart required)" ($r.Code -eq 0 -or $r.Code -eq 5) "exit $($r.Code) $($r.Json.error)"
            Check 'Same device instance' ($r.Json.deviceInstanceId -eq $status.Json.deviceInstanceId) "$($r.Json.deviceInstanceId)"
            $nextStep = if ($r.Code -eq 5) { 'Restart the VM, then run -Step update-verify.' } else { 'Run -Step update-verify now.' }
            Write-Host $nextStep -ForegroundColor Yellow
        }
        'update-verify' {
            if (-not (Test-Path -LiteralPath $a13State)) { throw 'Run -Step update first.' }
            $before = Get-Content -LiteralPath $a13State -Raw | ConvertFrom-Json
            $status = Invoke-Helper @('status') 'helper-status-after'
            Check 'helper status = installed' ($status.Json.state -eq 'installed') "state=$($status.Json.state)"
            Check "Driver is now $($before.expectedDriver)" ($status.Json.installedDriverVersion -eq $before.expectedDriver) "was $($before.driverBefore), now $($status.Json.installedDriverVersion)"
            Check 'Same device instance as before the update' ($status.Json.deviceInstanceId -eq $before.deviceInstanceId) "$($status.Json.deviceInstanceId)"
            $inventory = Invoke-Inventory 2 'inventory-after-update'
            Check 'Cable A/B endpoints present with their names and formats' ($inventory.Code -eq 0) 'inventory-after-update.txt'
            $after = Get-CableIds $inventory @('A', 'B')
            foreach ($key in 'A Input', 'A Output', 'B Input', 'B Output') {
                Write-Host ("  {0}: {1} -> {2}" -f $key, $before.ids.$key, $after[$key])
            }
            Write-Host '  (New endpoint IDs are expected after a driver update: 17 VCAB-05.)'
            $show = Invoke-FormatTool @('show') 'format-after-update'
            $format = Get-DeviceFormat $show.Text 'AudioRouter Cable B Output'
            Check 'Cable B Output kept its 96 kHz device format (settings migrated)' ($format -like '96000 Hz*') $format
            $restore = Invoke-FormatTool @('set', '--channels', '2', '--rate', '48000', '--endpoint', 'AudioRouter Cable B Output') 'format-restore-48k'
            Check 'Cable B Output restored to 48 kHz' ($restore.Code -eq 0) 'format-restore-48k.txt'
        }
        'repair' {
            if (-not (Test-Path -LiteralPath (Join-Path $nextPackage 'package.json'))) { throw 'This bundle has no driver-next package.' }
            $status = Invoke-Helper @('status') 'helper-status-before-repair'
            $r = Invoke-Helper @('repair', '--package', $nextPackage) 'helper-repair'
            Check 'helper repair (exit 0, or 5 = restart required)' ($r.Code -eq 0 -or $r.Code -eq 5) "exit $($r.Code) $($r.Json.error)"
            Check 'Same device instance after repair' ($r.Json.deviceInstanceId -eq $status.Json.deviceInstanceId) "$($r.Json.deviceInstanceId)"
            if ($r.Code -eq 0) { Check 'Four endpoints reported' (@($r.Json.endpoints).Count -eq 4) (@($r.Json.endpoints | ForEach-Object { $_.friendlyName }) -join '; ') }
            else { Write-Host 'Restart the VM, then run -Step status.' -ForegroundColor Yellow }
        }
        'verifier-on' {
            & verifier /standard /driver audioroutervirtual.sys | Set-Content (Join-Path $evidence 'verifier.txt')
            Check 'Driver Verifier configured' ($LASTEXITCODE -eq 0 -or $LASTEXITCODE -eq 2) 'Reboot the VM now (Restart-Computer).'
        }
        'verifier-ms-on' {
            & verifier /standard /driver ks.sys portcls.sys | Set-Content (Join-Path $evidence 'verifier.txt')
            Check 'Driver Verifier configured for ks.sys and portcls.sys' ($LASTEXITCODE -eq 0 -or $LASTEXITCODE -eq 2) 'Reboot the VM now (Restart-Computer).'
        }
        'fuzz-plain' {
            $verifier = (& verifier /querysettings) -join "`n"
            $verifier | Set-Content -LiteralPath (Join-Path $evidence 'verifier-settings.txt') -Encoding UTF8
            Check 'Driver Verifier is NOT watching audioroutervirtual.sys' ($verifier -notmatch 'audioroutervirtual.sys')
            $text = & $fuzzer --seconds $FuzzSeconds --cables $FuzzCables --workers $FuzzWorkers 2>&1 | Out-String
            $code = $LASTEXITCODE
            $text | Set-Content -LiteralPath (Join-Path $evidence 'fuzz.txt') -Encoding UTF8
            Write-Host ($text -split "`n" | Select-Object -Last 3)
            Check "IOCTL fuzz $FuzzSeconds s without Verifier on the driver: no crash, no unexpected result" ($code -eq 0)
        }
        'fuzz' {
            $verifier = (& verifier /querysettings) -join "`n"
            Check 'Driver Verifier active for audioroutervirtual.sys' ($verifier -match 'audioroutervirtual\.sys')
            $text = & $fuzzer --seconds $FuzzSeconds --cables $FuzzCables --workers $FuzzWorkers 2>&1 | Out-String
            $code = $LASTEXITCODE
            $text | Set-Content -LiteralPath (Join-Path $evidence 'fuzz.txt') -Encoding UTF8
            Write-Host ($text -split "`n" | Select-Object -Last 3)
            Check "IOCTL fuzz $FuzzSeconds s on $FuzzCables cable(s): no crash, no unexpected result, every cable leased" ($code -eq 0)
        }
        'verifier-off' {
            & verifier /reset | Set-Content (Join-Path $evidence 'verifier.txt')
            Check 'Driver Verifier reset' $true 'Reboot the VM now (Restart-Computer).'
        }
        'remove' {
            $r = Invoke-Helper @('remove') 'helper-remove'
            Check 'helper remove (exit 0 or 5 = restart pending)' ($r.Code -eq 0 -or $r.Code -eq 5) "exit $($r.Code) $($r.Json.error)"
            $left = @(Get-PnpDevice -Class MEDIA -ErrorAction SilentlyContinue | Where-Object { $_.FriendlyName -like '*AudioRouter*' })
            Check 'No AudioRouter device left' ($left.Count -eq 0) "$($left.Count) left"
        }
        'collect' {
            $collectZip = Join-Path $root ('evidence-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.zip')
            # Windows' driver-install log explains Code 10/52 and install failures.
            Copy-Item -LiteralPath 'C:\Windows\INF\setupapi.dev.log' -Destination (Join-Path $evidence 'setupapi.dev.log') -ErrorAction SilentlyContinue
            Get-PnpDevice -Class MEDIA, AudioEndpoint -ErrorAction SilentlyContinue |
                Select-Object FriendlyName, Status, Problem, InstanceId |
                ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'devices.json') -Encoding UTF8
            Check 'Evidence ready to archive' $true $evidence
        }
    }
} catch {
    Check 'Step ran without an error' $false $_.Exception.Message
} finally {
    $results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $evidence 'summary.json') -Encoding UTF8
    Stop-Transcript | Out-Null
}
if ($Step -eq 'collect') {
    try {
        # The transcript must be closed before Compress-Archive reads this tree.
        Compress-Archive -Path (Join-Path $evidenceRoot '*') -DestinationPath $collectZip
        # Minidumps help diagnose a blue screen during a test.
        foreach ($dump in @(Get-ChildItem C:\Windows\Minidump -Filter *.dmp -ErrorAction SilentlyContinue)) {
            Compress-Archive -Path $dump.FullName -DestinationPath $collectZip -Update
        }
        Check 'Evidence zipped' (Test-Path $collectZip) $collectZip
    } catch {
        Check 'Evidence zipped' $false $_.Exception.Message
    }
    $results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $evidence 'summary.json') -Encoding UTF8
    if (Test-Path $collectZip) {
        try {
            # Refresh the archive's copy with the final collection result.
            Compress-Archive -Path $evidence -DestinationPath $collectZip -Update
        } catch {
            Check 'Final collection summary added to zip' $false $_.Exception.Message
            $results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $evidence 'summary.json') -Encoding UTF8
        }
    }
}
$failed = @($results | Where-Object { -not $_.passed }).Count
if ($failed -eq 0) {
    Write-Host "`n${Step}: PASS ($($results.Count) checks). Evidence: $evidence" -ForegroundColor Green
    exit 0
}
Write-Host "`n${Step}: FAIL ($failed of $($results.Count) checks). Evidence: $evidence" -ForegroundColor Red
exit 1
