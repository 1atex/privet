# Distribution notes

Privet is an independent, experimental client. Apple, iPhone, iOS, Xcode, Microsoft, Windows and Bluetooth are names of their respective owners. There is no affiliation with or endorsement by those vendors.

The [MIT license](LICENSE) covers the original code and documentation in this project. Dependencies retain their own licenses. The Rust manifests and lockfiles record exact dependency versions. The Windows application uses [idevice](https://github.com/jkcoxson/idevice) for Apple device services and [windows-rs](https://github.com/microsoft/windows-rs) for Windows APIs. The iOS app uses the Apple SDK on the build host.

Obtain Apple Mobile Device, the appropriate developer disk image and FFmpeg from their respective providers under the applicable terms. The repository and CI bundle exclude those components, device pairing records, Apple signing identities and provisioning profiles. Privet starts a separately installed FFmpeg executable. It does not redistribute FFmpeg.

The Windows package retains the original local application identity for upgrade compatibility. Developer registration is local to the checkout or extracted directory. It does not certify the publisher or provide a Store signature.