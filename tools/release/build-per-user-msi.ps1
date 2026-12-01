[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$WixSourceDirectory,
    [Parameter(Mandatory = $true)][string]$OutputPath
)

$ErrorActionPreference = 'Stop'
$source = (Resolve-Path -LiteralPath $WixSourceDirectory).Path
$tools = Join-Path $env:LOCALAPPDATA 'tauri/WixTools314'
$output = [IO.Path]::GetFullPath($OutputPath)
$work = Join-Path $source 'audiorouter-per-user'
New-Item -ItemType Directory -Path $work -Force | Out-Null

[xml]$document = Get-Content -LiteralPath (Join-Path $source 'main.wxs') -Raw
$namespace = $document.DocumentElement.NamespaceURI
$namespaces = [Xml.XmlNamespaceManager]::new($document.NameTable)
$namespaces.AddNamespace('w', $namespace)
$product = $document.Wix.Product
$product.Package.SetAttribute('InstallScope', 'perUser')
$product.Package.SetAttribute('InstallPrivileges', 'limited')
$product.SetAttribute('UpgradeCode', 'b64b8d2c-c452-4425-a01a-05ced6ab96df')
$product.MajorUpgrade.RemoveAttribute('AllowDowngrades')
$product.MajorUpgrade.SetAttribute('DowngradeErrorMessage', 'A newer AudioRouter version is already installed. Uninstall it before rolling back.')

$installDirectory = $product.SelectSingleNode(".//w:Directory[@Id='INSTALLDIR']", $namespaces)
$installDirectory.ParentNode.SetAttribute('Id', 'LocalAppDataFolder')
$installDirectory.ParentNode.RemoveAttribute('Name')
$installDirectory.SetAttribute('Name', 'AudioRouterApp')
foreach ($id in @('INSTALLDIR', 'REINSTALLMODE')) {
    $property = $product.SelectSingleNode("w:Property[@Id='$id']", $namespaces)
    if ($property) { $null = $product.RemoveChild($property) }
}
# Tauri marks the shell exe with its bundle type only while it builds its own
# MSI, then restores the unmarked exe. This relink would package the restored
# exe, and the in-app updater (which updates only MSI-marked builds) would
# never turn on. Package a marked copy instead: the marker is a same-length
# byte swap, as Tauri does it.
$mainFile = $product.SelectSingleNode(".//w:File[@Id='Path']", $namespaces)
if (!$mainFile) { throw 'Tauri did not generate the main executable entry; review the WiX template.' }
$shellSource = $mainFile.GetAttribute('Source')
$shellBytes = [IO.File]::ReadAllBytes($shellSource)
# Latin-1 maps every byte to one character, so string offsets are byte offsets.
$shellText = [Text.Encoding]::GetEncoding(28591).GetString($shellBytes)
$unmarked = '__TAURI_BUNDLE_TYPE_VAR_UNK'
$markerAt = $shellText.IndexOf($unmarked, [StringComparison]::Ordinal)
if ($markerAt -lt 0) { throw 'The shell executable has no unmarked bundle-type marker; check the Tauri version.' }
if ($shellText.LastIndexOf($unmarked, [StringComparison]::Ordinal) -ne $markerAt) {
    throw 'The shell executable carries more than one bundle-type marker.'
}
$marked = [Text.Encoding]::ASCII.GetBytes('__TAURI_BUNDLE_TYPE_VAR_MSI')
[Array]::Copy($marked, 0, $shellBytes, $markerAt, $marked.Length)
$markedShell = Join-Path $work 'audiorouter-shell.exe'
[IO.File]::WriteAllBytes($markedShell, $shellBytes)
$mainFile.SetAttribute('Source', $markedShell)

# The old per-user NSIS installation owns its own directory and registry key.
foreach ($entry in $product.SelectNodes(".//w:RegistryValue[@Key='Software\audiorouter\AudioRouter']|.//w:RegistryKey[@Key='Software\audiorouter\AudioRouter']", $namespaces)) {
    $entry.SetAttribute('Key', 'Software\audiorouter\AudioRouterMsi')
}

