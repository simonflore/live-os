#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC. Checks that the stock MPC app is one Live OS was tested on: the md5 of
# /usr/bin/MPC must be in the list (default: stock-firmware beside this script). live-start.sh
# runs it before it stops anything, so on an MPC OS we never tried, Live OS does not start and the
# MPC app keeps running. Open MPC's Alt OS rules ask for this check (catalog/alt_os.json,
# stock_firmware).
# List format, one per line: <md5 of /usr/bin/MPC> <MPC OS version> <model ...>; # starts a comment.
# usage: stock-check.sh [LIST]       exit 0: known, 1: unknown or unreadable
# LIVEOS_STOCK_BIN overrides /usr/bin/MPC (tests).
set -eu
LIST="${1:-$(cd "$(dirname "$0")" && pwd)/stock-firmware}"
BIN="${LIVEOS_STOCK_BIN:-/usr/bin/MPC}"
if [ ! -f "$BIN" ]; then
    echo "stock check: no MPC app at $BIN, so this is not an MPC we know. Live OS does not start." >&2
    exit 1
fi
sum="$(md5sum "$BIN" | cut -d' ' -f1)"
known="$( { grep -v '^[[:space:]]*#' "$LIST" 2>/dev/null || true; } | awk -v s="$sum" '$1 == s { $1 = ""; sub(/^ /, ""); print; exit }')"
if [ -n "$known" ]; then
    echo "stock MPC app: $known"
    exit 0
fi
echo "stock check: this MPC's software (MPC app md5 $sum) is not a version Live OS was tested on." >&2
echo "Live OS does not start, so nothing changes: the MPC app keeps running. Tested on:" >&2
{ grep -v '^[[:space:]]*#' "$LIST" 2>/dev/null || true; } | awk 'NF > 1 { $1 = ""; sub(/^ /, ""); print "  " $0 }' >&2
echo "Look for a newer Live OS, or report it (docs/INSTALL.md)." >&2
exit 1
