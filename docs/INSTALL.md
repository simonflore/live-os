# Installing Live OS

Status: 2026-12-16. On MPC OS 3.11 and later, a Live OS tile in the mode menu (Akai's Launchers; not yet tried on a unit). Before: 2026-12-12. Holding SHIFT while Live OS starts skips it once (not yet tried on the unit). The Live OS Launcher plugin added (install and start Seen on a Key 37 G2; AUTOSTART start hook Seen at power-on). Before: 2026-12-11. Live OS checks the MPC OS version before it starts. Rewritten for testers who have never used a terminal; updates over Wi-Fi and the Live OS Installer app added; no 15-minute timer on start.

Live OS runs on an MPC Key 37 G2 in place of the normal MPC app. It is copied into the MPC's internal
storage and runs from memory. Nothing on the MPC is replaced: restart the MPC and the normal MPC app is
back, exactly as before.

## Without a computer: Live OS Launcher

From the version after 0.2.1 there is a plugin for the MPC app itself that installs and starts Live OS
over the MPC's Wi-Fi. No Developer mode, no SSH, no computer.

1. On the MPC: **Menu > Preferences > Enhancements (Beta)**. Turn on **Enable Enhancements** and
   **External Plugin Support**.
2. Get the plugin onto the MPC, one of two ways:
   - With Open MPC's **Plugin Manager**: find **Live OS Launcher** and install it.
   - With a USB stick or SD card: download `Live-OS-Launcher-<version>-mpc-sdk.zip` from the release
     page and unzip it into a folder named `VST2 Plugins` at the top of the stick. Plug the stick into
     the MPC.
3. On any track, add the plugin instrument **External Plugins > Live OS > Live OS Launcher**.
4. Press **INSTALL** and wait until it says Live OS is installed (Wi-Fi must be on).
5. Save your project, then press **START** twice. The MPC app closes and Live OS starts.

The same screen updates (**UPDATE**) and removes (**REMOVE**) Live OS. Restart the MPC to come back
to the MPC app.

To start Live OS every time the MPC is switched on, press **AUTOSTART** so it lights up. After
power-on the MPC app starts, restarts itself once, and Live OS takes over (about 40 seconds in all).
AUTOSTART adds a small start file in `/data/mpc-addins/liveos` and, if it is not there yet, Open MPC's
Addin Restore; **REMOVE** takes both away again. To skip Live OS once at power-on, hold **SHIFT**
for a second while it starts (in its first 15 seconds): the MPC app comes back. Press **AUTOSTART**
again to stop starting Live OS at power-on.

## The easy way: Live OS Installer

From the version after 0.1.0 there is an app for Mac and Windows that does all of this for you. Download
**Live OS Installer** from the release page (`Live-OS-Installer-<version>-mac.zip` or
`Live-OS-Installer-<version>-windows.exe`), then:

1. On the MPC, turn on Developer mode (step 1 below).
2. Open the app. The first time, a Mac asks whether to open an app from the internet: right-click it,
   choose **Open**, then **Open** again. On Windows, if SmartScreen warns, choose **More info** and **Run
   anyway**. A Mac may also ask to find devices on your local network: allow it.
3. Press **Connect**. If it can't find the MPC, type its IP address (Menu > Preferences > Wi-Fi). If the
   MPC asks for a password, the app shows a field for it.
4. Press **Install Live OS**. The app downloads the latest release, checks its signature and installs it.
5. Save your projects on the MPC, then press **Start Live OS**.

The same app updates, stops (**Back to the MPC app**) and removes Live OS. Once installed, Live OS also
updates itself from Settings (see Updating).

## The terminal way

It takes about 10 minutes. You copy and paste four lines into a window on your computer. Each step says
what you should see.

## Before you start

- **An MPC Key 37 G2** on MPC OS 3.10.1. Other Gen 2 models (One G2, Live III, XL) install and start but
  are untested: buttons may do the wrong thing, and a USB keyboard plays the sounds (`docs/OTHER-MODELS.md`). Live OS
  checks the MPC's software before it starts and does not start on a version it was not tested on.
- **A Mac, or a Windows 10 or 11 PC**, on the same Wi-Fi network as the MPC.
- **The package**, `live-os-<version>-aarch64.tar.gz`, downloaded to your computer's Downloads folder.
  Leave it packed: don't double-click it.
- **Your projects saved.** Live OS closes the MPC app while it runs.
- **Headphones or speakers turned down** for the first start.

In the lines below, replace `<version>` with the version in the file name, for example `0.1.0`.

## 1. Turn on Developer mode on the MPC

1. On the MPC: **Menu > Preferences > Enhancements**. Turn on **Enable Enhancements**, then
   **Developer Panel**.
2. Hold **SHIFT** and press **MENU**, and choose **Developer**. This lets your computer reach the MPC over
   the network (SSH). Only do this on a network you trust, such as your home Wi-Fi.
3. Write down the MPC's **IP address**: **Menu > Preferences > Wi-Fi** (four numbers with dots, like
   `192.168.1.42`). You may need it in step 2.

