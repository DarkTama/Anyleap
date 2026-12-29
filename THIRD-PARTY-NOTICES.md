# Third-Party Notices

AnyLeap is distributed under the Apache License 2.0 (see [LICENSE](LICENSE)).

Release builds of AnyLeap bundle the following third-party software, which is
**not** part of this repository's source (it is downloaded at build time by
`scripts/fetch-binaries.ps1` and packaged into the installer). Each component is
distributed under its own license; copies/attributions are reproduced below.

---

## scrcpy

- **Project:** scrcpy — <https://github.com/Genymobile/scrcpy>
- **Copyright:** © Genymobile / Romain Vimont and contributors
- **License:** Apache License 2.0
- **Bundled files:** `scrcpy.exe`, `scrcpy-server`, `scrcpy.png`,
  `disconnected.png`, and the SDL3 / FFmpeg / dav1d / libusb runtime DLLs
  shipped in the official `scrcpy-win64` release.

## Android SDK Platform-Tools (adb)

- **Project:** Android SDK Platform-Tools —
  <https://developer.android.com/tools/releases/platform-tools>
- **Copyright:** © The Android Open Source Project
- **License:** Apache License 2.0
- **Bundled files:** `adb.exe`, `AdbWinApi.dll`, `AdbWinUsbApi.dll`
  (shipped inside the scrcpy Windows release).

---

A copy of the Apache License 2.0 (the same license AnyLeap uses) applies to the
components above and is available in [LICENSE](LICENSE) and at
<https://www.apache.org/licenses/LICENSE-2.0>.

---

# AnyLeap Companion (Android)

The Companion APK is built from this repository and packages these libraries,
fetched by Gradle at build time. All are used under the Apache License 2.0.

| Component | Project | License |
|---|---|---|
| AndroidX and Jetpack Compose | <https://developer.android.com/jetpack/androidx> | Apache License 2.0 |
| Kotlin standard library and coroutines | <https://kotlinlang.org> | Apache License 2.0 |
| zxing-cpp (Android wrapper, QR reading) | <https://github.com/zxing-cpp/zxing-cpp> | Apache License 2.0 |
| Java Native Access (JNA) | <https://github.com/java-native-access/jna> | Apache License 2.0 (dual-licensed with LGPL 2.1+; used under Apache) |

---

## Screen mirror server

A Companion with the phone helper also packages the unchanged device-side server
of scrcpy, which the helper runs to show the phone's screen to a paired PC.

- **Project:** scrcpy — <https://github.com/Genymobile/scrcpy>
- **Version:** 5.0.1 (`scrcpy-server`, checked against a pinned SHA-256)
- **Copyright:** (C) 2018 Genymobile; (C) 2018-2026 Romain Vimont
- **License:** Apache License 2.0 (see [LICENSE](LICENSE))

---

## curve25519-dalek

The Companion's native library also contains this Rust crate. It is under the
BSD 3-Clause License, not the Apache License.

- **Project:** curve25519-dalek — <https://github.com/dalek-cryptography/curve25519-dalek>
- **Version:** 4.1.4

```text
Copyright (c) 2016-2021 isis agora lovecruft. All rights reserved.
Copyright (c) 2016-2021 Henry de Valence. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

1. Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS
IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED
TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

========================================================================

Portions of curve25519-dalek were originally derived from Adam Langley's
Go ed25519 implementation, found at <https://github.com/agl/ed25519/>,
under the following licence:

========================================================================

Copyright (c) 2012 The Go Authors. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * Neither the name of Google Inc. nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS
IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER
OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

---

## Pairing with Wireless Debugging

The Companion's pairing and connection code is written for AnyLeap and follows
the design of these sources, both under the Apache License 2.0:

- **Android Open Source Project**, `adb` — <https://android.googlesource.com/platform/packages/modules/adb/>
- **BoringSSL**, `spake25519` — <https://boringssl.googlesource.com/boringssl/>
