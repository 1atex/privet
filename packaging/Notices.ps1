# Collect the union of locked Windows registry dependencies, without network access.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Runtime.ps1"
$env:CARGO_TARGET_DIR = Join-Path $RootDir 'core\target'
$packages = @{}
foreach ($crate in 'native','core') {
    $manifest = Join-Path $RootDir "$crate\Cargo.toml"
    $json = cargo metadata --manifest-path $manifest --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw "Cannot resolve $crate notices." }
    $metadata = $json | ConvertFrom-Json
    foreach ($dep in $metadata.packages) {
        if (!$dep.source) { continue } # First-party path crates use the project license.
        if ($dep.source -ne 'registry+https://github.com/rust-lang/crates.io-index') {
            throw "Review license sources for $($dep.name) before distribution."
        }
        $packages["$($dep.name)-$($dep.version)"] = $dep
    }
}
if ($packages.Values.name -notcontains 'idevice' -or $packages.Values.name -notcontains 'windows') {
    throw 'Missing expected Windows dependencies. Review the Cargo metadata.'
}
$dest = Join-Path $RootDir 'core\target\dist'
Assert-PlainPath $dest
[void][IO.Directory]::CreateDirectory($dest)
$path = Join-Path $dest 'THIRD-PARTY-NOTICES.txt'
Assert-PlainPath $path
$tmp = Join-Path $dest ([IO.Path]::GetRandomFileName())
try {
    $writer = [IO.StreamWriter]::new([IO.File]::Open($tmp,'CreateNew'), [Text.UTF8Encoding]::new($false))
    try {
        $writer.WriteLine('Privet - Rust dependencies for Windows x64, including build and development dependencies.')
        $keys = [string[]]$packages.Keys
        [Array]::Sort($keys,[StringComparer]::Ordinal)
        foreach ($key in $keys) {
            $dep = $packages[$key]
            $dir = Split-Path -Parent $dep.manifest_path
            $writer.WriteLine()
            $writer.WriteLine("==== $key ====")
            $writer.WriteLine("https://crates.io/crates/$($dep.name)/$($dep.version)")
            $writer.WriteLine("License: $($dep.license)")
            $files = @(Get-ChildItem -LiteralPath $dir -File | Where-Object Name -Match '^(LICEN[CS]E|COPYING|NOTICE)' | Sort-Object Name)
            foreach ($file in $files) {
                if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint -or $file.Length -gt 2MB) {
                    throw "Unexpected license file for $key."
                }
                $writer.WriteLine("---- $($file.Name) ----")
                $writer.WriteLine([IO.File]::ReadAllText($file.FullName))
            }
            if (!$files.Count) { $writer.WriteLine('No license text at crate root. See the crate source linked above.') }
        }
    } finally { $writer.Dispose() }
    Copy-PrivetFile $tmp $path
    Write-Output "Collected notices for $($packages.Count) packages."
} finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
