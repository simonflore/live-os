# Over-the-air updates

Status: 2026-12-11. The release signing key exists (public half in crates/update/src/key.rs, private key in
live-os's secret LIVEOS_UPDATE_KEY and with the owner). In releases since 0.2.0. Seen 2026-12-11 22:15 UTC:
Seen 2026-12-11: a unit updated from 0.1.1 to 0.2.0 (a pre-release) this way, and it all worked.

Ours (the owner, 11 Dec 2026): testers install Live OS once by hand (docs/INSTALL.md); after that new versions
come in over Wi-Fi and install from Settings. Nothing installs while you play: only when you press Update and
confirm.

## What the player sees

Settings has an **UPDATES** key, lit when a new version is downloaded. Its page shows the installed version,
what the unit found (up to date, downloading, ready), the release notes, how the last update went,
**Automatic: on/off** and **Check now**. **Update to x.y.z** asks first: the sound stops for about a minute,
and it names songs that aren't saved (with a Save button). Then the screen goes dark and Live OS comes back on
the new version, or on the old one if the new one doesn't start.

A unit only updates itself when it runs a release package (live/VERSION is `MAJOR.MINOR.PATCH`) built with a
release key and an update address. A developer's unit (deploy.sh, no VERSION) shows "Development install:
updates are off", so it is never replaced by a public release.

## How it works

1. **Look.** mpc-ui's update thread (nice 19) reads `update.json` and `update.json.sig` from the feed: the
   latest *published* release of the repository the build came from (`LIVEOS_UPDATE_FEED`, set by the release
   workflow, like the source address). The release GitHub marks Latest must
   be a Live OS version: `.github/workflows/latest.yml` there (docs/release/latest.yml) gives the mark back
   when another release, such as `plugins`, takes it. Drafts and pre-releases are never "latest", so publishing a release on
   GitHub is what sends it out. First look 3 minutes after the start, then every 6 hours; after a failure, 30
   minutes. Plain GETs: apart from the count (Counting units) the unit sends nothing about itself.
2. **Verify the feed.** `update.json.sig` is an ed25519 signature over a fixed prefix and the feed's bytes.
   The public key is built in (`crates/update/src/key.rs`); the private key is the CI secret
   `LIVEOS_UPDATE_KEY`. The feed names the version, the package's URL, sha256 and size, and the release
   notes, all covered by the signature. A feed for the same or an older version is ignored, so nobody can
   push an old version as new.
3. **Download.** The package goes to `update/download/`, checked against the signed size and sha256 as it
   arrives. Anything else is thrown away.
4. **Stage.** It is unpacked into `update/staged.new/`: one top folder, plain files and folders only (no
   links, no `..`), every file matching the package's SHA256SUMS and nothing unlisted, VERSION equal to the
   feed's version, install.sh and the binaries present. Only then is it renamed to `update/staged/` and
   `update/ready.json` written. The UPDATES key lights.
5. **Install** (Update, confirmed). mpc-ui copies `live/live-update.sh` to `/run/mpc-live/` and runs it with
   `systemd-run --unit=mpc-live-update`, so it outlives the Live OS it stops. The script:
   - stops the `--net` timer and Live OS (`systemctl stop mpc-live`: superd tells lived to save and stop, as
     every stop does; saving by hand, unsaved edits are lost, which is why the confirm sheet names them),
   - keeps the installed version in `update/previous/` (bin/, the live scripts, VERSION, Basic Keys, Live FX),
   - writes `update/installing`, runs the new package's own `install.sh` (it never touches live.conf, keeps
     report.dsn unless the package carries one, and leaves sounds, setlists, presets, samples, settings and
     the outbox alone),
   - starts Live OS with live-start.sh and waits up to 150 s for `/run/mpc-live/healthy`.
6. **Healthy or back.** superd writes `/run/mpc-live/healthy` once normal mode has run 20 s without exiting
   and the screen 10 s, and removes it at every restart of the engine, so a version that runs a while and then
   crashes (slower than the crash-loop window) loses it. Safe mode never counts. With the mark kept 90 s, the update is done (`update/last`:
   `result=ok`) and the staged package is removed. Without it, or when Live OS stopped, the script stops Live
   OS, copies `update/previous/` back and starts that (`result=rolled-back`); the failed version is not
   downloaded again automatically, only with Check now. If the previous version doesn't come up healthy
   either, the stock MPC app is started (`result=stock`). An installer that fails puts the previous files back
   and starts them (`result=failed`); that version is removed and, like a rolled-back one, only fetched again
   with Check now. If Live OS still runs 90 s after Update was pressed (the script stopped before it stopped
   Live OS), the screen closes the sheet and shows what `update/last` says.
