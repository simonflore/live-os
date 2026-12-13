#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Builds the Live OS Launcher plugin (plugins/launcher) for the MPC and packs it as Akai's plugin
# folder: dist/launcher/Live OS - VST - Live OS Launcher/ and dist/Live-OS-Launcher-<version>-mpc-sdk.zip
# (unzip into "VST2 Plugins" on a USB stick, SD card or the MPC's drive). Builds only; publishes nothing.
# The release feed's address comes from LIVEOS_UPDATE_FEED, as for Live OS (docs/updates.md).
# usage: tools/release/launcher.sh [VERSION]       SKIP_BUILD=1 packs what target/ holds already.
set -eu
cd "$(dirname "$0")/../.."
VER="${1:-0.0.0}"
TARGET=aarch64-unknown-linux-gnu
REL=target/$TARGET/release
FOLDER="Live OS - VST - Live OS Launcher"
OUT="dist/launcher/$FOLDER"
ZIP="dist/Live-OS-Launcher-$VER-mpc-sdk.zip"

if [ "${SKIP_BUILD:-}" != 1 ]; then
    shim="$(mktemp -d "${TMPDIR:-/tmp}/liveos-launcher.XXXXXX")"
    trap 'rm -rf "$shim"' EXIT
    if ! command -v zig >/dev/null 2>&1; then
        PY="${ZIG_PY:-python3}"
        "$PY" -c 'import ziglang' 2>/dev/null || { echo "launcher.sh: no zig (put it on PATH, or pip install ziglang, or set ZIG_PY)" >&2; exit 1; }
        printf '#!/bin/sh\nexec "%s" -m ziglang "$@"\n' "$(command -v "$PY")" > "$shim/zig"
        chmod +x "$shim/zig"
        PATH="$shim:$PATH"
    fi
    rustup target list --installed | grep -qx "$TARGET" || rustup target add "$TARGET"
    command -v cargo-zigbuild >/dev/null || cargo install --locked cargo-zigbuild
    ROOT="$(pwd -P)"
    CARGO_HOME_DIR="$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)"
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="--remap-path-prefix=$ROOT=/build/live-os --remap-path-prefix=$CARGO_HOME_DIR=/build/cargo" \
    cargo zigbuild --locked --release -p launcher --target "$TARGET.2.34"
    # AUTOSTART's start hook (C, libc only).
    sh plugins/launcher/boot/build.sh
fi

rm -rf "dist/launcher" "$ZIP"
mkdir -p "$OUT/VST" "$OUT/Plugin Skins"
cp "$REL/libliveos_launcher.so" "$OUT/VST/live-os-launcher-arm64.so"
cp plugins/launcher/skin/"Plugin Skins"/* "$OUT/Plugin Skins/"
cp LICENSE "$OUT/"
# AUTOSTART: the start hook for /data/mpc-addins/liveos, and Open MPC's Addin Restore (MIT, unchanged).
mkdir -p "$OUT/boot/liveos" "$OUT/addin-restore"
cp target/launcher-boot/liveos/liveos_boot.so target/launcher-boot/liveos/addin.manifest "$OUT/boot/liveos/"
cp plugins/launcher/vendor/addin-restore/addin-restore-patch.sh plugins/launcher/vendor/addin-restore/LICENSE \
    plugins/launcher/vendor/addin-restore/README.md "$OUT/addin-restore/"
python3 - "$OUT/plugin.json" "$VER" <<'PY'
import json, sys
src = "plugins/launcher/plugin.json"
p = json.load(open(src))
p["version"] = sys.argv[2]
json.dump(p, open(sys.argv[1], "w"), indent=2)
open(sys.argv[1], "a").write("\n")
PY
# The scripted UI version the skin needs (never 1: the MPC would refuse the plugin).
printf '<?xml version="1.0" encoding="utf-8"?>\n<plugincontent version="1.0">\n    <version>%s.0</version>\n    <uiversion>0.1.0.0</uiversion>\n</plugincontent>\n' "$VER" > "$OUT/version.xml"
cat > "$OUT/INSTALL.txt" <<TXT
Live OS Launcher $VER

Installs, starts, updates and removes Live OS (MPC OS 3.10.1) from the MPC's screen. Made and tested
on the MPC Key 37 G2; other Gen 2 models (One, Live III, XL) are untested.

1. On the MPC: Menu > Preferences > Enhancements (Beta): turn on Enable Enhancements and
   External Plugin Support.
2. Copy the folder "$FOLDER" into a folder named "VST2 Plugins" at the top of a USB stick or
   SD card (or of the MPC's own drive), and plug it in.
3. On any track, add the plugin instrument External Plugins > Live OS > Live OS Launcher.
4. INSTALL, then START (twice: the MPC app closes, so save your project first).
5. Optional: AUTOSTART, so Live OS starts by itself after every power-on. It adds the folder
   /data/mpc-addins/liveos and, if missing, Open MPC's Addin Restore (addin-restore/, MIT).
   REMOVE takes both away again.

Restart the MPC to come back to the MPC app at any time. Free software under the GNU GPL v3 or later
(LICENSE).
TXT
# Leak check, where the private pattern file is.
if [ -f tools/release/leak-patterns ] || [ -n "${LIVEOS_LEAK_PATTERNS:-}" ]; then
    tools/release/leak-check.sh "dist/launcher" LICENSE
fi
python3 - "dist/launcher" "$FOLDER" "$ZIP" <<'PY'
import os, sys, zipfile
base, folder, out = sys.argv[1:]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for d, _, files in sorted(os.walk(os.path.join(base, folder))):
        for f in sorted(files):
            p = os.path.join(d, f)
            info = zipfile.ZipInfo.from_file(p, os.path.relpath(p, base))
            info.external_attr = (0o755 if f.endswith(".so") else 0o644) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, open(p, "rb").read())
PY
echo "built: $ZIP"
