// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MPC One G2. Untested: nobody has run Live OS on one yet. Owners, see docs/DEVICES.md.
//!
//! Reported (product pages, 2026-12-14): 4 GB RAM, 8-core Gen 2 processor, 7" touch screen,
//! 16 RGB pads with pressure, 4 touch-sensitive Q-Links, 2 line inputs, 2 line outputs plus
//! headphones, MIDI in and out on DIN, 4 CV/Gate jacks, no keys.
//! Seen 2026-12-10 (the 3.10.1 image on a Key 37 G2): hardware code ACVA3, USB gadget 09e8:2000,
//! and a surface firmware of the same STM32 kind as the Key 37's (DFU byte 00, the Key 37's is
//! 01). So its surface is most likely USB MIDI as on the Key 37, maybe with other numbers.

use crate::device::profile::{Audio, Profile, Screen, Status, SurfaceMap};

use super::key37_g2;

pub static PROFILE: Profile = Profile {
    id: "one-g2",
    name: "MPC One G2",
    // Ours: guesses at the device tree's wording; the first owner's report settles it.
    matches: &["MPC One G2", "MPC One Gen 2", "MPC One 2"],
    status: Status::Untested,
    keys: None,
    ram_mb: 4096,
    // Ours: the Key 37's map as a guess (`todo`).
    surface: &SURFACE,
    cpus: &key37_g2::RK3588S,
    audio: Audio { out_channels: 2, main_out: 0, in_channels: 2 },
    // Ours: a 7" panel like the Key 37's; size and touch not seen.
    screen: Screen { width: 800, height: 1280, touch: "" },
    todo: &[
        "device tree model text (cat /proc/device-tree/model)",
        "surface card name in /proc/asound/cards",
        "whether the start-up SysEx (F0 47 7F 01 ..., device byte 01 on the Key 37) needs another device byte",
        "button notes: the One G2 has buttons the Key 37 lacks and none of its keybed ones",
        "pad notes and channel, Q-Link CCs and touch notes, wheel CC",
        "pad colour SysEx and indices",
        "panel size and touch orientation",
        "codec channels (2 expected)",
    ],
};

/// The Key 37's surface without its keybed: the pads, Q-Links, wheel and buttons as a guess.
const SURFACE: SurfaceMap = SurfaceMap {
    keybed_channel: None,
    ..key37_g2::SURFACE
};
