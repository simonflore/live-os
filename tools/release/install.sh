#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC, as root, from the unpacked package: copies Live OS into /storage/mpc-live-os.
# It writes nothing outside /storage (on a Live III that is /data and /nvme: live/storage.sh), stops nothing and starts nothing: start it afterwards with
#   sh /storage/mpc-live-os/live/live-start.sh
# usage: sh install.sh [--no-plugin]   (--no-plugin: leave /storage/VST2 Plugins alone)
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT=/storage/mpc-live-os
LIVE=$ROOT/live
add_plugin=1
for a in "$@"; do
    case "$a" in
        --no-plugin) add_plugin=0 ;;
        *) echo "usage: sh install.sh [--no-plugin]" >&2; exit 2 ;;
    esac
done

[ "$(uname -m)" = aarch64 ] || { echo "install.sh: not an arm64 MPC ($(uname -m))" >&2; exit 1; }
systemctl cat acvs >/dev/null 2>&1 || { echo "install.sh: no stock MPC app (acvs) here: not an MPC?" >&2; exit 1; }
sh "$HERE/live/storage.sh" || exit 1
model="$(tr -d '\0' < /proc/device-tree/model 2>/dev/null || echo unknown)"
echo "unit: $model"
case "$model" in
    *"Key 37"*) ;;
    *) echo "Live OS is made and tested on the MPC Key 37 G2. On this model it installs and starts, but"
       echo "it is untested: buttons may do the wrong thing. Please send feedback (Settings > FEEDBACK)."
       echo "See docs/OTHER-MODELS.md." ;;
esac

# A fresh install (no Live OS before it, nothing kept by an uninstall): First setup comes up at the first
# start (crates/ui/src/welcome.rs). Known before anything is copied, written at the end.
fresh=1
for f in "$LIVE/live.conf" "$ROOT/library" "$ROOT/setlist.json"; do
    [ ! -e "$f" ] || fresh=0
done
mkdir -p "$LIVE/bin" "$LIVE/plugins"
# Every binary is copied first, then all are renamed into place: a copy that fails (a full
# /storage) stops the install before any binary is replaced. One command per line: in a list
# `cp && chmod && mv`, `set -e` passes over a cp that fails, and the install went on to say
# "installed" with some binaries new and some old.
for b in "$HERE"/bin/*; do
    n="$(basename "$b")"
    cp "$b" "$LIVE/bin/.$n.new"
    chmod 0755 "$LIVE/bin/.$n.new"
done
for b in "$HERE"/bin/*; do
    n="$(basename "$b")"
    mv "$LIVE/bin/.$n.new" "$LIVE/bin/$n"
done
cp "$HERE"/live/live-start.sh "$HERE"/live/live-stop.sh "$HERE"/live/live-update.sh "$HERE"/live/live.conf.example "$LIVE/"
cp "$HERE"/live/storage.sh "$HERE"/live/stock-check.sh "$HERE"/live/stock-firmware "$LIVE/"
# Where crash reports and feedback go, if the package has it (docs/reporting.md).
[ ! -f "$HERE/live/report.dsn" ] || cp "$HERE/live/report.dsn" "$LIVE/"
install_dir() {
    src="$1"
    dst="$2"
    parent="$(dirname "$dst")"
    base="$(basename "$dst")"
    tmp="$parent/.$base.new"
    old="$parent/.$base.old"
    rm -rf "$tmp" "$old"
    if ! cp -R "$src" "$tmp"; then
        rm -rf "$tmp"
        return 1
    fi
    if [ -e "$dst" ]; then
        mv "$dst" "$old"
    fi
    if ! mv "$tmp" "$dst"; then
        [ ! -e "$old" ] || mv "$old" "$dst"
        rm -rf "$tmp"
        return 1
    fi
    rm -rf "$old"
}
cp "$HERE/uninstall.sh" "$HERE/VERSION" "$LIVE/"
install_dir "$HERE/plugins/Basic Keys" "$LIVE/plugins/Basic Keys"
for p in "Live FX" "Live Synth" "Live Sampler"; do
    [ ! -d "$HERE/plugins/$p" ] || install_dir "$HERE/plugins/$p" "$LIVE/plugins/$p"
done
# The Live OS tile for Akai's Launchers (MPC OS 3.11 and later): the MPC app looks in Launchers in the root
# of the internal drive. It shows once Preferences > Enhancements is on (docs/INSTALL.md).
if [ -d "$HERE/Launchers/live-os" ]; then
    mkdir -p /storage/Launchers
    install_dir "$HERE/Launchers/live-os" /storage/Launchers/live-os
fi
# live.conf: the example the first time; an edited one stays.
[ -f "$LIVE/live.conf" ] || cp "$LIVE/live.conf.example" "$LIVE/live.conf"
# Factory sound and step presets: copied only where a preset of that name is not already in the
# player's library, so edits made on the MPC stay.
for kind in sounds steps; do
    if [ -d "$HERE/library/$kind" ]; then
        mkdir -p "$ROOT/library/$kind"
        for f in "$HERE/library/$kind"/*.json; do
            [ -f "$f" ] || continue
            dst="$ROOT/library/$kind/$(basename "$f")"
            [ -e "$dst" ] || cp "$f" "$dst"
        done
    fi
done
# Basic Keys, Live Synth and Live Sampler as instruments to pick, and Live FX as the FX rack (rig::devices::DEFAULT_RACK), next to
# the plugins installed for the stock app.
if [ "$add_plugin" = 1 ]; then
    mkdir -p "/storage/VST2 Plugins"
    install_dir "$HERE/plugins/Basic Keys" "/storage/VST2 Plugins/Live OS - VST - Basic Keys"
    for p in "Live FX" "Live Synth" "Live Sampler"; do
        [ ! -d "$HERE/plugins/$p" ] || install_dir "$HERE/plugins/$p" "/storage/VST2 Plugins/Live OS - VST - $p"
    done
fi
[ "$fresh" = 0 ] || echo '{"state":"new"}' > "$LIVE/welcome.json"
"$LIVE/bin/superd" "$LIVE/live.conf" --check
# Said now rather than at the first start: on an MPC OS Live OS was not tested on, it will not start.
sh "$LIVE/stock-check.sh" "$LIVE/stock-firmware" || echo "install.sh: installed, but Live OS will not start on this MPC OS (above)." >&2
echo "installed Live OS $(cat "$HERE/VERSION") in $ROOT"
echo "start: sh $LIVE/live-start.sh   (SHIFT + MENU for 2 s, or a restart, brings the stock app back)"
