[CmdletBinding(SupportsShouldProcess)]
param()
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Runtime.ps1"
$app = Get-PrivetPackage
Assert-AppFiles
Assert-PhoneClosed
$manifest = Join-Path $PSScriptRoot 'AppxManifest.xml'
$target = Join-Path $PhoneDir 'AppxManifest.xml'
$xml = [xml][IO.File]::ReadAllText($manifest)
$id = $xml.Package.Identity
$appDef = $xml.Package.Applications.Application
if ($id.Name -ne 'Noon.Privet' -or $id.Publisher -ne 'CN=Noon' -or $id.ProcessorArchitecture -ne 'x64' -or
    @($appDef).Count -ne 1 -or $appDef.Id -ne 'Privet' -or $appDef.Executable -ne 'privet.exe') {
    throw 'Unexpected Windows package manifest.'
}
if ($app -and (Get-FileHash -LiteralPath $manifest).Hash -ne (Get-FileHash -LiteralPath $target).Hash) {
    throw 'Manifest changed. Unregister this copy before registering it again.'
}
if (!$PSCmdlet.ShouldProcess($PhoneDir, 'Register or update Noon.Privet for this user')) { return }
if (!$app) {
    [void][IO.Directory]::CreateDirectory($PhoneDir)
    Copy-PrivetFile $manifest $target
    Add-Type -AssemblyName System.Drawing
    foreach ($asset in @{'Logo'=50;'Small'=44;'Tile'=150}.GetEnumerator()) {
        $path = Join-Path $PhoneDir ($asset.Key+'.png')
        if ([IO.File]::Exists($path)) { continue }
        $size = $asset.Value
        $bitmap = [Drawing.Bitmap]::new($size,$size)
        $g = [Drawing.Graphics]::FromImage($bitmap)
        $pen = [Drawing.Pen]::new([Drawing.Color]::FromArgb(39,29,60),10)
        try {
            $g.SmoothingMode='AntiAlias'
            $g.ScaleTransform($size/100.0,$size/100.0)
            $g.FillEllipse([Drawing.Brushes]::Aquamarine,1,1,98,98)
            $pen.StartCap = $pen.EndCap = 'Round'
            $g.DrawLine($pen,32,70,32,30)
            $g.DrawLine($pen,32,30,68,30)
            $g.DrawLine($pen,68,30,68,70)
            $stream = [IO.File]::Open($path,[IO.FileMode]::CreateNew)
            try { $bitmap.Save($stream,[Drawing.Imaging.ImageFormat]::Png) }
            finally { $stream.Dispose() }
        } finally { $pen.Dispose(); $g.Dispose(); $bitmap.Dispose() }
    }
}
Update-PrivetViewer
if (!$app) { Add-AppxPackage -Register $target -ErrorAction Stop }
$installed = Get-PrivetPackage
if (!$installed) { throw 'Registration was not confirmed.' }
$installed.Status
