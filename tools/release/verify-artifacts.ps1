[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$ManifestPath,
    # Tests only: the updater public key to check latest.json against.
    # Releases use plugins.updater.pubkey from src-tauri/tauri.conf.json.
    [string]$UpdaterPublicKey
)

$ErrorActionPreference = "Stop"
$requestedManifest = [IO.Path]::GetFullPath($ManifestPath)
$requestedItem = Get-Item -LiteralPath $requestedManifest -Force -ErrorAction Stop
if (($requestedItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
    throw "release manifest path must not be a reparse point: $requestedManifest"
}
$requestedParent = Split-Path -Parent $requestedManifest
while (-not [string]::IsNullOrWhiteSpace($requestedParent)) {
    $parentItem = Get-Item -LiteralPath $requestedParent -Force -ErrorAction Stop
    if (($parentItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "release manifest parent must not be a reparse point: $requestedParent"
    }
    $nextParent = Split-Path -Parent $requestedParent
    if ($nextParent -eq $requestedParent) { break }
    $requestedParent = $nextParent
}
$manifestFile = (Resolve-Path -LiteralPath $ManifestPath -ErrorAction Stop).Path
$root = Split-Path -Parent $manifestFile

function Assert-RegularDirectoryNoReparse {
    param([Parameter(Mandatory = $true)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if (-not $item.PSIsContainer -or (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
        throw "release root must be a regular non-reparse directory: $Path"
    }
}

function Assert-RegularFileNoReparse {
    param([Parameter(Mandatory = $true)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.PSIsContainer -or (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
        throw "release path must be a regular non-reparse file: $Path"
    }
}

Assert-RegularDirectoryNoReparse $root
Assert-RegularFileNoReparse $manifestFile
$manifest = Get-Content -LiteralPath $manifestFile -Raw | ConvertFrom-Json

if ($manifest.format -ne "audiorouter.release-preparation" -or $manifest.schemaVersion -ne 1) {
    throw "unsupported release manifest format or schema version"
}
if ($manifest.version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$' -or
    $manifest.architecture -ne "x64" -or $manifest.sourceRevision -notmatch '^[0-9a-f]{40}$') {
    throw "release manifest has invalid version, architecture, or source revision"
}
if ($null -ne $manifest.releaseTag -and $manifest.releaseTag -ne "v$($manifest.version)") {
    throw "release manifest tag does not match its version"
}
if ($manifest.signed -ne $false -or $manifest.publicationReady -ne $false) {
    throw "unsigned preparation manifest cannot claim signed or publication-ready status"
}
if (@($manifest.blockers).Count -eq 0) {
    throw "unsigned preparation manifest must retain explicit blockers"
}
if ($null -eq $manifest.build -or $manifest.build.profile -ne "release" -or
    [string]::IsNullOrWhiteSpace($manifest.build.target) -or
    [string]::IsNullOrWhiteSpace($manifest.build.rustc) -or
    [string]::IsNullOrWhiteSpace($manifest.build.cargo)) {
    throw "release manifest has incomplete build provenance"
}

$sbom = Join-Path $root "sbom.cargo.json"
if (-not (Test-Path -LiteralPath $sbom -PathType Leaf)) {
    throw "release SBOM is missing: $sbom"
}
Assert-RegularFileNoReparse $sbom
$null = Get-Content -LiteralPath $sbom -Raw | ConvertFrom-Json
$shellSbom = Join-Path $root "sbom.shell.cargo.json"
if (-not (Test-Path -LiteralPath $shellSbom -PathType Leaf)) {
    throw "shell release SBOM is missing: $shellSbom"
}
Assert-RegularFileNoReparse $shellSbom
$null = Get-Content -LiteralPath $shellSbom -Raw | ConvertFrom-Json
$notices = Join-Path $root "THIRD-PARTY-NOTICES.txt"
if (-not (Test-Path -LiteralPath $notices -PathType Leaf)) {
    throw "third-party notices are missing: $notices"
}
Assert-RegularFileNoReparse $notices

$names = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($entry in @($manifest.artifacts)) {
    if ([string]::IsNullOrWhiteSpace($entry.file) -or $entry.file -match '[\\/]' -or $entry.file -in @('.', '..')) {
        throw "release artifact name must be a single safe filename: $($entry.file)"
    }
    if (-not $names.Add($entry.file)) {
        throw "duplicate release artifact entry: $($entry.file)"
    }
    if ($entry.sha256 -notmatch '^[0-9a-f]{64}$' -or [uint64]$entry.bytes -lt 1) {
        throw "invalid checksum or byte count for release artifact: $($entry.file)"
    }
    $artifact = Join-Path $root $entry.file
    if (-not (Test-Path -LiteralPath $artifact -PathType Leaf)) {
        throw "release artifact is missing: $artifact"
    }
    Assert-RegularFileNoReparse $artifact
    $actual = Get-FileHash -LiteralPath $artifact -Algorithm SHA256
    if ($actual.Hash -ne $entry.sha256.ToUpperInvariant()) {
        throw "checksum mismatch for release artifact: $($entry.file)"
    }
    if ((Get-Item -LiteralPath $artifact).Length -ne [uint64]$entry.bytes) {
        throw "byte count mismatch for release artifact: $($entry.file)"
    }
}
if ($names.Count -eq 0) {
    throw "release manifest contains no artifacts"
}
if (-not $names.Contains("THIRD-PARTY-NOTICES.txt")) {
    throw "release manifest does not include THIRD-PARTY-NOTICES.txt"
}
$includesDriver = $true
if ($manifest.PSObject.Properties.Name -contains "includesDriver") {
    if ($manifest.includesDriver -isnot [bool]) { throw "includesDriver must be a boolean" }
    $includesDriver = $manifest.includesDriver
}
$driverArtifacts = @("audioroutervirtual.inf", "audioroutervirtual.sys", "audioroutervirtual.cat", "LICENSE-MS-PL.txt")
$installerType = if ($manifest.PSObject.Properties.Name -contains 'installerType') { $manifest.installerType } else { 'nsis' }
if ($installerType -cnotin @('nsis', 'msi') -or ($installerType -ceq 'msi' -and $includesDriver)) {
    throw 'Invalid installer type for the release profile.'
}
$installer = if ($installerType -ceq 'msi') { "AudioRouter_$($manifest.version)_x64.msi" } else { "AudioRouter_$($manifest.version)_x64-setup.exe" }
$requiredArtifacts = @(
    $installer,
    "sbom.cargo.json",
    "sbom.shell.cargo.json",
    "sbom.npm.json",
    "sbom.npm.package-lock.json",
    "com.mrdesjardins.audiorouter.streamDeckPlugin",
    "sbom.streamdeck.package-lock.json",
    "sbom.streamdeck.json",
    "THIRD-PARTY-NOTICES.txt",
    "SHA256SUMS.txt"
)
if ($includesDriver) {
    $requiredArtifacts += $driverArtifacts
} else {
    foreach ($driver in $driverArtifacts + @("audiorouter-driver-helper.exe")) {
        if ($names.Contains($driver)) { throw "app-only release contains driver content: $driver" }
    }
}
if ($manifest.PSObject.Properties.Name -contains "includesDriver") {
    $requiredArtifacts += @("tunnel-client-runtime-LICENSE.txt", "tunnel-client-runtime-NOTICE.txt", "tunnel-client-runtime-licenses.txt", "tunnel-client-runtime.spdx.json")
}
$inAppUpdate = $false
if ($manifest.PSObject.Properties.Name -contains "inAppUpdate") {
    if ($manifest.inAppUpdate -isnot [bool]) { throw "inAppUpdate must be a boolean" }
    $inAppUpdate = $manifest.inAppUpdate
}
if ($inAppUpdate -and $installerType -cne 'msi') { throw "only the per-user MSI updates in the app" }
if ($inAppUpdate) {
    $requiredArtifacts += "latest.json"
} elseif ($names.Contains("latest.json")) {
    throw "release contains latest.json but does not declare an in-app update"
}
foreach ($required in $requiredArtifacts) {
    if (-not $names.Contains($required)) {
        throw "release manifest is missing required artifact: $required"
    }
}
if ($inAppUpdate) {
    # The feed must name this release's MSI only and carry a signature of
    # its exact bytes by the key compiled into the app.
    $updaterKey = $UpdaterPublicKey
    if ([string]::IsNullOrWhiteSpace($updaterKey)) {
        $workspaceRoot = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
        $shellConfig = Get-Content -LiteralPath (Join-Path $workspaceRoot "src-tauri/tauri.conf.json") -Raw | ConvertFrom-Json
        $updaterKey = [string]$shellConfig.plugins.updater.pubkey
    }
    if ([string]::IsNullOrWhiteSpace($updaterKey)) { throw "in-app update declared but tauri.conf.json has no updater public key" }
    & node.exe (Join-Path $PSScriptRoot "update-feed.mjs") check $updaterKey (Join-Path $root $installer) (Join-Path $root "latest.json") "v$($manifest.version)"
    if ($LASTEXITCODE -ne 0) { throw "latest.json does not verify for this release" }
}

$checksumPath = Join-Path $root "SHA256SUMS.txt"
$checksumEntries = @{}
foreach ($line in Get-Content -LiteralPath $checksumPath) {
    if ($line -notmatch '^(?<sha256>[0-9a-f]{64}) \*(?<file>[^\\/]+)$') {
        throw "checksum file contains an invalid entry"
    }
    $name = $Matches.file
    if ($name -eq "SHA256SUMS.txt" -or $checksumEntries.ContainsKey($name)) {
        throw "checksum file contains a duplicate or self-referential entry: $name"
    }
    $checksumEntries[$name] = $Matches.sha256
}
foreach ($entry in @($manifest.artifacts | Where-Object { $_.file -ne "SHA256SUMS.txt" })) {
    if (-not $checksumEntries.ContainsKey($entry.file) -or $checksumEntries[$entry.file] -ne $entry.sha256) {
        throw "checksum file does not match release manifest entry: $($entry.file)"
    }
}
if ($checksumEntries.Count -ne @($manifest.artifacts | Where-Object { $_.file -ne "SHA256SUMS.txt" }).Count) {
    throw "checksum file contains unlisted or missing artifacts"
}

$allowed = [Collections.Generic.HashSet[string]]::new($names, [StringComparer]::OrdinalIgnoreCase)
$null = $allowed.Add("release-manifest.json")
foreach ($entry in Get-ChildItem -LiteralPath $root -Force) {
    if ($entry.Name -notin $allowed) {
        throw "release directory contains an unlisted entry: $($entry.Name)"
    }
    if ($entry.PSIsContainer) {
        throw "release directory must not contain nested directories: $($entry.Name)"
    }
}

Write-Output "Verified unsigned artifacts in $root"
