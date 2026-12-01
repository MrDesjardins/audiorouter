[CmdletBinding()]
param(
    [ValidateSet('x64', 'ARM64')]
    [string] $Platform = 'x64'
)

$ErrorActionPreference = 'Stop'

# Some managed shells expose both Path and PATH in the process environment.
# PowerShell's Start-Process cannot materialize that case-insensitive duplicate;
# normalize this test process only. The process exits after the acceptance run,
# so the machine/user environment is not changed.
$existingPath = $env:Path
[Environment]::SetEnvironmentVariable('PATH', $null, 'Process')
[Environment]::SetEnvironmentVariable('Path', $existingPath, 'Process')

$workspace = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$build = Join-Path $workspace 'drivers/audiorouter-virtual/build.ps1'
$manage = Join-Path $workspace 'drivers/audiorouter-virtual/manage.ps1'
$powershellExe = Join-Path $env:WINDIR 'System32/WindowsPowerShell/v1.0/powershell.exe'
$adapter = Join-Path $workspace 'drivers/audiorouter-virtual/Source/Main/adapter.cpp'
$bridgeHeader = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Inc/bridgeio.h') -Raw
$miniPairs = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Filters/minipairs.h') -Raw
$waveTable = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Filters/cablewavtable.h') -Raw
$inventorySource = Get-Content -LiteralPath (Join-Path $workspace 'crates/windows-audio/examples/m03_cable_inventory.rs') -Raw
$windowsAudioSource = Get-Content -LiteralPath (Join-Path $workspace 'crates/windows-audio/src/lib.rs') -Raw
if (-not $waveTable.Contains('C_ASSERT(KSAUDIO_SPEAKER_7POINT1_SURROUND == 0x63F);') -or
    -not $inventorySource.Contains('8 => 0x63F,') -or
    $waveTable.Contains('AR_CHANNEL_FORMATS(8, KSAUDIO_SPEAKER_7POINT1),')) {
    throw 'driver and user-mode inventory must agree on surround 7.1 mask 0x63F, not obsolete wide 0xFF'
}
# Match the name only: rustfmt may wrap the parameter list (c183b09c0 did).
$displayInventoryStart = $windowsAudioSource.IndexOf('unsafe fn enumerate_display_info_after_com_init(')
$stateInventoryStart = if ($displayInventoryStart -lt 0) { -1 } else {
    $windowsAudioSource.IndexOf('unsafe fn enumerate_states_after_com_init(', $displayInventoryStart)
}
if ($displayInventoryStart -lt 0 -or $stateInventoryStart -le $displayInventoryStart) {
    throw 'active endpoint display inventory function boundary is missing'
}
$displayInventorySource = $windowsAudioSource.Substring(
    $displayInventoryStart,
    $stateInventoryStart - $displayInventoryStart
)
# Since c183b09c0 the caller chooses: active endpoints for the format
# inventory, all states only for missing-microphone recovery.
if (-not $displayInventorySource.Contains('EnumAudioEndpoints(flow, state_mask)') -or
    -not ($displayInventorySource -match 'let state_mask = if active_only \{\s*DEVICE_STATE_ACTIVE') -or
    $displayInventorySource.Contains('DEVICE_STATE_ALL')) {
    throw 'endpoint format inventory must inspect active endpoints only, not disabled/stale endpoint records'
}
$topologyTable = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Filters/cabletopotable.h') -Raw
$infSource = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Main/AudioRouterVirtual.inx') -Raw
foreach ($required in @(
        'AUDIOROUTERVIRTUAL.WaveCableARender.szPname="AudioRouter Cable A Input"',
        'AUDIOROUTERVIRTUAL.WaveCableACapture.szPname="AudioRouter Cable A Output"',
        'AUDIOROUTERVIRTUAL.WaveCableHCapture.szPname="AudioRouter Cable H Output"',
        'AUDIOROUTERVIRTUAL.WaveCablePCapture.szPname="AudioRouter Cable P Output"',
        'AUDIOROUTERVIRTUAL_SA.DeviceDesc="AudioRouter Virtual Cable"',
        'HKR,,CableCount,0x00010001,2',
        'ROOT\AudioRouterVirtual')) {
    if (-not $infSource.Contains($required)) {
        throw "driver endpoint identity contract is missing: $required"
    }
}
if ($infSource.Contains('SWD\AudioRouterVirtual') -or
    ([regex]::Matches($infSource, '(?m)^AddInterface=')).Count -ne 160) {
    throw 'driver INF must contain only the root device and all 160 interfaces for sixteen cable pairs'
}
foreach ($required in @(
        'CableRenderWaveFilterDescriptor',
        'CableCaptureWaveFilterDescriptor',
        'DEFINE_CABLE_TOPOLOGY_PAIR(letter)',
        'eCableHRender, eCableHCapture',
        '&CableHRenderMiniports',
        '&CableHCaptureMiniports',
        'eCablePRender, eCablePCapture',
        '&CablePRenderMiniports',
        '&CablePCaptureMiniports',
        'C_ASSERT(eMaxDeviceType == 2 * AR_BRIDGE_MAX_CABLES);')) {
    if (-not $miniPairs.Contains($required)) {
        throw "cable-specific endpoint pair wiring is missing: $required"
    }
}
if ($miniPairs.Contains('SpeakerWaveMiniportFilterDescriptor') -or
    $miniPairs.Contains('MicArrayWaveMiniportFilterDescriptor') -or
    $miniPairs.Contains('MicArray1TopoMiniportFilterDescriptor')) {
    throw 'cable pairs must not retain the sample wave/microphone-array descriptors'
}
# W0 E1/E2: a signed audio driver ships no sample file-writing code and no
# unused sample topology sources. They were compiled by the original sample
# even though every cable uses cabletopotable.h/cablewavtable.h.
$utilitiesProject = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Utilities/Utilities.vcxproj') -Raw
$mainProject = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Main/Main.vcxproj') -Raw
$solution = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/AudioRouterVirtual.sln') -Raw
foreach ($removed in @('savedata.cpp', 'micarraytopo.cpp', 'speakertopo.cpp')) {
    if ($utilitiesProject.Contains($removed) -or $mainProject.Contains($removed) -or $solution.Contains($removed)) {
        throw "sample source $removed must not be compiled into the release driver"
    }
}
if ($solution.Contains('Source\Filters\Filters.vcxproj') -or $mainProject.Contains('Filters.lib')) {
    throw 'the sample Filters static library must not be built or linked; its cable header tables stay in ..\Filters'
}
foreach ($path in @(
        'Source/Utilities/savedata.cpp', 'Source/Utilities/savedata.h',
        'Source/Filters/micarraytopo.cpp', 'Source/Filters/micarraytopo.h',
        'Source/Filters/micarray1toptable.h', 'Source/Filters/micarraywavtable.h',
        'Source/Filters/speakertopo.cpp', 'Source/Filters/speakertopo.h',
        'Source/Filters/speakerwavtable.h', 'Source/Filters/speakerwavtable.h',
        'Source/Filters/speakertoptable.h')) {
    if (Test-Path -LiteralPath (Join-Path $workspace "drivers/audiorouter-virtual/$path")) {
        throw "removed sample source is still present: $path"
    }
}
$commonSource = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Main/common.cpp') -Raw
foreach ($forbidden in @('CSaveData', 'InitializeWorkItems', 'DestroyWorkItems', 'savedata.h')) {
    if ($commonSource.Contains($forbidden)) {
        throw "adapter common must not reference the sample file writer: $forbidden"
    }
}
if (-not $miniPairs.Contains('&DEVPKEY_KsAudio_PacketSize_Constraints2') -or
    $miniPairs.Contains('DEVPKEY_DeviceInterface_FriendlyName')) {
    throw 'wave interfaces must retain packet constraints without relying on ignored adapter friendly-name properties'
}
$pinCategoryGuids = Join-Path $workspace 'drivers/audiorouter-virtual/Source/Filters/cabletopotable.h'
$pinCategoryGuids = Get-Content -LiteralPath $pinCategoryGuids -Raw
if (([regex]::Matches($pinCategoryGuids, 'static const GUID Cable[A-P]RenderPinName')).Count -ne 16 -or
    ([regex]::Matches($pinCategoryGuids, 'static const GUID Cable[A-P]CapturePinCategory')).Count -ne 16 -or
    ([regex]::Matches($infSource, '(?m)^HKR,MediaCategories\\%GUID\.Cable[A-P]RenderPinName%,Name,,%Name\.Cable[A-P]RenderPinName%\r?$')).Count -ne 16 -or
    ([regex]::Matches($infSource, '(?m)^HKR,MediaCategories\\%GUID\.Cable[A-P]CapturePinCategory%,Name,,%Name\.Cable[A-P]CapturePinCategory%\r?$')).Count -ne 16) {
    throw 'each render bridge pin name and capture bridge pin category must be uniquely registered'
}
foreach ($required in @('&Cable##letter##RenderPinName', '&KSNODETYPE_ANALOG_CONNECTOR', '&Cable##letter##CapturePinCategory')) {
    if (-not $topologyTable.Contains($required)) { throw "per-cable bridge pin naming/type is not assigned: $required" }
}
if (-not $topologyTable.Contains('KSPIN_DATAFLOW_OUT, KSPIN_COMMUNICATION_NONE, &KSNODETYPE_ANALOG_CONNECTOR, &Cable##letter##RenderPinName') -or
    $topologyTable.Contains('&KSNODETYPE_SPEAKER') -or
    ([regex]::Matches($infSource, '(?m)^HKR,EP\\0,%PKEY_AudioDevice_EnableEndpointByDefault%,0x00010001,0x00000101\r?$')).Count -ne 32) {
    throw 'render bridges must use unique non-speaker names and explicit render-only enable policy on all 32 interfaces'
}
if (-not $bridgeHeader.Contains('#define AR_BRIDGE_LEASE_SLOTS (AR_BRIDGE_MAX_CABLES * 2)')) {
    throw 'bridge lease table must reserve one slot per cable and direction'
}
foreach ($required in @(
        'AR_CHANNEL_FORMATS(1, KSAUDIO_SPEAKER_MONO)',
        'AR_CHANNEL_FORMATS(2, KSAUDIO_SPEAKER_STEREO)',
        'AR_CHANNEL_FORMATS(4, KSAUDIO_SPEAKER_QUAD)',
        'AR_CHANNEL_FORMATS(6, KSAUDIO_SPEAKER_5POINT1)',
        'AR_CHANNEL_FORMATS(8, KSAUDIO_SPEAKER_7POINT1_SURROUND)',
        'AR_RATE_FORMATS(ch, mask, 44100)',
        'AR_RATE_FORMATS(ch, mask, 48000)',
        'AR_RATE_FORMATS(ch, mask, 96000)',
        'AR_WFX_PCM(ch, rate, 16, 16, mask)',
        'AR_WFX_PCM(ch, rate, 32, 24, mask)',
        'AR_WFX_PCM(ch, rate, 32, 32, mask)',
        'AR_WFX_FLOAT(ch, rate, mask)',
        '&CableSupportedFormats[19].DataFormat')) {
    if (-not $waveTable.Contains($required)) {
        throw "required cable format inventory is missing: $required"
    }
}
foreach ($required in @(
        '#define AR_RANGE_WITH_ATTRIBUTES(range)',
        'AR_RANGE_WITH_ATTRIBUTES(&CablePcmDataRanges[0])',
        'AR_RANGE_WITH_ATTRIBUTES(&CablePcmDataRanges[4])',
        'AR_RANGE_WITH_ATTRIBUTES(&CableFloatDataRanges[0])',
        'AR_RANGE_WITH_ATTRIBUTES(&CableFloatDataRanges[4])',
        'C_ASSERT(SIZEOF_ARRAY(CableStreamDataRanges) == 20)')) {
    if (-not $waveTable.Contains($required)) {
        throw "KS data-range attribute list pairing is missing: $required"
    }
}
if ($waveTable -match '(?s)CableStreamDataRanges\[\]\s*=\s*\{[^}]*PKSDATARANGE\(&PinDataRangeAttributeList\)\s*\}') {
    throw 'KS data-range attribute pointers must follow each flagged range, not appear only once at the end'
}
if ($topologyTable.Contains('KSNODETYPE_MICROPHONE_ARRAY') -or
    $topologyTable.Contains('KSNODETYPE_VOLUME') -or
    $topologyTable.Contains('KSNODETYPE_MUTE')) {
    throw 'cable topologies must have no microphone-array or inserted processing nodes'
}
$infGenerator = Join-Path $workspace 'tools/m03-inf-gen/generate.ps1'
& $infGenerator -Check
$buildScript = Get-Content -LiteralPath $build -Raw
$manageScript = Get-Content -LiteralPath $manage -Raw
foreach ($required in @(
        'ParameterSetName = ''Install''',
        'ParameterSetName = ''Uninstall''',
        'Preview',
        'AllowDriverInstall',
        'Refusing to overwrite existing lifecycle state',
        'refusing unmanaged cleanup',
        '$driverRootPrefix',
        'Assert-NoReparsePath',
        'Assert-NoReparseAncestors',
        '$maxStateBytes',
        'Read-BoundedState',
        'Assert-AudioRouterInf',
        'Assert-AudioRouterPackage',
        'package is incomplete',
        'package file cannot be a reparse point',
        'packageFiles',
        'lifecycle state file cannot be a reparse point',
        'lifecycle state file exceeds',
        'FileAttributes]::ReparsePoint',
        'temporaryStatePath',
        'automatic driver rollback',
        '/add-driver',
        '/delete-driver',
        'publishedName -notmatch ''^oem\d+\.inf$''',
        'Lifecycle state INF does not match the requested INF')) {
    if (-not $manageScript.Contains($required)) {
        throw "guarded driver lifecycle control is missing: $required"
    }
}
foreach ($required in @(
        '$outputWasProvided',
        '$outputExistedBeforeBuild',
        '$platformOutputRoot',
        '$outputIsUnderTemp',
        'Preserved caller-owned build output')) {
    if (-not $buildScript.Contains($required)) {
        throw "driver build cleanup guard is missing: $required"
    }
}

