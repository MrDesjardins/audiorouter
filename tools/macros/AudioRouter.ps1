# Windows PowerShell 5.1. Run Setup interactively once per Windows user.
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Setup','Play','Stop','PlayStop','Mute','Unmute','ToggleMute','Toggle','Set')]
    [string] $Action,
    [string] $Node,
    [string] $Setting,
    [double] $Value,
    [string] $SessionId,
    [ValidateRange(1,65535)][int] $Port = 17891
)
$ErrorActionPreference = 'Stop'
$folder = Join-Path $env:LOCALAPPDATA 'AudioRouter'
$file = Join-Path $folder "macro-$Port.dpapi"
if ($Action -eq 'Setup') {
    $secret = Read-Host 'Paste the token from AudioRouter > API' -AsSecureString
    if ([Net.NetworkCredential]::new('', $secret).Password -notmatch '\A[0-9a-fA-F]{64}\z') {
        throw 'Expected a 64-character hexadecimal API token.'
    }
    [void][IO.Directory]::CreateDirectory($folder)
    [IO.File]::WriteAllText($file, (ConvertFrom-SecureString $secret))
    return
}

$body = @{ idempotencyKey = "macro-$([guid]::NewGuid())" }
if ($SessionId) {
    if ($Action -in 'Mute','Unmute','ToggleMute') { throw 'Privacy mute applies to all sessions.' }
    $body.sessionId = $SessionId
}
if ($Action -in 'Toggle','Set' -and (!$Node -or !$Setting)) { throw 'Specify -Node and -Setting.' }
$path = switch ($Action) {
    'Play'       { 'sessions/play' }
    'Stop'       { 'session/stop' }
    'PlayStop'   { 'sessions/togglePlay' }
    'Mute'       { $body.muted = $true; 'safety/setPrivacyMute' }
    'Unmute'     { $body.muted = $false; 'safety/setPrivacyMute' }
    'ToggleMute' { 'safety/togglePrivacyMute' }
    'Toggle'     { $body.node = $Node; $body.target = $Setting; 'nodes/toggle' }
    'Set'        {
        if (!$PSBoundParameters.ContainsKey('Value') -or [double]::IsNaN($Value) -or [double]::IsInfinity($Value)) { throw 'Specify a finite -Value.' }
        $body.node = $Node
        $body.parameters = @{ $Setting = $Value }
        'nodes/set'
    }
}
try {
    $secret = ConvertTo-SecureString ([IO.File]::ReadAllText($file))
    $token = [Net.NetworkCredential]::new('', $secret).Password
    if ($token -notmatch '\A[0-9a-fA-F]{64}\z') { throw 'Invalid token' }
} catch { throw 'Run AudioRouter.ps1 -Action Setup for this port and Windows user first.' }

# Never forward credentials via a system proxy or follow an HTTP redirect.
Add-Type -AssemblyName System.Net.Http
$handler = [Net.Http.HttpClientHandler]::new()
$handler.UseProxy = $false
$handler.AllowAutoRedirect = $false
function Send-Action($path, $body) {
    $json = ConvertTo-Json -InputObject $body -Compress
    $content = [Net.Http.StringContent]::new($json, [Text.Encoding]::UTF8, 'application/json')
    try {
        return $client.PostAsync("http://127.0.0.1:$Port/api/v1/$path", $content).GetAwaiter().GetResult()
    } finally { $content.Dispose() }
}
$client = [Net.Http.HttpClient]::new($handler)
try {
    $client.Timeout = [TimeSpan]::FromSeconds(15)
    $client.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $token)
    $response = Send-Action $path $body
    if ($Action -eq 'PlayStop' -and $response.StatusCode -eq 403) {
        $query = @{}
        if ($SessionId) { $query.sessionId = $SessionId }
        $summary = Send-Action 'sessions/summary' $query
        try {
            if ($summary.IsSuccessStatusCode) {
                $live = ConvertFrom-Json $summary.Content.ReadAsStringAsync().GetAwaiter().GetResult()
                if ($live.playing -is [bool] -and $live.playing -and $live.sessionId) {
                    $response.Dispose()
                    $response = Send-Action 'session/stop' @{ sessionId = $live.sessionId; idempotencyKey = "macro-$([guid]::NewGuid())" }
                }
            }
        } finally { $summary.Dispose() }
    }
    if (!$response.IsSuccessStatusCode) {
        throw "AudioRouter returned HTTP $([int]$response.StatusCode). Check API setup, permissions and the saved route."
    }
} finally {
    if ($response) { $response.Dispose() }
    $client.Dispose()
}
