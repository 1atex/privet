@echo off
setlocal EnableExtensions DisableDelayedExpansion
cd /d "%~dp0" || exit /b 1
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$paths = 'bin\privet.exe','native\target\release\privet.exe','core\target\release\privet.exe','local\phone\privet.exe' | ForEach-Object {Join-Path $PWD $_}; foreach ($p in (Get-Process -Name privet -ErrorAction SilentlyContinue)) { if ($paths -contains $p.Path -and !$p.HasExited) { if (!$p.CloseMainWindow() -or !$p.WaitForExit(8000)) { Write-Error 'Close this Privet window manually first.'; exit 1 } } }"
exit /b %errorlevel%
