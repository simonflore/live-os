# Live OS on other Gen 2 MPCs

Status: 2026-12-28. Minimal support built and tested on the Mac and in the cloud (unit and brain
tests). We have no unit other than the Key 37 G2. Reported 2026-12-21: an owner ran 0.4.0 with their own
patches on a Live III and measured it (the public repository's issue 5); those facts are in its profile
now, not yet tried there as built here. Gen 1
(32-bit) is out of scope.

## What "minimal" means

Ours (2026-12-13): Live OS installs, starts
and plays on an MPC One G2, Live III or XL, without claiming that their controls work. Their
control maps come from the people who own them.

| Part | Key 37 G2 | Other Gen 2 models |
|---|---|---|
| Install, Launcher, updates | Seen | Ours: same build, nothing in them checks the model. Reported 2026-12-21, Live III: `/storage` is an empty folder on the read-only system, so Live OS goes to `/data/mpc-live-os` and `tools/boot/storage.sh` puts `/data` on `/storage` until the next restart |
| Stock check | Seen (3.10.1 md5 in `tools/boot/stock-firmware`) | Ours: passes only if `/usr/bin/MPC` is the same file. Seen 10 Dec: the 3.10.1 image on our unit carries the model codes of every Gen 2 unit, so one shared image is likely. Reported 2026-12-21: the Live III's 3.11.0.12 is the same file as the Key 37's. If it differs, Live OS does not start and says so |
| Control surface | card id `M37`, Seen | found by name: the first USB-Audio card called "MPC …" (`common::device`). Reported 2026-12-21: the Live III's is card 0, "MPC LIVE III", the codec's card too. The XL's is not known |
| Surface missing | lived stops, superd starts it again | lived plays on without it (touch, USB and DIN keyboards) |
| Device profile | `models/key37_g2.rs`, Seen | `models/one_g2.rs`, `live3.rs`, `xl.rs` in `crates/common/src/device/`: Reported facts, guesses marked, a `todo` list each (docs/DEVICES.md). An MPC no profile names gets `OTHER` |
| Buttons, pads, Q-Links | Seen map (`docs/HARDWARE.md`) | Live III: its own map, lamps and pad colours (Reported 2026-12-21). One G2 and XL: the Key 37 map is used as a guess; a button may do the wrong thing |
| Unknown controls | ignored | logged: up to 500 `lived: … unmapped control [..]` lines in the journal per run |
| Keys | its keybed | none on One, Live and XL: a USB keyboard plugged in gets KEYS (plays the sounds) and CTRL by default, until the player sets its roles |
| Audio out | `hw:0,0`, 2 channels, Seen | if the codec does not take 2 channels, its nearest count; the mix plays on outputs 1-2 |
| Line in | 2 channels, Seen | the codec's own count (26 on a Live III, Reported 2026-12-21), the first two heard; `--line-channels L,R` (from 1) in `live.conf` picks others |
| Screen | portrait 800x1280, turned 270° | turned only when the panel is portrait; a landscape panel is drawn upright. The screen is laid out for 1280x800 |
| Touch | as on the Key 37 | as the panel sits; else set `swap`, `flipx`, `flipy` or `landscape` (comma separated) in `/storage/mpc-live-os/live/touch` (or `MPC_UI_TOUCH`) |
| Notice | none | Settings shows "<model>: untested …"; it is also the first message on the Perform line |
| Reports | model in every report | the same: feedback and crash reports carry `/proc/device-tree/model` |

Pads that play the step's sounds as notes (an MPC OS keygroup-style mode), which a unit without
keys wants, are a separate piece of work.

## Helping with a control map

The map goes into your model's device profile; docs/DEVICES.md walks through it.

If you own a One G2, Live III or XL:

1. Open an issue on the public Live OS repository with the "My MPC is not a Key 37 G2" form
   (the landing page's Try it section links to it), or send feedback
   from Settings › System › FEEDBACK. The model goes with the feedback by itself.
2. With Developer Mode and SSH: `journalctl -u mpc-live | grep unmapped` lists what your controls
   send that Live OS does not understand. Press each control once, in reading order, and send that.
3. For a full capture, stop Live OS and run safe mode's engine with a log:
   `/run/mpc-live/bin/engined "/storage/mpc-live-os/live/plugins/Basic Keys" --live --alsa-out hw:0,0 --keys 0 --midi-in hw:SURFACE,0,0 --midi-in hw:SURFACE,0,1 --surface-out hw:SURFACE,0,0 --midi-log /storage/surface.log`,
   then work through every control. This is how the Key 37's map was made (`docs/HARDWARE.md`).

## Open

- Whether the start-up SysEx (`engine::surface::STARTUP`, `F0 47 7F 01 …`) addresses the Key 37
  alone. Reported (10 Dec, firmware file names): the One G2 and Force G2 surfaces answer to other
  DFU bytes (00, 04), so their surface may stay silent until it is sent with theirs.
- The panel size of each model; a panel larger than 1280x800 shows the screen in a corner.
- Each model's profile filled in from a unit (docs/DEVICES.md says how).