$buildOutput = @(& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $build -Platform $Platform 2>&1)
if ($LASTEXITCODE -ne 0) {
    throw "AudioRouter virtual-driver build failed with exit code $LASTEXITCODE"
}
$buildText = $buildOutput -join "`n"
$expectedPlatformRoot = [IO.Path]::Combine($workspace, 'drivers', 'audiorouter-virtual', $Platform)
$unexpectedPlatform = if ($Platform -eq 'x64') { 'ARM64' } else { 'x64' }
if ($buildText -notmatch [regex]::Escape("Driver binary: $expectedPlatformRoot") -or
    $buildText -notmatch [regex]::Escape("Driver INF: $expectedPlatformRoot") -or
    $buildText -match [regex]::Escape("Driver binary: $([IO.Path]::Combine($workspace, 'drivers', 'audiorouter-virtual', $unexpectedPlatform))") -or
    $buildText -match [regex]::Escape("Driver INF: $([IO.Path]::Combine($workspace, 'drivers', 'audiorouter-virtual', $unexpectedPlatform))")) {
    throw "driver build reported an artifact outside the requested $Platform platform root`n$buildText"
}

# Exercise the lifecycle guard against the generated .inf but no state record.
# This must reach the precise missing-state refusal after walking the file's
# parent chain, and must never invoke pnputil or delete a package.
$guardState = Join-Path ([IO.Path]::GetTempPath()) ('audiorouter-driver-guard-' + [guid]::NewGuid().ToString('N') + '.json')
$trackedState = Join-Path ([IO.Path]::GetTempPath()) ('audiorouter-driver-tracked-' + [guid]::NewGuid().ToString('N') + '.json')
$incompletePackage = Join-Path $expectedPlatformRoot ('Release/package/audiorouter-incomplete-' + [guid]::NewGuid().ToString('N'))
$guardInf = Join-Path $expectedPlatformRoot 'Release/package/AudioRouterVirtual.inf'
$foreignInf = Join-Path $expectedPlatformRoot 'Release/package/audiorouter-foreign-test.inf'
$guardStdout = [IO.Path]::GetTempFileName()
$guardStderr = [IO.Path]::GetTempFileName()
$consentStdout = [IO.Path]::GetTempFileName()
$consentStderr = [IO.Path]::GetTempFileName()
if (-not (Test-Path -LiteralPath $guardInf -PathType Leaf)) {
    throw "generated driver INF is missing for lifecycle regression: $guardInf"
}
try {
    'Class=MEDIA' | Set-Content -LiteralPath $foreignInf -Encoding ASCII -NoNewline
    $identityProcess = Start-Process -FilePath $powershellExe -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $manage,
        '-Install', '-Preview', '-Inf', $foreignInf, '-State', $guardState
    ) -RedirectStandardOutput $guardStdout -RedirectStandardError $guardStderr -PassThru
    $identityProcess.WaitForExit(); $identityProcess.Refresh()
    $identityOutput = ((Get-Content -LiteralPath $guardStdout -Raw -ErrorAction SilentlyContinue) +
        (Get-Content -LiteralPath $guardStderr -Raw -ErrorAction SilentlyContinue))
    if ($identityProcess.ExitCode -eq 0 -or $identityOutput -notmatch 'not an AudioRouter package') {
        throw "driver lifecycle accepted an unrelated INF: $identityOutput"
    }

    New-Item -ItemType Directory -Path $incompletePackage | Out-Null
    foreach ($packageFile in @('AudioRouterVirtual.inf', 'AudioRouterVirtual.sys', 'AudioRouterVirtual.cat')) {
        Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $guardInf) $packageFile) `
            -Destination (Join-Path $incompletePackage $packageFile)
    }
    Remove-Item -LiteralPath (Join-Path $incompletePackage 'AudioRouterVirtual.sys') -Force
    $incompleteInf = Join-Path $incompletePackage 'AudioRouterVirtual.inf'
    $incompleteProcess = Start-Process -FilePath $powershellExe -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $manage,
        '-Install', '-Preview', '-Inf', $incompleteInf, '-State', $guardState
    ) -RedirectStandardOutput $guardStdout -RedirectStandardError $guardStderr -PassThru
    $incompleteProcess.WaitForExit(); $incompleteProcess.Refresh()
    $incompleteOutput = ((Get-Content -LiteralPath $guardStdout -Raw -ErrorAction SilentlyContinue) +
        (Get-Content -LiteralPath $guardStderr -Raw -ErrorAction SilentlyContinue))
    if ($incompleteProcess.ExitCode -eq 0 -or $incompleteOutput -notmatch 'package is incomplete') {
        throw "driver lifecycle accepted an incomplete package: $incompleteOutput"
    }

    $previewOutput = @(& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $manage `
        -Install -Preview -Inf $guardInf -State $guardState)
    if ($LASTEXITCODE -ne 0) { throw "driver lifecycle preview failed with exit code $LASTEXITCODE" }
    $preview = ($previewOutput -join "`n") | ConvertFrom-Json
    if ($preview.mutates -ne $false -or $preview.action -ne 'install' -or
        $preview.ready -ne $true -or $preview.statePresent -ne $false -or
         $preview.packageFiles.'AudioRouterVirtual.sys' -eq $null -or
         $preview.packageFiles.'AudioRouterVirtual.cat' -eq $null -or
         $preview.consentProvided -ne $false -or $preview.command[0] -ne '/add-driver' -or
        (Test-Path -LiteralPath $guardState)) {
        throw "driver lifecycle preview was not read-only or did not describe install: $($previewOutput -join ' ')"
    }

    $consentProcess = Start-Process -FilePath $powershellExe -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $manage,
        '-Install', '-Inf', $guardInf, '-State', $guardState
    ) -RedirectStandardOutput $consentStdout -RedirectStandardError $consentStderr -PassThru
    $consentProcess.WaitForExit(); $consentProcess.Refresh()
    $consentOutput = ((Get-Content -LiteralPath $consentStdout -Raw -ErrorAction SilentlyContinue) +
        (Get-Content -LiteralPath $consentStderr -Raw -ErrorAction SilentlyContinue))
    if ($consentProcess.ExitCode -eq 0 -or $consentOutput -notmatch 'require .*AllowDriverInstall') {
        throw "driver install did not fail closed without consent: $consentOutput"
    }

    $uninstallPreviewOutput = @(& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $manage `
        -Uninstall -Preview -Inf $guardInf -State $guardState)
    if ($LASTEXITCODE -ne 0) { throw "driver lifecycle uninstall preview failed with exit code $LASTEXITCODE" }
    $uninstallPreview = ($uninstallPreviewOutput -join "`n") | ConvertFrom-Json
    if ($uninstallPreview.mutates -ne $false -or $uninstallPreview.action -ne 'uninstall' -or
        $uninstallPreview.ready -ne $false -or $uninstallPreview.statePresent -ne $false -or
        $uninstallPreview.blocker -notmatch 'no lifecycle state') {
        throw "driver lifecycle preview did not describe the missing uninstall state: $($uninstallPreviewOutput -join ' ')"
    }

    @{ schemaVersion = 1; inf = $guardInf; publishedName = 'oem123.inf' } |
        ConvertTo-Json | Set-Content -LiteralPath $trackedState -Encoding UTF8 -NoNewline
    $trackedPreviewOutput = @(& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $manage `
        -Uninstall -Preview -Inf $guardInf -State $trackedState)
    if ($LASTEXITCODE -ne 0) { throw "tracked driver lifecycle preview failed with exit code $LASTEXITCODE" }
    $trackedPreview = ($trackedPreviewOutput -join "`n") | ConvertFrom-Json
    if ($trackedPreview.mutates -ne $false -or $trackedPreview.ready -ne $true -or
        $trackedPreview.publishedName -ne 'oem123.inf' -or
        $trackedPreview.command[0] -ne '/delete-driver' -or $trackedPreview.command[1] -ne 'oem123.inf') {
        throw "tracked driver lifecycle preview did not describe uninstall: $($trackedPreviewOutput -join ' ')"
    }

    $guardProcess = Start-Process -FilePath $powershellExe -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $manage,
        '-Uninstall', '-AllowDriverInstall', '-Inf', $guardInf, '-State', $guardState
    ) -RedirectStandardOutput $guardStdout -RedirectStandardError $guardStderr -PassThru
    $guardProcess.WaitForExit(); $guardProcess.Refresh()
    $guardOutput = ((Get-Content -LiteralPath $guardStdout -Raw -ErrorAction SilentlyContinue) +
        (Get-Content -LiteralPath $guardStderr -Raw -ErrorAction SilentlyContinue))
    if ($guardProcess.ExitCode -eq 0 -or $guardOutput -notmatch 'No lifecycle state exists') {
        throw "driver lifecycle guard did not refuse an untracked package: $guardOutput"
    }
} finally {
    foreach ($guardPath in @($foreignInf, $guardState, $trackedState, $guardStdout, $guardStderr, $consentStdout, $consentStderr)) {
        if (Test-Path -LiteralPath $guardPath) { Remove-Item -LiteralPath $guardPath -Force }
    }
    if (Test-Path -LiteralPath $incompletePackage) {
        Remove-Item -LiteralPath $incompletePackage -Recurse -Force
    }
}

