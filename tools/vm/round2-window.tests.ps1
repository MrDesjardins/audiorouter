# Regression for host-load windows across planned guest restarts. No VM used.
$ErrorActionPreference = 'Stop'
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot 'run-stage-a.ps1'), [ref]$null, [ref]$null)
$failures = 0
function Check([string] $Name, [bool] $Passed) {
    if ($Passed) { Write-Host "PASS $Name" } else { Write-Host "FAIL $Name"; $script:failures++ }
}
& {
    foreach ($name in 'Session-Round2', 'Save-State') {
        $fn = $ast.Find({ param($n)
            $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name
        }, $true)
        . ([scriptblock]::Create($fn.Extent.Text))
    }
    function Step-HostLoadSampler { }
    function Read-HostLoadRows { for ($i = 0; $i -lt $script:testRows; $i++) { $i } }
    function Add-Result { }
    function Add-HostLoadResult([string] $Name, [int] $From, [string] $Note = '', [int] $To = 0) {
        $script:observed[$Name] = $From
        $script:observedEnd[$Name] = $To
    }
    function Block-Ab { $script:abCalls++; $script:testRows = 650 }
    function Block-Verifier {
        # Model a planned restart before Add-HostLoadResult is reached.
        Save-State
        if ($script:restart) { throw 'planned restart' }
    }
    $Session = 'round2'; $Blocks = 'verifier'; $WithHostPause = $false
    $done = @(); $results = @([pscustomobject]@{ step = 'host-load sampler'; verdict = 'PASS' })
    $state = [pscustomobject]@{ current = $null; crashed = $false
        startedUtc = '2026-11-28T08:27:58Z'; hostRows = 0; hostWindows = @{}; hostWindowEnds = @{} }
    $work = Join-Path ([IO.Path]::GetTempPath()) ('ar-round2-window-' + [guid]::NewGuid().ToString('N'))
    $peer = Join-Path $work 'peer'
    New-Item -ItemType Directory -Path $peer -Force | Out-Null
    $statePath = Join-Path $work 'state.json'
    $script:observed = @{}; $script:observedEnd = @{}; $script:testRows = 601; $script:restart = $true
    try {
        try { Session-Round2 '' } catch {
            if ($_.Exception.Message -ne 'planned restart') { throw }
        }
        $saved = Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
        Check 'the real Save-State serializes the first block boundary' ($null -ne $saved.hostWindows -and $saved.hostWindows.verifier -eq 601)
        # Simulate JSON reload after the guest reboot; no clock matching.
        $state.hostWindows = @{}
        if ($saved.hostWindows) {
            foreach ($p in $saved.hostWindows.PSObject.Properties) { $state.hostWindows[$p.Name] = [int]$p.Value }
        }
        $script:testRows = 1183; $script:restart = $false
        Session-Round2 ''
        Check 'resumed verifier block includes samples before the restart' ($script:observed['verifier block'] -eq 601)
        Check 'resumed runner summary includes the original start' ($script:observed['this runner process'] -eq 601)
        $state.hostWindows = @{}; $script:testRows = 0
        Session-Round2 ''
        $script:testRows = 10
        Session-Round2 ''
        Check 'zero is a valid saved boundary, not a missing value' ($script:observed['verifier block'] -eq 0)
        # A later block can reboot too. Earlier completed blocks must not be
        # replayed or have their load windows extended into that later block.
        $Blocks = 'ab,verifier'; $state.hostWindows = @{}; $state.hostWindowEnds = @{}
        $script:testRows = 601; $script:restart = $true; $script:abCalls = 0
        try { Session-Round2 '' } catch {
            if ($_.Exception.Message -ne 'planned restart') { throw }
        }
        $saved = Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
        Check 'a completed block end is serialized before the later restart' ($null -ne $saved.hostWindowEnds -and $saved.hostWindowEnds.ab -eq 650)
        $script:restart = $false; $script:testRows = 1183
        Session-Round2 ''
        Check 'a completed block is not replayed after a later restart' ($script:abCalls -eq 1)
        Check 'a completed block window excludes later blocks' ($script:observedEnd['ab block'] -eq 650)
    } finally {
        # Only files created in this private test directory; no recursive delete.
        foreach ($file in @($statePath, (Join-Path $peer 'round2-state.json'))) {
            Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
        }
        [IO.Directory]::Delete($peer)
        [IO.Directory]::Delete($work)
    }
}
if ($failures) { exit 1 }
