// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A device's own panel, open in the brain: the reading of the plugin's answers is
//! `rig::s4`'s.

pub use rig::s4::*;
use serde_json::Value;

/// The open native panel.
#[derive(Debug, Clone, Default)]
pub struct S4Panel {
    pub slot: usize,
    pub view: rig::proto::S4View,
    /// The category the player picked, if any; otherwise the current sound's.
    pub cat_pick: Option<usize>,
    /// The `osc` answer, asked once per panel.
    pub osc: Option<Value>,
    /// The tab on screen (its name, "" for the first): the Q-Links follow it.
    pub tab: String,
    /// Q-Link ticks not yet turned into a step, per knob (stepped settings).
    pub ticks: [i32; 4],
    /// A plain plugin that answers no panel questions: the brain answers `params` for it from
    /// its parameter list and the panel file's `fields` (`rig::s4::plain_params`).
    pub plain: bool,
}

/// Q-Link ticks per step of a stepped setting (a choice, a switch, a drawbar). Ours: one detent
/// of fine turning should not jump a whole drawbar step; Shift steps on every tick.
pub const TICKS_PER_STEP: i32 = 4;
