#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Cross-builds what a release package holds for the MPC (aarch64, glibc 2.34 floor) with cargo-zigbuild:
# engined, lived, livectl, vsthost, superd, mpc-ui, Basic Keys and Live FX. Nothing else in the workspace.
# zig: `zig` on PATH, else $ZIG_PY (a python with the ziglang package), else `python3 -m ziglang`
# (pip install ziglang). mpc-ui needs only glibc: libudev, libinput and libxkbcommon are dlopened.
# Output: target/aarch64-unknown-linux-gnu/release/
# usage: tools/release/build.sh
set -eu
cd "$(dirname "$0")/../.."
TARGET=aarch64-unknown-linux-gnu

shim="$(mktemp -d "${TMPDIR:-/tmp}/liveos-build.XXXXXX")"
trap 'rm -rf "$shim"' EXIT
if ! command -v zig >/dev/null 2>&1; then
    PY="${ZIG_PY:-python3}"
    "$PY" -c 'import ziglang' 2>/dev/null || { echo "build.sh: no zig (put it on PATH, or pip install ziglang, or set ZIG_PY)" >&2; exit 1; }
    printf '#!/bin/sh\nexec "%s" -m ziglang "$@"\n' "$(command -v "$PY")" > "$shim/zig"
    chmod +x "$shim/zig"
    PATH="$shim:$PATH"
fi
rustup target list --installed | grep -qx "$TARGET" || rustup target add "$TARGET"
command -v cargo-zigbuild >/dev/null || cargo install --locked cargo-zigbuild

# Panic locations carry source paths: the workspace's and the cargo registry's. Remapped to neutral
# names, so a package built on anyone's machine names no home folder (the leak check would stop it).
ROOT="$(pwd -P)"
CARGO_HOME_DIR="$(cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)"
REMAP="--remap-path-prefix=$ROOT=/build/live-os --remap-path-prefix=$CARGO_HOME_DIR=/build/cargo"
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="$REMAP" \
cargo zigbuild --locked --release -p engine -p live -p vsthost -p supervisor -p basic-keys -p live-fx -p live-synth -p live-sampler --target "$TARGET.2.34"

# The input and xkbcommon crates still pass -linput / -lxkbcommon / -ludev to the linker; every symbol
# is defined in the binary (dlopen shims), so empty stub libraries satisfy it and --as-needed drops them.
mkdir -p "$shim/lib"
: > "$shim/empty.c"
for l in input xkbcommon udev; do
    zig cc -target aarch64-linux-gnu.2.34 -shared -o "$shim/lib/lib$l.so" "$shim/empty.c"
done
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-L native=$shim/lib $REMAP" \
cargo zigbuild --locked --release -p ui --bin mpc-ui --target "$TARGET.2.34" \
    --config 'target.aarch64-unknown-linux-gnu.libudev.rustc-link-lib=[]'
echo "build.sh: target/$TARGET/release"