## 2. Open a terminal on your computer

- **Mac:** press **Cmd + Space**, type `Terminal` and press Return.
- **Windows:** right-click the **Start** button and choose **Terminal** (or **Windows PowerShell**).

A window opens with a blinking cursor. Paste each line below into it (Cmd + V on a Mac, Ctrl + V or a
right-click on Windows) and press Return. Wait for each line to finish before pasting the next.

The lines use the MPC's network name, `mpc-key-37.local`. If one says *Could not resolve hostname*,
use the IP address from step 1 instead, for example `root@192.168.1.42`.

## 3. Copy the package to the MPC

    cd ~/Downloads
    scp live-os-<version>-aarch64.tar.gz root@mpc-key-37.local:/storage/

The first time, it asks *Are you sure you want to continue connecting?* Type `yes` and press Return.
You then see the file copied, with a progress bar up to 100%.

## 4. Install

    ssh root@mpc-key-37.local "cd /storage && tar xzf live-os-<version>-aarch64.tar.gz && sh live-os-<version>-aarch64/install.sh"

It ends with *installed Live OS* and the version. Nothing has changed on the MPC's screen yet:
installing only copies files into the MPC's storage.

## 5. Start Live OS

    ssh root@mpc-key-37.local "sh /storage/mpc-live-os/live/live-start.sh"

The MPC's screen goes dark for a few seconds, then Live OS appears. Basic Keys, the keyboard sound that
comes with Live OS, is among your instruments from the start, and Live FX, its FX rack (reverbs, delays,
chorus, amps, rotary and more), can be used on every sound's FX board and on Send 3 and 4. If anything looks wrong, hold SHIFT + MENU
for 2 seconds or restart the MPC: the normal MPC app comes back (see below).

You can close the terminal window: Live OS keeps running.

## Going back to the normal MPC app

Any of these works, at any time:

- Hold **SHIFT + MENU** for 2 seconds.
- Restart the MPC (with AUTOSTART on, hold **SHIFT** for a second while Live OS starts).

If Live OS crashes several times in a row, the normal MPC app comes back by itself. To play with just one
safe sound (Basic Keys on the keys, nothing else), hold **SHIFT + STOP** for 2 seconds.

## Starting it again later

After a restart the MPC opens its normal app. To start Live OS again, turn on Developer mode
(SHIFT + MENU > Developer) and paste the line from step 5. There is no need to install again.

On MPC OS 3.11 and later there is an easier way: the **Live OS tile** in the MPC's mode menu. The
installer puts it in the `Launchers` folder of the internal drive. To see it, turn on
**Preferences > Enhancements > Enable Enhancements** once (the **Launchers** box is ticked already), open
the mode menu and go to the page after the last page of modes. Pressing **LIVE OS** stops the MPC app,
without saving, and starts Live OS: save your project first. On an MPC OS that Live OS was not tested on,
the MPC app keeps running. What happened is in `Launchers/live-os/last-start.log` on the internal drive.

## Your instruments

After a first install Live OS opens **First setup**: join Wi-Fi if the MPC isn't on it yet, leave out the packs
you don't want, and press **Install**. It gets free pianos, an organ, synths, effects and the samples the
factory presets play, about 1.2 GB in all, and you can play meanwhile. **Not now** skips it;
**Settings > System > FIRST SETUP** opens it again.

