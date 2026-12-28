# Live OS Launcher

Status: 2026-12-12. Seen 12 Dec on a Key 37 G2 (3.10.1): INSTALL of 0.2.1 from the published feed
and START worked, the plugin driven from a test host on the MPC (not yet tapped in the MPC app).
AUTOSTART's start hook Seen at power-on the same day (copied by hand); the Launcher's own copy of it tested in the cloud only.

A plugin for the stock MPC app that installs, starts, updates and removes Live OS from the MPC's own
screen. A tester needs no computer, no Developer mode and no SSH: only **Preferences > Enhancements
(Beta) > Enable Enhancements** and **External Plugin Support** turned on. It makes no sound.

- Ours: the Launcher is the "probe, then build the plugin" pick of 12 Dec 2026. Minimal on purpose: five buttons, two lines of text, nothing else.
- Reported (Open MPC, docs/NOTES.md, 2026-10-01): a plugin's `systemd-run` unit lives outside the
  MPC app's cgroup and survives `systemctl stop acvs`; Open MPC's Plugin Manager restarts the MPC app
  that way. Start relies on it, as the Live OS tile does.

## Getting it onto the MPC

- **Plugin Manager** (Open MPC): once listed in the catalog, Discover > Live OS Launcher > INSTALL.
- **USB stick or SD card**: unzip `Live-OS-Launcher-<version>-mpc-sdk.zip` into a folder named
  `VST2 Plugins` at the root of the stick, so it holds `Live OS - VST - Live OS Launcher/`. Reported (Akai SDK
  docs): the MPC lists plugins from that folder on every drive. Not yet Seen on our unit.

Then add it as a plugin instrument on any track: **External Plugins > Live OS > Live OS Launcher**.

## The buttons

| Button | What it does |
|---|---|
| INSTALL | Reads the latest published release's signed feed (`update.json`, the over-the-air update feed, docs/updates.md), downloads the package, checks its size, sha256 and SHA256SUMS, unpacks it into `/storage/mpc-live-os/update/staged` and installs it. Over an existing Live OS it uses the package's `live-update.sh install`, which keeps the previous version and puts it back if the install stops. Over a developer's build (no release VERSION) it asks for a second tap. It never installs an older release than the one installed. After installing it runs `live/stock-check.sh` and says so if this MPC OS is not one Live OS starts on. |
| UPDATE | The same, only when the feed names a newer release than the installed one. Never over a developer's build. |
| START | Asks for a second tap (the MPC app closes: unsaved work is lost), then runs `live/live-start.sh` in its own systemd unit `live-launcher-start`. If Live OS does not start (an MPC OS it was not tested on, say), the MPC app stays and the screen shows the script's last line. |
| REMOVE | Asks for a second tap, then runs the installed `live/uninstall.sh`: Live OS goes, sounds, setlists and samples stay. |
| AUTOSTART | A toggle, lit while Start at power-on is on: the same flag as the Live OS tile's (`live/autostart`). Turning it on copies the start hook `liveos_boot.so` (plugins/launcher/boot) to `/data/mpc-addins/liveos` and, only if missing, installs Open MPC's Addin Restore (vendored unchanged, MIT) into `/storage/MPC Documents/Devices`. At power-on Addin Restore loads the add-ins and restarts the MPC app once; the hook then runs `live-start.sh` in its own unit, once per boot (`/run/mpc-live/boot-checked`, shared with the tile). Seen 12 Dec on a Key 37 G2: Live OS healthy about 41 s after power-on, exactly one start with the tile and the hook both present; with the flag off the MPC stays in the MPC app. To skip Live OS once, hold SHIFT for 1 s in the first 15 s after it starts: lived exits to the stock app (crates/live/src/combos.rs; not yet tried on the unit). Off removes only the flag. REMOVE also removes the hook, and Addin Restore if the Launcher installed it and no other add-in is left. |

Ours: a second tap counts within 8 s. Reported (Open MPC Plugin Manager notes): one tap on a Gen2 screen can arrive as two presses up to 140 ms
apart, so presses of the same button within 300 ms count once.

On a unit whose `/storage` is no drive (a Live III, Reported 2026-12-21) the Live OS folder is
`/data/mpc-live-os`; install.sh and live-start.sh put `/data` on `/storage` (tools/boot/storage.sh).

Without AUTOSTART, nothing is written outside `/storage/mpc-live-os` (and `/storage/VST2 Plugins/Live OS - VST - Basic
Keys`, which the package's install.sh adds) and `/run/live-launcher` (Start's log). No network
traffic until INSTALL or UPDATE is pressed; nothing is counted.

## How it is built

- `src/launcher.rs`: the buttons (tested with `cargo test -p launcher`, no MPC needed).
- `src/lib.rs`: the VST2 plugin. Parameters 0 and 1 are the two text lines (their value text is the
  message; writes are ignored), 2 to 5 the buttons. A press is only recorded on the host's thread;
  the plugin's own thread acts on it, reports the button back to 0 (`audioMasterAutomate`) and asks
  for a redraw (`audioMasterUpdateDisplay`) at most every 250 ms. The project state is a fixed chunk,
  so loading a project presses nothing.
- `skin/Plugin Skins/`: the screen (Akai's scripted UI), written by `skin/make_skin.py`.
- `tools/release/launcher.sh VERSION`: cross-builds the plugin and makes the plugin folder and its
  zip in `dist/`. The release feed's address is built in from `LIVEOS_UPDATE_FEED`, as for Live OS
  itself; a build without it says "no release address" on INSTALL.
