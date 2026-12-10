# Installing Live OS (testers)

Status: 2026-12-10. Draft for the first tester package. Nothing has been sent to testers yet.

Live OS replaces the MPC app while it runs, on Akai's own system. It installs only into
`/storage/mpc-live-os` and runs from memory: a reboot always brings back the stock MPC app.

## What you need

- An MPC Key 37 G2 on its stock OS. Other models are untested: the controls, screen and audio routing
  were only seen on the Key 37 G2.
- A computer on the same network, with `ssh` and `scp`.
- The package `live-os-<version>-aarch64.tar.gz`.
- Headphones or speakers at a low volume for the first start.

## 1. Turn on Developer mode

1. Save any open project. Live OS stops the MPC app.
2. Menu > Preferences > Enhancements: turn on Developer mode.
3. Hold SHIFT + MENU and choose Developer. This also turns on SSH. SSH gives root access to the MPC:
   only do this on a network you trust.
4. Note the MPC's name or IP address (Menu > Preferences > Wi-Fi).

## 2. Copy and install

    scp live-os-<version>-aarch64.tar.gz root@<mpc>.local:/storage/
    ssh root@<mpc>.local
    cd /storage && tar xzf live-os-<version>-aarch64.tar.gz
    sh /storage/live-os-<version>-aarch64/install.sh

`install.sh` checks that it runs on an MPC, then copies everything into `/storage/mpc-live-os/` and
puts Basic Keys, the instrument that comes with Live OS, in `/storage/VST2 Plugins/` (`--no-plugin`
leaves that folder alone). It writes nowhere else and starts nothing.

## 3. Start

    sh /storage/mpc-live-os/live/live-start.sh --net 15

The screen goes dark for a few seconds, then Live OS appears. With `--net 15` the stock app comes back
by itself after 15 minutes: a safety net for your first tries. Leave it out once you trust it.

Your instruments are the plugins in `/storage/VST2 Plugins`, as for the stock app.

## Going back to the stock app

- Hold SHIFT + MENU for 2 seconds, or
- reboot the MPC, or
- run `sh /storage/mpc-live-os/live/live-stop.sh`.

Safe mode: hold SHIFT + STOP for 2 seconds. Basic Keys on the keybed, nothing else. If Live OS
crashes several times in a row, the stock app comes back by itself.

## Reporting a problem

On the first start Live OS asks whether it may send crash reports. If you say yes, a crash is
reported once the MPC is on Wi-Fi: what crashed and where, the Live OS version, the model and OS
version, and a random id. Nothing of your songs, sounds, setlists, samples or network. Settings ›
Feedback changes the answer, and has a box to type feedback and send it straight to us (add your
email in the text if you'd like an answer). Details: `docs/reporting.md`.

For a problem that needs more than that:

    /storage/mpc-live-os/live/bin/livectl --report

writes `/storage/mpc-live-os/report-<time>.tar.gz` with versions, `live.conf`, the recent log and the
last exits. It holds no setlists, sounds, presets or keys, but the log can name songs and plugins: look
inside before you send it.

## Uninstall

    sh /storage/mpc-live-os/live/uninstall.sh          # keeps your sounds and presets
    sh /storage/mpc-live-os/live/uninstall.sh --all    # removes everything

Then turn Developer mode off if you no longer need SSH.

## Licence and source

Live OS is free software under the GNU General Public License, version 3 or later (`LICENSE` in the package).
`THIRD-PARTY.md` and `THIRD-PARTY-LICENSES.txt` list the work it builds on. `SOURCE.md` says where the
matching source code is.

