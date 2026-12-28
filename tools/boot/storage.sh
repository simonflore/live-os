#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC, as root, before anything of Live OS is read or written. Live OS lives in /storage,
# the internal drive on the Key 37 G2: there this looks, and changes nothing. Reported 2026-12-21 (MPC
# Live III, 3.11.0.12): /storage is an empty folder on the read-only system there, the writable
# internal partition is /data (ext4) and the MPC app's own drive /nvme (exFAT). On such a unit:
#   1. /data is bound on /storage until the next restart (`mount --bind`, in a unit of its own: this
#      may run inside the MPC app's), so Live OS is in /data/mpc-live-os,
#   2. where the MPC app keeps plugins, launchers and documents on /nvme, /storage gets a link to each
#      that it has nothing for: Live OS then finds the player's plugins, and the MPC app Live OS's.
# usage: storage.sh        exit 0: /storage can be written; 1: it cannot, and nothing was changed
# Tests move the folders with LIVEOS_STORAGE, LIVEOS_DATA and LIVEOS_NVME.
set -u
STORAGE="${LIVEOS_STORAGE:-/storage}"
DATA="${LIVEOS_DATA:-/data}"
NVME="${LIVEOS_NVME:-/nvme}"

# A real write: as root, BusyBox's `test -w` says yes on a read-only drive too.
writable() {
    [ -d "$1" ] && (: > "$1/.liveos-write-test") 2>/dev/null && rm -f "$1/.liveos-write-test"
}

writable "$STORAGE" && exit 0
# Only an empty folder is covered: a drive that is there but read-only (full of errors, say) stays.
if [ ! -d "$STORAGE" ] || [ -n "$(ls -A "$STORAGE" 2>/dev/null)" ]; then
    echo "Live OS cannot write to $STORAGE: is the MPC's internal drive all right?" >&2
    exit 1
fi
if ! writable "$DATA"; then
    echo "Live OS found no internal drive it can write to ($STORAGE and $DATA are read-only)." >&2
    exit 1
fi
systemd-run --quiet --wait --collect mount --bind "$DATA" "$STORAGE" 2>/dev/null || true
# No systemd-run, or this runs where the new mount does not show: here too.
writable "$STORAGE" || mount --bind "$DATA" "$STORAGE" 2>/dev/null || true
if ! writable "$STORAGE"; then
    echo "Live OS could not put the internal drive $DATA on $STORAGE." >&2
    exit 1
fi
echo "Live OS uses the internal drive $DATA (as $STORAGE)"
if writable "$NVME"; then
    mkdir -p "$NVME/VST2 Plugins" "$NVME/Launchers"
    for d in "VST2 Plugins" Launchers "MPC Documents"; do
        [ -d "$NVME/$d" ] || continue
        [ -e "$STORAGE/$d" ] || [ -L "$STORAGE/$d" ] || ln -s "$NVME/$d" "$STORAGE/$d"
    done
fi
exit 0
