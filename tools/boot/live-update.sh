#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC, as root, in its own transient unit (mpc-live-update), so it outlives the Live OS it
# stops. Installs a staged update and puts the previous version back when the new one doesn't start
# (docs/updates.md):
#   1. stops Live OS (superd tells lived to save and stop) and the --net safety timer,
#   2. keeps the installed version in update/previous (binaries, scripts, VERSION, Basic Keys),
#   3. runs the new package's own install.sh (it keeps live.conf, report.dsn and all player data),
#   4. starts Live OS and waits for superd's healthy mark (/run/mpc-live/healthy: normal mode and
#      the screen up for 20 s), then watches 90 s more: the mark must stay (a crash removes it),
#   5. no mark within the wait, or Live OS stopped: stops it, puts update/previous back and starts
#      that; if even that isn't healthy, starts the stock MPC app.
# What happened goes to update/last (result=ok|failed|rolled-back|stock), for Settings to show.
# mpc-ui runs a copy in /run, because install.sh replaces this file on /storage while it runs.
# usage: live-update.sh apply STAGED_DIR      the update itself
#        live-update.sh install STAGED_DIR    (the Launcher plugin, in the stock app, Live OS not
#                                             running) steps 2 and 3 only, with the previous version
#                                             put back when install.sh stops; starts nothing
#        live-update.sh recover               (live-start.sh) an update cut short, by a power cut
#                                             say: puts update/previous back; starts nothing
# Tests move it with LIVEOS_ROOT, LIVEOS_RUN, LIVEOS_SYSTEMCTL, LIVEOS_UPDATE_WAIT and
# LIVEOS_UPDATE_SETTLE (seconds).
set -u
ROOT="${LIVEOS_ROOT:-/storage/mpc-live-os}"
RUN="${LIVEOS_RUN:-/run/mpc-live}"
SYSTEMCTL="${LIVEOS_SYSTEMCTL:-systemctl}"
WAIT="${LIVEOS_UPDATE_WAIT:-150}"
SETTLE="${LIVEOS_UPDATE_SETTLE:-90}"
LIVE="$ROOT/live"
U="$ROOT/update"
PREV="$U/previous"
# What a version is, besides bin/: these files of live/ and the plugins Live OS ships (Basic Keys, Live FX).
FILES="storage.sh live-start.sh live-stop.sh live-update.sh live.conf.example uninstall.sh VERSION"
from=none
to=none

log() { echo "live-update: $*"; }

result() {
    mkdir -p "$U"
    printf 'result=%s\nfrom=%s\nto=%s\nat=%s\nwhy=%s\n' "$1" "$from" "$to" "$(date +%s)" "$2" > "$U/.last.new" \
        && mv "$U/.last.new" "$U/last"
    log "$1: $2"
}

stop_live() {
    "$SYSTEMCTL" stop mpc-live 2>/dev/null || true
}

start_live() {
    rm -f "$RUN/healthy"
    LIVEOS_UPDATING=1 sh "$LIVE/live-start.sh"
}

# 0 once superd marks the start healthy and the mark then stays for SETTLE seconds; 1 when Live
# OS stopped, WAIT seconds passed without a mark, or the mark went away (superd removes it at every
# restart of the engine, so a version that crashes now and then is caught too).
wait_healthy() {
    i=0
    while [ ! -f "$RUN/healthy" ]; do
        "$SYSTEMCTL" is-active -q mpc-live || return 1
        [ "$i" -lt "$WAIT" ] || return 1
        sleep 1
        i=$((i + 1))
    done
    i=0
    while [ "$i" -lt "$SETTLE" ]; do
        sleep 1
        [ -f "$RUN/healthy" ] || return 1
        "$SYSTEMCTL" is-active -q mpc-live || return 1
        i=$((i + 1))
    done
    return 0
}