$source = Get-Content -LiteralPath $adapter -Raw
$bridgeHeader = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Inc/bridgeio.h') -Raw
if (-not $bridgeHeader.Contains('Request->Reserved2 != 0')) {
    throw 'bridge request validation must reject non-zero reserved fields'
}
foreach ($required in @(
        "Request->BusId[index] == L'\0'",
        "Request->BusId[index] != L'\0'")) {
    if (-not $bridgeHeader.Contains($required)) {
        throw "bridge UTF-16 identity validation is missing: $required"
    }
}
foreach ($required in @(
        'if (Irp == NULL)',
        'NTSTATUS BridgeControlCreateClose',
        'if (stack == NULL)',
        'stack == NULL || stack->FileObject == NULL',
        'IoCreateDeviceSecure',
        'AUDIOROUTER_BRIDGE_DEVICE_SDDL',
        'IoCreateSymbolicLink',
        'DriverObject->MajorFunction[IRP_MJ_DEVICE_CONTROL] = BridgeControlDeviceControl',
        'DriverObject->MajorFunction[IRP_MJ_CLEANUP] = BridgeControlCreateClose',
        'DriverObject->MajorFunction[IRP_MJ_CLOSE] = BridgeControlCreateClose',
    'IOCTL_AUDIOROUTER_BRIDGE_OPEN &&',
    'IOCTL_AUDIOROUTER_BRIDGE_HEARTBEAT',
    'request->SectionHandle == 0',
    'request->SectionHandle != 0',
    'BridgeRequestsHaveSameLeaseIdentity',
    'SectionHandle and MappingBytes',
    'Left->Generation == Right->Generation',
    'RtlCompareMemory(Left->BusId, Right->BusId')) {
    if (-not $source.Contains($required)) {
        throw "driver IOCTL handle-role validation is missing: $required"
    }
}
foreach ($required in @(
        'AudioRouterCopyLeaseBlockForDirection',
        'AudioRouterPublishLeaseBlockForDirection',
        'AudioRouterGetLeaseShapeForDirection')) {
    if (-not $source.Contains($required)) {
        throw "driver bridge direction export is missing: $required"
    }
}
# Regression: PortCls initialization used to overwrite the bridge dispatch
# entries, so helper status opened the zero-extension control device in PortCls
# and crashed the VM. Moving handlers alone must not intercept audio FDO IRPs.
$portInit = $source.IndexOf('ntStatus =  PcInitializeAdapterDriver(')
# Since the control device is published at StartDevice (not DriverEntry), the
# creation call to compare against is StartDevice's. A check for the old
# DriverEntry call site silently matched nothing (-1) and always threw.
$controlPublish = $source.IndexOf('CreateBridgeControlDevice(DeviceObject->DriverObject)')
foreach ($major in @('CREATE', 'CLEANUP', 'CLOSE', 'DEVICE_CONTROL')) {
    $registration = $source.IndexOf("DriverObject->MajorFunction[IRP_MJ_$major] = BridgeControl")
    if ($portInit -lt 0 -or $registration -le $portInit -or $controlPublish -le $registration) {
        throw "bridge $major dispatch must be registered after PortCls initialization and before control publication"
    }
}
foreach ($handler in @('BridgeControlCreateClose', 'BridgeControlDeviceControl')) {
    # IRPs are completed by the handler, hence _Inout_ since the dispatch
    # wrapper rewrite; the old _In_ pattern never matched and always threw.
    $body = [regex]::Match($source, "(?s)NTSTATUS $handler\(_In_ PDEVICE_OBJECT DeviceObject, _Inout_ PIRP Irp\).*?\n\}").Value
    # Identity is resolved from the object (a deleted control device still
    # receives CLEANUP/CLOSE), so the guard is IsBridgeControlDevice, not the
    # old g_BridgeControlDevice pointer comparison.
    if (-not $body.Contains('if (!IsBridgeControlDevice(DeviceObject))') -or
        -not $body.Contains('return PcDispatchIrp(DeviceObject, Irp);') -or
        $body.IndexOf('return PcDispatchIrp(DeviceObject, Irp);') -gt $body.IndexOf('CompleteBridgeIrp(')) {
        throw "$handler must forward audio device requests before bridge processing/completion"
    }
}
$publishRequestStart = $source.IndexOf('static void PublishBridgeRequest(')
$publishRequestEnd = $source.IndexOf('// This helper is intentionally independent', $publishRequestStart)
if ($publishRequestStart -lt 0 -or $publishRequestEnd -le $publishRequestStart) {
    throw 'callback request publication helper boundary is missing'
}
$publishRequest = $source.Substring($publishRequestStart, $publishRequestEnd - $publishRequestStart)
$generationClear = $publishRequest.IndexOf('Request.Generation), 0)')
$requestCopy = $publishRequest.IndexOf('Lease->Request.ProtocolMajor = Request->ProtocolMajor;')
$generationPublish = $publishRequest.LastIndexOf('Request->Generation))')
if ($generationClear -lt 0 -or $requestCopy -le $generationClear -or
    $generationPublish -le $requestCopy) {
    throw 'callback request publication must clear generation, publish shape, then publish generation'
}
foreach ($required in @(
        'StoreBridgeUshort(&Lease->Request.Channels',
        '&Lease->Request.FramesPerQuantum',
        '&Lease->Request.Direction')) {
    if (-not $publishRequest.Contains($required)) {
        throw "callback request publication is missing atomic shape store: $required"
    }
}
if (-not $source.Contains('ClearBridgeRequest(')) {
    throw 'callback request teardown helper is missing'
}
foreach ($required in @(
        'ReleaseLeasesOwnedByFileObject',
        'IRP_MJ_CLEANUP',
        'IRP_MJ_CLOSE',
        'DriverObject->MajorFunction[IRP_MJ_CLEANUP] = BridgeControlCreateClose',
    'OwnerFileObject == FileObject',
    'lease->Active || lease->Retiring',
    'lease->OwnerFileObject = stack->FileObject',
    'lease->RundownStarted == oldRundownStarted',
    'Do not resurrect a lease for a closed handle',
    'RetireBridgeResources(lease, mappedView, sectionObject')) {
    if (-not $source.Contains($required)) {
        throw "driver close cleanup is missing required ownership invariant: $required"
    }
}
if ($source.Contains('if (lease->Retiring)')) {
    throw 'bridge retirement cleanup must use captured state after rundown, not an unlocked lease read'
}
$deleteStart = $source.IndexOf('void DeleteBridgeControlDevice()')
$deleteEnd = $source.IndexOf('#pragma code_seg("PAGE")', $deleteStart)
if ($deleteStart -lt 0 -or $deleteEnd -le $deleteStart) {
    throw 'bridge unload cleanup boundary is missing'
}
$deleteSource = $source.Substring($deleteStart, $deleteEnd - $deleteStart)
$retireIndex = $deleteSource.IndexOf('RetireBridgeResources(')
$clearIndex = $deleteSource.IndexOf('ClearBridgeRequest(&g_BridgeLeases[index])')
if ($retireIndex -lt 0 -or $clearIndex -le $retireIndex) {
    throw 'bridge unload must clear request identity after rundown retirement'
}
$copyStart = $source.IndexOf('NTSTATUS AudioRouterCopyLeaseBlock(')
$copyEnd = $source.IndexOf('static void RetireBridgeResources(', $copyStart)
if ($copyStart -lt 0 -or $copyEnd -le $copyStart) {
    throw 'driver callback lease helper boundary is missing'
}
$copyHelper = $source.Substring($copyStart, $copyEnd - $copyStart)
foreach ($required in @(
        'ExAcquireRundownProtection',
        'InterlockedCompareExchangePointer',
        'InterlockedCompareExchange64',
        'MinimumSequence',
        'AudioRouterCopyBridgeBlock',
        'generation != 0',
        'STATUS_RETRY',
        'ExReleaseRundownProtection')) {
    if (-not $copyHelper.Contains($required)) {
        throw "callback lease helper is missing required invariant: $required"
    }
}
if ($copyHelper.Contains('KeAcquireSpinLock')) {
    throw 'callback lease helper must not acquire the lease spin lock'
}
if (-not $copyHelper.Contains('direction == AR_BRIDGE_DIRECTION_CAPTURE_SINK')) {
    throw 'capture endpoint consumer must read the capture-sink lease'
}
if (-not $source.Contains('AudioRouterValidateNextGeneration(') -or
    -not $source.Contains('AudioRouterRecordGeneration(&lease->LastGeneration, &lease->PriorGeneration, request->Generation);')) {
    throw 'bridge OPEN must reject reused generations and retain the last published generation'
}
$streamSource = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Main/minwavertstream.cpp') -Raw
if (-not $source.Contains('AudioRouterParseCableBusId(') -or
    -not $source.Contains('busIndex >= g_EnabledCableCount') -or
    -not $streamSource.Contains('GetCableBusIndex()') -or
    -not $streamSource.Contains('sampleRate == m_pWfExt->Format.nSamplesPerSec')) {
    throw 'driver bridge must bind cable IDs to stable enabled buses and reject rate mismatches'
}
$readBytesStart = $streamSource.IndexOf('VOID CMiniportWaveRTStream::ReadBytes')
$readBytesEnd = $streamSource.IndexOf('#pragma code_seg("PAGE")', $readBytesStart)
if ($readBytesStart -lt 0 -or $readBytesEnd -le $readBytesStart) {
    throw 'ReadBytes callback boundary is missing'
}
$readBytesSource = $streamSource.Substring($readBytesStart, $readBytesEnd - $readBytesStart)
if ($readBytesSource.Contains('m_SaveData.WriteData')) {
    throw 'ReadBytes callback must not perform diagnostic file output'
}
if (-not $readBytesSource.Contains('m_pDmaBuffer == NULL || m_ulDmaBufferSize == 0')) {
    throw 'ReadBytes callback must fail closed before DMA-buffer modulo arithmetic'
}
foreach ($required in @(
        'AudioRouterGetLeaseShapeForDirection(',
        'm_BridgeScratchFrames = 0;',
        'm_BridgeScratchFrameOffset = 0;',
        'm_BridgeScratchFrames > m_BridgePublishFrames',
        'stale frame state',
        'AdvanceDmaOffset(',
        'nextWritePosition')) {
    if (-not $streamSource.Contains($required)) {
        throw "WaveRT bridge scratch-shape guard is missing: $required"
    }
}
if ($streamSource.Contains('RtlZeroMemory(m_BridgeScratch,')) {
    throw 'WaveRT audio callbacks must invalidate scratch by bounds without clearing the maximum 256 KiB buffer'
}

