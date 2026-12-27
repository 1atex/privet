[CmdletBinding(SupportsShouldProcess)]
param()
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Runtime.ps1"
$app = Get-PrivetPackage
if (!$app) { Write-Output 'No user registration found.'; return }
Assert-PhoneClosed
if ($PSCmdlet.ShouldProcess($app.PackageFullName, 'Unregister this copy for the current Windows user')) {
    Remove-AppxPackage -Package $app.PackageFullName -ErrorAction Stop
    Write-Output 'Unregistered. The portable folder and Privet data were not deleted by this script.'
}
