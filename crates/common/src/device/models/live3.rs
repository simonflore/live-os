// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MPC Live III. Untested: nobody has run Live OS on one yet. Owners, see docs/DEVICES.md.
//!
//! Reported (product pages, 2026-12-14): 8 GB RAM, 8-core Gen 2 processor, 7" multi-touch
//! screen, 16 RGB pads with 3D sensing, 4 encoders, a touch strip, 2 XLR/TRS combo inputs plus
//! phono, 6 line outputs, 2 MIDI in and 2 MIDI out, 8 CV/Gate outputs, battery, built-in
//! speakers, no keys.
//! Seen 2026-12-10 (the 3.10.1 image on a Key 37 G2): hardware code ACVG, and a new kind of
//! surface board ("RP Board", .rbin firmware, CapTIvate touch) unlike the Key 37's STM32. So
//! its surface may not be a USB MIDI device at all; then this map does not apply and the
//! surface needs its own reader (docs/DEVICES.md, "A surface that is not USB MIDI").

use crate::device::profile::{Audio, Profile, Screen, Status, SurfaceMap};

use super::key37_g2;

pub static PROFILE: Profile = Profile {
    id: "live3",
    name: "MPC Live III",
    // Ours: guesses at the device tree's wording.
    matches: &["MPC Live III", "MPC Live 3"],
    status: Status::Untested,
    keys: None,
    ram_mb: 8192,
    surface: &SURFACE,
    cpus: &key37_g2::RK3588S,
    // Ours: 6 outputs Reported; the codec's channel count is not seen. The engine opens what
    // the codec offers and plays the main mix on `main_out` and the next.
    audio: Audio { out_channels: 6, main_out: 0, in_channels: 2 },
    screen: Screen { width: 800, height: 1280, touch: "" },
    todo: &[
        "device tree model text (cat /proc/device-tree/model)",
        "whether the surface is USB MIDI at all (/proc/asound/cards, lsusb)",
        "start-up SysEx and heartbeat the MPC app sends it",
        "button notes, pad notes, encoder CCs, touch strip, wheel",
        "pad colour messages",
        "panel size and touch orientation",
        "codec channels and which pair is MAIN OUT",
        "line input channels, phono switch",
    ],
};

/// The Key 37's surface without its keybed, as a guess.
const SURFACE: SurfaceMap = SurfaceMap { keybed_channel: None, ..key37_g2::SURFACE };
