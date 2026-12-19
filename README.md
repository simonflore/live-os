# Live OS

A live-performance system for the Akai MPC Key 37 G2. While it runs it replaces the stock MPC app, on the
unit's own operating system: setlists, sounds per song part, gapless switching between them, effects, a
mixer and the hardware controls, built for playing on stage rather than producing. It installs only into
`/storage/mpc-live-os` and runs from memory, so a reboot always brings back the stock app.

![The Perform page: the song, its parts, the setlist and the sounds playing now](docs/screenshot.png)

Status: early test release, open to anyone who wants to try it. Tested on the MPC Key 37 G2 only.

## Install

The easiest way is **Live OS Installer**, an app for Mac and Windows: download it from the
[latest release](../../releases/latest) (`Live-OS-Installer-<version>-mac.zip`
or `-windows.exe`), turn on Developer mode on the MPC, then Connect and Install. It downloads the latest
release, checks its signature and installs it. From 0.2.0 on, Live OS updates itself (Settings > System > UPDATES).

To install by hand, download the release package (`live-os-<version>-aarch64.tar.gz`) and follow
`docs/INSTALL.md`. The installer is built from `installer/` (`cargo build --release` there).

## Build from source

You need Rust (stable), and for the MPC build `cargo-zigbuild` and zig (`pip install ziglang` works).

    cargo test --workspace                 # hardware-free tests, on any Linux or macOS machine
    tools/release/build.sh                 # cross-build for the MPC (aarch64)
    tools/release/package.sh               # the release package in dist/

`docs/EXTENSIONS.md` describes how Live OS talks to setlist sources, importers, device tables and plugin
panels through files and commands.

Live OS is made on the MPC Key 37 G2. Other Gen 2 models (One G2, Live III, XL) start with an
"untested" note: `docs/OTHER-MODELS.md` says what works, and `docs/DEVICES.md` how to fit Live OS
to your model by filling in its device profile.

## Contributing

Reports, ideas and pull requests are welcome: `CONTRIBUTING.md` says how, `SECURITY.md` how to report a
security problem privately, and `ACCESSIBILITY.md` what Live OS does for access and how to report a barrier.
Everyone taking part follows the `CODE_OF_CONDUCT.md`.

## Support

Live OS is free. If it is useful to you, you can buy the maker a coffee: https://buymeacoffee.com/simonflore

## Licence

Copyright (C) 2026 Gigmeister. GNU General Public License, version 3 or later (`LICENSE`). Third-party notices: `THIRD-PARTY.md`.

Live OS is not made, endorsed or supported by inMusic or Akai Professional. "MPC" and "Akai Professional"
are trademarks of inMusic Brands, Inc. "VST" is a trademark of Steinberg Media Technologies GmbH. Use at your
own risk.
