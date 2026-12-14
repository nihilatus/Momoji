# Third-Party Notices

Momoji bundles or depends on the following third-party assets and open-source software.

---

## Bundled Fonts (SIL Open Font License 1.1)

Momoji downloads and bundles the following Japanese fonts at build time from `google/fonts`
(pinned commit `1179807583d55291a13604e30b6affd988d08bb4`):

- **Noto Serif JP** (`NotoSerifJP-VF.ttf`) — Copyright 2014–2024 The Noto Project Authors (<https://github.com/notofonts/noto-cjk>)
- **Noto Sans JP** (`NotoSansJP-VF.ttf`) — Copyright 2014–2024 The Noto Project Authors (<https://github.com/notofonts/noto-cjk>)
- **Klee One** (`KleeOne-Regular.ttf`) — Copyright 2020 The Klee Project Authors (<https://github.com/fontworks-fonts/Klee>)

These fonts are licensed under the **SIL Open Font License, Version 1.1**:

```text
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font creation
efforts of academic and linguistic communities, and to provide a free and
open framework in which fonts may be shared and improved in partnership
with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded,
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply
to any document created using the fonts or their derivatives.

PERMISSION & CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed, modify,
redistribute, and sell modified and unmodified copies of the Font
Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components,
in Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the corresponding
Copyright Holder. This restriction only applies to the primary font name as
presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created
using the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY,
OR CONSEQUENTIAL DAMAGES ARISING FROM, OUT OF OR IN CONNECTION WITH THE
USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM OTHER DEALINGS IN THE
FONT SOFTWARE.
```

---

## Mozc OSS Dictionary Data (BSD 3-Clause License)

The built-in Japanese IME dictionary (`momoji_mozc.bin` and `momoji_conn.bin`) is compiled
at build time from the Mozc OSS dictionary data (`google/mozc`, pinned commit
`2b9916deb8204f121a91e6ddad7bf88f0567d706`):

- **Mozc** — Copyright 2010–2024 Google Inc. (<https://github.com/google/mozc>)

Licensed under the **BSD 3-Clause License**:

```text
Copyright 2010-2024, Google Inc.
All rights reserved.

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

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

---

## Rust Dependencies

The following are the direct dependencies declared by the current workspace manifests:

### Momoji runtime (`momoji`)

- **libc** — MIT or Apache-2.0; Rust bindings for Linux system calls and Kobo system APIs.
- **swash** — MIT or Apache-2.0; variable-font shaping and glyph rasterization.
- **unicode-segmentation** — MIT or Apache-2.0; Unicode grapheme segmentation.
- **zbus** — MIT; pure-Rust D-Bus support for the Kobo MediaTek Bluetooth pairing agent.

The display backend accesses `/dev/fb0` and MTK `hwtcon` through the Rust implementation; it has no separate C shim or native display-library dependency.

### Build utility (`xtask`)

- **sha2** — MIT or Apache-2.0; SHA-256 asset verification during the build-utility workflow. `xtask` is not included in the Kobo runtime bundle.

The build may also include transitive dependencies recorded in `Cargo.lock`; their licenses remain governed by their respective upstream packages.

---

## Historical Android Pivot

Momoji was previously prototyped around an Android APK + Kobo Wi-Fi architecture.
The Android-specific implementation and dependencies are retained only in Git tag
`v0.2-android-kdp`; they are not compiled, linked, bundled, or distributed by the
current native Momoji build.
