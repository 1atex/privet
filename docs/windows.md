# Privet on Windows x64

[Project](https://github.com/1atex/privet) · [Руководство на русском](../README.ru.md) · [Bluetooth details](../telephony/README.md)

Use Windows 11 x64. The app has a Russian interface. Bluetooth and the Wi-Fi mirror have separate setup paths. The current USB binding code explicitly checks for an iPhone 17 Pro (iPhone18,1). Mirroring requires the phone to be unlocked. Do not rely on this experimental client for emergency calls.

## Portable build

1. Get `Privet-windows-x64.zip` and `Privet-windows-x64.zip.sha256` from [Releases](https://github.com/1atex/privet/releases). For an unreleased change, download the Windows artifact from a **trusted run and commit** in [GitHub Actions](https://github.com/1atex/privet/actions/workflows/windows.yml), or build from source below. CI does not publish releases. Unzip the outer Actions artifact to get the portable ZIP and its checksum.
2. In Windows PowerShell, compare SHA-256 before extracting. Both files originate from the same build. The digest checks file integrity. Neither the EXEs nor the local AppX registration have a trusted publisher signature.
3. Extract the inner ZIP into a **new, permanent local folder** writable only by you. Keep subfolders intact. Install the [Microsoft Visual C++ Redistributable x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170) if VCRUNTIME140.dll is missing.

~~~powershell
$zip = '.\Privet-windows-x64.zip'
$expected = (Get-Content -LiteralPath "$zip.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) { throw 'Checksum mismatch' }
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Privet'
if (Test-Path -LiteralPath $dir) { throw 'Choose an empty installation folder first' }
Expand-Archive -LiteralPath $zip -DestinationPath $dir
Set-Location -LiteralPath $dir
.\Start-viewer.cmd --unpackaged
~~~

Streaming starts off. Close the window with Alt+F4. The portable ZIP needs no Rust installation. From source, run commands from the checkout root.

## Bluetooth and optional phone calls

Pair the iPhone in Windows Bluetooth settings. On the iPhone, open the Bluetooth information page for the PC and allow notification sharing or contact sync as needed. For notifications use Ctrl+2 and «Подключить». For messages use Ctrl+4 and «Обновить». Only supported incoming messages are available.

For Windows calls, enable [Windows Developer Mode](https://learn.microsoft.com/en-us/windows/apps/get-started/enable-your-device-for-development) if allowed on your PC. This is separate from Developer Mode on the phone. Inspect the scripts and manifest first. The optional unpacked package runs with full desktop trust and requests Bluetooth, phone activation and phone transport permissions. [Developer registration](https://learn.microsoft.com/en-us/powershell/module/appx/add-appxpackage) is for the current Windows user. No signing certificate is installed.

Close Privet and run as your usual Windows user from the extracted folder or checkout.

~~~powershell
powershell.exe -NoProfile -File .\packaging\Register.ps1 -WhatIf
powershell.exe -NoProfile -File .\packaging\Register.ps1
.\Start-viewer.cmd --connect-calls --paused
~~~

If unsigned scripts are blocked, follow your administrator's policy. Direct EXE startup still works without registration. The installer uses local\phone inside this folder. Keep it in place while registered. It refuses to modify a Noon.Privet registration from another location. A registered package can also be opened from Start. To return to direct EXE startup for one run use --unpackaged.

If the system denies line access, check whether Phone Link owns the calls feature under Windows Bluetooth & devices → Mobile devices. Turn off that feature for this iPhone only if you intend to use Privet instead. Reconnect Bluetooth, then try Ctrl+3 → «Подключить звонки». Incoming audio is routed separately from system audio on the mirror.

## Optional screen and input

- Install [Apple Devices for Windows](https://support.apple.com/guide/devices-windows/welcome/windows) with Apple Mobile Device support. Verify Apple Devices recognizes the phone over USB and accept trust on your own unlocked phone. The client reads Windows Apple pairing records locally.
- Follow Apple's instructions for [Developer Mode on the iPhone](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device). Obtain the matching developer disk image (DDI) from your authorized Apple developer tools.
- Install a trusted [FFmpeg build](https://ffmpeg.org/download.html) with HEVC decoding and AAC-ELD for optional system sound. Make ffmpeg.exe available on PATH. An optional ffplay.exe can provide fallback audio. To select a specific FFmpeg for direct launch, set PRIVET_FFMPEG to its full path and use --unpackaged.
- Put the matching iOS DDI Cryptex files together under %LOCALAPPDATA%\Privet\DDI if mounting is needed. The required names are BuildManifest.plist, Image.dmg, Image.dmg.trustcache, Image.dmg.cryptex_info and Image.dmg.root_hash. Personalization can require an Internet connection to Apple.

Connect exactly one trusted iPhone by USB, put the PC and phone on the same trusted LAN, close the viewer and run the first command. **Binding enables Wi-Fi access for trusted computers on the phone.** To reverse this, see removal below. Press Ctrl+P to start or stop streaming. On subsequent runs, if discovery is unavailable, substitute your phone's actual private IPv4 address in the second command.

~~~powershell
.\Start-viewer.cmd --bind-usb --mount
.\Start-viewer.cmd --stream --ip 192.168.1.40
~~~

## Diagnostics

Close the client before using the CLI. Select the path for the distribution you installed.

~~~powershell
$cli = if (Test-Path .\native\Cargo.toml) { '.\core\target\release\privet-core.exe' } else { '.\bin\privet-core.exe' }
Get-Command ffmpeg.exe
Get-Service -DisplayName '*Apple Mobile Device*'
& $cli probe
& $cli display
& $cli video
~~~

| Symptom | Check |
| --- | --- |
| Missing EXE | Extract both levels of the Actions download. From source use Build.cmd. |
| No Apple pairing | Confirm the phone appears in Apple Devices, is unlocked and trusts this PC. Bind again only with the intended device connected. |
| No Wi-Fi match | Check LAN isolation and Bonjour/mDNS. Try --ip. The client still verifies the selected Apple pairing. |
| DDI missing | The probe command checks the local DDI first. The display command checks advertised services. If already bound, retry --mount after restarting iOS. |
| No video | Verify FFmpeg is discoverable in the launch environment. The video command counts frames for seven seconds. |
| No calls | Check the package location with Get-AppxPackage -Name Noon.Privet. Verify that only the intended client controls the line. |

For local diagnostics start with --diagnostics. Review %LOCALAPPDATA%\Privet privately. Do not upload pairing records, DDI files, phone.sha256, bluetooth.txt or unreviewed logs to an issue. The program and its registered copy share this state.

## Build and test from source

Install the x64 MSVC Rust toolchain, Visual Studio Build Tools with **Desktop development with C++**, and the Windows SDK. The locked idevice configuration uses ring and rustls. The compiler needs an MSVC C toolchain. A separate OpenSSL installation, Apple tools, a connected iPhone and FFmpeg are unnecessary for ordinary build and unit tests.

The [Windows workflow](https://github.com/1atex/privet/blob/main/.github/workflows/windows.yml) pins Rust 1.94.0. Fetch the locked dependencies once while online. Repeat the fetch if the lockfiles change.

~~~powershell
rustup toolchain install 1.94.0-x86_64-pc-windows-msvc --profile minimal
$env:RUSTUP_TOOLCHAIN = '1.94.0-x86_64-pc-windows-msvc'
foreach ($crate in 'core','native','notifications','telephony','telephony/access') {
    cargo fetch --locked --target x86_64-pc-windows-msvc --manifest-path "$crate/Cargo.toml"
    if ($LASTEXITCODE) { throw "Cannot fetch $crate" }
}
.\Build.cmd --offline --test
~~~

A regular Build.cmd creates core\target\release\privet-core.exe and native\target\release\privet.exe. Close the registered viewer before updating it. Use --ci for shared build products in core\target only, with no update of the local registration. Tests marked ignored, including real-device tests, do not run by default.

To build a portable archive, run the following from the source checkout. This performs a distribution build with remapped source paths, runs the same release tests and writes the ZIP and SHA-256 under core\target\dist. Compiler flag changes can require a second compilation and additional free space.

~~~powershell
powershell.exe -NoProfile -File .\packaging\Test-Package.ps1
powershell.exe -NoProfile -File .\packaging\Make-Zip.ps1 -Build -Offline
~~~

The ZIP uses a fixed file list and entry timestamps. Each entry is read back and checked against its source. THIRD-PARTY-NOTICES.txt lists locked Windows crates including build and development dependencies. The archive excludes device state, AppX working copies, signing credentials, FFmpeg and DDI assets. Repeating the recipe does not guarantee byte-identical executables across Windows SDK or linker versions.

## Update or remove

1. Before switching back to Phone Link, use «Отключить линию» on the calls tab while idle. Then restore the phone calls option in Windows if desired.
2. Close this copy with Alt+F4 or .\Stop-viewer.cmd. The script asks windows belonging to this folder to close and does not force termination.
3. To undo Wi-Fi binding, keep the local pairing data in place, reconnect the same trusted phone over USB and run the CLI command below. This changes Wi-Fi access on the phone and can affect other trusted computers.
4. If registered, unregister from the same folder. The script checks the exact package identity and location. It leaves portable files and shared Privet data intact.

~~~powershell
$cli = if (Test-Path .\native\Cargo.toml) { '.\core\target\release\privet-core.exe' } else { '.\bin\privet-core.exe' }
& $cli wifi-off
powershell.exe -NoProfile -File .\packaging\Unregister.ps1 -WhatIf
powershell.exe -NoProfile -File .\packaging\Unregister.ps1
~~~

For a portable update, extract the new build to a clean folder and register it again if needed. The Wi-Fi step is only needed when revoking access. To remove the app, delete only its own extracted folder. Remove %LOCALAPPDATA%\Privet separately if you no longer need its settings, logs or your DDI. Leave the system Apple pairing store intact.