Live OS plays the plugins in the MPC's *VST2 Plugins* folder, the same ones the MPC app uses. More are in
**Get plugins** inside Live OS (it needs Wi-Fi).

To browse the whole Open MPC catalog with search, sorting and Update all, use Open MPC's **Plugin Manager
App** (open-mpc.github.io, add-ins) in the normal MPC app: it installs into the same *VST2 Plugins* folder, so
every plugin it installs is in Live OS at its next start. Its web page shares port 8790 with Live OS's, so Live
OS stops the Plugin Manager's background service when it starts; it comes back with the MPC app.

## If something goes wrong

| What you see | What to do |
|---|---|
| *Could not resolve hostname* | Use the MPC's IP address instead of `mpc-key-37.local` (step 1). |
| *Connection refused* or *Operation timed out* | Developer mode is off, or the MPC is on another network. Do step 1 again and check both are on the same Wi-Fi. |
| *No such file or directory* after `scp` | The package is not in Downloads, or the version in the line doesn't match the file name. |
| *WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED* | Happens after an MPC update. Paste `ssh-keygen -R mpc-key-37.local` (or the IP address), then try again. |
| *install.sh: not an arm64 MPC* or *no stock MPC app* | The line ran on your computer, not on the MPC. Copy the whole line, starting with `ssh`. |
| *is not a version Live OS was tested on* | Your MPC runs another MPC OS version (an update, say). Nothing changed and the MPC app keeps running. Look for a newer Live OS, or report it (below). |
| The screen stays dark for more than 30 seconds | Hold SHIFT + MENU for 2 seconds, or restart the MPC, then report it (below). |
| No sound | Check the volume and the headphones. Then try safe mode: SHIFT + STOP for 2 seconds. |

## Reporting a problem

On the first start Live OS asks whether it may send crash reports. If you say yes, a crash is reported
once the MPC is on Wi-Fi: what crashed and where, the Live OS version, the model and OS version, and a
random id. Nothing of your songs, sounds, setlists, samples or network. **Settings › System › Feedback** changes
the answer, and has a box to type feedback and send it straight to us (add your email address in the text
if you'd like an answer). Details: `docs/reporting.md`.

For a problem that needs more than that, paste:

    ssh root@mpc-key-37.local /storage/mpc-live-os/live/bin/livectl --report

It writes `/storage/mpc-live-os/report-<time>.tar.gz` with versions, `live.conf`, the recent log and the
last exits. It holds no setlists, sounds, presets or keys, but the log can name songs and plugins: look
inside before you send it.

## Updating

From the version after 0.1.0 on, Live OS updates itself over Wi-Fi. It looks for a new version in the
background and downloads it; nothing changes until you open **Settings > System > UPDATES** and press **Update**.
The sound stops for about a minute while Live OS restarts on the new version. If the new version doesn't
start, the one you had comes back by itself. Your sounds, presets, setlists and settings stay.
**Automatic: off** on the same page stops the checks; **Check now** looks at once.

By hand (and once, to get from 0.1.0 to a version that updates itself): download the new package and do
steps 3, 4 and 5 again with the new version. Your sounds, presets and setlists stay.

## Uninstalling

    ssh root@mpc-key-37.local "sh /storage/mpc-live-os/live/uninstall.sh"

This keeps your sounds and presets, in case you come back. To remove everything:

    ssh root@mpc-key-37.local "sh /storage/mpc-live-os/live/uninstall.sh --all"

The package you copied stays in the MPC's storage, in `live-os-<version>-aarch64` and the `.tar.gz`
next to it. Delete them in the MPC's own file browser if you like. Then turn Developer mode off
(Menu > Preferences > Enhancements) if you no longer need it.

## Licence and source

Live OS is free software under the GNU General Public License, version 3 or later (`LICENSE` in the
package). `THIRD-PARTY.md` and `THIRD-PARTY-LICENSES.txt` list the work it builds on. `SOURCE.md` says
where the matching source code is.
