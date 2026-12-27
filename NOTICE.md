# Distribution notes

Privet is an independent, experimental client. Apple, iPhone, iOS, Xcode, Microsoft, Windows and Bluetooth are names of their respective owners. There is no affiliation with or endorsement by those vendors.

The [MIT license](LICENSE) covers the original code and documentation in this project. Dependencies retain their own licenses. The Rust manifests and lockfiles record exact dependency versions. The Windows application uses [idevice](https://github.com/jkcoxson/idevice) for Apple device services and [windows-rs](https://github.com/microsoft/windows-rs) for Windows APIs. The iOS app uses the Apple SDK on the build host.

Obtain Apple Mobile Device, the appropriate developer disk image and FFmpeg from their respective providers under the applicable terms. The repository and CI bundle exclude those components, device pairing records, Apple signing identities and provisioning profiles. Privet starts a separately installed FFmpeg executable. It does not redistribute FFmpeg.

The Windows package retains the original local application identity for upgrade compatibility. Developer registration is local to the checkout or extracted directory. It does not certify the publisher or provide a Store signature.

## idevice

The [upstream MIT notice](https://github.com/jkcoxson/idevice/blob/a4a31b1f1e0406dd2c8f4236fb797a35cc434bd3/LICENSE.txt) is reproduced below.

Copyright 2026 Jackson Coxson

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the “Software”), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED “AS IS”, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
