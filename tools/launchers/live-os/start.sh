# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# The Live OS tile in the MPC app's mode menu, for Akai's Launchers (MPC OS 3.11 and later,
# Preferences > Enhancements > Launchers). The MPC app runs this with /bin/sh (BusyBox ash), as
# root, in a systemd unit of its own, with no arguments and AZ0X_SCRIPT_SRCDIR set to this folder.
# It hands the start to live-start.sh in a unit of its own (mpc-live-launch, the same unit the
# Live OS page of the rig add-in uses) and returns: a child of this script would die with it.
# live-start.sh does the rest: the stock check, then it stops the MPC app and starts Live OS.
# What happened goes to last-start.log in this folder (the MPC app shows nothing a launcher prints).
LIVE="${LIVEOS_LIVE:-/storage/mpc-live-os/live}"   # LIVEOS_LIVE: tests only
DIR="${AZ0X_SCRIPT_SRCDIR:-$(cd "$(dirname "$0")" && pwd)}"
LOG="$DIR/last-start.log"
# The tile can sit on a drive mounted read-only: then the log goes to /tmp (Akai's launcher guide).
: > "$LOG" 2>/dev/null || LOG=/tmp/live-os-last-start.log
say() {
    echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*" >> "$LOG" 2>/dev/null
    echo "$*"
}
: > "$LOG" 2>/dev/null
# On a unit whose /storage is empty after a restart (a Live III) Live OS is in /data; its
# live-start.sh then puts that drive on /storage.
DATA_LIVE="${LIVEOS_DATA:-/data}/mpc-live-os/live"
if [ ! -f "$LIVE/live-start.sh" ] && [ -f "$DATA_LIVE/live-start.sh" ]; then
    LIVE="$DATA_LIVE"
fi
if [ ! -f "$LIVE/live-start.sh" ]; then
    say "Live OS is not installed ($LIVE/live-start.sh is missing): install it first (docs/INSTALL.md)"
    exit 1
fi
# A second press while Live OS runs or starts does nothing.
if systemctl is-active -q mpc-live || systemctl is-active -q mpc-live-launch; then
    say "Live OS is already running or starting"
    exit 0
fi
systemctl reset-failed mpc-live-launch 2>/dev/null
# Whatever the MPC app still has to write reaches the drive before live-start.sh stops it.
sync
if systemd-run --quiet --unit=mpc-live-launch --collect /bin/sh "$LIVE/live-start.sh"; then
    say "started live-start.sh (journalctl -u mpc-live-launch); if the MPC app keeps running, the stock check said no"
else
    say "could not start live-start.sh"
    exit 1
fi