# Copies a version's files from $1 into $2 (each binary under a temporary name first, then all
# renamed, as install.sh does: a full disk stops it before anything is replaced).
copy_version() {
    src="$1"
    dst="$2"
    mkdir -p "$dst/bin" || return 1
    for b in "$src"/bin/*; do
        [ -f "$b" ] || continue
        n="$(basename "$b")"
        cp "$b" "$dst/bin/.$n.new" || return 1
        chmod 0755 "$dst/bin/.$n.new" || return 1
    done
    for b in "$src"/bin/*; do
        [ -f "$b" ] || continue
        n="$(basename "$b")"
        mv "$dst/bin/.$n.new" "$dst/bin/$n" || return 1
    done
    for f in $FILES; do
        [ -f "$src/$f" ] || continue
        cp "$src/$f" "$dst/.$f.new" || return 1
        mv "$dst/.$f.new" "$dst/$f" || return 1
    done
    for p in "Basic Keys" "Live FX"; do
        [ -d "$src/plugins/$p" ] || continue
        mkdir -p "$dst/plugins" || return 1
        rm -rf "$dst/plugins/.$p.new"
        cp -R "$src/plugins/$p" "$dst/plugins/.$p.new" || return 1
        rm -rf "$dst/plugins/$p"
        mv "$dst/plugins/.$p.new" "$dst/plugins/$p" || return 1
    done
}

keep_previous() {
    rm -rf "$PREV.new"
    copy_version "$LIVE" "$PREV.new" || { rm -rf "$PREV.new"; return 1; }
    rm -rf "$PREV"
    mv "$PREV.new" "$PREV"
}

# The stock app's copies of the plugins Live OS ships (install.sh puts them there unless --no-plugin).
VST2="$(dirname "$ROOT")/VST2 Plugins"

put_back() {
    [ -f "$PREV/VERSION" ] && [ -d "$PREV/bin" ] || return 1
    copy_version "$PREV" "$LIVE" || return 1
    # Binaries only the new version brought go too.
    for b in "$LIVE"/bin/*; do
        [ -f "$b" ] || continue
        [ -f "$PREV/bin/$(basename "$b")" ] || rm -f "$b"
    done
    for p in "Basic Keys" "Live FX"; do
        VST="$VST2/Live OS - VST - $p"
        if [ -d "$VST" ] && [ -d "$PREV/plugins/$p" ]; then
            rm -rf "$VST.new"
            cp -R "$PREV/plugins/$p" "$VST.new" && rm -rf "$VST" && mv "$VST.new" "$VST" \
                || log "could not put back $VST"
        fi
    done
    return 0
}

# The new version did not start ($1 says how): the previous one goes back.
roll_back() {
    stop_live
    if put_back; then
        rm -f "$U/installing"
        if start_live && wait_healthy; then
            result rolled-back "$to $1; back on $from"
            exit 1
        fi
        stop_live
        result stock "$to $1, and $from did not start again either: the stock MPC app is back"
    else
        rm -f "$U/installing"
        result stock "$to $1, and $from could not be put back: the stock MPC app is back"
    fi
    "$SYSTEMCTL" start acvs
    exit 1
}

apply() {
    staged="$1"
    from="$(cat "$LIVE/VERSION" 2>/dev/null || echo none)"
    if [ ! -f "$staged/install.sh" ] || [ ! -f "$staged/VERSION" ]; then
        result failed "no update is staged in $staged"
        exit 1
    fi
    to="$(cat "$staged/VERSION")"
    log "updating $from to $to"
    "$SYSTEMCTL" stop mpc-live-net.timer 2>/dev/null || true
    stop_live
    if ! keep_previous; then
        if start_live && wait_healthy; then
            result failed "could not keep $from (is the storage full?); nothing changed"
        else
            stop_live
            result stock "could not keep $from (is the storage full?), and $from did not start again: the stock MPC app is back"
            "$SYSTEMCTL" start acvs
        fi
        exit 1
    fi
    echo "$from $to" > "$U/installing"
    if ! (cd "$staged" && sh ./install.sh); then
        # Not offered again by itself: the next check skips $to (update/last), Check now can retry.
        rm -f "$U/ready.json"
        rm -rf "$staged"
        if put_back; then
            rm -f "$U/installing"
            if start_live && wait_healthy; then
                result failed "the installer of $to stopped; $from is still installed"
            else
                stop_live
                result stock "the installer of $to stopped, and $from did not start again: the stock MPC app is back"
                "$SYSTEMCTL" start acvs
            fi
            exit 1
        fi
        roll_back "did not install"
    fi
    if start_live && wait_healthy; then
        rm -f "$U/installing" "$U/ready.json"
        rm -rf "$staged"
        result ok "$to started and is healthy"
        exit 0
    fi
    rm -f "$U/ready.json"
    rm -rf "$staged"
    roll_back "did not start within $WAIT s"
}

# From the stock MPC app (plugins/launcher): Live OS is not running, and nothing is started or
# stopped here. The installed version is kept first, so a power cut is undone by the next
# live-start.sh (recover) and a failed install.sh by putting it back now.
install() {
    staged="$1"
    from="$(cat "$LIVE/VERSION" 2>/dev/null || echo none)"
    if [ ! -f "$staged/install.sh" ] || [ ! -f "$staged/VERSION" ]; then
        result failed "no package in $staged"
        exit 1
    fi
    to="$(cat "$staged/VERSION")"
    log "installing $to over $from"
    if ! keep_previous; then
        result failed "could not keep $from (is the storage full?); nothing changed"
        exit 1
    fi
    echo "$from $to" > "$U/installing"
    if (cd "$staged" && sh ./install.sh); then
        rm -f "$U/installing"
        result ok "$to installed"
        exit 0
    fi
    if put_back; then
        rm -f "$U/installing"
        result failed "the installer of $to stopped; $from is still installed"
    else
        result failed "the installer of $to stopped and $from could not be put back"
    fi
    exit 1
}

recover() {
    [ -f "$U/installing" ] || exit 0
    read -r from to < "$U/installing" || true
    if put_back; then
        rm -f "$U/installing"
        result rolled-back "the update to $to was cut short; back on $from"
    else
        rm -f "$U/installing"
        result failed "the update to $to was cut short and $from could not be put back"
    fi
}

# In the stock app on a Live III after a restart: the internal drive is not on /storage yet.
[ -d "$ROOT" ] || [ ! -f "$(dirname "$0")/storage.sh" ] || sh "$(dirname "$0")/storage.sh" || exit 1
case "${1:-}" in
    apply) apply "${2:?usage: live-update.sh apply STAGED_DIR}" ;;
    install) install "${2:?usage: live-update.sh install STAGED_DIR}" ;;
    recover) recover ;;
    *) echo "usage: live-update.sh apply STAGED_DIR | install STAGED_DIR | recover" >&2; exit 2 ;;
esac
