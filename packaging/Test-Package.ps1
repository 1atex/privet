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
try {
    foreach ($word in 'first','second') {
        [IO.File]::WriteAllText($source,$word)
        Copy-PrivetFile $source $target
        if ([IO.File]::ReadAllText($target) -ne $word) { throw 'Copy mismatch.' }
    }
} finally {
    [IO.File]::Delete($source)
    [IO.File]::Delete($target)
    [IO.Directory]::Delete($sandbox)
}
Write-Output 'Package identity, parser and file replacement checks passed.'
