# Windows PowerShell 5.1. A fixed list is shared with the archive audit.
[CmdletBinding()]
param([switch]$Build, [switch]$Offline)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Runtime.ps1"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
if ($Build) {
    # Release binaries can embed paths from panic locations, even after stripping.
    $flags = @("--remap-path-prefix=$env:USERPROFILE=/builder")
    if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME=/cargo" }
    $flags += "--remap-path-prefix=$RootDir=/src"
    $prev = $env:CARGO_ENCODED_RUSTFLAGS
    try {
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        $options = @('--ci','--test')
        if ($Offline) { $options += '--offline' }
        & "$RootDir\Build.cmd" @options
        if ($LASTEXITCODE) { throw "Build or tests failed: $LASTEXITCODE" }
    } finally { $env:CARGO_ENCODED_RUSTFLAGS = $prev }
} elseif ($Offline) { throw 'Use -Offline together with -Build.' }

$files = [ordered]@{
    'bin/privet.exe' = 'core\target\release\privet.exe'
    'bin/privet-core.exe' = 'core\target\release\privet-core.exe'
}
foreach ($name in @(
    'LICENSE','NOTICE.md','README.md','README.ru.md',
    'SECURITY.md','CONTRIBUTING.md','ios/README.md',
    'docs/windows.md','docs/continuity.md','notifications/README.md','telephony/README.md',
    'docs/stream-power.md','docs/screens/alerts.png','docs/screens/calls.png',
    'docs/screens/messages.png','docs/screens/mirror.png','docs/screens/session.png',
    'Start-viewer.cmd','Stop-viewer.cmd',
    'packaging/Activation.ps1','packaging/AppxManifest.xml','packaging/Runtime.ps1',
    'packaging/Launch.ps1','packaging/Register.ps1','packaging/Unregister.ps1'
)) { $files.Add($name,$name) }
$dest = Join-Path $RootDir 'core\target\dist'
Assert-PlainPath $dest
[void][IO.Directory]::CreateDirectory($dest)
$notices = Join-Path $dest 'THIRD-PARTY-NOTICES.txt'
Assert-PlainPath $notices
& "$PSScriptRoot\Notices.ps1"
$files.Add('THIRD-PARTY-NOTICES.txt','core\target\dist\THIRD-PARTY-NOTICES.txt')
$zipPath = Join-Path $dest 'Privet-windows-x64.zip'
$tmp = Join-Path $dest ([IO.Path]::GetRandomFileName())
try {
    $outZip = [IO.Compression.ZipFile]::Open($tmp, 'Create')
    try {
        foreach ($name in $files.Keys) {
            $source = Join-Path $RootDir $files[$name]
            Assert-PlainPath $source
            $bytes = [IO.File]::ReadAllBytes($source)
            if (!$bytes.Length) { throw "Empty package file: $name" }
            if ($name.EndsWith('.exe')) {
                $pe = [BitConverter]::ToInt32($bytes,60)
                if ($bytes[0] -ne 77 -or $bytes[1] -ne 90 -or
                    [BitConverter]::ToUInt32($bytes,$pe) -ne 0x4550 -or
                    [BitConverter]::ToUInt16($bytes,$pe + 4) -ne 0x8664) {
                    throw "Not an x64 executable: $name"
                }
                $text = [Text.Encoding]::UTF8.GetString($bytes).Replace('/','\')
                foreach ($path in @($env:USERPROFILE,$RootDir,$env:CARGO_HOME)) {
                    if ($path -and $text.IndexOf($path, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                        throw "Unmapped build path in $name. Rebuild with Make-Zip.ps1 -Build."
                    }
                }
            }
            $entry = $outZip.CreateEntry($name,'Optimal')
            $entry.LastWriteTime = [DateTimeOffset]::new(2000,1,1,0,0,0,[TimeSpan]::Zero)
            $stream = $entry.Open()
            try { $stream.Write($bytes,0,$bytes.Length) }
            finally { $stream.Dispose() }
        }
    } finally { $outZip.Dispose() }

    $audit = [IO.Compression.ZipFile]::OpenRead($tmp)
    try {
        if ($audit.Entries.Count -ne $files.Count) { throw 'Unexpected ZIP entry count.' }
        foreach ($name in $files.Keys) {
            $entry = $audit.GetEntry($name)
            if (!$entry) { throw "Missing $name" }
            $stream = $entry.Open()
            try { $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ($hash -ne (Get-FileHash -LiteralPath (Join-Path $RootDir $files[$name])).Hash) {
                throw "Archive content mismatch: $name"
            }
        }
    } finally { $audit.Dispose() }

    Assert-PlainPath $zipPath
    Assert-PlainPath "$zipPath.sha256"
    Copy-PrivetFile $tmp $zipPath
    $digest = (Get-FileHash -LiteralPath $zipPath).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText($tmp, "$digest  Privet-windows-x64.zip" + [Environment]::NewLine, [Text.Encoding]::ASCII)
    Copy-PrivetFile $tmp "$zipPath.sha256"
    Write-Output "Validated $($files.Count) files. $zipPath"
} finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
