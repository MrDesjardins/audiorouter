# Operate only on the isolated shell owned by packaged-shell-smoke. Sampling
# uses OS counters, independent of background JavaScript timer throttling.
param(
    [Parameter(Mandatory)][int]$OwnerPid,
    [ValidateSet('sample','minimize','close','open','released')][string]$Action = 'sample',
    [ValidateRange(2,300)][int]$Seconds = 30,
    [string]$RendererIds = ''
)
$ErrorActionPreference = 'Stop'
$shell = Get-Process -Id $OwnerPid
if ($shell.ProcessName -ne 'audiorouter-shell') { throw 'Unexpected smoke process' }
if ($Action -ne 'sample' -and $Action -ne 'released') {
    if (@(Get-Process -Name audiorouter-shell).Count -ne 1) { throw 'Ambiguous shell' }
    if ($Action -eq 'open') {
        $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $event = [Threading.EventWaitHandle]::OpenExisting("Local\AudioRouter.ShowWindow.$sid")
        try { if (!$event.Set()) { throw 'Show request failed' } } finally { $event.Dispose() }
    } elseif ($Action -eq 'close') {
        if (!$shell.CloseMainWindow()) { throw 'Close request failed' }
    } else {
        Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
        $window = [Windows.Automation.AutomationElement]::FromHandle($shell.MainWindowHandle)
        $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Minimized)
    }
    return
}
function Get-Renderers {
    $web = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'")
    $roots = @($web | Where-Object { $_.ParentProcessId -eq $OwnerPid } | ForEach-Object { $_.ProcessId })
    $web | Where-Object { $_.ParentProcessId -in $roots -and $_.CommandLine -match '--type=renderer\b' }
}
if ($Action -eq 'released') {
    $expected = [int[]]($RendererIds.Split(','))
    for ($i = 0; $i -lt 30; $i++) {
        $shell.Refresh()
        if ($shell.HasExited) { throw 'Shell died with the editor' }
        $remaining = @(Get-Process -Id $expected -ErrorAction SilentlyContinue)
        # Playwright already observed the editor page closing. The tray shell
        # can still have another top-level HWND; it is not a WebView renderer.
        if (!$remaining.Count -and !(Get-Renderers)) { return }
        Start-Sleep -Milliseconds 500
    }
    $rendererPids = @(Get-Renderers | ForEach-Object { $_.ProcessId })
    throw "Clean close timed out: HWND=$($shell.MainWindowHandle), original=$($remaining.Id -join ','), current=$($rendererPids -join ',')"
}
$clock = [Diagnostics.Stopwatch]::StartNew()
$initialIds = $null
for ($i = 0; $i -le $Seconds; $i++) {
    $remainingMs = $i * 1000 - $clock.ElapsedMilliseconds
    if ($remainingMs -gt 0) { Start-Sleep -Milliseconds $remainingMs }
    if ($shell.HasExited) { throw 'Shell exited during sampling' }
    $ids = @(Get-Renderers | ForEach-Object { $_.ProcessId } | Sort-Object)
    if (!$ids.Count) { throw 'No WebView2 renderer for this shell' }
    if (!$i) { $initialIds = $ids -join ',' }
    foreach ($p in (Get-Process -Id $ids)) {
        $p.Refresh()
        if ($p.HasExited) { throw 'Renderer exited during sampling' }
        [ordered]@{ pid=$p.Id; seconds=$clock.Elapsed.TotalSeconds; cpu=$p.CPU;
            cores=[Environment]::ProcessorCount; workingMiB=$p.WorkingSet64 / 1MB;
            privateMiB=$p.PrivateMemorySize64 / 1MB } | ConvertTo-Json -Compress
    }
    # Keep the unexpected PID's counters in partial stdout before failing.
    if (($ids -join ',') -ne $initialIds) { throw 'Renderer set changed during sampling' }
}
