#!/usr/bin/env bash
# Builds Voxcoder Keys: arm64 for the MPC, and native for the host test
# (crates/vst2/tests/voxcoder_keys.rs). Upstream Voxcoder (GPL-3.0-or-later) and the MPC Plugin
# SDK (MIT, for its header-only framework) are fetched at pinned commits into .build/; only our
# shell, manifest and UI live in this repository.
#
#   plugins/voxcoder/build.sh
#     -> .build/out/Live OS - VST - Voxcoder Keys/   (copy into /storage/VST2 Plugins)
#     -> .build/native/voxcoder-keys.so              (VOXCODER_KEYS_SO for the test)
#
# Needs git, a C++ compiler, and zig: on PATH, or ZIG="python3 -m ziglang" (pip install ziglang).
# SDK_DIR reuses an SDK checkout (the Mac has one at ~/Code/mpc-plugin-builder-sdk).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
B="$HERE/.build"
UPSTREAM_REPO="https://github.com/tkleisas/voxcoder-vst.git"
UPSTREAM_COMMIT="d606a47aad978dd066872774a43da63fde9c93f4"   # v0.1.0
SDK_REPO="https://github.com/inmusic-software/mpc-plugin-builder-sdk.git"
SDK_COMMIT="a5949cf6fe2cbfb95bcbe0ddf1f7ef555e71f2be"        # the one upstream pins
FOLDER="Live OS - VST - Voxcoder Keys"
ZIG="${ZIG:-zig}"

fetch() { # repo commit dir
    if [ ! -d "$3/.git" ]; then git clone --quiet "$1" "$3"; fi
    git -C "$3" fetch --quiet origin "$2" 2>/dev/null || true
    git -C "$3" checkout --quiet "$2"
}
mkdir -p "$B"
fetch "$UPSTREAM_REPO" "$UPSTREAM_COMMIT" "$B/upstream"
SDK="${SDK_DIR:-$B/sdk}"
if [ -z "${SDK_DIR:-}" ]; then fetch "$SDK_REPO" "$SDK_COMMIT" "$SDK"; fi

SRC="$HERE/src/VoxcoderKeys.cpp"
INC=(-I"$SDK/framework" -I"$B/upstream/plugin/Voxcoder/src")
# The SDK's flags for the MPC (tools/build.py, arm64 with zig).
FLAGS=(-std=c++17 -fPIC -shared -fvisibility=hidden -fvisibility-inlines-hidden
       -ffunction-sections -fdata-sections -O2)

OUT="$B/out/$FOLDER"
rm -rf "$B/out"
mkdir -p "$OUT/VST" "$B/native"
# shellcheck disable=SC2086
$ZIG c++ -target aarch64-linux-gnu.2.31 -mcpu=cortex_a55 "${FLAGS[@]}" "${INC[@]}" \
    -Wl,--gc-sections -Wl,-s -Wl,--version-script="$SDK/tools/exports.map" \
    -o "$OUT/VST/voxcoder-keys-arm64.so" "$SRC"
"${CXX:-c++}" "${FLAGS[@]}" "${INC[@]}" -o "$B/native/voxcoder-keys.so" "$SRC"

cp "$HERE/plugin.json" "$HERE/ui.json" "$OUT/"
# The panel: the SDK's host_sim dumps the parameters from the native build, gen_ui.py turns them
# and ui.json into "Plugin Skins" (TUI.json + Q-Links.json), which Live OS and the MPC show as
# the plugin's panel. Without it the sound has no panel.
"${CXX:-c++}" -std=c++17 -O2 -I"$SDK/framework" -I"$SDK/tools/host-sim" -o "$B/native/host_sim" "$SDK/tools/host-sim/host_sim.cpp" -ldl -lpthread -lm
"$B/native/host_sim" "$B/native/voxcoder-keys.so" dump > "$B/native/params.json"
python3 "$SDK/tools/gen_ui.py" --params "$B/native/params.json" --ui "$HERE/ui.json" --out "$OUT/Plugin Skins" --kit-cache "$B/native"
test -f "$OUT/Plugin Skins/TUI.json"
cp "$B/upstream/LICENSE" "$OUT/LICENSE"
cat > "$OUT/SOURCE.txt" <<TXT
Voxcoder Keys: the Voxcoder vocoder by bokontep, with a keys-played carrier shell for MPC Live OS.
Engine: $UPSTREAM_REPO at $UPSTREAM_COMMIT (GPL-3.0-or-later)
Shell: plugins/voxcoder/src/VoxcoderKeys.cpp in MPC Live OS (GPL-3.0-or-later)
MPC Plugin SDK: $SDK_REPO at $SDK_COMMIT (MIT)
TXT
echo "built: $OUT"
echo "test:  VOXCODER_KEYS_SO=$B/native/voxcoder-keys.so cargo test -p vst2 --test voxcoder_keys"
