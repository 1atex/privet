# Offline checks only. Never invoke AppX cmdlets, activation, or phone services here.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\Runtime.ps1"
function Expect-Failure([scriptblock]$Operation) {
    try { & $Operation } catch { return }
    throw "Expected a rejection: $Operation"
}
$mock = [pscustomobject]@{
    Name = 'Noon.Privet'; Publisher = 'CN=Noon'; Architecture = 'X64'; InstallLocation = $PhoneDir
}
Assert-PrivetPackage $mock
$mock.InstallLocation = Join-Path $RootDir 'other'
Expect-Failure { Assert-PrivetPackage $mock }
$mock.InstallLocation = $PhoneDir
$mock.Publisher = 'CN=Other'
Expect-Failure { Assert-PrivetPackage $mock }
Expect-Failure { Assert-PlainPath (Join-Path $RootDir '..\outside') }
$xml = [xml][IO.File]::ReadAllText((Join-Path $PSScriptRoot 'AppxManifest.xml'))
if ($xml.Package.Identity.Name -ne 'Noon.Privet' -or
    $xml.Package.Identity.Publisher -ne 'CN=Noon' -or
    $xml.Package.Applications.Application.Executable -ne 'privet.exe' -or
    $xml.Package.Applications.Application.Id -ne 'Privet') {
    throw 'Unexpected application identity.'
}
foreach ($script in (Get-ChildItem -LiteralPath $PSScriptRoot -Filter '*.ps1')) {
    $tokens = $null
    $errors = $null
    [void][Management.Automation.Language.Parser]::ParseFile($script.FullName,[ref]$tokens,[ref]$errors)
    if ($errors.Count) { throw "Invalid PowerShell: $($script.Name)" }
}
$sandbox = Join-Path $RootDir ('core\target\package-test-' + [guid]::NewGuid().ToString('N'))
Assert-PlainPath $sandbox
[void][IO.Directory]::CreateDirectory($sandbox)
$source = Join-Path $sandbox 'input'
$target = Join-Path $sandbox 'output'
$Viewer = $source
$PhoneDir = Join-Path $sandbox 'phone'
$PhoneExe = Join-Path $PhoneDir 'privet.exe'
$metadata = Join-Path $PhoneDir 'microsoft.system.package.metadata'
$extra = Join-Path $PhoneDir 'unexpected'
try {
    foreach ($word in 'first','second') {
        [IO.File]::WriteAllText($source,$word)
        Copy-PrivetFile $source $target
        if ([IO.File]::ReadAllText($target) -ne $word) { throw 'Copy mismatch.' }
    }
    [void][IO.Directory]::CreateDirectory($metadata)
    Expect-Failure { Assert-AppFiles }
    [IO.File]::SetAttributes($metadata, [IO.FileAttributes]::Hidden)
    Update-PrivetViewer
    [IO.File]::WriteAllText($source, 'updated')
    Update-PrivetViewer
    if ([IO.File]::ReadAllText($PhoneExe) -ne 'updated') { throw 'Registered update failed.' }
    [void][IO.Directory]::CreateDirectory($extra)
    [IO.File]::SetAttributes($extra, [IO.FileAttributes]::Hidden)
    Expect-Failure { Assert-AppFiles }
} finally {
    foreach ($dir in $extra,$metadata) {
        if ([IO.Directory]::Exists($dir)) { [IO.Directory]::Delete($dir) }
    }
    [IO.File]::Delete($PhoneExe)
    if ([IO.Directory]::Exists($PhoneDir)) { [IO.Directory]::Delete($PhoneDir) }
    [IO.File]::Delete($source)
    [IO.File]::Delete($target)
    [IO.Directory]::Delete($sandbox)
}
Write-Output 'Package identity, parser and file replacement checks passed.'