$sha = [Security.Cryptography.SHA256]::Create()
try {
    foreach ($component in $product.SelectNodes(".//w:DirectoryRef[@Id='INSTALLDIR']//w:Component[w:File]", $namespaces)) {
        $file = $component.SelectSingleNode('w:File', $namespaces)
        $relativePath = $file.GetAttribute('Name')
        if (!$relativePath) { $relativePath = 'audiorouter-shell.exe' }
        for ($directory = $component.ParentNode; $directory.LocalName -eq 'Directory'; $directory = $directory.ParentNode) {
            $relativePath = $directory.GetAttribute('Name') + '/' + $relativePath
        }
        # Stable across builds even when Tauri generates fresh WiX identifiers.
        $digest = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes('AudioRouter per-user MSI v1:' + $relativePath))
        $guid = [guid]::new([byte[]]$digest[0..15]).ToString()
        $component.SetAttribute('Guid', $guid)
        $component.RemoveAttribute('KeyPath')
        $file.RemoveAttribute('KeyPath')
        $entry = $document.CreateElement('RegistryValue', $namespace)
        $entry.SetAttribute('Root', 'HKCU')
        $entry.SetAttribute('Key', 'Software\audiorouter\AudioRouterMsi\Components')
        $entry.SetAttribute('Name', $guid)
        $entry.SetAttribute('Type', 'integer')
        $entry.SetAttribute('Value', '1')
        $entry.SetAttribute('KeyPath', 'yes')
        $null = $component.AppendChild($entry)
    }
} finally {
    $sha.Dispose()
}
foreach ($directory in $product.SelectNodes(".//w:DirectoryRef[@Id='INSTALLDIR']//w:Directory", $namespaces)) {
    $component = $directory.SelectSingleNode('w:Component', $namespaces)
    if ($component) {
        $remove = $document.CreateElement('RemoveFolder', $namespace)
        $remove.SetAttribute('Id', ('Remove_' + $directory.Id))
        $remove.SetAttribute('On', 'uninstall')
        $null = $component.AppendChild($remove)
    }
}

# The stock WiX template embeds an over-length PowerShell custom action.
# Keep installation deterministic and let the user install the official runtime.
foreach ($action in $product.SelectNodes(".//w:CustomAction[@Id='DownloadAndInvokeBootstrapper']|.//w:Custom[@Action='DownloadAndInvokeBootstrapper']", $namespaces)) {
    $null = $action.ParentNode.RemoveChild($action)
}
if (!$product.SelectSingleNode("w:Property[@Id='INSTALLED_WEBVIEW2_VERSION']", $namespaces)) {
    throw 'Tauri did not generate WebView2 detection; review the WiX template.'
}
$condition = $document.CreateElement('Condition', $namespace)
$condition.SetAttribute('Message', 'AudioRouter requires Microsoft Edge WebView2 Runtime. Install the Evergreen Runtime from https://developer.microsoft.com/microsoft-edge/webview2/ and try again.')
$condition.InnerText = 'Installed OR INSTALLED_WEBVIEW2_VERSION'
$null = $product.AppendChild($condition)

$wxs = Join-Path $work 'per-user.wxs'
$object = Join-Path $work 'per-user.wixobj'
$document.Save($wxs)
& (Join-Path $tools 'candle.exe') -arch x64 -ext WixUtilExtension -out $object $wxs
if ($LASTEXITCODE) { throw "WiX compiler failed: $LASTEXITCODE" }
# ICE90/91 address switching ALLUSERS. This package is per-user only.
& (Join-Path $tools 'light.exe') -ext WixUIExtension -ext WixUtilExtension -loc (Join-Path $source 'locale.wxl') -sice:ICE90 -sice:ICE91 -out $output $object
if ($LASTEXITCODE) { throw "WiX linker failed: $LASTEXITCODE" }
