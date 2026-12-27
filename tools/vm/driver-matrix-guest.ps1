<#
  Guest side of the protocol 1.2 driver matrix (night 2026-12-01). Runs inside
  AR-DriverTest, elevated through the ArAdmin task; the host runner
  (driver-matrix-host.ps1) calls one -Phase at a time and restarts the guest
  between phases when the marker file asks for it.

  Phases
    install    copy the bundle, preflight, install the bundle driver
    reinstall  install again after a removal
    cables     vm-checks cables (2-8-9-16-17 refused-2), then set-cables 16
    high       a lease on cable-i and cable-p, the product route on O->P with
               its negotiated bridge layout, then set-cables 2
    routes     the product route on A->B twice
    rm-none    driver removal with no audio client at all
    rm-wasapi  driver removal while a WASAPI client plays into Cable A Input
    rm-route   driver removal while a product route holds both bridge leases
               (no WASAPI endpoint client)
    up-none    driver update to driver-next with no audio client
    up-wasapi  driver update while a WASAPI client plays into Cable A Input
    up-route   driver update while a product route holds both bridge leases
    after-up   the driver-next image is loaded and reports its version, the
               product route A->B plays on it, then the driver is removed
               (a failed route is recorded, the removal always runs)
    fuzz-smoke set-cables 16, a 2-minute fuzz-plain over all 16 cables
               (leases per cable logged), then set-cables 2
    cfg-handle-count / cfg-handle-param
               set-cables 4 / configure MaxLeaseMs=59000 while a bare
               bridge handle is open (decision 6, 2026-12-03)
    cfg-route-count / cfg-route-param
               set-cables 2 / configure MaxLeaseMs=60000 while the product
               route plays; the route's state 25 s later is logged
    cfg-stopped    the route started and ended, then set-cables 3
    cfg-none-param configure MaxLeaseMs=58000 with no client
    mw-count / mw-lowlat / mw-update / mw-remove
               the app's maintenance window (m03_cable_session
               --maintenance-*, fix/cable-maintenance-window) around
               set-cables 4 / configure DefaultPeriodFrames=128 / update to
               driver-next / remove, while the product route plays
    cables16   set-cables 16, then (when no restart is asked) all 32 endpoints
               enumerate (owner request 2026-12-26: every cable, not only A)
    bitexact16 run-cable-bitexact.ps1 on 16 product routes, A->B ... O->P and
               B->A ... P->O, so every Input and every Output is checked
    iso16 / iso16q
               run-cable-isolation-matrix.ps1 -Cables 16 (240 ordered pairs;
               iso16q is the 1-second trial)
    cont16f / cont16r / cont16q
               run-cable-continuity.ps1 -Cables 16, 8 routes at once, forward
               (A->B ... O->P) or reverse (B->A ... P->O), 60 minutes;
               cont16q is the 2-minute forward trial
    cables2    set-cables 2 (restores the snapshot's count)
    bitexactab run-cable-bitexact.ps1 A->B and B->A three times each at the
               current cable count (2026-12-27 control: 2 cables vs 16)
    cont2f<g> / cont2r<g> / cont2q
               run-cable-continuity.ps1 -Cables 16 -RouteCount 2 -FirstPair
               2*g, 60 minutes: group g of two routes (g=0 A/B and C/D ...
               g=3 M/N and O/P), forward or reverse. 2026-12-27: eight routes
               lost ~97% of impulses on one vCPU. cont2q is group 0 forward
               for 2 minutes (trial).
    quiet      quiet-guest.ps1 -Apply -SettleSeconds 600 (Defender, Windows
               Update and maintenance paused; the snapshot restore undoes it).
               2026-12-27: without it the route saw 100-590 ms service gaps.

  W1 item 3 / owner decision 4: a removal (or update) that returns exit 5
  needs a restart. Each rm-* phase saves the Kernel-PnP events written during
  the removal; event 225 names the process that vetoed the device removal.

  Every result goes to \\VBoxSvr\ar-share\<Out>; the marker done-<phase>.txt
  holds 'ok', 'ok restart' or 'error: ...'.
#>
param(
    [Parameter(Mandatory)][string] $Bundle,
    [Parameter(Mandatory)][ValidateSet('install', 'reinstall', 'cables', 'high', 'routes', 'rm-none', 'rm-wasapi', 'rm-route', 'up-none', 'up-wasapi', 'up-route', 'after-up', 'fuzz-smoke', 'up-handle', 'up-route-stopped', 'cfg-handle-count', 'cfg-handle-param', 'cfg-route-count', 'cfg-route-param', 'cfg-stopped', 'cfg-none-param', 'mw-count', 'mw-lowlat', 'mw-update', 'mw-remove', 'cables16', 'bitexact16', 'iso16', 'iso16q', 'cont16f', 'cont16r', 'cont16q', 'cables2', 'bitexactab', 'quiet', 'cont2q', 'cont2f0', 'cont2f1', 'cont2f2', 'cont2f3', 'cont2r0', 'cont2r1', 'cont2r2', 'cont2r3')][string] $Phase,
    [Parameter(Mandatory)][string] $Out,
    [int] $RouteSeconds = 60
)
$ErrorActionPreference = 'Stop'
$share = '\\VBoxSvr\ar-share'
$local = "C:\ar\$Bundle"
$outDir = Join-Path $share $Out
New-Item -ItemType Directory -Force $outDir | Out-Null
$log = Join-Path $outDir 'guest.log'
$probe = Join-Path $local 'tools\m00-probe.exe'
$helper = Join-Path $local 'tools\audiorouter-driver-helper.exe'
$session = Join-Path $local 'tools\m03_cable_session.exe'
$tone = Join-Path $local 'tools\m03_bridge_tone.exe'
function Log($m) { $line = (Get-Date -Format 'HH:mm:ss') + " [$Phase] $m"; Add-Content -LiteralPath $log -Value $line; Write-Host $line }
function Save-Json($name, $value) { $value | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $outDir $name) -Encoding UTF8 }
function Run-Check([string] $Step, [string[]] $Extra = @()) {
    $o = Join-Path $outDir "vmchecks-$Phase-$Step-$(Get-Date -Format 'HHmmss').txt"
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $local 'vm-checks.ps1') -Step $Step @Extra *> $o
    $code = $LASTEXITCODE
    Log "vm-checks $Step exit $code"
    [pscustomobject]@{ Code = $code; Text = (Get-Content -LiteralPath $o -Raw) }
}
function Invoke-Helper([string[]] $Arguments, [string] $Name) {
    $result = Join-Path $outDir "$Name.json"
    $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
    try { $text = & $helper @Arguments --result $result 2>&1 | Out-String; $code = $LASTEXITCODE }
    finally { Remove-Item Env:\AUDIOROUTER_ALLOW_TEST_DRIVER -ErrorAction SilentlyContinue }
    Set-Content -LiteralPath (Join-Path $outDir "$Name.txt") $text
    $json = if (Test-Path $result) { try { Get-Content $result -Raw | ConvertFrom-Json } catch { $null } } else { $null }
    Log "helper $($Arguments -join ' ') exit $code $(if ($json -and $json.error) { $json.error })"
    [pscustomobject]@{ Code = $code; Json = $json }
}
# Windows adds endpoints some time after set-cables returns (2026-12-01: Cable I
# Input was still missing 20 s after set-cables 16), so poll for up to 3 minutes.
function Get-EndpointMatch([string] $Flow, [string] $Name) {
    $until = (Get-Date).AddMinutes(3)
    do {
        $text = (& $probe inventory | Out-String)
        $m = [regex]::Matches($text, "(?m)^$Flow\[(\d+)\] name=" + [regex]::Escape($Name) + ' \(AudioRouter Virtual Cable\) id=(\S+)')
        if ($m.Count -eq 1) { return $m[0] }
        Start-Sleep 5
    } while ((Get-Date) -lt $until)
    throw "expected one $Flow endpoint '$Name', found $($m.Count) after 3 minutes"
}
function Get-EndpointId([string] $Flow, [string] $Name) { (Get-EndpointMatch $Flow $Name).Groups[2].Value }
function Get-EndpointIndex([string] $Flow, [string] $Name) { (Get-EndpointMatch $Flow $Name).Groups[1].Value }
function Assert-Identity([string] $Package = 'driver') {
    $sys = (Get-FileHash "$local\$Package\audioroutervirtual.sys").Hash
    $svc = Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'" -ErrorAction SilentlyContinue
    $img = if ($svc) { $svc.PathName -replace '^\\\?\?\\', '' -replace '^\\SystemRoot', $env:SystemRoot } else { '' }
    if ($img -and -not [IO.Path]::IsPathRooted($img)) { $img = Join-Path $env:SystemRoot $img }
    $loaded = if ($img -and (Test-Path $img)) { (Get-FileHash $img).Hash } else { 'none' }
    $line = "state=$($svc.State) loaded=$loaded bundle=$sys match=$($loaded -ieq $sys)"
    Add-Content (Join-Path $outDir 'identity.txt') "$Phase $line"
    Log "identity $line"
    if ($loaded -ine $sys -or $svc.State -ne 'Running') { throw 'the loaded driver is not the bundle driver' }
}
# One product route through the real control plane, with its tone and layout report.
function Invoke-Route([string] $Tag, [string] $RenderBus, [string] $CaptureBus, [string] $RenderName, [string] $CaptureName) {
    $r = Get-EndpointId 'render' $RenderName
    $c = Get-EndpointId 'capture' $CaptureName
    $o = Join-Path $outDir "route-$Tag.txt"
    $p = Start-Process $session -ArgumentList @('--render-bus', $RenderBus, '--capture-bus', $CaptureBus, '--seconds', [string]$RouteSeconds,
        '--tone', '997', '--render-endpoint', $r, '--capture-endpoint', $c) -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput $o -RedirectStandardError (Join-Path $outDir "route-$Tag-stderr.txt")
    $null = $p.Handle   # keep the handle so ExitCode is available after exit
    if (-not $p.WaitForExit(($RouteSeconds + 90) * 1000)) { Stop-Process -Id $p.Id -Force; Log "$Tag route timed out" }
    $text = Get-Content -LiteralPath $o -Raw
    $layouts = @([regex]::Matches($text, '(?m)^bridge layout .*$') | ForEach-Object { $_.Value.Trim() })
    $result = ([regex]::Match($text, '(?m)^tone result \(Cable [A-P] Output\): (.*)$')).Groups[1].Value
    if (-not $result) { $result = ([regex]::Match($text, '(?m)^tone result [^:]*: (.*)$')).Groups[1].Value }
    $minor2 = @($layouts | Where-Object { $_ -match 'header 256 bytes \(minor 2\), reserved nonzero 0$' }).Count
    $summary = [ordered]@{
        tag = $Tag; exit = $p.ExitCode; renderBus = $RenderBus; captureBus = $CaptureBus; layouts = $layouts
        layoutsMinor2ReservedZero = $minor2; toneResult = $result
        toneFraction = ([regex]::Match($result, '\btone_fraction=(-?[0-9.]+)')).Groups[1].Value
        finalRoute = ([regex]::Match($text, '(?m)^final cableRoute=(.*)$')).Groups[1].Value
    }
    Save-Json "route-$Tag.json" $summary
    Log "$Tag exit $($p.ExitCode); $minor2 of $($layouts.Count) layout lines minor 2 with reserved zero; tone_fraction $($summary.toneFraction)"
    $summary
}
# Kernel-PnP events since $Since, both channels, for the removal attribution.
function Save-PnpEvents([datetime] $Since, [string] $Name) {
    $events = @()
    foreach ($logName in 'Microsoft-Windows-Kernel-PnP/Configuration', 'System') {
        $events += @(Get-WinEvent -FilterHashtable @{ LogName = $logName; StartTime = $Since } -ErrorAction SilentlyContinue |
            Where-Object { $logName -ne 'System' -or $_.ProviderName -like '*Kernel-PnP*' -or $_.ProviderName -like '*UserPnp*' })
    }
    $rows = @($events | Sort-Object TimeCreated | ForEach-Object { [ordered]@{ time = $_.TimeCreated.ToString('o'); log = $_.LogName; id = $_.Id; provider = $_.ProviderName; message = $_.Message } })
    Save-Json "$Name-pnp-events.json" $rows
    $vetoes = @($events | Where-Object { $_.Id -in 225, 226 })
    foreach ($v in $vetoes) { Log "veto event $($v.Id): $($v.Message -replace '\s+', ' ')" }
    $rows.Count
}
function Save-DeviceState([string] $Name) {
    $devices = @(Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.FriendlyName -like '*AudioRouter*' -or $_.InstanceId -like '*AUDIOROUTER*' })
    $rows = foreach ($d in $devices) {
        $problem = (Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_ProblemCode' -ErrorAction SilentlyContinue).Data
        [ordered]@{ instance = $d.InstanceId; name = $d.FriendlyName; status = [string]$d.Status; problem = $problem }
    }
    $svc = Get-CimInstance Win32_SystemDriver -Filter "Name='audioroutervirtual'" -ErrorAction SilentlyContinue
    Save-Json "$Name-device-state.json" ([ordered]@{ devices = @($rows); service = $(if ($svc) { [string]$svc.State } else { 'absent' }) })
    Log "$Name devices left $(@($rows).Count); service $(if ($svc) { $svc.State } else { 'absent' })"
}
function Invoke-CountChange([int] $Count, [string] $Name) {
    $since = (Get-Date).AddSeconds(-1)
    $r = Invoke-Helper @('set-cables', '--count', [string]$Count) $Name
    Start-Sleep 5
    $events = Save-PnpEvents $since $Name
    Log "$Name exit $($r.Code); $events Kernel-PnP events saved"
    $r.Code
}
function Invoke-Removal([string] $Name) {
    Start-Sleep 2
    $since = (Get-Date).AddSeconds(-1)
    $r = Invoke-Helper @('remove') "$Name-remove"
    Start-Sleep 5
    $count = Save-PnpEvents $since $Name
    Save-DeviceState $Name
    Log "$Name removal exit $($r.Code); $count Kernel-PnP events saved"
    $r.Code
}
# 2026-12-02: the update counterpart of Invoke-Removal (W1 item 3, decision 4:
# an update while an app plays is still to be retested).
function Invoke-Update([string] $Name) {
    Start-Sleep 2
    $before = (Get-EndpointMatch 'render' 'AudioRouter Cable A Input').Groups[2].Value
    Set-Content -LiteralPath (Join-Path $outDir "$Name-endpoint-before.txt") $before
    $since = (Get-Date).AddSeconds(-1)
    $r = Invoke-Helper @('update', '--package', (Join-Path $local 'driver-next')) "$Name-update"
    Start-Sleep 5
    $count = Save-PnpEvents $since $Name
    Save-DeviceState $Name
    Log "$Name update exit $($r.Code); $count Kernel-PnP events saved; Cable A Input id before $before"
    $r.Code
}
function Set-UpdateMarker([int] $Code, [string] $What = 'update') {
    Set-Content $marker $(if ($Code -eq 5) { 'ok restart' } elseif ($Code -eq 0) { 'ok' } else { "error: $What exit $Code" })
}
# 2026-12-03 (decision 6): set-cables and configure restart the device too.
# Run a helper command while a bare bridge handle is open (no lease), as
# up-handle does for an update. Returns the helper's exit code.
function Invoke-HelperUnderHandle([string] $Arguments, [string] $Name) {
    $fuzzer = Join-Path $local 'tools\m03-bridge-fuzz.exe'
    $result = Join-Path $outDir "$Name.json"
    # No spaces in these paths or arguments, so cmd /c needs no quotes.
    $command = "$helper $Arguments --result $result"
    $since = (Get-Date).AddSeconds(-1)
    $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
    try { $text = & $fuzzer --probe-stale-open $command 2>&1 | Out-String; $probeExit = $LASTEXITCODE }
    finally { Remove-Item Env:\AUDIOROUTER_ALLOW_TEST_DRIVER -ErrorAction SilentlyContinue }
    Set-Content -LiteralPath (Join-Path $outDir "$Name-probe.txt") $text
    Start-Sleep 5
    $count = Save-PnpEvents $since $Name
    Save-DeviceState $Name
    $json = if (Test-Path $result) { try { Get-Content $result -Raw | ConvertFrom-Json } catch { $null } } else { $null }
    $code = if ($json) { [int]$json.exitCode } else { -1 }
    Log "${Name}: bare bridge handle held during 'helper $Arguments'; helper exit $code, restartRequired $(if ($json) { $json.restartRequired }); probe exit $probeExit; $count Kernel-PnP events"
    foreach ($l in @($text -split "`r?`n" | Where-Object { $_ -match '^probe-stale' })) { Log $l.Trim() }
    $code
}
# Decision 6, app side: the product route plays, and 20 s in the session tool
# calls virtualCable.beginMaintenance, runs the helper, then
# virtualCable.endMaintenance (m03_cable_session --maintenance-*). The tool
# exits 0 only if the route ends where it should: running again after a
# resume, stopped after a removal. Returns the helper's exit code.
function Invoke-MaintenanceRoute([string] $Arguments, [string] $Name, [bool] $Resume = $true, [int] $Seconds = 120) {
    $result = Join-Path $outDir "$Name.json"
    # No spaces in these paths or arguments, so cmd /c needs no quotes.
    $command = "$helper $Arguments --result $result"
    $o = Join-Path $outDir "$Name-session.txt"
    $toolArgs = @('--seconds', [string]$Seconds, '--maintenance-at-s', '20', '--maintenance-command', "`"$command`"", '--maintenance-resume', $(if ($Resume) { 'true' } else { 'false' }))
    $since = (Get-Date).AddSeconds(-1)
    $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
    try {
        $p = Start-Process $session -ArgumentList $toolArgs -PassThru -WindowStyle Hidden -RedirectStandardOutput $o `
            -RedirectStandardError (Join-Path $outDir "$Name-session-stderr.txt")
        $null = $p.Handle
        if (-not $p.WaitForExit(($Seconds + 900) * 1000)) { Stop-Process -Id $p.Id -Force; Log "${Name}: session tool did not end; stopped" }
    } finally { Remove-Item Env:\AUDIOROUTER_ALLOW_TEST_DRIVER -ErrorAction SilentlyContinue }
    $count = Save-PnpEvents $since $Name
    Save-DeviceState $Name
    $text = Get-Content -LiteralPath $o -Raw -ErrorAction SilentlyContinue
    $json = if (Test-Path $result) { try { Get-Content $result -Raw | ConvertFrom-Json } catch { $null } } else { $null }
    $code = if ($json) { [int]$json.exitCode } else { -1 }
    foreach ($pattern in '(?m)^maintenance (begin|end) .*$', '(?m)^maintenance command exit .*$', '(?m)^state timeline: .*$', '(?m)^route stopped after the removal.*$') {
        foreach ($m in [regex]::Matches([string]$text, $pattern)) { Log "${Name}: $($m.Value.Trim())" }
    }
    $final = ([regex]::Match([string]$text, '(?m)^final cableRoute=(.*)$')).Groups[1].Value
    $blocks = [regex]::Matches([string]$text, '"blockFrames":(\d+)') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique
    Log "${Name}: helper exit $code, restartRequired $(if ($json) { $json.restartRequired }); session tool exit $($p.ExitCode); $count Kernel-PnP events; blockFrames seen $($blocks -join ',')"
    Save-Json "$Name-summary.json" ([ordered]@{ helperExit = $code; restartRequired = $(if ($json) { $json.restartRequired }); toolExit = $p.ExitCode; finalRoute = $final; blockFrames = @($blocks) })
    if ($p.ExitCode -ne 0) { throw "the route did not end as expected (session tool exit $($p.ExitCode)); helper exit $code" }
    $code
}
# Start the product route A->B and wait until it runs. Returns the process.
function Start-ProductRoute([string] $Name) {
    $o = Join-Path $outDir "$Name-session.txt"
    $p = Start-Process $session -ArgumentList @('--seconds', '300') -PassThru -WindowStyle Hidden -RedirectStandardOutput $o `
        -RedirectStandardError (Join-Path $outDir "$Name-session-stderr.txt")
    $null = $p.Handle
    $until = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $until -and -not $p.HasExited -and -not ((Get-Content $o -Raw -ErrorAction SilentlyContinue) -match 'progress \d+ ms: cableRoute=\{[^\r\n]*"state":"running"')) { Start-Sleep 2 }
    if ($p.HasExited) { throw "the route ended before the helper ran (exit $($p.ExitCode))" }
    Log "product route pid $($p.Id) running (bridge leases only, no endpoint client)"
    $p
}
# Run a helper command while the product route plays, then record how the
# route took the device restart (its last progress line) and end it.
function Invoke-HelperUnderRoute([string[]] $Arguments, [string] $Name) {
    $p = Start-ProductRoute $Name
    $since = (Get-Date).AddSeconds(-1)
    $r = Invoke-Helper $Arguments $Name
    Start-Sleep 5
    $count = Save-PnpEvents $since $Name
    Save-DeviceState $Name
    Start-Sleep 20
    $o = Join-Path $outDir "$Name-session.txt"
    $last = @((Get-Content $o -ErrorAction SilentlyContinue) | Where-Object { $_ -match '^progress' }) | Select-Object -Last 1
    $state = if ($p.HasExited) { "ended by itself, exit $($p.ExitCode)" } else { 'still running' }
    Log "${Name}: route $state 25 s after 'helper $($Arguments -join ' ')' (exit $($r.Code), $count Kernel-PnP events); last progress: $last"
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force; $null = $p.WaitForExit(15000) }
    $r.Code
}
# Runs one of the bundle's cable runners from C:\ar\<Bundle>. They copy their
# evidence zip to Z:\<Bundle>, so the share is mapped first; the zip is also
# copied to this phase's results folder.
function Invoke-BundleRunner([string] $Script, [string[]] $Arguments, [string] $Name, [int] $TimeoutMinutes) {
    if (-not (Test-Path -LiteralPath 'Z:\')) { & net.exe use Z: $share /persistent:no | Out-Null }
    if (-not (Test-Path -LiteralPath "Z:\$Bundle" -PathType Container)) { throw "Z:\$Bundle is not reachable" }
    $before = @(Get-ChildItem -LiteralPath $local -Filter '*.zip' -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    $o = Join-Path $outDir "$Name.txt"
    $e = Join-Path $outDir "$Name-stderr.txt"
    $argText = (@('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $local $Script)) + $Arguments | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
    Log "${Name}: $Script $($Arguments -join ' ')"
    $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $argText -WorkingDirectory $local -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $o -RedirectStandardError $e
    $null = $p.Handle
    if (-not $p.WaitForExit($TimeoutMinutes * 60000)) {
        Log "${Name}: still running after $TimeoutMinutes min; stopped"
        Stop-Process -Id $p.Id -Force
        foreach ($n in 'm00-probe', 'm03_bridge_tone', 'm03_cable_session') { Get-Process -Name $n -ErrorAction SilentlyContinue | Stop-Process -Force }
        $code = -1
    } else { $code = $p.ExitCode }
    $zips = @(Get-ChildItem -LiteralPath $local -Filter '*.zip' -ErrorAction SilentlyContinue | Where-Object { $before -notcontains $_.Name })
    foreach ($z in $zips) { Copy-Item -LiteralPath $z.FullName -Destination $outDir -Force }
    $text = if (Test-Path -LiteralPath $o) { Get-Content -LiteralPath $o -Raw } else { '' }
    $err = if (Test-Path -LiteralPath $e) { (Get-Content -LiteralPath $e -Raw) } else { '' }
    $last = @(($text + "`n" + $err) -split "`r?`n" | Where-Object { $_.Trim() }) | Select-Object -Last 3
    Log "${Name}: exit $code; zips $(@($zips | ForEach-Object { $_.Name }) -join ', '); last: $($last -join ' | ')"
    [pscustomobject]@{ Code = $code; Text = $text; Error = $err; Zips = @($zips | ForEach-Object { $_.Name }) }
}
function Assert-SixteenCables {
    foreach ($i in 0..15) {
        $letter = [string][char](65 + $i)
        $null = Get-EndpointIndex 'render' "AudioRouter Cable $letter Input"
        $null = Get-EndpointIndex 'capture' "AudioRouter Cable $letter Output"
    }
    Log 'all 16 cables enumerate (32 endpoints)'
}
$marker = Join-Path $outDir "done-$Phase.txt"
try {
    Log "start; bundle $Bundle; computer $env:COMPUTERNAME"
    switch ($Phase) {
        { $_ -in 'install', 'reinstall' } {
            if ($Phase -eq 'install') {
                powercfg /change monitor-timeout-ac 0; powercfg /change standby-timeout-ac 0
                robocopy "$share\$Bundle" $local /MIR /NFL /NDL /NP /NJH /XF *.zip round2-state.json round2-ab-rows.jsonl pool-tags.csv | Out-Null
                Log "bundle driver SYS $((Get-FileHash "$local\driver\audioroutervirtual.sys").Hash)"
                if ((Run-Check 'preflight').Code -ne 0) { throw 'preflight failed' }
            }
            $ins = Run-Check 'install'
            if ($ins.Code -ne 0 -and $ins.Text -notmatch 'exit 5') { throw "install failed ($($ins.Code))" }
            Set-Content $marker $(if ($ins.Text -match 'exit 5') { 'ok restart' } else { 'ok' })
        }
        # The matrix is three phases so a count change that asks for a restart
        # (2026-12-01: set-cables 16 within a second of the cables step's last
        # set-cables 2 returned exit 5) gets one, with its Kernel-PnP events kept.
        'cables' {
            Assert-Identity
            if ((Run-Check 'status').Code -ne 0) { throw 'status failed' }
            $cables = Run-Check 'cables'
            if ($cables.Code -ne 0) { throw "cables step failed ($($cables.Code))" }
            Start-Sleep 30
            $code = Invoke-CountChange 16 'cables-set-16'
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: set-cables 16 exit $code" })
        }
        'high' {
            Assert-Identity
            $results = [ordered]@{}
            # The tone tool needs an app playing into the render cable and one
            # recording the capture cable (its primed block must be consumed).
            $ri = Get-EndpointIndex 'render' 'AudioRouter Cable I Input'
            $ci = Get-EndpointIndex 'capture' 'AudioRouter Cable P Output'
            $capFile = 'C:\ar\matrix-cableP.raw'
            $f1 = Start-Process $probe -ArgumentList @('tone', '60000', $ri) -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $outDir 'tone-i-p-feed-render.txt')
            $f2 = Start-Process $probe -ArgumentList @('capture-file', $ci, '60000', $capFile) -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $outDir 'tone-i-p-feed-capture.txt')
            Start-Sleep 3
            $o = Join-Path $outDir 'tone-i-p.txt'
            $p = Start-Process $tone -ArgumentList @('--seconds', '30', '--render-bus', 'cable-i', '--capture-bus', 'cable-p', '--discard') -PassThru -WindowStyle Hidden `
                -RedirectStandardOutput $o -RedirectStandardError (Join-Path $outDir 'tone-i-p-stderr.txt')
            $null = $p.Handle
            if (-not $p.WaitForExit(120000)) { Stop-Process -Id $p.Id -Force }
            foreach ($f in $f1, $f2) { if (-not $f.WaitForExit(60000)) { Stop-Process -Id $f.Id -Force } }
            $capBytes = if (Test-Path $capFile) { (Get-Item $capFile).Length } else { 0 }
            Remove-Item $capFile -ErrorAction SilentlyContinue
            $t = Get-Content -LiteralPath $o -Raw
            $results.toneIP = [ordered]@{ exit = $p.ExitCode; layout = ([regex]::Match($t, '(?m)^bridge layout: .*$')).Value.Trim()
                beforeClose = ([regex]::Match($t, '(?m)^reserved nonzero bytes before CLOSE: .*$')).Value.Trim(); cablePCaptureBytes = $capBytes }
            Log "tone cable-i/cable-p exit $($p.ExitCode) layout '$($results.toneIP.layout)'"
            $results.routeOP = Invoke-Route 'o-p' 'cable-o' 'cable-p' 'AudioRouter Cable O Input' 'AudioRouter Cable P Output'
            Start-Sleep 30
            $code = Invoke-CountChange 2 'high-set-2'
            $results.set2 = $code
            Save-Json 'matrix-high.json' $results
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: set-cables 2 exit $code" })
        }
        'routes' {
            Assert-Identity
            $results = [ordered]@{}
            $results.routeAB1 = Invoke-Route 'a-b-1' 'cable-a' 'cable-b' 'AudioRouter Cable A Input' 'AudioRouter Cable B Output'
            $results.routeAB2 = Invoke-Route 'a-b-2' 'cable-a' 'cable-b' 'AudioRouter Cable A Input' 'AudioRouter Cable B Output'
            Save-Json 'matrix-routes.json' $results
            Set-Content $marker 'ok'
        }
        'rm-none' {
            Assert-Identity
            if (Get-Process -Name 'm00-probe', 'm03_bridge_tone', 'm03_cable_session' -ErrorAction SilentlyContinue) { throw 'an audio test process is running' }
            $code = Invoke-Removal 'rm-none'
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: remove exit $code" })
        }
        'rm-wasapi' {
            Assert-Identity
            $ri = Get-EndpointIndex 'render' 'AudioRouter Cable A Input'
            $f = Start-Process $probe -ArgumentList @('tone', '300000', $ri) -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $outDir 'rm-wasapi-feeder.txt')
            Start-Sleep 8
            if ($f.HasExited) { throw "the WASAPI client ended before the removal (exit $($f.ExitCode))" }
            Log "WASAPI client pid $($f.Id) plays into Cable A Input"
            $code = Invoke-Removal 'rm-wasapi'
            if (-not $f.WaitForExit(30000)) { Stop-Process -Id $f.Id -Force; Log 'WASAPI client still running 30 s after the removal; stopped' }
            else { Log "WASAPI client ended by itself, exit $($f.ExitCode)" }
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: remove exit $code" })
        }
        'rm-route' {
            Assert-Identity
            $o = Join-Path $outDir 'rm-route-session.txt'
            $p = Start-Process $session -ArgumentList @('--seconds', '300') -PassThru -WindowStyle Hidden -RedirectStandardOutput $o `
                -RedirectStandardError (Join-Path $outDir 'rm-route-session-stderr.txt')
            $null = $p.Handle
            $until = (Get-Date).AddSeconds(60)
            while ((Get-Date) -lt $until -and -not $p.HasExited -and -not ((Get-Content $o -Raw -ErrorAction SilentlyContinue) -match 'progress \d+ ms: cableRoute=\{[^\r\n]*"state":"running"')) { Start-Sleep 2 }
            if ($p.HasExited) { throw "the route ended before the removal (exit $($p.ExitCode))" }
            Log "product route pid $($p.Id) running (bridge leases only, no endpoint client)"
            $code = Invoke-Removal 'rm-route'
            if (-not $p.WaitForExit(60000)) { Stop-Process -Id $p.Id -Force; Log 'route still running 60 s after the removal; stopped' }
            else { Log "route ended by itself, exit $($p.ExitCode)" }
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: remove exit $code" })
        }
        'up-none' {
            Assert-Identity
            if (Get-Process -Name 'm00-probe', 'm03_bridge_tone', 'm03_cable_session' -ErrorAction SilentlyContinue) { throw 'an audio test process is running' }
            Set-UpdateMarker (Invoke-Update 'up-none')
        }
        'up-wasapi' {
            Assert-Identity
            $ri = Get-EndpointIndex 'render' 'AudioRouter Cable A Input'
            $f = Start-Process $probe -ArgumentList @('tone', '300000', $ri) -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $outDir 'up-wasapi-feeder.txt')
            $null = $f.Handle
            Start-Sleep 8
            if ($f.HasExited) { throw "the WASAPI client ended before the update (exit $($f.ExitCode))" }
            Log "WASAPI client pid $($f.Id) plays into Cable A Input"
            $code = Invoke-Update 'up-wasapi'
            if (-not $f.WaitForExit(30000)) { Stop-Process -Id $f.Id -Force; Log 'WASAPI client still running 30 s after the update; stopped' }
            else { Log "WASAPI client ended by itself, exit $($f.ExitCode)" }
            Set-UpdateMarker $code
        }
        'up-route' {
            Assert-Identity
            $o = Join-Path $outDir 'up-route-session.txt'
            $p = Start-Process $session -ArgumentList @('--seconds', '300') -PassThru -WindowStyle Hidden -RedirectStandardOutput $o `
                -RedirectStandardError (Join-Path $outDir 'up-route-session-stderr.txt')
            $null = $p.Handle
            $until = (Get-Date).AddSeconds(60)
            while ((Get-Date) -lt $until -and -not $p.HasExited -and -not ((Get-Content $o -Raw -ErrorAction SilentlyContinue) -match 'progress \d+ ms: cableRoute=\{[^\r\n]*"state":"running"')) { Start-Sleep 2 }
            if ($p.HasExited) { throw "the route ended before the update (exit $($p.ExitCode))" }
            Log "product route pid $($p.Id) running (bridge leases only, no endpoint client)"
            $code = Invoke-Update 'up-route'
            if (-not $p.WaitForExit(60000)) { Stop-Process -Id $p.Id -Force; Log 'route still running 60 s after the update; stopped' }
            else { Log "route ended by itself, exit $($p.ExitCode)" }
            Set-UpdateMarker $code
        }
        # 2026-12-02: up-route asked for a restart (exit 5, no veto event) where
        # rm-route did not. Is it the route's open bridge handle? up-handle holds
        # only a bare control-device handle (no lease) during the update;
        # up-route-stopped starts the route and ends it before the update.
        'up-handle' {
            Assert-Identity
            $fuzzer = Join-Path $local 'tools\m03-bridge-fuzz.exe'
            $before = (Get-EndpointMatch 'render' 'AudioRouter Cable A Input').Groups[2].Value
            Set-Content -LiteralPath (Join-Path $outDir 'up-handle-endpoint-before.txt') $before
            $result = Join-Path $outDir 'up-handle-update.json'
            # No spaces in these paths, so cmd /c needs no quotes.
            $command = "$helper update --package $(Join-Path $local 'driver-next') --result $result"
            $since = (Get-Date).AddSeconds(-1)
            $env:AUDIOROUTER_ALLOW_TEST_DRIVER = '1'
            try { $text = & $fuzzer --probe-stale-open $command 2>&1 | Out-String; $probeExit = $LASTEXITCODE }
            finally { Remove-Item Env:\AUDIOROUTER_ALLOW_TEST_DRIVER -ErrorAction SilentlyContinue }
            Set-Content -LiteralPath (Join-Path $outDir 'up-handle-probe.txt') $text
            Start-Sleep 5
            $count = Save-PnpEvents $since 'up-handle'
            Save-DeviceState 'up-handle'
            $json = if (Test-Path $result) { try { Get-Content $result -Raw | ConvertFrom-Json } catch { $null } } else { $null }
            $code = if ($json) { [int]$json.exitCode } else { -1 }
            $restartLine = ([regex]::Match($text, 'restart command exit (-?\d+)')).Groups[1].Value
            Log "up-handle: bare bridge handle held during the update; helper exit $code (cmd exit $restartLine), restartRequired $(if ($json) { $json.restartRequired }); probe exit $probeExit; $count Kernel-PnP events"
            foreach ($l in @($text -split "`r?`n" | Where-Object { $_ -match '^probe-stale' })) { Log $l.Trim() }
            Set-UpdateMarker $code
        }
        'up-route-stopped' {
            Assert-Identity
            $o = Join-Path $outDir 'up-route-stopped-session.txt'
            $p = Start-Process $session -ArgumentList @('--seconds', '300') -PassThru -WindowStyle Hidden -RedirectStandardOutput $o `
                -RedirectStandardError (Join-Path $outDir 'up-route-stopped-session-stderr.txt')
            $null = $p.Handle
            $until = (Get-Date).AddSeconds(60)
            while ((Get-Date) -lt $until -and -not $p.HasExited -and -not ((Get-Content $o -Raw -ErrorAction SilentlyContinue) -match 'progress \d+ ms: cableRoute=\{[^\r\n]*"state":"running"')) { Start-Sleep 2 }
            if ($p.HasExited) { throw "the route ended before it could be stopped (exit $($p.ExitCode))" }
            Log "product route pid $($p.Id) running; ending it before the update"
            Stop-Process -Id $p.Id -Force
            $null = $p.WaitForExit(15000)
            Start-Sleep 3
            if (Get-Process -Name 'm00-probe', 'm03_bridge_tone', 'm03_cable_session' -ErrorAction SilentlyContinue) { throw 'an audio test process is still running' }
            Set-UpdateMarker (Invoke-Update 'up-route-stopped')
        }
        # 2026-12-03 (decision 6): do set-cables and configure ask for a restart
        # while a bridge handle or a product route is open, as update does?
        # MaxLeaseMs defaults to 60000; these values keep every route valid.
        'cfg-handle-count' {
            Assert-Identity
            Set-UpdateMarker (Invoke-HelperUnderHandle 'set-cables --count 4' 'cfg-handle-count') 'set-cables'
        }
        'cfg-handle-param' {
            Assert-Identity
            Set-UpdateMarker (Invoke-HelperUnderHandle 'configure --param MaxLeaseMs=59000' 'cfg-handle-param') 'configure'
        }
        'cfg-route-count' {
            Assert-Identity
            Set-UpdateMarker (Invoke-HelperUnderRoute @('set-cables', '--count', '2') 'cfg-route-count') 'set-cables'
        }
        'cfg-route-param' {
            Assert-Identity
            Set-UpdateMarker (Invoke-HelperUnderRoute @('configure', '--param', 'MaxLeaseMs=60000') 'cfg-route-param') 'configure'
        }
        # Controls: the same commands with no client, after a route has ended.
        'cfg-stopped' {
            Assert-Identity
            $p = Start-ProductRoute 'cfg-stopped'
            Stop-Process -Id $p.Id -Force
            $null = $p.WaitForExit(15000)
            Start-Sleep 3
            if (Get-Process -Name 'm00-probe', 'm03_bridge_tone', 'm03_cable_session' -ErrorAction SilentlyContinue) { throw 'an audio test process is still running' }
            Set-UpdateMarker (Invoke-CountChange 3 'cfg-stopped-count') 'set-cables'
        }
        'cfg-none-param' {
            Assert-Identity
            $since = (Get-Date).AddSeconds(-1)
            $r = Invoke-Helper @('configure', '--param', 'MaxLeaseMs=58000') 'cfg-none-param'
            Start-Sleep 5
            $count = Save-PnpEvents $since 'cfg-none-param'
            Log "cfg-none-param exit $($r.Code); $count Kernel-PnP events saved"
            Set-UpdateMarker $r.Code 'configure'
        }
        # Decision 6, app side (see Invoke-MaintenanceRoute). Pass: the helper
        # returns 0 and the route plays again (stops after mw-remove).
        'mw-count' {
            Assert-Identity
            Set-UpdateMarker (Invoke-MaintenanceRoute 'set-cables --count 4' 'mw-count') 'set-cables'
        }
        'mw-lowlat' {
            # The app's low-latency switch; the route must reopen at the new
            # block size.
            Assert-Identity
            Set-UpdateMarker (Invoke-MaintenanceRoute 'configure --param DefaultPeriodFrames=128' 'mw-lowlat') 'configure'
        }
        'mw-update' {
            Assert-Identity
            Set-UpdateMarker (Invoke-MaintenanceRoute "update --package $(Join-Path $local 'driver-next')" 'mw-update' $true 180) 'update'
        }
        'mw-remove' {
            Assert-Identity
            Set-UpdateMarker (Invoke-MaintenanceRoute 'remove' 'mw-remove' $false) 'remove'
        }
        'after-up' {
            # Runs once per update case; the time tag keeps each run's files.
            $tag = "after-up-$(Get-Date -Format 'HHmmss')"
            Assert-Identity 'driver-next'
            $next = Get-Content -LiteralPath (Join-Path $local 'driver-next\package.json') -Raw | ConvertFrom-Json
            $status = Invoke-Helper @('status') "$tag-status"
            $found = if ($status.Json) { [string]$status.Json.installedDriverVersion } else { '' }
            Log "status installedDriverVersion '$found', expected '$($next.driverVersion)'"
            if ($found -ne $next.driverVersion) { throw "the updated driver reports '$found', not $($next.driverVersion)" }
            $after = (Get-EndpointMatch 'render' 'AudioRouter Cable A Input').Groups[2].Value
            # A route failure is recorded, not thrown: the removal must still run
            # so the next update case starts from a clean 0.2.9 install.
            $route = $null
            try { $route = Invoke-Route "$tag-a-b" 'cable-a' 'cable-b' 'AudioRouter Cable A Input' 'AudioRouter Cable B Output' }
            catch { Log "route on the updated driver failed to run: $($_.Exception.Message)" }
            $routePass = [bool]($route -and $route.layoutsMinor2ReservedZero -ge 4 -and [double]$route.toneFraction -gt 0)
            Log "route on the updated driver: $(if ($routePass) { 'PASS' } else { 'FAIL' })"
            $code = Invoke-Removal $tag
            # What the removal left in the driver store: a leftover 0.2.10
            # package would be chosen by the next reinstall (higher DriverVer).
            $store = (& pnputil.exe /enum-drivers | Out-String) -split '(\r?\n){2,}' | Where-Object { $_ -match 'audioroutervirtual' }
            Set-Content -LiteralPath (Join-Path $outDir "$tag-driver-store.txt") ($store -join "`r`n`r`n")
            Log "$(@($store).Count) audioroutervirtual package(s) left in the driver store"
            Save-Json "$tag.json" ([ordered]@{ driverVersion = $found; cableAInputIdAfter = $after; routePass = $routePass; route = $route; removeExit = $code; storePackagesLeft = @($store).Count })
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: remove exit $code" })
        }
        'fuzz-smoke' {
            # 2026-12-02: the --cables fuzzer had never run; check it leases all
            # 16 cables (without Verifier) before the long Verifier block uses it.
            Assert-Identity
            if ((Invoke-CountChange 16 'fuzz-smoke-set-16') -ne 0) { throw 'set-cables 16 did not finish without a restart' }
            Start-Sleep 30
            $fz = Run-Check 'fuzz-plain' @('-FuzzSeconds', '120', '-FuzzCables', '16', '-FuzzWorkers', '8')
            $lines = @($fz.Text -split "`r?`n" | Where-Object { $_ -match 'leases per cable|cables leased|complete calls' })
            foreach ($l in $lines) { Log "fuzz-smoke: $($l.Trim())" }
            Save-Json 'fuzz-smoke.json' ([ordered]@{ exit = $fz.Code; lines = $lines })
            Start-Sleep 30
            $code = Invoke-CountChange 2 'fuzz-smoke-set-2'
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: set-cables 2 exit $code" })
        }
        'quiet' {
            Assert-Identity
            $o = Join-Path $outDir 'quiet-guest.txt'
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $local 'quiet-guest.ps1') -Apply -SettleSeconds 600 *> $o
            $code = $LASTEXITCODE
            Log "quiet-guest -Apply exit $code; last: $((@(Get-Content -LiteralPath $o -ErrorAction SilentlyContinue) | Select-Object -Last 2) -join ' | ')"
            Set-Content $marker $(if ($code -eq 0) { 'ok' } else { "error: quiet-guest exit $code" })
        }
        { $_ -in 'cables16', 'cables2' } {
            Assert-Identity
            $count = if ($Phase -eq 'cables16') { 16 } else { 2 }
            $code = Invoke-CountChange $count "$Phase-set"
            if ($code -eq 0 -and $count -eq 16) { Assert-SixteenCables }
            Set-Content $marker $(if ($code -eq 5) { 'ok restart' } elseif ($code -eq 0) { 'ok' } else { "error: set-cables $count exit $code" })
        }
        { $_ -in 'bitexact16', 'bitexactab' } {
            Assert-Identity
            if ($Phase -eq 'bitexact16') { Assert-SixteenCables }
            $rows = @()
            $groups = if ($Phase -eq 'bitexact16') { 0..7 } else { 0, 0, 0 }
            foreach ($i in $groups) {
                $first = [string][char](65 + 2 * $i); $second = [string][char](66 + 2 * $i)
                foreach ($pair in @(@($first, $second), @($second, $first))) {
                    $r = Invoke-BundleRunner 'run-cable-bitexact.ps1' @('-Channels', '2', '-Seconds', '10', '-Render', $pair[0], '-Capture', $pair[1]) "bitexact-$($pair[0])-to-$($pair[1])" 5
                    $verdict = ([regex]::Match($r.Text, '(?m)^2 channels, float32: (PASS|FAIL)')).Groups[1].Value
                    $samples = ([regex]::Match($r.Text, '(?m)^  samples: .*$')).Value.Trim()
                    $rows += [pscustomobject]@{ Render = $pair[0]; Capture = $pair[1]; Exit = $r.Code; Verdict = $verdict; Samples = $samples; Zips = $r.Zips }
                    Save-Json "$Phase-progress.json" $rows
                }
            }
            $passed = @($rows | Where-Object { $_.Exit -eq 0 -and $_.Verdict -eq 'PASS' }).Count
            Log "${Phase}: $passed of $($rows.Count) routes bit-exact"
            Save-Json "$Phase.json" $rows
            Set-Content $marker $(if ($passed -eq $rows.Count) { 'ok' } else { "error: $Phase $passed of $($rows.Count) passed" })
        }
        { $_ -in 'iso16', 'iso16q' } {
            Assert-Identity
            Assert-SixteenCables
            $sec = if ($Phase -eq 'iso16q') { '1' } else { '5' }
            $r = Invoke-BundleRunner 'run-cable-isolation-matrix.ps1' @('-Cables', '16', '-Seconds', $sec) $Phase 70
            $pass = @([regex]::Matches($r.Text, '(?m)^cable-[A-P]-to-[A-P]: PASS')).Count
            $fail = @([regex]::Matches($r.Text, '(?m)^cable-[A-P]-to-[A-P]: FAIL.*$') | ForEach-Object { $_.Value.Trim() })
            Save-Json "$Phase.json" ([ordered]@{ exit = $r.Code; pass = $pass; fail = $fail; zips = $r.Zips })
            Log "${Phase}: $pass of 240 pairs passed; failures: $($fail -join '; ')"
            Set-Content $marker $(if ($r.Code -eq 0 -and $pass -eq 240) { 'ok' } else { "error: $Phase exit $($r.Code), $pass of 240 passed" })
        }
        { $_ -match '^cont2([fr][0-3]|q)$' } {
            Assert-Identity
            Assert-SixteenCables
            $dir = if ($Phase -like 'cont2r*') { 'reverse' } else { 'forward' }
            $group = if ($Phase -eq 'cont2q') { 0 } else { [int][string]$Phase[-1] }
            $min = if ($Phase -eq 'cont2q') { 2 } else { 60 }
            $r = Invoke-BundleRunner 'run-cable-continuity.ps1' @('-Cables', '16', '-RouteCount', '2', '-FirstPair', [string](2 * $group), '-Direction', $dir, '-Minutes', [string]$min) $Phase ($min + 12)
            Save-Json "$Phase.json" ([ordered]@{ exit = $r.Code; direction = $dir; group = $group; minutes = $min; zips = $r.Zips
                    lines = @($r.Text -split "`r?`n" | Where-Object { $_ -match '-to-.*lost|Event causes|PASS|FAIL' } | Select-Object -Last 20) })
            Set-Content $marker $(if ($r.Code -eq 0) { 'ok' } else { "error: $Phase exit $($r.Code)" })
        }
        { $_ -in 'cont16f', 'cont16r', 'cont16q' } {
            Assert-Identity
            Assert-SixteenCables
            $dir = if ($Phase -eq 'cont16r') { 'reverse' } else { 'forward' }
            $min = if ($Phase -eq 'cont16q') { 2 } else { 60 }
            $r = Invoke-BundleRunner 'run-cable-continuity.ps1' @('-Cables', '16', '-Direction', $dir, '-Minutes', [string]$min) $Phase ($min + 12)
            Save-Json "$Phase.json" ([ordered]@{ exit = $r.Code; direction = $dir; minutes = $min; zips = $r.Zips
                    lines = @($r.Text -split "`r?`n" | Where-Object { $_ -match '-to-|impulse|loss|corrupt|PASS|FAIL' } | Select-Object -Last 40) })
            Set-Content $marker $(if ($r.Code -eq 0) { 'ok' } else { "error: $Phase exit $($r.Code)" })
        }
    }
    $bug = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; Id = 1001, 41 } -ErrorAction SilentlyContinue |
        Where-Object { $_.ProviderName -like '*BugCheck*' -or $_.ProviderName -like '*Kernel-Power*' -or $_.ProviderName -like '*WER-SystemErrorReporting*' })
    $dumps = @(Get-ChildItem C:\Windows\Minidump, C:\Windows\MEMORY.DMP -ErrorAction SilentlyContinue)
    Log "bugcheck/unexpected-power events since install image: $($bug.Count); dumps $($dumps.Count)"
    Log 'done'
} catch {
    Log "ERROR: $($_.Exception.Message)"
    Set-Content $marker "error: $($_.Exception.Message)"
}
