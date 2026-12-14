// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! One file per MPC model. To add one: copy `key37_g2.rs`, fill in what the unit shows, add it to
//! `ALL` below. docs/DEVICES.md walks through it.

use super::profile::{Audio, Profile, Screen, Status, SurfaceMap};

pub mod key37_g2;
pub mod live3;
pub mod one_g2;
pub mod xl;

/// Every known model, the one tried first first.
pub static ALL: [&Profile; 4] = [&key37_g2::PROFILE, &live3::PROFILE, &one_g2::PROFILE, &xl::PROFILE];

/// A Gen 2 MPC no profile names: plays on as the Key 37 would, without keys (MIDI keyboards
/// play the sounds), and says it is untested.
pub static OTHER: Profile = OTHER_CONST;

const OTHER_SURFACE: SurfaceMap = SurfaceMap { keybed_channel: None, ..key37_g2::SURFACE };

/// As `OTHER`, for an MPC with keys that no profile names: its keybed is guessed to be the Key 37's.
pub static OTHER_WITH_KEYS: Profile = Profile { id: "other-keys", keys: Some(37), surface: &key37_g2::SURFACE, ..OTHER_CONST };

const OTHER_CONST: Profile = Profile {
    id: "other",
    name: "MPC",
    matches: &["MPC"],
    status: Status::Untested,
    keys: None,
    ram_mb: 4096,
    surface: &OTHER_SURFACE,
    cpus: &key37_g2::RK3588S,
    audio: Audio { out_channels: 2, main_out: 0, in_channels: 2 },
    screen: Screen { width: 800, height: 1280, touch: "" },
    todo: &["everything: this model has no profile yet (docs/DEVICES.md)"],
};