$publishStart = $source.IndexOf('NTSTATUS AudioRouterPublishLeaseBlock(')
$publishEnd = $source.IndexOf('static void RetireBridgeResources(', $publishStart)
if ($publishStart -lt 0 -or $publishEnd -le $publishStart) {
    throw 'capture callback publisher boundary is missing'
}
$publishHelper = $source.Substring($publishStart, $publishEnd - $publishStart)
foreach ($required in @(
        'AR_BRIDGE_DIRECTION_RENDER_SOURCE',
        'USHORT framesPerQuantum',
        'LoadBridgeUshort(&Lease->Request.FramesPerQuantum)',
        'USHORT channels',
        'LoadBridgeUshort(&Lease->Request.Channels)',
        'framesPerQuantum != Frames',
        'channels != Channels',
        'InterlockedIncrement64',
        'InterlockedCompareExchange64',
        'generation == 0',
        'nextSequence == MAXULONGLONG',
        'STATUS_DEVICE_NOT_READY',
        'STATUS_DEVICE_BUSY',
        'STATUS_INTEGER_OVERFLOW',
        'ExReleaseRundownProtection')) {
    if (-not $publishHelper.Contains($required)) {
        throw "capture callback publisher is missing required invariant: $required"
    }
}
if ($publishHelper.Contains('KeAcquireSpinLock')) {
    throw 'capture callback publisher must not acquire the lease spin lock'
}

