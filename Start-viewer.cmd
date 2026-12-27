@echo off
setlocal EnableExtensions DisableDelayedExpansion
cd /d "%~dp0" || exit /b 1
set "ps=%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe"
set "viewer=bin\privet.exe"
set "cli=bin\privet-core.exe"
set "args="
set "packargs="
set "plain="
set "bind="
set "mount="
:parse
if "%~1"=="" goto prepare
if /I "%~1"=="--ip" (
  if "%~2"=="" goto usage
  set "PRIVET_IP=%~2"
  shift
) else if /I "%~1"=="--stream" (
  set "args=%args% --stream"
  set "packargs=%packargs% -Stream"
) else if /I "%~1"=="--audio" (
  set "args=%args% --audio"
  set "packargs=%packargs% -Audio"
) else if /I "%~1"=="--paused" (
  set "args=%args% --paused"
  set "packargs=%packargs% -Paused"
) else if /I "%~1"=="--diagnostics" (
  set "args=%args% --diagnostics"
  set "packargs=%packargs% -Diagnostics"
) else if /I "%~1"=="--connect-calls" (
  set "args=%args% --connect-calls"
  set "packargs=%packargs% -ConnectCalls"
) else if /I "%~1"=="--unpackaged" (
  set "plain=1"
) else if /I "%~1"=="--bind-usb" (
  set "bind=1"
) else if /I "%~1"=="--mount" (
  set "mount=1"
) else (
  goto usage
)
shift
goto parse
:usage
echo Start-viewer.cmd [--ip IPv4] [--bind-usb] [--mount] [--diagnostics] [--paused] [--connect-calls] [--audio] [--stream] [--unpackaged]
exit /b 2
:prepare
if defined PRIVET_IP (
  "%ps%" -NoProfile -NonInteractive -Command "$ip=$null; if (![Net.IPAddress]::TryParse($env:PRIVET_IP,[ref]$ip) -or $ip.AddressFamily -ne 'InterNetwork' -or $ip.ToString() -ne $env:PRIVET_IP) { exit 1 }" || goto usage
)
if exist "native\Cargo.toml" (
  set "viewer=native\target\release\privet.exe"
  set "cli=core\target\release\privet-core.exe"
  if not exist "native\target\release\privet.exe" call Build.cmd || goto failed
  if not exist "core\target\release\privet-core.exe" call Build.cmd || goto failed
)
if not exist "%viewer%" goto failed
if not exist "%cli%" goto failed
if defined bind "%cli%" bind || goto failed
if defined mount "%cli%" mount || goto failed
if not defined plain if exist "local\phone\AppxManifest.xml" (
  "%ps%" -NoProfile -NonInteractive -File "packaging\Launch.ps1" %packargs% || goto failed
  exit /b 0
)
start "" "%viewer%" %args%
exit /b %errorlevel%
:failed
echo Check docs\windows.md for setup and diagnostics.
exit /b 1
