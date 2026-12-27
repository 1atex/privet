param([switch]$Paused, [switch]$Diagnostics, [switch]$ConnectCalls, [switch]$Audio, [switch]$Stream, [switch]$UpdateOnly)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Runtime.ps1"
$app = Get-PrivetPackage
if ($app) { Update-PrivetViewer }
if ($UpdateOnly) { return }
$options = @()
if ($Stream) { $options+='--stream' }
if ($Paused) { $options+='--paused' }
if ($Diagnostics) { $options+='--diagnostics' }
if ($ConnectCalls) { $options+='--connect-calls' }
if ($Audio) { $options+='--audio' }
if ($env:PRIVET_IP) {
    $addr = [System.Net.IPAddress]::Parse($env:PRIVET_IP)
    if ($addr.AddressFamily -ne 'InterNetwork') { throw 'Expected an IPv4 address.' }
    $options += '--ip=' + $addr.ToString()
}
if ($app) {
    . "$PSScriptRoot\Activation.ps1"
    [PrivetLaunch]::Open($app.PackageFamilyName+'!Privet', ($options -join ' '))
} elseif ($options.Count) {
    Start-Process -FilePath $Viewer -ArgumentList $options
} else { Start-Process -FilePath $Viewer }
