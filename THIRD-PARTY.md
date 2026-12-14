# Third-party notices

Status: 2026-12-13.

Live OS is Copyright (C) 2026 Gigmeister and licensed under the GNU General Public License, version 3 or (at your option) any later version
(`LICENSE`). It includes or is derived from the works below, under their own licences. A release package also
carries `THIRD-PARTY-LICENSES.txt`, the licence text of every Rust crate linked into its binaries
(`tools/release/third-party.sh` writes it).

## inMusic MPC Plugin Builder SDK (MIT)

`crates/vst2/src/abi.rs` is written from `framework/mpc_vst2_abi.h` in the MPC Plugin Builder SDK
(https://github.com/inmusic-software/mpc-plugin-builder-sdk), a clean-room description of the publicly
documented VST 2.4 layout. `plugins/voxcoder` builds against the SDK's header-only framework, fetched at a
pinned commit.

```
MIT License

Copyright (c) 2026 inMusic Brands, Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

No code from Steinberg's VST SDK is included. "VST" is a trademark of Steinberg Media Technologies GmbH.
"MPC" and "Akai Professional" are trademarks of inMusic Brands, Inc. Live OS is not made, endorsed or
supported by inMusic or Akai Professional.

## Signalsmith Stretch and Signalsmith Linear (MIT)

`crates/stretch/cpp/signalsmith-stretch` (https://github.com/Signalsmith-Audio/signalsmith-stretch) and
`crates/stretch/cpp/signalsmith-linear` (https://github.com/Signalsmith-Audio/linear) are vendored unchanged,
with their licence files beside them. They stretch loop pads to the song's tempo (Warp).

```
MIT License

Copyright (c) 2022 Geraint Luff / Signalsmith Audio Ltd.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

Signalsmith Linear: MIT License, Copyright (c) 2025 Signalsmith Audio (same terms, `crates/stretch/cpp/signalsmith-linear/LICENSE.txt`).

## Slint (GPL-3.0-only, used under the GPL)

The screen (`crates/ui`) uses the Slint toolkit (https://slint.dev), offered under GPL-3.0-only, the Slint
Royalty-free licence or the Slint Software licence. Live OS uses it under GPL-3.0-only, so a Live OS binary
that contains Slint is distributed under GPL-3.0. `vendor/i-slint-backend-linuxkms` is Slint's crate 1.19.1
with one change (`vendor/README.md`).

## Voxcoder (GPL-3.0-or-later)

`plugins/voxcoder` uses the engine, parameter table and programs of Voxcoder by bokontep
(https://github.com/tkleisas/voxcoder-vst), fetched at commit `d606a47aad978dd066872774a43da63fde9c93f4`
(v0.1.0). Copyright (C) 2026 bokontep.

## Fonts (SIL Open Font License 1.1)

In `crates/ui/ui/fonts/`, each with its licence file beside it:

- Inter, Copyright 2020 The Inter Project Authors (`Inter-VariableFont.ttf.license`).
- Barlow Semi Condensed, Copyright 2017 The Barlow Project Authors (`BarlowSemiCondensed.OFL.txt`).
- DSEG7 Classic, Copyright (c) 2017 keshikan (`DSEG.OFL.txt`).

## Rust crates

The binaries link crates from crates.io under MIT, Apache-2.0, BSD, ISC, Zlib, Unicode and similar
permissive licences, all compatible with GPL-3.0. `THIRD-PARTY-LICENSES.txt` in each release lists them with
their licence texts.