$stream = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Main/minwavertstream.cpp') -Raw
foreach ($required in @(
        'IsBridgePcmFormat',
        'ReadBridgeSample',
        'WriteBridgeSample',
        'KSDATAFORMAT_SUBTYPE_PCM',
        'KSDATAFORMAT_SUBTYPE_IEEE_FLOAT',
        'Format->Samples.wValidBitsPerSample == 24',
        'AudioRouterDoubleToPcm32',
        'WriteBridgeSample(',
        'ReadBridgeSample(')) {
    if (-not $stream.Contains($required)) {
        throw "WaveRT bridge PCM conversion guard is missing: $required"
    }
}
foreach ($required in @(
        'AudioRouterCopyLeaseBlockForDirection',
        'AudioRouterPublishLeaseBlockForDirection',
        'AudioRouterGetLeaseShapeForDirection',
        'RefreshBridgePublishShape();',
        'm_BridgeScratch',
        'm_CaptureQueue.Sequence',
        'header.Sequence',
        'header.Frames',
        'AR_BRIDGE_DIRECTION_RENDER_SOURCE',
        'AR_BRIDGE_DIRECTION_CAPTURE_SINK',
        'RtlZeroMemory')) {
    if (-not $stream.Contains($required)) {
        throw "WaveRT bridge fill path is missing required fail-closed seam: $required"
    }
}
if (-not $stream.Contains('ReadBytes(ByteDisplacement);')) {
    throw 'WaveRT render consumption must run the bridge publisher even when file diagnostics are disabled'
}
$updatePositionStart = $stream.IndexOf('VOID CMiniportWaveRTStream::UpdatePosition')
$writeBytesStart = $stream.IndexOf('VOID CMiniportWaveRTStream::WriteBytes', $updatePositionStart)
if ($updatePositionStart -lt 0 -or $writeBytesStart -le $updatePositionStart) {
    throw 'WaveRT position-update callback boundary is missing'
}
$updatePositionSource = $stream.Substring($updatePositionStart, $writeBytesStart - $updatePositionStart)
foreach ($required in @('WriteBytes(ByteDisplacement);', 'ReadBytes(ByteDisplacement);')) {
    if (-not $updatePositionSource.Contains($required)) {
        throw "WaveRT position-update callback does not reach the bridge path: $required"
    }
}
$timerStart = $stream.LastIndexOf('TimerNotifyRT')
if ($timerStart -lt 0) {
    throw 'WaveRT timer callback boundary is missing'
}
$timerSource = $stream.Substring($timerStart)
if (-not $timerSource.Contains('_this->UpdatePosition(qpc);')) {
    throw 'WaveRT timer callback does not reach the position-update bridge path'
}
$captureUpdate = $timerSource.IndexOf('_this->UpdatePosition(qpc);')
$notificationGate = $timerSource.IndexOf('if (!bufferCompleted && !_this->m_bEoSReceived)')
if ($captureUpdate -lt 0 -or
    $notificationGate -le $captureUpdate -or
    ([regex]::Matches($timerSource, '_this->UpdatePosition\(qpc\);')).Count -ne 1) {
    throw 'both directions must service DMA before the notification gate, without double updates'
}
$readBytesStart = $stream.IndexOf('VOID CMiniportWaveRTStream::ReadBytes')
$readBytesEnd = $stream.IndexOf('BOOLEAN CMiniportWaveRTStream::RefreshBridgePublishShape', $readBytesStart)
if ($readBytesStart -lt 0 -or $readBytesEnd -le $readBytesStart) {
    throw 'WaveRT capture callback boundary is missing'
}
$readBytesSource = $stream.Substring($readBytesStart, $readBytesEnd - $readBytesStart)
if (-not $readBytesSource.Contains('RefreshBridgePublishShape();')) {
    throw 'WaveRT render callback must refresh the capture-sink bridge shape before publication'
}
$writeBytesSource = $stream.Substring($writeBytesStart, $readBytesStart - $writeBytesStart)
if (-not $writeBytesSource.Contains('AudioRouterCopyLeaseBlockForDirection')) {
    throw 'WaveRT capture callback must consume only through the bounded bridge helper'
}
if (-not $writeBytesSource.Contains('AR_BRIDGE_DIRECTION_CAPTURE_SINK')) {
    throw 'WaveRT capture callback must consume the capture-sink lease direction'
}
if (-not $writeBytesSource.Contains('AR_BRIDGE_DIRECTION_CAPTURE_SINK, &readFrames, &readChannels')) {
    throw 'WaveRT capture callback must track the capture-sink lease generation'
}
if (-not $writeBytesSource.Contains('m_CaptureQueue.Reset();')) {
    throw 'WaveRT capture callback must reset its minimum sequence at sink lease turnover'
}
foreach ($required in @('m_CaptureQueue.Clear();', 'header.Generation != readGeneration',
        'captureBlocks[slot]', 'm_CaptureQueue.Consume(copyFrames)',
        'captureSnapshotValid = false', 'prefetch();')) {
    if (-not $writeBytesSource.Contains($required)) {
        throw "capture prefetch integration is missing: $required"
    }
}
if (-not $writeBytesSource.Contains('header.Channels != bridgeChannels')) {
    throw 'WaveRT render callback must reject a bridge channel-shape mismatch'
}
# A lease at another rate/channel count must produce silence, never a
# wrong-speed stream (17 §5.2), and the mismatch must be counted.
foreach ($required in @(
        'readSampleRate == m_pWfExt->Format.nSamplesPerSec &&',
        'if (!captureLeaseUsable ||',
        'activity.FormatMismatches',
        'activity.UnderrunFrames += frames - writtenFrames',
        'AudioRouterSequenceGap(',
        'RecordBridgeActivity(AR_BRIDGE_DIRECTION_CAPTURE_SINK')) {
    if (-not $writeBytesSource.Contains($required)) {
        throw "WaveRT capture callback is missing a format/counter invariant: $required"
    }
}
$minipairs = Get-Content -LiteralPath (Join-Path $workspace 'drivers/audiorouter-virtual/Source/Filters/minipairs.h') -Raw
foreach ($required in @(
        'DEVPKEY_KsAudio_PacketSize_Constraints2',
        'g_CableWaveInterfaceProperties[]',
        'SIZEOF_ARRAY(g_CableWaveInterfaceProperties)')) {
    if (-not $minipairs.Contains($required)) {
        throw "cable wave interfaces must advertise low-latency packet constraints: $required"
    }
}
foreach ($required in @(
        'ReadBridgeConfig(DeviceObject)',
        'AudioRouterMinPacketPeriodHns(g_BridgeConfig.MinPeriodFrames)',
        'AudioRouterLeaseWithinConfig(request->LeaseMs, &g_BridgeConfig)')) {
    if (-not $source.Contains($required)) {
        throw "registry configuration (17 §5.5) is not applied: $required"
    }
}
# The packet constraint must be set before any filter registers its interface.
if ($source.IndexOf('g_CablePacketSizeConstraints.MinPacketPeriodInHns') -gt $source.IndexOf('InstallAllRenderFilters(DeviceObject')) {
    throw 'packet constraints must be configured before the cable filters are installed'
}
foreach ($required in @(
        'IOCTL_AUDIOROUTER_BRIDGE_QUERY',
        'AudioRouterValidateBridgeQueryLength(',
        'AudioRouterValidateBridgeRequestLength(',
        'AudioRouterValidateBridgeOpenExtension(',
        'InitializeBridgeViewHeader(mappedView, payloadOffset);',
        'AudioRouterRenderSlotAvailable(',
        'static_cast<UCHAR*>(view) + AR_BRIDGE_READER_SEQUENCE_OFFSET),')) {
    if (-not $source.Contains($required)) {
        throw "bridge protocol negotiation/counter invariant is missing: $required"
    }
}
if (-not $writeBytesSource.Contains('while (writtenFrames < frames)')) {
    throw 'WaveRT capture callback must drain successive bridge quanta within one DMA segment'
}
if (-not $writeBytesSource.Contains('writtenFrames += copyFrames')) {
    throw 'WaveRT capture callback must advance bounded bridge-quantum consumption'
}
$callbackBoundaries = @(
    $stream.Substring($stream.IndexOf('VOID CMiniportWaveRTStream::WriteBytes'), $stream.IndexOf('VOID CMiniportWaveRTStream::ReadBytes') - $stream.IndexOf('VOID CMiniportWaveRTStream::WriteBytes')),
    $readBytesSource
)
foreach ($callback in $callbackBoundaries) {
    foreach ($forbidden in @('KeWaitFor', 'KeDelayExecutionThread', 'ExAllocatePool', 'IoQueueWorkItem')) {
        if ($callback.Contains($forbidden)) {
            throw "WaveRT bridge callback contains a forbidden realtime operation: $forbidden"
        }
    }
    $loggingLine = $callback -split "`r?`n" | Where-Object {
        $trimmed = $_.TrimStart()
        $trimmed.StartsWith('DPF_') -or $trimmed.StartsWith('DbgPrint')
    } | Select-Object -First 1
    if ($null -ne $loggingLine) {
        throw 'WaveRT bridge callback contains a forbidden realtime logging call'
    }
}
if (-not $readBytesSource.Contains('AudioRouterPublishLeaseBlockForDirection')) {
    throw 'WaveRT capture callback must publish only through the bounded bridge helper'
}
if (-not $readBytesSource.Contains('AR_BRIDGE_DIRECTION_RENDER_SOURCE')) {
    throw 'WaveRT render callback must publish the render-source lease direction'
}
if (-not $stream.Substring($stream.IndexOf('BOOLEAN CMiniportWaveRTStream::RefreshBridgePublishShape')).Contains('AR_BRIDGE_DIRECTION_RENDER_SOURCE')) {
    throw 'WaveRT render callback must negotiate the render-source lease shape'
}
if (-not $stream.Substring($stream.IndexOf('VOID CMiniportWaveRTStream::WriteBytes')).Contains('RtlZeroMemory')) {
    throw 'WaveRT render callback must retain a fail-closed silence path'
}
if (-not $stream.Contains('IID_IMiniportWaveRTOutputStream) && (!this->m_bCapture)')) {
    throw 'WaveRT capture streams must not advertise the render-stream interface'
}
if (-not $stream.Contains('m_pDmaBuffer == NULL || m_ulDmaBufferSize == 0 || m_ulDmaMovementRate == 0')) {
    throw 'WaveRT position callback must fail closed before DMA buffer arithmetic'
}
if (-not $stream.Contains('m_ullPerformanceCounterFrequency.QuadPart == 0')) {
    throw 'WaveRT position callback must reject an uninitialized performance-counter frequency'
}
if (-not $stream.Contains('static_cast<ULONGLONG>(hnsCurrentTime) < m_ullDmaTimeStamp') -or
    $stream.Contains('static_cast<ULONGLONG>(ilQPC.QuadPart) < m_ullDmaTimeStamp')) {
    throw 'WaveRT position must compare converted 100ns time, never raw QPC ticks, to its timestamp'
}
# Frame-based displacement (AudioRouterAdvanceFrames): elapsed 100 ns units
# are widened to ULONGLONG before the frame multiply, with the fractional
# frame carried in m_ulFrameRemainder, and the byte result checked against
# MAXULONG / nBlockAlign before the ULONG cast.
if (-not $stream.Contains('AudioRouterAdvanceFrames(elapsedHns, sampleRate, &frameRemainder, &frames)') -or
    -not $stream.Contains('frames > MAXULONG / m_pWfExt->Format.nBlockAlign')) {
    throw 'WaveRT DMA displacement arithmetic must widen before multiplication and fail closed on overflow'
}
if (-not $stream.Contains('m_ulFrameRemainder = static_cast<ULONG>(frameRemainder);')) {
    throw 'DMA updates must preserve fractional carry and never advance by partial sample frames'
}
if ($stream.Contains('m_ullLastDPCTimeStamp') -or $stream.Contains('m_hnsDPCTimeCarryForward') -or
    $timerSource.Contains('m_llPacketCounter++') -or
    -not $stream.Contains('AudioRouterCompletedPackets(') -or
    -not $timerSource.Contains('m_llPacketCounter > _this->m_llLastNotifiedPacketCounter')) {
    throw 'WaveRT packets and notifications must follow actual DMA progress, never a second timer clock'
}
if (-not $stream.Contains('AudioRouterSurvivingDmaWindow(') -or
    -not $stream.Contains('activity.UnderrunFrames += window.SkippedBytes / deviceFrameBytes') -or
    -not $stream.Contains('AudioRouterCompletedPacketStart(')) {
    throw 'capture catch-up must be bounded and counted; capture timestamps must identify the first sample'
}
$stopStart = $stream.IndexOf('case KSSTATE_STOP:')
$stopSource = $stream.Substring($stopStart, $stream.IndexOf('case KSSTATE_ACQUIRE:', $stopStart) - $stopStart)
foreach ($required in @('m_llLastNotifiedPacketCounter = 0', 'm_hnsElapsedTimeCarryForward = 0', 'm_ulFrameRemainder = 0')) {
    if (-not $stopSource.Contains($required)) { throw "STOP must reset the packet clock: $required" }
}
foreach ($required in @('generation != ExpectedGeneration', 'AudioRouterRenderSlotAvailable(nextSequence, readerSequence)',
        'Activity->OverrunFrames')) {
    if (-not $source.Contains($required)) { throw "render publication invariant missing: $required" }
}
foreach ($required in @('m_RenderQueue.Push(m_BridgePrefetch, m_BridgeScratch)',
        'm_RenderQueue.Reset(m_BridgePublishFrames, m_BridgePublishChannels, generation)',
        'm_bLastBufferRendered && _this->m_RenderQueue.Count == 0',
        'ByteDisplacement = m_ulDmaBufferSize;', 'activity.OverrunFrames +=',
        'm_RenderQueue.Clear();')) {
    if (-not $stream.Contains($required)) { throw "render retention invariant missing: $required" }
}
$initialOpen = $source.Substring($source.IndexOf('// Ownership checks passed'),
    $source.IndexOf('sectionObject = NULL;', $source.IndexOf('// Ownership checks passed')) - $source.IndexOf('// Ownership checks passed'))
