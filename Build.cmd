@echo off
setlocal EnableExtensions DisableDelayedExpansion
cd /d "%~dp0" || exit /b 1
set "CARGO_TARGET_DIR=%CD%\core\target"
set "offline="
set "tests="
set "ci="
:parse
if "%~1"=="" goto build
if /I "%~1"=="--offline" (
  set "offline=--offline"
) else if /I "%~1"=="--test" (
  set "tests=1"
) else if /I "%~1"=="--ci" (
  set "ci=1"
) else (
  echo Usage: Build.cmd [--offline] [--test] [--ci]
  exit /b 2
)
shift
goto parse
:build
for %%C in (core native) do (
  cargo build --manifest-path "%%C\Cargo.toml" --release --locked %offline% || exit /b 1
)
if defined tests (
  for %%C in (core native notifications telephony telephony\access) do (
    cargo test --all-targets --manifest-path "%%C\Cargo.toml" --release --locked %offline% || exit /b 1
  )
)
if defined ci exit /b 0
if not exist "native\target\release\" mkdir "native\target\release"
copy /Y "core\target\release\privet.exe" "native\target\release\privet.exe" >nul || exit /b 1
if exist "local\phone\AppxManifest.xml" (
  "%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -File "packaging\Launch.ps1" -UpdateOnly || exit /b 1
)
echo Built native\target\release\privet.exe
exit /b 0
