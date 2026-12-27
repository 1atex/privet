# Windows PowerShell 5.1. All AppX operations are scoped to this user and this directory.
$RootDir = Split-Path -Parent $PSScriptRoot
$PhoneDir = Join-Path $RootDir 'local\phone'
$PhoneExe = Join-Path $PhoneDir 'privet.exe'
$Viewer = if (Test-Path -LiteralPath (Join-Path $RootDir 'native\Cargo.toml')) {
    Join-Path $RootDir 'native\target\release\privet.exe'
} else { Join-Path $RootDir 'bin\privet.exe' }

function Assert-PlainPath([string]$Path) {
    $p = [IO.Path]::GetFullPath($Path)
    if (!$p.StartsWith($RootDir + '\', [StringComparison]::OrdinalIgnoreCase)) { throw "Outside package root: $p" }
    while ($p -and $p -ne $RootDir) {
        if (Test-Path -LiteralPath $p) {
            $item = Get-Item -LiteralPath $p -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Link or junction not allowed: $p" }
        }
        $p = Split-Path -Parent $p
    }
}
function Assert-PrivetPackage($Package) {
    if (@($Package).Count -ne 1 -or $Package.Name -ne 'Noon.Privet' -or
        $Package.Publisher -ne 'CN=Noon' -or $Package.Architecture -ne 'X64' -or
        $Package.InstallLocation -ne $PhoneDir) {
        throw 'A different Noon.Privet installation exists. Use that copy or run Start-viewer.cmd --unpackaged.'
    }
}
function Get-PrivetPackage {
    $app = Get-AppxPackage -Name Noon.Privet -ErrorAction Stop
    if ($app) {
        Assert-PrivetPackage $app
        Assert-PlainPath $PhoneDir
        return $app
    }
}
function Assert-PhoneClosed {
    if (Get-Process -Name privet -ErrorAction SilentlyContinue | Where-Object Path -eq $PhoneExe) {
        throw 'Close this copy of Privet before updating or unregistering it.'
    }
}
function Assert-AppFiles {
    foreach ($path in $Viewer, $PhoneDir, $PhoneExe, (Join-Path $PSScriptRoot 'AppxManifest.xml')) {
        Assert-PlainPath $path
    }
    if (![IO.File]::Exists($Viewer)) { throw 'Missing viewer. Extract the whole ZIP or run Build.cmd.' }
    if (Test-Path -LiteralPath $PhoneDir) {
        foreach ($file in (Get-ChildItem -LiteralPath $PhoneDir -Force)) {
            Assert-PlainPath $file.FullName
            # Windows creates this hidden directory after AppX registration.
            # Never enumerate, copy or modify its contents.
            if ($file.PSIsContainer -and $file.Name -eq 'microsoft.system.package.metadata' -and
                ($file.Attributes -band [IO.FileAttributes]::Hidden)) { continue }
            if ($file.PSIsContainer -or $file.Name -notin 'privet.exe','AppxManifest.xml','Logo.png','Small.png','Tile.png') {
                throw "Unexpected package file: $($file.Name). Use a clean folder."
            }
        }
    }
}
function Copy-PrivetFile([string]$Source, [string]$Destination) {
    # Never overwrite the contents of an existing hard link.
    $tmp = Join-Path (Split-Path -Parent $Destination) ([IO.Path]::GetRandomFileName())
    [IO.File]::Copy($Source, $tmp, $false)
    try {
        if ([IO.File]::Exists($Destination)) {
            [IO.File]::Replace($tmp, $Destination, [System.Management.Automation.Language.NullString]::Value)
        }
        else { [IO.File]::Move($tmp, $Destination) }
    } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
}
function Update-PrivetViewer {
    Assert-AppFiles
    if (!(Test-Path -LiteralPath $PhoneExe) -or
        (Get-FileHash -LiteralPath $Viewer).Hash -ne (Get-FileHash -LiteralPath $PhoneExe).Hash) {
        Assert-PhoneClosed
        Copy-PrivetFile $Viewer $PhoneExe
    }
}
