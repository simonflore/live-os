#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC, as root. Starts the live system:
#   0. checks the stock MPC app is a version Live OS was tested on (stock-check.sh); if not, stops
#      here and the MPC app keeps running,
#   1. copies the binaries from /storage/mpc-live-os/live/bin to tmpfs (/run/mpc-live/bin),
#   2. runs each program in live/pre-start.d (a one-time file rewrite, say), then
#      checks live.conf with `superd --check` (nothing stops if the config is wrong),
#   3. with --net MIN, arms a timer that runs live-stop.sh after MIN minutes (dev safety net),
#   4. stops the stock MPC app (acvs) and runs superd as the transient unit mpc-live.
# Nothing persistent changes: /run and the unit are gone after a reboot, which is always stock.
# usage: live-start.sh [--net MIN]       logs: journalctl -u mpc-live -f
set -eu
LIVE=/storage/mpc-live-os/live
RUN=/run/mpc-live
net=""
while [ $# -gt 0 ]; do
    case "$1" in
        --net) net="${2:?--net needs minutes}"; shift 2 ;;
        *) echo "usage: live-start.sh [--net MIN]" >&2; exit 2 ;;
    esac
done
# On a unit whose /storage is empty after a restart (a Live III), this script was started from
# /data/mpc-live-os/live: the internal drive goes on /storage first (storage.sh). Never where Live OS
# is in /storage already: nothing new may keep a Key 37 from starting.
[ -d "$LIVE/bin" ] || sh "$(dirname "$0")/storage.sh"
if systemctl is-active -q mpc-live; then
    echo "mpc-live is already running"
    exit 0
fi
# Only on an MPC OS we tested (Open MPC's Alt OS rule): before anything runs or stops.
sh "$LIVE/stock-check.sh" "$LIVE/stock-firmware"
# An update cut short (the power went while it installed): the version before it goes back first
# (live-update.sh, docs/updates.md). Not while an update itself starts the new version.
if [ -z "${LIVEOS_UPDATING:-}" ] && [ -f /storage/mpc-live-os/update/installing ] && [ -f "$LIVE/live-update.sh" ]; then
    sh "$LIVE/live-update.sh" recover || true
fi
mkdir -p "$RUN/bin"
for b in engined lived vsthost superd mpc-ui livectl; do
    cp "$LIVE/bin/$b" "$RUN/bin/.$b.new"
    chmod 0755 "$RUN/bin/.$b.new"
    mv "$RUN/bin/.$b.new" "$RUN/bin/$b"
done
# Programs that must run while nothing of Live OS does, before the config is read: each gets the
# Live OS folder. One that fails stops the start, so nothing runs on files it left half done.
for p in "$LIVE"/pre-start.d/*; do
    [ -x "$p" ] || continue
    echo "pre-start: $p"
    "$p" /storage/mpc-live-os
done
"$RUN/bin/superd" "$LIVE/live.conf" --check
if [ -n "$net" ]; then
    systemctl stop mpc-live-net.timer 2>/dev/null || true
    systemd-run --quiet --unit=mpc-live-net --collect --on-active="${net}m" /bin/sh "$LIVE/live-stop.sh"
    echo "safety net: stock app back in $net min"
fi
systemctl stop acvs
# Open MPC's Plugin Manager (plugin or app) serves its web page on port 8790 from a unit of its own,
# which outlives the MPC app; Live OS's store and sample drop use the same port. The MPC app starts it
# again when it comes back. Ours (16 Dec 2026), from Open MPC's notes; not seen on a unit.
systemctl stop openmpc-pm-daemon 2>/dev/null || true
# The stock app's plugin picture cache: raw images it writes to tmpfs (RAM) as it starts and keeps
# open in nothing once stopped. Seen 14 Dec 2026: 208 files, 504 MB of the 4 GB, all written in
# 14 s while the stock app booted. Gone, Live OS has that memory; the stock app makes them again
# when it starts (Ours: a guess from their names and timing, not checked yet).
strips="${MPC_FILMSTRIPS:-/var/volatile/tmp/filmstrips}"
if [ -d "$strips" ]; then
    kb=$(du -sk "$strips" 2>/dev/null | cut -f1)
    rm -f "$strips"/temp_*.img
    echo "stock app picture cache cleared: ${kb:-0} kB"
fi
# OOMPolicy=continue: when the kernel stops a plugin host for memory, systemd must not stop all
# of Live OS with it (seen 9 Dec: one host killed, the whole unit stopped, the screen went dark).
# Delegate=memory: the engine gives each plugin host its own memory cap (cgroup v2, engine::cgroup).
# Only memory: the cpu controller could get in the way of the real-time priorities.
# TimeoutStopSec: longer than superd's grace (30 s), which is longer than lived's save on a stop.
# When the unit cannot be started, the MPC app comes back: without it the screen stays dark until a
# restart.
if ! systemd-run --quiet --unit=mpc-live --collect -p KillMode=mixed -p TimeoutStopSec=35 -p OOMPolicy=continue -p Delegate=memory \
    "$RUN/bin/superd" "$LIVE/live.conf"; then
    echo "live-start.sh: mpc-live did not start; starting the MPC app again" >&2
    systemctl stop mpc-live-net.timer 2>/dev/null || true
    systemctl start acvs
    exit 1
fi
echo "mpc-live started; logs: journalctl -u mpc-live -f"