7. **Power cut mid-update.** A reboot is the stock app, as always. The next live-start.sh sees
   `update/installing` and runs `live-update.sh recover`, which puts `update/previous/` back first.

Every version must keep writing the healthy mark and keep `live-update.sh` and `install.sh` working the same
way: the installed (old) version runs the update, the new package's install.sh does the copying.

## Files on the unit

| Path (under /storage/mpc-live-os) | What |
|---|---|
| `update/download/` | the package while it downloads |
| `update/staged/`, `update/ready.json` | the verified, unpacked package and its feed |
| `update/previous/` | the version before the last update |
| `update/installing` | an update is between "files copied" and "healthy" |
| `update/last` | what the last update came to (result, from, to, at, why) |
| `update/auto` | `off` when automatic checks are off |
| `live/update-feed` | optional: another feed base URL (tests); still needs the built-in key |
| `/run/mpc-live/healthy` | superd's mark (tmpfs) |

uninstall.sh removes `update/` with `live/`.

## Releasing an update

As in docs/RELEASING.md, plus:

- Release notes: `docs/release/notes/VERSION.md`. export.sh makes it the tag's message; CI puts it in the
  feed and on the release page.
- CI makes `update.json` with `livesign feed`, signs it with `livesign sign` and checks it against the
  built-in key with `livesign check` (the release stops when the secret isn't that key's), then attaches both
  to the draft release.
- Publishing the draft sends it to every unit with automatic checks on, within six hours.

## Setting up the key (once)

On the Mac, in this repository:

    cargo run -q -p update --bin livesign -- keygen ~/.config/mpc-live-os/update.key

It writes the private key (mode 0600) and prints the public key. Then:

1. Put the printed public key in `crates/update/src/key.rs` (`RELEASE_KEY`) and commit it.
2. Add the private key as the secret `LIVEOS_UPDATE_KEY` of the public release repository
   (`gh secret set LIVEOS_UPDATE_KEY < ~/.config/mpc-live-os/update.key`, in that repository's folder).
3. Keep a backup of the key file somewhere safe. A lost key means every unit has to be updated by hand once
   (to a version with a new public key); a leaked key means the same, quickly.

## Counting units

Ours (the owner, 11 Dec 2026): to know how many units run Live OS, each update check (automatic or Check
now) also sends `GET <LIVEOS_PING_URL>?v=<version>&u=<id>`: the installed version and a random 32-hex id
made on first use (`update/ping-id`, not the crash reports' id). Nothing else; nothing while automatic checks
are off, not even on Check now; a counter that is down is ignored after 5 s. The URL is the release
repository's variable `LIVEOS_PING_URL`, built in like the feed; a build without it counts nothing.

The counter is `tools/ping-server` (Python, standard library, SQLite; a Dockerfile for Coolify). It keeps per
day the hashed ids (HMAC with `PING_SECRET`) and their version, deletes rows after 400 days, writes no
request log and stores no address. `GET /stats?token=PING_TOKEN` gives units today, in 7 and 30 days, and
per day per version. Tests: `python3 -m unittest tools/ping-server/test_server.py`.

## The installer app (first install)

`installer/` is Live OS Installer, for Mac and Windows (its own Cargo workspace, eframe window, russh for
SSH). It uses the same feed and key as the units: it finds the latest release, checks the signature and the
package's sha256, copies the package over SSH (Developer mode, user root: no password, an empty one, or one
the player types), runs the package's install.sh and starts or stops Live OS with the same commands as
docs/INSTALL.md. It remembers the MPC's host key on first use. CI builds it on each tag (a universal Mac app
in a zip, a Windows exe) and adds it to the draft release. Unsigned: macOS and Windows ask to confirm on the
first open.

## Testing

Hardware-free (any Linux or Mac): `cargo test -p update` covers the feed, signatures, downloads, unpacking and,
with a fake systemctl, every path of live-update.sh (good update, rollback, failed installer, both versions bad,
recover after a power cut). `cargo test -p supervisor` covers the healthy mark. `cargo test -p ui` covers the
Settings texts and the help page. `cargo test --manifest-path installer/Cargo.toml` covers the installer's
commands; `-- --ignored` with `LIVEOS_TEST_SSH`/`LIVEOS_TEST_SSH_PW` runs its SSH against a real server (done
11 Dec against OpenSSH: password, wrong password, exit codes, 3 MB through stdin).

On a unit (not done yet): install a release build of version N by hand, publish a test feed for N+1
(`live/update-feed` pointing at it, signed with the real key), check that Settings downloads and installs it,
then a deliberately broken N+2 (a lived that exits at once) and check it rolls back to N+1.
