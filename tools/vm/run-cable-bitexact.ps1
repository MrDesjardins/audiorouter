<# Guest-only sample check of the product cable route at N channels (WP-09b): the probe
   renders deterministic noise into Cable A Input at its negotiated shared mix format
   and compares Cable B Output sample for sample (float32) or against a one-LSB limit
   (PCM16/PCM24-in-32), while the product route
   (m03_cable_session --channels N: identity map, multichannel direct mapping when N != 2)
   carries it. Both cables' Windows formats must already be N channels, 48 kHz (Sound
   settings); the run refuses to judge otherwise. Diagnostic only, never qualification.
   -Render and -Capture pick other cables (letters A-P, default A and B); the cable
   count must already include them. #>
[CmdletBinding()]
param([ValidateRange(1, 8)][int] $Channels = 8,
    [ValidateSet(44100,48000,96000)][int] $Rate = 48000,
    [ValidateSet(0,16,24,32)][int] $PcmBits = 0,
    [ValidateRange(5, 60)][int] $Seconds = 20,
    [ValidatePattern('^[A-Pa-p]$')][string] $Render = 'A',
    [ValidatePattern('^[A-Pa-p]$')][string] $Capture = 'B')
$ErrorActionPreference = 'Stop'
$Render = $Render.ToUpper(); $Capture = $Capture.ToUpper()
if ($Render -eq $Capture) { throw 'Use two different cables for -Render and -Capture.' }
$bundle = [IO.Path]::GetFullPath($PSScriptRoot).TrimEnd('\')
if ($env:COMPUTERNAME -ine 'AR-DriverTest' -or $bundle -notlike 'C:\ar\*') { throw 'Run inside AR-DriverTest from the copied bundle under C:\ar.' }
. (Join-Path $bundle 'paired-trace-support.ps1')
. (Join-Path $bundle 'repo\tests\acceptance\m03-driver-vm-support.ps1')
Assert-PairedTraceAdministrator
Assert-PairedTraceBundle $bundle
if (Get-Process -Name 'm03_bridge_tone','m03_cable_session','m03_direct_audio','m00-probe' -ErrorAction SilentlyContinue) { throw 'Another audio test is running. Wait for it to end.' }
$peer = Join-Path 'Z:\' (Split-Path -Leaf $bundle)
if (-not (Test-Path -LiteralPath $peer -PathType Container)) { throw 'Copy the complete bundle from Z: first; evidence destination is missing.' }
$probe = Join-Path $bundle 'tools\m00-probe.exe'
$quality = Join-Path $bundle 'tools\m03-cable-quality.exe'
$cableSession = Join-Path $bundle 'tools\m03_cable_session.exe'
if (-not (Test-Path -LiteralPath $cableSession)) { throw 'This bundle has no m03_cable_session.exe.' }
if (-not (Test-Path -LiteralPath $quality)) { throw 'This bundle has no m03-cable-quality.exe analyzer.' }
$formatLabel = if ($PcmBits -eq 0) { 'float32' } else { "pcm$PcmBits" }
$pairLabel = if ($Render -eq 'A' -and $Capture -eq 'B') { '' } else { "$($Render.ToLower())$($Capture.ToLower())-" }
$run = "bitexact-$pairLabel$formatLabel-$Rate" + 'hz-' + "$Channels" + 'ch-' + [Guid]::NewGuid().ToString('N')
$evidence = Join-Path 'C:\ar\evidence' $run
New-Item -ItemType Directory -Path $evidence | Out-Null
$powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$failure = $null
$route = $null
$result = $null
function Get-ProbeValue([string] $Text, [string] $Name) {
    $match = [regex]::Match($Text, "(?m)\b$([regex]::Escape($Name))=(-?[0-9.]+)")
    if ($match.Success) { return [double]$match.Groups[1].Value }
    return $null
}
try {
    Write-Host "Cable sample capture (product route, Cable $Render to Cable $Capture, $Channels channels, $formatLabel): $Seconds s of noise. No manual playback needed."
    $status = Invoke-DriverVmProcess -Executable $powershell -Arguments @('-NoProfile','-ExecutionPolicy','Bypass','-File',(Join-Path $bundle 'vm-checks.ps1'),'-Step','status') `
        -Stdout (Join-Path $evidence 'status.txt') -Stderr (Join-Path $evidence 'status-stderr.txt') -TimeoutSeconds 60
    if ($status.Code -ne 0) { throw 'Installed-driver status failed. No audio test started.' }
    $inventory = Invoke-DriverVmProcess -Executable $probe -Arguments @('inventory') -Stdout (Join-Path $evidence 'inventory.txt') `
        -Stderr (Join-Path $evidence 'inventory-stderr.txt') -TimeoutSeconds 20
    $inventoryText = Get-Content -LiteralPath (Join-Path $evidence 'inventory.txt') -Raw
    $renderMatch = [regex]::Matches($inventoryText, ('(?m)^render\[(\d+)\] name=AudioRouter Cable ' + $Render + ' Input \(AudioRouter Virtual Cable\) id='))
    $captureMatch = [regex]::Matches($inventoryText, ('(?m)^capture\[(\d+)\] name=AudioRouter Cable ' + $Capture + ' Output \(AudioRouter Virtual Cable\) id='))
    if ($inventory.Code -ne 0 -or $renderMatch.Count -ne 1 -or $captureMatch.Count -ne 1) { throw "Expected exactly one Cable $Render Input and one Cable $Capture Output; no audio test started." }
    $routeOut = Join-Path $evidence 'route.txt'
    $route = Start-Process -FilePath $cableSession -ArgumentList ((@('--render-bus',"cable-$($Render.ToLower())",'--capture-bus',"cable-$($Capture.ToLower())",'--channels',[string]$Channels,'--seconds',[string]($Seconds + 15)) | ForEach-Object { ConvertTo-DriverProcessArgument $_ }) -join ' ') `
        -WindowStyle Hidden -PassThru -RedirectStandardOutput $routeOut -RedirectStandardError (Join-Path $evidence 'route-stderr.txt')
    $null = $route.Handle
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (-not ((Test-Path -LiteralPath $routeOut) -and ((Get-Content -LiteralPath $routeOut -Raw) -match 'cable route running'))) {
        if ($route.HasExited) { throw "The route exited before it ran (exit $($route.ExitCode)); see route-stderr.txt." }
        if ($watch.Elapsed.TotalSeconds -ge 15) { throw 'Route readiness timed out.' }
        Start-Sleep -Milliseconds 50
    }
    Start-Sleep -Milliseconds 1500
    $measured = Invoke-DriverVmProcess -Executable $probe -Arguments @('cable-bitexact',[string]$Seconds,$renderMatch[0].Groups[1].Value,$captureMatch[0].Groups[1].Value,$evidence) `
        -Stdout (Join-Path $evidence 'probe.txt') -Stderr (Join-Path $evidence 'probe-stderr.txt') -TimeoutSeconds ($Seconds + 60)
    if (-not $route.WaitForExit(($Seconds + 60) * 1000)) { throw 'The route did not finish within its watchdog.' }
    $probeText = Get-Content -LiteralPath (Join-Path $evidence 'probe.txt') -Raw
    $referenceWav = Join-Path $evidence 'cable-bitexact-reference.wav'
    $captureWav = Join-Path $evidence 'cable-bitexact-capture.wav'
    if (-not (Test-Path -LiteralPath $referenceWav) -or -not (Test-Path -LiteralPath $captureWav)) { throw 'The native probe did not produce both sample WAVs.' }
    $formatChannels = Get-ProbeValue $probeText 'bitexact_channels'
    $formatRate = Get-ProbeValue $probeText 'bitexact_rate'
    $formatEncoding = ([regex]::Match($probeText, '(?m)\bbitexact_encoding=([a-z0-9-]+)')).Groups[1].Value
    # Check the negotiated format before analysing: Windows mixes PCM device
    # formats as float32 in shared mode, which the PCM analyzer cannot read.
    if ($formatChannels -ne $Channels) {
        throw "Cable $Render Input / Cable $Capture Output run at $formatChannels channels in Windows, not $Channels. Set both to $Channels channels and $Rate Hz in Sound settings, then run again."
    }
    if ($formatRate -ne $Rate) {
        throw "Cable $Render Input / Cable $Capture Output run at $formatRate Hz in Windows, not $Rate Hz. Set both endpoints to $Rate Hz, then run again."
    }
    if ($formatEncoding -ne $formatLabel) { throw "Windows negotiated $formatEncoding, not requested $formatLabel. Set both Cable endpoints to $formatLabel in Sound settings." }
    $analysisPath = Join-Path $evidence 'metrics.json'
    $analysisMode = if ($PcmBits -eq 0) { 'analyze' } else { 'pcm' }
    $analysisArguments = if ($PcmBits -eq 0) { @($analysisMode,$referenceWav,$captureWav,$analysisPath) } else { @($analysisMode,$referenceWav,$captureWav,$analysisPath,[string]$PcmBits) }
    $analysis = Invoke-DriverVmProcess -Executable $quality -Arguments $analysisArguments `
        -Stdout (Join-Path $evidence 'analysis.txt') -Stderr (Join-Path $evidence 'analysis-stderr.txt') -TimeoutSeconds 60
    if ($analysis.Code -ne 0 -or -not (Test-Path -LiteralPath $analysisPath)) { throw 'Rust sample analyzer failed; see analysis-stderr.txt.' }
    $metrics = Get-Content -LiteralPath $analysisPath -Raw | ConvertFrom-Json
    $routeText = Get-Content -LiteralPath $routeOut -Raw
    $result = [pscustomobject][ordered]@{
        Render = $Render; Capture = $Capture; Channels = $Channels; RequestedRate = $Rate; RequestedEncoding = $formatLabel; ProbeEncoding = $formatEncoding
        ProbeCode = $measured.Code; RouteCode = $route.ExitCode
        FormatChannels = $formatChannels; FormatRate = $formatRate; NativeBitExactPass = Get-ProbeValue $probeText 'bitexact_pass'
        AnalyzerBitExact = $metrics.bitExact; AnalyzerMaxError = $metrics.maxAbsoluteError
        AnalyzerRmsError = $metrics.rmsError; AnalyzerPass = $metrics.pass
        MaximumErrorLsb = $metrics.maximumErrorLsb; Metrics = $analysisPath
        CaptureDropped = Get-ProbeValue $probeText 'bitexact_capture_dropped_frames'
        CaptureFlagged = Get-ProbeValue $probeText 'bitexact_capture_flagged_packets'
        CaptureOverflow = Get-ProbeValue $probeText 'bitexact_capture_overflow_packets'
        MismatchedSamples = Get-ProbeValue $probeText 'bitexact_mismatched_samples'
        FirstMismatchFrame = Get-ProbeValue $probeText 'bitexact_first_mismatch_frame'
        CableRoute = ([regex]::Match($routeText, '(?m)^final cableRoute=(.*)$')).Groups[1].Value
    }
    $metricPass = if ($PcmBits -eq 0) { [bool]$metrics.bitExact } else { [bool]$metrics.pass }
    $captureClean = $result.CaptureDropped -eq 0 -and $result.CaptureFlagged -eq 0 -and $result.CaptureOverflow -eq 0
    $verdict = if ($measured.Code -eq 0 -and $route.ExitCode -eq 0 -and $metricPass -and $captureClean -and ($PcmBits -ne 0 -or $result.NativeBitExactPass -eq 1)) { 'PASS' } else { 'FAIL' }
    $result | Add-Member NoteProperty Verdict $verdict
    Write-Host ("{0} channels, {1}: {2} (capture dropped {3} frames, flagged {4}, overflow {5}, probe exit {6}, route exit {7})" -f `
        $Channels, $formatLabel, $verdict, $result.CaptureDropped, $result.CaptureFlagged, $result.CaptureOverflow, $measured.Code, $route.ExitCode)
    # The capture counters alone hide a mid-run slip: report the sample compare too.
    Write-Host ("  samples: {0} mismatched (first at noise frame {1}), analyzer bit-exact {2}, max error {3}" -f `
        $result.MismatchedSamples, $result.FirstMismatchFrame, $metrics.bitExact, $metrics.maxAbsoluteError)
    Write-Host "  cableRoute=$($result.CableRoute)"
    if ($verdict -ne 'PASS') { throw "Cable sample diagnostic failed for Cable $Render to Cable $Capture, $Channels channels at $Rate Hz ($formatLabel). See result.json and metrics.json." }
} catch { $failure = $_ } finally {
    if ($route) {
        try { if (-not $route.HasExited) { $route.Kill(); [void]$route.WaitForExit(5000) } } finally { $route.Dispose() }
    }
    Write-PairedTraceJson (Join-Path $evidence 'result.json') @{ Run = $run; Passed = (-not [bool]$failure); Error = [string]$failure
        Render = $Render; Capture = $Capture; Channels = $Channels; Rate = $Rate; Seconds = $Seconds; Result = $result; Qualification = $false
        Scope = "$formatLabel sample check: Cable $Render Input -> product cable route (control plane, CableRouteWorker; direct mapping when not stereo) -> Cable $Capture Output at the requested shared mix format; diagnostic only, not VCAB-20/21 or A16 qualification" }
    $zip = Join-Path $bundle "$run.zip"
    Compress-Archive -LiteralPath $evidence -DestinationPath $zip
    Copy-Item -LiteralPath $zip -Destination $peer
    Get-FileHash -LiteralPath $zip -Algorithm SHA256
    Write-Host "Current-run reports copied to Z:\$(Split-Path -Leaf $bundle)\$run.zip"
}
if ($failure) { throw $failure }
Write-Host 'Cable sample check measured. Send the output.'
