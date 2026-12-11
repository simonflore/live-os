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
if systemctl is-active -q mpc-live 2>/dev/null; then
    systemctl stop mpc-live || true
    systemctl stop mpc-live-net.timer 2>/dev/null || true
    systemctl start acvs
fi
rm -rf "/storage/VST2 Plugins/Live OS - VST - Basic Keys"
if [ "$all" = 1 ]; then
    rm -rf "$ROOT"
    echo "removed $ROOT"
else
    rm -rf "$ROOT/live" "$ROOT/update"
    echo "removed $ROOT/live; your sounds, presets and samples stay in $ROOT (--all removes them too)"
fi
