# Live OS

A live-performance system for the Akai MPC Key 37 G2. While it runs it replaces the stock MPC app, on the
unit's own operating system: setlists, sounds per song part, gapless switching between them, effects, a
mixer and the hardware controls, built for playing on stage rather than producing. It installs only into
`/storage/mpc-live-os` and runs from memory, so a reboot always brings back the stock app.

Status: early test release, open to anyone who wants to try it. Tested on the MPC Key 37 G2 only.

## Install

Download a release package (`live-os-<version>-aarch64.tar.gz`) and follow `docs/INSTALL.md`.

## Build from source

You need Rust (stable), and for the MPC build `cargo-zigbuild` and zig (`pip install ziglang` works).

    cargo test --workspace                 # hardware-free tests, on any Linux or macOS machine
    tools/release/build.sh                 # cross-build for the MPC (aarch64)
    tools/release/package.sh               # the release package in dist/

`docs/EXTENSIONS.md` describes how Live OS talks to setlist sources, importers, device tables and plugin
panels through files and commands.

## Support

Live OS is free. If it is useful to you, you can buy the maker a coffee: https://buymeacoffee.com/simonflore

## Licence

Copyright (C) 2026 Gigmeister. GNU General Public License, version 3 or later (`LICENSE`). Third-party notices: `THIRD-PARTY.md`.

Live OS is not made, endorsed or supported by inMusic or Akai Professional. "MPC" and "Akai Professional"
are trademarks of inMusic Brands, Inc. "VST" is a trademark of Steinberg Media Technologies GmbH. Use at your
own risk.
