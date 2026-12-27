# Security and privacy

Privet runs with the authority of the local Windows user and an Apple trust pairing. A paired development computer can have significant access to your phone. Use a PC and network you control. Do not copy trust records between machines or use this with somebody else's device.

## Data flow

- An Apple Mobile Device pairing is established by the user. Binding enables Wi-Fi access for trusted computers and writes a device hash and Bluetooth address under `%LOCALAPPDATA%\Privet`. Apple maintains the actual pairing records separately.
- Screen data is decoded by a local FFmpeg process. The renderer keeps the most recent frame in memory. Input is sent to the phone while the window has focus and direct input is enabled. Calls and notification traffic use Bluetooth separately.
- Clipboard operations are user initiated and transfer plain text. Pasting can replace the existing clipboard on either device. Treat both clipboards as sensitive. No continuous clipboard mirror is enabled.
- Call history and favorites load on request. Notification banners are optional and show the source app. Windows can display them on the lock screen according to system settings.
- Session logs can show timing and device state. Local files, screenshots, exported power data and crash dumps are private. The iOS companion stores measurements on the device and exports only on request.
- No Privet telemetry or relay server is needed. Developer image personalization may contact Apple. CI uses hosted builders with synthetic fixtures only.

## Stop and remove access

1. Ctrl+P stops mirroring. Alt+F4 closes the process. Stopping video does not revoke trust or unpair Bluetooth.
2. Before deleting local files, close the viewer, connect the same phone via USB and run `.\core\target\release\privet-core.exe wifi-off` from a source build or use the corresponding CLI from the extracted bundle. This changes Wi-Fi access for trusted computers, not just Privet.
3. To stop using Bluetooth calling, release the line in the Calls tab when idle. Restore the Windows Phone Link calls setting if needed. Disable notification sharing or forget the pairing from the Bluetooth settings when appropriate.
4. See [Windows cleanup](docs/windows.md) for package removal. Remove local Privet state if no longer needed. Removing the app does not revoke an Apple trust pairing. Review Apple trust and Developer Mode settings separately.

## Reporting

If private vulnerability reporting is enabled, use the repository's Security tab. Otherwise contact the maintainer privately first. Never send phone identifiers, pairing material, QR codes, signing keys, numbers, messages, credentials, full logs or personal screenshots to a public issue. Include only the affected revision, OS versions and a minimal reproduction with dummy data.