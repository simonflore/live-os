#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC, as root: stops Live OS if it runs (the stock app comes back) and removes it.
# Keeps the player's sounds, presets and samples unless --all.
# usage: sh /storage/mpc-live-os/live/uninstall.sh [--all]
set -eu
ROOT=/storage/mpc-live-os
all=0
for a in "$@"; do
    case "$a" in
        --all) all=1 ;;
        *) echo "usage: uninstall.sh [--all]" >&2; exit 2 ;;
    esac
done
# On a Live III after a restart the internal drive is not on /storage yet (storage.sh).
[ -d "$ROOT" ] || sh "$(dirname "$0")/storage.sh"
if systemctl is-active -q mpc-live 2>/dev/null; then
    systemctl stop mpc-live || true
fi
systemctl stop mpc-live-net.timer 2>/dev/null || true
# Also when Live OS had already ended (a failed start, a crashed supervisor): the MPC app comes back.
systemctl is-active -q acvs 2>/dev/null || systemctl start acvs
rm -rf "/storage/VST2 Plugins/Live OS - VST - Basic Keys" "/storage/VST2 Plugins/Live OS - VST - Live FX" \
    "/storage/VST2 Plugins/Live OS - VST - Live Synth" "/storage/VST2 Plugins/Live OS - VST - Live Sampler"
# The mode menu tile (Akai's Launchers); the Launchers folder goes too if nothing else is in it.
rm -rf /storage/Launchers/live-os
rmdir /storage/Launchers 2>/dev/null || true
if [ "$all" = 1 ]; then
    rm -rf "$ROOT"
    echo "removed $ROOT"
else
    rm -rf "$ROOT/live" "$ROOT/update"
    echo "removed $ROOT/live; your sounds, presets and samples stay in $ROOT (--all removes them too)"
fi
