#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Builds liveos_boot.so for the MPC (aarch64, glibc 2.34 floor, libc only) into
# target/launcher-boot/liveos/ with its addin.manifest: the folder that goes to /data/mpc-addins/liveos/.
# zig: `zig` on PATH, else $ZIG_PY (a python with the ziglang package), else `python3 -m ziglang`.
set -eu
cd "$(dirname "$0")/../../.."
OUT=target/launcher-boot/liveos
if command -v zig >/dev/null 2>&1; then ZIG="zig"; else ZIG="${ZIG_PY:-python3} -m ziglang"; fi
mkdir -p "$OUT"
# shellcheck disable=SC2086
# No debug info and no build paths: the release's leak check reads the binary (a home folder
# would stop it), and the add-in needs no symbols beyond its constructor.
$ZIG cc -target aarch64-linux-gnu.2.34 -shared -fPIC -O2 -Wall -Wextra -Werror \
    -g0 -s -ffile-prefix-map="$(pwd -P)"=. \
    -o "$OUT/liveos_boot.so" plugins/launcher/boot/liveos_boot.c
cp plugins/launcher/boot/addin.manifest "$OUT/"
echo "built: $OUT/liveos_boot.so"
