[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^v\d+\.\d+\.\d+$')]
    [string]$Tag,
    [Parameter(Mandatory = $true)]
    [string]$NotesPath,
    [Parameter(Mandatory = $true)]
    [string]$OutputDirectory,
    [string]$DriverPackage = $env:AUDIOROUTER_SIGNED_DRIVER_PACKAGE,
    [switch]$AppOnly,
    [switch]$PerUserMsi
)

$ErrorActionPreference = "Stop"
$workspace = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
if (-not $AppOnly -and [string]::IsNullOrWhiteSpace($DriverPackage)) {
    throw "Set AUDIOROUTER_SIGNED_DRIVER_PACKAGE to the Microsoft-signed Partner Center driver payload directory before preparing a cable-enabled release."
}
$notes = [IO.Path]::GetFullPath($NotesPath)
$notesItem = Get-Item -LiteralPath $notes -Force -ErrorAction Stop
if ($notesItem.PSIsContainer -or (($notesItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
    throw "release notes must be a regular, non-reparse file: $notes"
}
if ($notesItem.Length -lt 1 -or $notesItem.Length -gt 100KB) {
    throw "release notes must be between 1 byte and 100 KiB"
}

Push-Location $workspace
try {
    $dirty = & git status --porcelain --untracked-files=all
    if ($LASTEXITCODE -ne 0) { throw "could not inspect Git working-tree state" }
    if ($dirty) { throw "draft release inputs must come from a clean Git working tree" }

    $config = Get-Content -LiteralPath (Join-Path $workspace "src-tauri/tauri.conf.json") -Raw | ConvertFrom-Json
    if ($Tag -ne "v$($config.version)") { throw "release tag must match the app version v$($config.version)" }
    $tagCommit = (& git rev-parse --verify "$Tag^{commit}").Trim()
    if ($LASTEXITCODE -ne 0) { throw "release tag does not exist locally: $Tag" }
    $headCommit = (& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $tagCommit -ne $headCommit) {
        throw "checked-out source must be exactly the existing release tag commit"
    }

    $remote = (& git remote get-url origin).Trim()
    if ($LASTEXITCODE -ne 0 -or $remote -notmatch 'github\.com[:/](?<slug>[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?$') {
        throw "origin must identify a GitHub owner/repository"
    }
    $repository = $Matches.slug
    $null = Get-Command gh -ErrorAction Stop
    & gh auth status --hostname github.com
    if ($LASTEXITCODE -ne 0) { throw "GitHub CLI is not authenticated" }
    # A missing release is the expected case and gh reports it on stderr.
    # Under Windows PowerShell 5.1 a redirected native stderr line becomes an
    # error record, which "Stop" would turn into a failure, so relax it here.
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & gh release view $Tag --repo $repository *> $null
        $releaseExists = $LASTEXITCODE -eq 0
    } finally {
        $ErrorActionPreference = $previousPreference
    }
    if ($releaseExists) { throw "a GitHub release already exists for $Tag; refusing to replace it" }

    $output = [IO.Path]::GetFullPath($OutputDirectory)
    $outputParent = Split-Path -Parent $output
    if (-not (Test-Path -LiteralPath $outputParent -PathType Container)) {
        throw "release output parent must already exist: $outputParent"
    }
    if (Test-Path -LiteralPath $output) {
        throw "release output directory already exists; refusing to overwrite: $output"
    }

    $prepareArguments = @("-OutputDirectory", $output, "-ReleaseTag", $Tag)
    if ($AppOnly) { $prepareArguments += "-AppOnly" } else { $prepareArguments += @("-DriverPackage", $DriverPackage) }
    if ($PerUserMsi) { $prepareArguments += "-PerUserMsi" }
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "prepare-artifacts.ps1") @prepareArguments
    if ($LASTEXITCODE -ne 0) { throw "release artifact preparation failed with exit code $LASTEXITCODE" }
    $manifestPath = Join-Path $output "release-manifest.json"
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "verify-artifacts.ps1") -ManifestPath $manifestPath
    if ($LASTEXITCODE -ne 0) { throw "release artifact verification failed with exit code $LASTEXITCODE" }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    if ($manifest.releaseTag -ne $Tag -or $manifest.sourceRevision -ne $headCommit -or $manifest.publicationReady -ne $false) {
        throw "release manifest provenance does not match the reviewed tag or draft-only state"
    }

    $assets = @($manifest.artifacts | ForEach-Object { Join-Path $output $_.file }) + @($manifestPath)
    # Every release page opens with the same download guide, so testers know
    # the installer is the only file they need.
    $version = $manifest.version
    $installer = if ($PerUserMsi) { "AudioRouter_${version}_x64.msi" } else { "AudioRouter_${version}_x64-setup.exe" }
    $migration = if ($PerUserMsi) {
        'If AudioRouter was installed using the older EXE installer, quit AudioRouter and uninstall that copy first. Leave the option to delete application data unchecked. The MSI opens the retained sessions. Microsoft Edge WebView2 Evergreen Runtime is required.'
    } else { '' }
    $downloadGuide = @"
