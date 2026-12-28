# Adding an MPC model

Status: 2026-12-14. The profile layer is built and tested in the cloud and on the Mac. Only the
MPC Key 37 G2 profile is Seen on a unit; the One G2, Live III and XL profiles are written from
product pages and guesses and say so.

Live OS keeps everything that differs between MPC models in one place: a device profile, one file
per model in `crates/common/src/device/models/`. The engine, the brain and the screen never ask
which model they run on. They ask the profile. If you own a Gen 2 MPC other than the Key 37 G2,
this page is how you make Live OS fit it without touching the core.

## What a profile holds

`crates/common/src/device/profile.rs` defines it. In short:

| Field | What it is | Used by |
|---|---|---|
| `id`, `name`, `matches` | a short id, the name shown, the text in `/proc/device-tree/model` that means this model | picking the profile, logs, reports |
| `status` | `Seen("YYYY-MM-DD")` once it ran on a unit, else `Untested` | the "untested" note in Settings and on Perform; whether a missing surface stops Live OS |
| `keys` | keys on the keybed, or `None` | a unit without keys lets USB keyboards and the pads play the sounds |
| `ram_mb` | memory | reports; Live OS budgets by what is free, not by this |
| `surface` | the control map (`SurfaceMap`, below) | decoding buttons, pads, knobs, wheel, keybed; lights; start-up and heartbeat |
| `cpus` | which core runs the engine, MIDI, the plugin hosts (`CpuPlan`) | real-time setup |
| `audio` | codec channels, which pair is MAIN OUT, line in channels | the main mix's outputs |
| `screen` | panel size, default touch orientation | touch input |
| `todo` | what is still unknown | contributors; an untested profile must list something |

The `SurfaceMap` says, for each control in `common::device::Button`, which note it sends, and on
which channels the buttons, pads and keybed are; the Q-Link CCs and touch notes; the wheel's CC;
the SysEx the surface needs at start-up and as a heartbeat; how a pad's colour is written.

## Steps

1. Capture what your unit sends. With Developer Mode and SSH, Live OS installed and started:
   `journalctl -u mpc-live | grep unmapped` lists the controls it did not understand. For a full
   capture use safe mode's engine with `--midi-log` as in docs/OTHER-MODELS.md, press every
   control once in reading order, and keep the log. Also note `cat /proc/device-tree/model`,
   `cat /proc/asound/cards` and the screen's size from `cat /sys/class/drm/*/modes`.
2. Copy the closest profile (`key37_g2.rs` for a unit with keys, `one_g2.rs` without) or edit
   your model's file if it exists. Fill in what the capture shows. Mark each fact the way the
   rest of the code does: `Seen` with the date when you saw it on your unit, `Reported` when it
   comes from a manual or forum, `Ours` for a guess or a choice.
3. If your model is new, add it to `ALL` in `models/mod.rs`. Order matters only when one model's
   `matches` text is part of another's; a test checks that no profile hides another.
4. A button the Key 37 G2 does not have gets a new variant in
   `crates/common/src/device/controls.rs` and a card in `crates/ui/help/buttons.md` (a test asks
   for one). What it does is the brain's business (`crates/live/src/brain/`); leave it unmapped
   in the brain if you are not sure, it is then ignored.
5. Run `cargo test -p common -p engine`. `every_profile_is_sound` checks your profile: unique
   notes, channels in range, keys and keybed channel together, a sane CPU plan, whole SysEx
   messages. Then try it on the unit; `LIVEOS_DEVICE=<id>` forces a profile when the device tree
   text is not matched yet.
6. When it plays on your unit, set `status: Status::Seen("<date>")`, empty the `todo` list for
   what you checked, and send a pull request with the capture's summary.

## What the profile does not cover yet

These need code, not only data. Each is a good first contribution for the owner of such a unit.

- A surface that is not USB MIDI. Reported 2026-12-10: the Live III and XL have a new surface
  board ("RP Board"); the Live III's is USB MIDI (Reported 2026-12-21), the XL's is not known. If it shows no "MPC …" card in `/proc/asound/cards`, Live OS plays on
  without it; reading it needs its own reader beside `engine::midi`, feeding the same
  `engine::controls::Event`s.
- More than 4 Q-Links (XL: 16, with OLEDs) or 16 pads. The brain and the screen use 4 and 16
  today (`MAX_QLINKS`, `MAX_PADS` in `profile.rs`; the profile test refuses more).
- The touch strip, the 16 step buttons and << >> of the Live III (their notes are in `live3.rs`),
  and the XL's Q-Link OLEDs.
- Outputs beyond MAIN OUT: the mix plays on one pair (`audio.main_out`); sends or a cue on other
  pairs are not routed.
- The MAIN VOLUME message (`engine::midi`, Seen as `F0 47 7F 01 5B …` on the Key 37) and the
  surface's port layout (Public on port 0, Private on port 1) are not in the profile yet.
- The sample rate (44.1 kHz) is fixed.
- A panel other than 1280x800 landscape (the XL's 10.1"): the screen is laid out at 1280x800.

## Rules for the core

So the core stays the same for every model:

- No model names or model checks outside `crates/common/src/device/`. Ask `Profile::here()`.
- No raw note or CC numbers of the surface outside the profiles. Code names controls by
  `Button`, lights by `Led::Button { button, .. }`, pads by their number.
- A profile is data. If a model needs behaviour, add a field to the profile with the Key 37 G2's
  value as the default behaviour, and a test that the Key 37 G2 still behaves the same.