if ($initialOpen.IndexOf('InterlockedExchangePointer(&lease->MappedView, mappedView)') -le
    $initialOpen.IndexOf('InterlockedExchange64(&lease->NextSequence, 0)')) {
    throw 'initial OPEN must expose the view only after resetting the publication sequence'
}
$destructorStart = $stream.IndexOf('CMiniportWaveRTStream::~CMiniportWaveRTStream')
$destructor = $stream.Substring($destructorStart, $stream.IndexOf('} // ~CMiniportWaveRTStream', $destructorStart) - $destructorStart)
if ($destructor.IndexOf('ExDeleteTimer(') -gt $destructor.IndexOf('m_pMiniport->Release()')) {
    throw 'stream timer must be joined before callback dependencies are released'
}
$eosGate = $timerSource.IndexOf('if (_this->m_bLastBufferRendered && _this->m_RenderQueue.Count != 0)')
if ($eosGate -lt 0 -or $eosGate -gt $timerSource.IndexOf('KeSetEvent(') -or
    -not $timerSource.Contains('if (_this->m_bEosCompletionNotified)') -or
    -not $timerSource.Contains('_this->m_bEosCompletionNotified = TRUE;')) {
    throw 'EoS completion must wait for the render tail and be sent only once'
}
if (-not $stream.Contains('ByteDisplacement > MAXULONGLONG - m_ullPresentationPosition')) {
    throw 'WaveRT position callback must reject presentation-position overflow'
}
if (-not $stream.Contains('ByteDisplacement > MAXULONGLONG - m_ullLinearPosition')) {
    throw 'WaveRT position callback must reject linear-position overflow'
}
foreach ($required in @(
        'm_ullPerformanceCounterFrequency.QuadPart <= 0',
        'static_cast<ULONGLONG>(packetCounter) >',
        'MAXULONGLONG / packetSize',
        'hnsElapsedTimeCarryForward >',
        'MAXULONGLONG - ullLinearPosition',
        'advancedLinearPosition < linearPositionOfAvailablePacket',
        'deltaLinearPosition > MAXULONGLONG / 10000000',
        'deltaTimeInHns > ullDmaTimeStamp',
        'AudioRouterHnsToQpc(timeOfAvailablePacketInHns,')) {
    if (-not $stream.Contains($required)) {
        throw "WaveRT packet timestamp arithmetic guard is missing: $required"
    }
}
foreach ($required in @(
        'completedPackets, static_cast<ULONGLONG>(MAXLONGLONG)',
        'before the counter can wrap')) {
    if (-not $stream.Contains($required)) {
        throw "WaveRT packet counter overflow guard is missing: $required"
    }
}
if (-not $stream.Contains('static_cast<ULONGLONG>(RequestedSize_) * 10000000')) {
    throw 'WaveRT notification setup must preserve sub-millisecond period precision'
}
if (-not $stream.Contains('if (_this->m_pMiniport == NULL)')) {
    throw 'WaveRT timer callback must guard its miniport owner'
}
if (-not $stream.Contains('PacketNumber == NULL || Flags == NULL')) {
    throw 'WaveRT packet query must validate output pointers'
}
if (-not $stream.Contains('if (Position_ == NULL)')) {
    throw 'WaveRT position query must validate its output pointer'
}
if (-not $stream.Contains('m_pDmaBuffer == NULL')) {
    throw 'WaveRT DMA allocation must reject a failed mapping'
}
if (-not $stream.Contains('m_pMiniport == NULL')) {
    throw 'WaveRT write-position updates must reject a missing miniport owner'
}
if (-not $stream.Contains('pAdapterComm == NULL')) {
    throw 'WaveRT write-position updates must reject a missing adapter owner'
}
if (-not $stream.Contains('ullPresentationPosition > MAXULONGLONG / sampleRate')) {
    throw 'WaveRT presentation position must reject multiplication overflow'
}
if (-not $stream.Contains('m_pPortStream == NULL')) {
    throw 'WaveRT DMA allocation must reject a missing PortCls stream owner'
}
if ($stream.Contains('m_SaveData') -or $stream.Contains('SetMaxWriteSize')) {
    throw 'WaveRT stream must not retain sample file-writer state or allocation'
}
if (-not $stream.Contains('static_cast<ULONGLONG>(RequestedSize_) * 10000000')) {
    throw 'WaveRT notification interval must be calculated in 100 ns units'
}
# R3: teardown detaches the DMA view under the position lock first
# (DetachDmaBuffer), then frees the MDL only when the PortCls stream owner
# that allocated it is still present.
if (-not $stream.Contains('BYTE* dmaBuffer = DetachDmaBuffer();') -or
    -not $stream.Contains('if (Mdl_ != NULL && m_pPortStream != NULL)')) {
    throw 'WaveRT buffer teardown must detach under the position lock and never dereference a missing PortCls stream owner'
}
if (-not $stream.Contains('if (NotificationEvent_ == NULL)')) {
    throw 'WaveRT notification registration must reject a null event'
}
if (-not $stream.Contains('if (Latency_ == NULL)')) {
    throw 'WaveRT hardware-latency query must handle a null output pointer'
}
if (-not $stream.Contains('if (drmRights == NULL || m_pMiniport == NULL)')) {
    throw 'WaveRT content-id handling must validate DRM rights and miniport ownership'
}
if (-not $stream.Contains('m_pNotificationTimer = NULL;')) {
    throw 'WaveRT constructor must initialize the notification timer owner before allocation'
}
if (-not $stream.Contains('m_hnsNotificationInterval > 0 && m_pNotificationTimer == NULL')) {
    throw 'WaveRT RUN transition must fail closed without its notification timer owner'
}
if (-not $stream.Contains('if (!NT_SUCCESS(ntStatus))')) {
    throw 'WaveRT state transitions must not publish a failed state change'
}
if (-not $stream.Contains('m_pPortStream->FreePagesFromMdl(pBufferMdl)')) {
    throw 'WaveRT DMA mapping failure must release allocated pages'
}