## Which file do I download?

**Download ``$installer`` and open it.** It installs AudioRouter and its companion tools for your Windows account. This experimental installer is unsigned and Windows may show a publisher or download-reputation warning.

$migration

- **Stream Deck:** after installing, open AudioRouter, go to **API**, start the API and choose **Install Stream Deck plugin**. ``com.mrdesjardins.audiorouter.streamDeckPlugin`` is the same plugin, for a Stream Deck on another PC that controls AudioRouter over your network.
- **Everything else** (``SHA256SUMS.txt``, ``release-manifest.json``, ``sbom.*``, ``THIRD-PARTY-NOTICES.txt``) is for verifying the download and for license review. You do not need it to use AudioRouter.
- **``latest.json``** is the update feed: AudioRouter reads it to download and check a new version. You do not need to download it.

"@
    $releaseNotes = Join-Path ([IO.Path]::GetTempPath()) "audiorouter-release-notes-$PID.md"
    if (Test-Path -LiteralPath $releaseNotes) { throw "temporary release notes file already exists: $releaseNotes" }
    # Windows PowerShell 5.1's "-Encoding utf8" writes a BOM, which GitHub
    # keeps in the body and which stops the first heading from rendering.
    # Write BOM-less UTF-8 and keep a blank line between the guide and notes.
    # Read the notes as strict UTF-8: Get-Content -Raw in 5.1 reads a
    # BOM-less file as Windows-1252, which turned each em dash and arrow into
    # three characters in the 0.0.17 to 0.0.20 notes. Invalid UTF-8 now stops
    # the release, and so does UTF-8 that was already mis-decoded once
    # (U+00E2 U+20AC / U+2020, U+00C3, or U+FFFD). Keep this file ASCII: 5.1
    # reads a script without a BOM as Windows-1252 too.
    $notesText = [IO.File]::ReadAllText($notes, (New-Object Text.UTF8Encoding($false, $true)))
    $combinedNotes = $downloadGuide.TrimEnd() + "`n`n" + $notesText.TrimStart([char]0xFEFF)
    $misdecoded = '{0}[{1}{2}]|{3}|{4}' -f [char]0xE2, [char]0x20AC, [char]0x2020, [char]0xC3, [char]0xFFFD
    if ($combinedNotes -match $misdecoded) { throw "release notes contain mis-decoded characters: $notes" }
    [IO.File]::WriteAllText($releaseNotes, $combinedNotes, (New-Object Text.UTF8Encoding($false)))
    $ghArguments = @(
        "release", "create", $Tag,
        "--repo", $repository,
        "--verify-tag", "--draft",
        "--title", "AudioRouter $Tag",
        "--notes-file", $releaseNotes
    ) + $assets
    if ($PSCmdlet.ShouldProcess("GitHub release $Tag in $repository", "Create draft and upload verified artifacts")) {
        & gh @ghArguments
        if ($LASTEXITCODE -ne 0) { throw "GitHub draft release creation failed with exit code $LASTEXITCODE" }
        Write-Output "Created draft GitHub release $Tag. Review it and publish it manually when the M08 release gates are satisfied."
    }
    Write-Output "Verified release artifacts: $output"
}
finally {
    if ($releaseNotes -and (Test-Path -LiteralPath $releaseNotes)) { Remove-Item -LiteralPath $releaseNotes -Force }
    Pop-Location
}
