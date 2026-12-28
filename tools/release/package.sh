#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Builds the tester package: dist/live-os-<version>-aarch64.tar.gz with the binaries, the start and stop
# scripts, live.conf.example, Basic Keys, Live FX, Live Synth, Live Sampler, the Launchers tile, install.sh, uninstall.sh, INSTALL.md, LICENSE, THIRD-PARTY.md,
# THIRD-PARTY-LICENSES.txt, SOURCE.md (where the matching source is) and SHA256SUMS. Nothing personal
# goes in: no extensions, no device table, no private plugins. Builds only; it publishes nothing.
# usage: tools/release/package.sh [VERSION]      (default: the date and the commit)
#        SKIP_BUILD=1 packages what target/ holds already (CI builds first).
set -eu
cd "$(dirname "$0")/../.."
COMMIT="$(git rev-parse --short HEAD 2>/dev/null || echo local)"
VER="${1:-$(date -u +%Y%m%d)-$COMMIT}"
REL=target/aarch64-unknown-linux-gnu/release
NAME="live-os-$VER-aarch64"
OUT="dist/$NAME"

[ "${SKIP_BUILD:-}" = 1 ] || LIVEOS_COMMIT="$COMMIT" tools/release/build.sh
rm -rf "$OUT" "dist/$NAME.tar.gz"
mkdir -p "$OUT/bin" "$OUT/live" "$OUT/plugins/Basic Keys/VST" "$OUT/plugins/Live FX/VST"
for b in engined lived livectl mpc-ui vsthost superd; do cp "$REL/$b" "$OUT/bin/"; done
cp tools/boot/storage.sh tools/boot/live-start.sh tools/boot/live-stop.sh tools/boot/live-update.sh tools/boot/live.conf.example tools/boot/stock-check.sh tools/boot/stock-firmware "$OUT/live/"
cp plugins/basic-keys/plugin.json "$OUT/plugins/Basic Keys/"
cp "$REL/libbasic_keys.so" "$OUT/plugins/Basic Keys/VST/basic-keys-arm64.so"
cp plugins/live-fx/plugin.json "$OUT/plugins/Live FX/"
cp "$REL/liblive_fx.so" "$OUT/plugins/Live FX/VST/live-fx-arm64.so"
# Live Synth and Live Sampler, with the panel each draws in Live OS. Live Piano stays out until the
# sound catalogue has piano kits: without a kit it plays nothing.
for p in synth:Synth sampler:Sampler; do
    dir="$OUT/plugins/Live ${p#*:}"
    mkdir -p "$dir/VST"
    cp "plugins/live-${p%%:*}/plugin.json" "plugins/live-${p%%:*}/liveos-panel.json" "$dir/"
    cp "$REL/liblive_${p%%:*}.so" "$dir/VST/live-${p%%:*}-arm64.so"
done
mkdir -p "$OUT/Launchers"
cp -R tools/launchers/live-os "$OUT/Launchers/live-os"
if [ -d presets/library ]; then
    mkdir -p "$OUT/library"
    cp -R presets/library/. "$OUT/library/"
fi
cp tools/release/install.sh tools/release/uninstall.sh docs/INSTALL.md LICENSE THIRD-PARTY.md "$OUT/"
tools/release/third-party.sh "$OUT/THIRD-PARTY-LICENSES.txt"
echo "$VER" > "$OUT/VERSION"
cat > "$OUT/SOURCE.md" <<SRC
# Source code

Live OS is free software under the GNU GPL, version 3 or later (LICENSE). This package was built from
commit $COMMIT. ${LIVEOS_SOURCE_URL:+The matching source: $LIVEOS_SOURCE_URL}
${LIVEOS_SOURCE_URL:-The matching source is available on request from whoever gave you this package, for at least three years.}
SRC
# Where crash reports and feedback go (docs/reporting.md): a Sentry DSN, from the environment or
# ~/.config/mpc-live-os/report.dsn. Not in the repository. Without one the package sends nothing.
DSN="${LIVEOS_REPORT_DSN:-$(cat "$HOME/.config/mpc-live-os/report.dsn" 2>/dev/null || true)}"
if [ -n "$DSN" ]; then echo "$DSN" > "$OUT/live/report.dsn"; else echo "package.sh: no report DSN, crash reports and feedback are off in this package" >&2; fi
# Leak check, where the private pattern file is (the third-party licences are other people's texts).
if [ -f tools/release/leak-patterns ] || [ -n "${LIVEOS_LEAK_PATTERNS:-}" ]; then
    tools/release/leak-check.sh "$OUT" THIRD-PARTY-LICENSES.txt
else
    echo "package.sh: no leak pattern file here, the package was not checked for names (export.sh checks the source)" >&2
fi
(cd "$OUT" && find . -type f ! -name SHA256SUMS -exec sha256sum {} + | sort -k2 > SHA256SUMS)
# No builder's user or group name in the tar headers: every file is root's, as on the MPC.
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    tar czf "dist/$NAME.tar.gz" --owner=0 --group=0 --numeric-owner -C dist "$NAME"
else
    tar czf "dist/$NAME.tar.gz" --uid 0 --gid 0 --uname root --gname root -C dist "$NAME"
fi
echo "built: dist/$NAME.tar.gz"
