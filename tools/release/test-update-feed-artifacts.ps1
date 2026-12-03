[CmdletBinding()]
param()

# Release verification of the in-app update feed (latest.json) for the
# per-user MSI. Uses the throwaway test key in fixtures/update-feed, never the
# release key. Run: powershell -File tools/release/test-update-feed-artifacts.ps1
$ErrorActionPreference = "Stop"
$verifier = Join-Path $PSScriptRoot "verify-artifacts.ps1"
$feedTool = Join-Path $PSScriptRoot "update-feed.mjs"
$fixtures = Join-Path $PSScriptRoot "fixtures/update-feed"
$testKey = (Get-Content -LiteralPath (Join-Path $fixtures "test-key.pub") -Raw).Trim()
$otherKey = (Get-Content -LiteralPath (Join-Path $fixtures "other-key.pub") -Raw).Trim()
$installer = "AudioRouter_9.9.9_x64.msi"
$root = Join-Path ([IO.Path]::GetTempPath()) ("audiorouter-update-feed-" + [guid]::NewGuid().ToString("N"))

function Write-Release {
    param([bool]$InAppUpdate, [bool]$IncludeFeed)
    Get-ChildItem -LiteralPath $root -Force | Remove-Item -Force
    Copy-Item -LiteralPath (Join-Path $fixtures $installer) -Destination (Join-Path $root $installer)
    if ($IncludeFeed) {
        & node.exe $feedTool write $testKey (Join-Path $root $installer) (Join-Path $fixtures "$installer.sig") "v9.9.9" (Join-Path $root "latest.json") | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "could not write the test feed" }
    }
    foreach ($name in @(
        "sbom.cargo.json", "sbom.shell.cargo.json", "sbom.npm.json", "sbom.npm.package-lock.json",
        "com.mrdesjardins.audiorouter.streamDeckPlugin", "sbom.streamdeck.package-lock.json",
        "sbom.streamdeck.json", "THIRD-PARTY-NOTICES.txt", "tunnel-client-runtime-LICENSE.txt",
        "tunnel-client-runtime-NOTICE.txt", "tunnel-client-runtime-licenses.txt", "tunnel-client-runtime.spdx.json"
    )) {
        $content = if ($name -like "sbom.*cargo.json") { '{"packages":[]}' } else { "fixture $name" }
        [IO.File]::WriteAllText((Join-Path $root $name), $content)
    }
    $entries = @(Get-ChildItem -LiteralPath $root -File | Sort-Object Name | ForEach-Object {
        [ordered]@{ file = $_.Name; sha256 = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(); bytes = $_.Length }
    })
    $sums = Join-Path $root "SHA256SUMS.txt"
    @($entries | ForEach-Object { "$($_.sha256) *$($_.file)" }) | Set-Content -LiteralPath $sums -Encoding utf8
    $entries += [ordered]@{ file = "SHA256SUMS.txt"; sha256 = (Get-FileHash -LiteralPath $sums -Algorithm SHA256).Hash.ToLowerInvariant(); bytes = (Get-Item -LiteralPath $sums).Length }
    $manifest = [ordered]@{
        format = "audiorouter.release-preparation"
        schemaVersion = 1
        version = "9.9.9"
        releaseTag = "v9.9.9"
        architecture = "x64"
        sourceRevision = ("d" * 40)
        build = [ordered]@{ profile = "release"; target = "x86_64-pc-windows-msvc"; rustc = "1.96.0"; cargo = "cargo 1.96.0" }
        includesDriver = $false
        installerType = "msi"
        inAppUpdate = $InAppUpdate
        artifacts = $entries
        signed = $false
        publicationReady = $false
        blockers = @("test blocker")
    }
    $path = Join-Path $root "release-manifest.json"
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $path -Encoding utf8
    return $path
}

function Assert-Refused {
    param([string]$Manifest, [string]$Key, [string]$Because, [string]$Expect)
    $message = $null
    try { & $verifier -ManifestPath $Manifest -UpdaterPublicKey $Key 2>$null | Out-Null } catch { $message = $_.Exception.Message }
    if ($null -eq $message) { throw "verifier accepted $Because" }
    if ($message -notmatch $Expect) { throw "verifier refused $Because for another reason: $message" }
}

try {
    New-Item -ItemType Directory -Path $root | Out-Null

    $manifest = Write-Release -InAppUpdate $true -IncludeFeed $true
    & $verifier -ManifestPath $manifest -UpdaterPublicKey $testKey | Out-Null

    Assert-Refused (Write-Release -InAppUpdate $true -IncludeFeed $true) $otherKey "a feed signed by another key" "latest.json does not verify|different key"

    # Re-sign the checksums so only the update signature can catch the change.
    $manifest = Write-Release -InAppUpdate $true -IncludeFeed $true
    $feed = Get-Content -LiteralPath (Join-Path $root "latest.json") -Raw | ConvertFrom-Json
    $feed.platforms.'windows-x86_64-msi'.url = "https://example.com/$installer"
    [IO.File]::WriteAllText((Join-Path $root "latest.json"), ($feed | ConvertTo-Json -Depth 5))
    Assert-Refused $manifest $testKey "a feed pointing at another host" "checksum mismatch|latest.json does not verify"

    Assert-Refused (Write-Release -InAppUpdate $true -IncludeFeed $false) $testKey "an in-app update release without latest.json" "missing required artifact: latest.json"
    Assert-Refused (Write-Release -InAppUpdate $false -IncludeFeed $true) $testKey "latest.json in a release without an in-app update" "does not declare an in-app update"

    # Notice-only MSI releases (no key configured) still verify.
    $manifest = Write-Release -InAppUpdate $false -IncludeFeed $false
    & $verifier -ManifestPath $manifest | Out-Null

    Write-Output "Update feed artifact tests passed"
}
finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