$retireStart = $source.IndexOf('static void RetireBridgeResources(')
$retireEnd = $source.IndexOf('static AR_BRIDGE_LEASE_STATE* BridgeLeaseForBusDirection(', $retireStart)
if ($retireStart -lt 0 -or $retireEnd -le $retireStart) {
    throw 'driver resource-retirement helper boundary is missing'
}
$retireHelper = $source.Substring($retireStart, $retireEnd - $retireStart)
$waitOffset = $retireHelper.IndexOf('ExWaitForRundownProtectionRelease')
$unmapOffset = $retireHelper.IndexOf('MmUnmapViewInSystemSpace')
if ($waitOffset -lt 0 -or $unmapOffset -lt 0 -or $waitOffset -ge $unmapOffset) {
    throw 'mapped-view retirement must wait for rundown before unmapping'
}

$commitStart = $stream.IndexOf('NTSTATUS CMiniportWaveRTStream::SetWritePacket')
$commitEnd = $stream.IndexOf('NTSTATUS CMiniportWaveRTStream::GetOutputStreamPresentationPosition', $commitStart)
if ($commitStart -lt 0 -or $commitEnd -le $commitStart) {
    throw 'render packet commit boundary is missing'
}
$commitBody = $stream.Substring($commitStart, $commitEnd - $commitStart)
# The OS writes a packet before SetWritePacket: its slot provenance must be
# recorded before progress consumes bytes, and admission (the documented
# return code) must follow progress, all under one position lock.
# The lock's early-exit re-check of the detached-buffer invariants (R3) owns
# the one extra release; provenance, progress, admission and counter
# publication all stay inside the single acquire region that ends at the
# final release.
$acquireOffset = $commitBody.IndexOf('KeAcquireSpinLock(')
$recordOffset = $commitBody.IndexOf('m_RenderCommits.RecordWrite(')
$progressOffset = $commitBody.IndexOf('UpdatePosition(')
$admissionOffset = $commitBody.IndexOf('AudioRouterRenderCommitDelta(')
$releaseOffset = $commitBody.LastIndexOf('KeReleaseSpinLock(')
if ($acquireOffset -lt 0 -or $recordOffset -le $acquireOffset -or $progressOffset -le $recordOffset -or
    $admissionOffset -le $progressOffset -or $releaseOffset -le $admissionOffset -or
    $commitBody.Contains('m_RenderCommits.Commit(') -or $commitBody.Contains('InvalidateSlot(') -or
    ([regex]::Matches($commitBody, 'KeAcquireSpinLock\(').Count -ne 1)) {
    throw 'render slot provenance must be recorded before progress and admission under one position lock'
}
if (-not $commitBody.Contains('activity.PacketsLate = 1;') -or -not $commitBody.Contains('activity.PacketsOverrun = 1;') -or
    -not $commitBody.Contains('activity.PacketsAccepted = 1;') -or
    $commitBody.IndexOf('RecordBridgeActivity(') -le $admissionOffset -or
    $commitBody.IndexOf('RecordBridgeActivity(') -ge $releaseOffset) {
    throw 'SetWritePacket outcomes must be reported through the packet counters'
}
if (-not $stream.Contains('m_RenderCommits.Contains(') -or
    -not $stream.Contains('if (!committed) { ++activity.UnderrunFrames; }') -or
    -not $stream.Contains('committed ? ReadBridgeSample(') -or
    -not $stream.Contains('m_SampleEncoding) : 0.0;')) {
    throw 'render DMA must gate sample reads and count silence for missing packet commits'
}

Write-Output 'M03 AudioRouter virtual-driver build acceptance passed'
Write-Output "Scope: project-owned $Platform WDK compile/signability/catalog qualification only; no installation, loading, signing-mode, boot-policy, service, or audio configuration action."
