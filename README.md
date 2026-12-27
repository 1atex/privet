# Привет  /  Privet

[Русский гайд](README.ru.md) · [Windows setup](docs/windows.md) · [iOS companion](ios/README.md) · [Battery tests](docs/stream-power.md) · [Privacy](SECURITY.md)

Privet is a local iPhone client for Windows. See and control an **unlocked** iPhone over Wi-Fi, or leave video stopped and use Bluetooth for calls, notifications and messages. The desktop app uses Rust, Win32, Direct2D and DirectWrite. There is no Privet account, relay or cloud backend.

> **Experimental.** The current USB binding checks for iPhone 17 Pro (`iPhone18,1`). The reference setup is iOS 27.3 and Windows 11 x64. This is a personal project using developer services that can change between OS builds. It does not implement Apple Remote Unlock. Keep the phone available for calls and emergencies.

<p align="center">
  <img src="docs/screens/mirror.png" width="48%" alt="Privet mirror controls, device mock and energy saver">
  <img src="docs/screens/calls.png" width="48%" alt="Bluetooth dial pad with recents and favorites">
</p>

The Windows UI is in Russian. Screenshots are offline renders with synthetic data. The gradient stands in for a live screen.

## Try it

1. Download `Privet-windows-x64.zip` and its `.sha256` file from [Releases](https://github.com/1atex/privet/releases), get the Windows artifact from a successful [Windows workflow](https://github.com/1atex/privet/actions/workflows/windows.yml), or run `Build.cmd` from a source checkout. Extract the entire archive. Read the [installation guide](docs/windows.md) before registering the package.
2. **For Bluetooth only**, pair your iPhone in Windows, register the local application for calls and open `Start-viewer.cmd`. The app starts with mirroring off. On the iPhone, allow system notifications and contact sync for this PC only if you want those features.
3. **For screen control**, install Apple Mobile Device and FFmpeg. Enable Developer Mode on your own iPhone and obtain the matching Xcode developer image. Follow the [DDI and trust instructions](README.ru.md#сборка-и-привязка). Connect one unlocked phone over USB and approve the trust prompt. From this directory run `.\Start-viewer.cmd --bind-usb --mount`. Binding enables Wi-Fi connections for trusted computers. Keep the PC and iPhone on a trusted LAN.
4. Choose **Экран → Подключить** or press **Ctrl+P**. The first frame can take several seconds. Click to tap, drag to swipe, scroll to move. Ctrl+P ends video, keyboard and system audio without unregistering Bluetooth. Alt+F4 exits.

The [optional SwiftUI app](ios/README.md) records manual battery measurements locally. No iPhone app is required for mirroring. The [iOS workflow](https://github.com/1atex/privet/actions/workflows/ios.yml) builds without Apple signing credentials. An unsigned build needs signing before use on a device.

## Controls

| Key | Action |
| --- | --- |
| Ctrl+1 / 2 / 3 / 4 | Mirror, notifications, calls, SMS |
| F2 | Phone-only window. Drag with Alt held. Right-click or F2 to return |
| Ctrl+K | Send hardware keystrokes to iPhone |
| F6 / Ctrl+Space | Cycle the iPhone keyboard while typing |
| Ctrl+A / X / C / V | Select all, cut, copy, paste. Clipboard transfer is explicit and text-only |
| Ctrl+Shift+C / V | Read or replace the phone clipboard without a selection or paste action |
| Ctrl+M | Toggle iPhone system audio. Re-enable keyboard after stream restart |
| Ctrl+B | Request a single power and temperature sample |
| F7 | Reset the inactivity countdown |
| F8 | Session panel with frame history, battery check, idle timer and focus pause |
| F9 | Keep the current frame in memory and stop mirroring. Press again to resume, Esc to discard |
| Shift + wheel | Horizontal swipe at the cursor |

**Keyboard following.** With direct input enabled, Privet observes language changes in its Windows window and sends one Control-Space to iOS per transition. For best results use two languages in matching order and align them once with F6. The label shows the PC language. Privet cannot query the selected iOS keyboard. Emoji, other input sources and app-specific changes can cause drift. Disable following under **Ещё** for manual switching with Ctrl+Shift or left Alt+Shift.

**Power.** Open [the session panel](docs/screens/session.png) with F8. Eco stops video after two minutes without input by default. Choose 30 seconds, two minutes, five minutes or off. Hidden windows pause after three seconds in Eco or eight otherwise. Focus pause is optional. Background audio is a separate opt-in that keeps the video stream running too. F9 lets you read without streaming. Minimizing, switching tabs, sleep or a Windows session lock clears the still. None of these actions turns off the physical iPhone screen. [How to compare power use](docs/stream-power.md).

## Scope

| Feature | Transport and limits |
| --- | --- |
| Screen, gestures, keys, clipboard, system audio | Local Wi-Fi, Apple developer services. The phone display can remain lit |
| Notification list and optional private Windows banners | [Bluetooth LE ANCS](notifications/README.md). Banners omit sender and message text |
| Calls, routing, recents and favorites | [Bluetooth HFP and PBAP](telephony/README.md). Needs a Windows package identity. A two-way conversation still requires device validation |
| Messages | Bluetooth MAP. Availability depends on iOS permissions and exposed folders. It is not a full iMessage archive |
| Locked-screen control | [Known limitations](docs/continuity.md). No lock bypass |

## Development

[Build and test](CONTRIBUTING.md) · [Security and cleanup](SECURITY.md) · [MIT](LICENSE) · [Third-party notices](NOTICE.md)

No pairing records, developer images, signing keys or bundled FFmpeg are included. Privet is independent of Apple and Microsoft.