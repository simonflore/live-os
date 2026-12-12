// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Samples on pads, the brain's side (`docs/samples.md`): which pads the step plays, the kit sent
//! to the render loop, the pad router's role, the sample screens' ops, and the pad lights.

use super::*;
use crate::desk::Effect;
use crate::pads::{kit_from_addr, kit_to_addr, PadRole};
use rig::samples::{PadAssign, SampleOp};

/// The screens that edit a sample: the pads play its slices there.
pub(super) fn editing_screen(screen: &str) -> bool {
    matches!(screen, "chop" | "clean" | "send")
}

/// Frames a Q-Link detent moves a slice edge (10 ms), and the wheel's or SHIFT's (1 ms).
const NUDGE: i64 = 441;
const FINE: i64 = 44;

impl Brain {
    /// Chop or Clean is on the screen: the Q-Links, the wheel, PLAY and STOP work the sample.
    pub(super) fn sample_hands(&self) -> bool {
        matches!(self.screen.as_str(), "chop" | "clean") && self.desk.slices_len() > 0
    }

    /// Q1..Q4 on Chop: start, end, the mode's setting, zoom; on Clean: gain, fade in, fade out,
    /// zoom (docs/samples.md).
    pub(super) fn sample_knob(&mut self, knob: u8, ticks: i32, o: &mut dyn Out) {
        let step = if self.shift { FINE } else { NUDGE };
        let op = match (self.screen.as_str(), knob) {
            ("chop", 1) => SampleOp::Nudge { end: false, frames: ticks as i64 * step },
            ("chop", 2) => SampleOp::Nudge { end: true, frames: ticks as i64 * step },
            ("chop", 3) => SampleOp::Setting { delta: ticks },
            ("clean", 1) => SampleOp::Tool { tool: "gain".into(), delta: ticks },
            ("clean", 2) => SampleOp::Tool { tool: "fade_in".into(), delta: ticks },
            ("clean", 3) => SampleOp::Tool { tool: "fade_out".into(), delta: ticks },
            (_, 4) => SampleOp::Zoom { delta: ticks.signum() },
            _ => return,
        };
        self.samples_op(op, o);
    }

    /// The wheel nudges the selected slice's start by 1 ms (SHIFT: its end).
    pub(super) fn sample_wheel(&mut self, ticks: i32, o: &mut dyn Out) {
        self.samples_op(SampleOp::Nudge { end: self.shift, frames: ticks as i64 * FINE }, o);
    }

    /// The pads the step playing now has: the song's, with the step's own over them.
    pub(super) fn song_pads(&self) -> Vec<PadAssign> {
        let Some(song) = self.song() else { return Vec::new() };
        let Some(l) = self.loaded.get(&song.song_id) else { return Vec::new() };
        let step: &[PadAssign] = self.source().and_then(|src| l.sounds.steps.get(&src)).map_or(&[], |s| &s.pads);
        rig::samples::effective(&l.sounds.pads, step)
    }

    fn wanted_role(&self, pads: &[PadAssign]) -> PadRole {
        if self.seq.held {
            // The parts pads, while TRACK MUTE is held: every pad comes to the brain.
            PadRole::Steps
        } else if editing_screen(&self.screen) && self.desk.editing().is_some() {
            PadRole::Chop
        } else if !pads.is_empty() && self.screen != "sound" {
            PadRole::Samples
        } else {
            PadRole::Steps
        }
    }

    /// Send the pads' role and kit when they changed (`force`: the kit's buffers changed).
    pub(super) fn refresh_pads(&mut self, force: bool, o: &mut dyn Out) {
        let pads = self.song_pads();
        let role = self.wanted_role(&pads);
        if !self.pad_role_sent || role != self.pad_role {
            self.pad_role = role;
            self.pad_role_sent = true;
            o.render(ToRender::Pads(role.code()));
        }
        let want = (pads, role == PadRole::Chop);
        if force || self.kit_sent.as_ref() != Some(&want) {
            let kit = if want.1 { self.desk.chop_kit() } else { self.desk.kit(&want.0) };
            o.render(ToRender::Kit(kit_to_addr(kit)));
            self.kit_sent = Some(want);
        }
        self.pad_lights(o);
    }

    pub(super) fn samples_op(&mut self, op: SampleOp, o: &mut dyn Out) {
        let fx = self.desk.op(op);
        self.take_effect(fx, o);
    }

    pub(super) fn take_effect(&mut self, fx: Effect, o: &mut dyn Out) {
        if let Some((pads, whole_song)) = fx.send {
            self.store_pads(pads, whole_song);
        }
        self.refresh_pads(fx.kit, o);
        if let Some((pad, velocity)) = fx.hit {
            o.render(ToRender::PadHit { pad: pad as u8, velocity });
        }
        self.changed = true;
    }

    fn store_pads(&mut self, pads: Vec<PadAssign>, whole_song: bool) {
        if whole_song {
            let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
            let Some(l) = self.loaded.get_mut(&g) else { return };
            for p in pads {
                rig::samples::put(&mut l.sounds.pads, p);
            }
        } else if let Some(st) = self.own_step_mut() {
            for p in pads {
                rig::samples::put(&mut st.pads, p);
            }
        }
        self.mark = super::Mark::Nothing;
        self.edited();
    }

    /// The render loop is done with a kit: free it here.
    pub(super) fn retire_kit(&mut self, addr: usize) {
        // SAFETY: the render loop hands back each kit it got from `refresh_pads` once.
        drop(unsafe { kit_from_addr(addr) });
    }

    /// Pads lit for samples: assigned pads of bank A in their slice colours (dim), the rest dark.
    /// Returns false when the pads are not showing samples.
    pub(super) fn sample_pad_lights(&self, o: &mut dyn Out) -> bool {
        let lit: Vec<u8> = match self.pad_role {
            PadRole::Steps => return false,
            PadRole::Samples => self.kit_sent.as_ref().map(|(p, _)| p.iter().map(|a| a.pad).filter(|&p| p < 16).collect()).unwrap_or_default(),
            PadRole::Chop => {
                let n = self.desk.slices_len().min(16);
                (0..n as u8).collect()
            }
        };
        for i in 0..16u8 {
            let c = rig::proto::LAYER_RGB[i as usize % rig::proto::LAYER_RGB.len()];
            let rgb = if lit.contains(&i) { [c[0] / 3, c[1] / 3, c[2] / 3] } else { [0, 0, 0] };
            o.led(Led::Pad { index: i, rgb });
        }
        true
    }
}
