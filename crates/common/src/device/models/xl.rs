// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MPC XL. Untested: nobody has run Live OS on one yet. Owners, see docs/DEVICES.md.
//!
//! Reported (product pages, 2026-12-14): 16 GB RAM, 8-core Gen 2 processor, 256 GB SSD, 10.1"
//! multi-touch screen, 16 pads with 3D sensing, 16 Q-Links each with an OLED, a touch strip,
//! 4 inputs (2 combo with preamps, 2 instrument), 8 line outputs, 16 CV outs, no keys.
//! Seen 2026-12-10 (the 3.10.1 image on a Key 37 G2): hardware code ACVC, and the same new
//! "RP Board" surface (.rbin firmware) as the Live III, which drives the OLEDs. Its surface may
//! not be USB MIDI; see live3.rs.

use crate::device::profile::{Audio, Profile, Screen, Status, SurfaceMap};

use super::key37_g2;

pub static PROFILE: Profile = Profile {
    id: "xl",
    name: "MPC XL",
    // Ours: a guess at the device tree's wording.
    matches: &["MPC XL"],
    status: Status::Untested,
    keys: None,
    ram_mb: 16384,
    surface: &SURFACE,
    cpus: &key37_g2::RK3588S,
    audio: Audio { out_channels: 8, main_out: 0, in_channels: 4 },
    // Ours: a larger panel, size not known; Live OS lays out 1280x800 and shows it in a corner
    // of a bigger panel.
    screen: Screen { width: 1280, height: 800, touch: "" },
    todo: &[
        "device tree model text (cat /proc/device-tree/model)",
        "whether the surface is USB MIDI at all (/proc/asound/cards, lsusb)",
        "start-up SysEx and heartbeat",
        "the 16 Q-Links' CCs and how their OLEDs are written (the profile maps 4: the brain has 4 today, MAX_QLINKS)",
        "button notes, pad notes, touch strip, wheel",
        "panel size (10.1\"), touch orientation, and scaling the 1280x800 layout up",
        "codec channels and which pair is MAIN OUT",
    ],
};

/// The Key 37's surface without its keybed, as a guess; 16 Q-Links once their CCs are known.
const SURFACE: SurfaceMap = SurfaceMap { keybed_channel: None, ..key37_g2::SURFACE };
