param([switch]$CallActivation,[switch]$DesktopActivation,[switch]$TestRegistration,[switch]$Connect,[ValidateSet("Desktop","Window","Both")] [string]$HostKind="Both")
$ErrorActionPreference='Stop'
$root = Split-Path $PSScriptRoot
$dest = Join-Path $root 'local\line-check'
$name = 'Noon.Privet.LineCheck'
if (Get-AppxPackage -Name $name) { throw 'Diagnostic package already installed.' }
$target=(Get-Content -LiteralPath "$env:LOCALAPPDATA\Privet\bluetooth.txt" -Raw).Trim() -replace '[:-]',''
if ($target -notmatch '^[0-9a-fA-F]{12}$') { throw 'A bound iPhone is required.' }
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -LiteralPath (Join-Path $root 'core\target\release\privet-line-check.exe') -Destination $dest -Force
foreach ($png in 'Logo','Tile','Small') {
    Copy-Item -LiteralPath (Join-Path $root "local\phone\$png.png") -Destination $dest -Force
}
[xml]$doc=Get-Content -Encoding UTF8 -LiteralPath "$PSScriptRoot\AppxManifest.xml" -Raw
$doc.Package.Identity.Name=$name
$doc.Package.Properties.DisplayName='Privet line test'
$apps=$doc.Package.Applications
$app=$apps.Application
if ($app.Extensions) { [void]$app.RemoveChild($app.Extensions) }
$app.Id='Desktop'
$app.Executable='privet-line-check.exe'
$app.VisualElements.DisplayName='Privet line test'
$uwp=$app.CloneNode($true)
$uwp.Id='Window'
$uwp.EntryPoint='Privet.LineCheck'
if ($CallActivation -or $DesktopActivation) {
    $extensions=$doc.CreateElement('Extensions',$app.NamespaceURI)
    $ext=$doc.CreateElement('uap13','Extension','http://schemas.microsoft.com/appx/manifest/uap/windows10/13')
    $ext.SetAttribute('Category','windows.phoneCallActivation')
    [void]$extensions.AppendChild($ext)
    if ($DesktopActivation) { [void]$app.AppendChild($extensions) } else { [void]$uwp.AppendChild($extensions) }
}
[void]$apps.AppendChild($uwp)
$file=Join-Path $dest 'AppxManifest.xml'
$doc.Save($file)
. "$PSScriptRoot\Activation.ps1"
Add-AppxPackage -Register $file
$package=Get-AppxPackage -Name $name
if (!$package -or $package.InstallLocation -ne $dest) {throw 'Failed to register test package.'}
try {
    $dir=Join-Path $env:LOCALAPPDATA "Packages\$($package.PackageFamilyName)\LocalState"
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    [IO.File]::WriteAllText((Join-Path $dir 'target.txt'),$target)
    if ($TestRegistration) { [IO.File]::WriteAllText((Join-Path $dir 'test-registration'),'1') }
    if ($Connect) { [IO.File]::WriteAllText((Join-Path $dir 'connect'),'1') }
    foreach ($id in 'Window','Desktop') {
        if ($HostKind -ne 'Both' -and $id -ne $HostKind) {continue}
        $argument = if ($id -eq 'Desktop') {'--desktop'} else {''}
        $procId=[PrivetLaunch]::Open($package.PackageFamilyName+'!'+$id,$argument)
        $proc=Get-Process -Id $procId -ErrorAction SilentlyContinue
        if ($proc -and !$proc.WaitForExit(16000)) {throw 'Diagnostic timed out.'}
    }
    Get-Content -LiteralPath (Join-Path $dir 'check.log')
} finally {
    Remove-AppxPackage -Package $package.PackageFullName
}
