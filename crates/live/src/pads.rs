// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The pad router (`docs/samples.md`): what a pad hit means right now. It runs in the render
//! loop, so a sample pad sounds without a trip through the brain.
//!
//! Roles: Steps (pads pick the song's steps, or sounds on the Sound page: the brain decides),
//! Samples (pads play the kit, PAD BANK A-D pages through 64; SHIFT held hands them to the brain
//! as steps, 2026-12-08), Chop (pad hits go to the brain with the preview's position, to
//! drop a slice there or hear one). Arps and the sequencer come as more roles.

use engine::sampler::Kit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadRole {
    #[default]
    Steps,
    Samples,
    Chop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadAction {
    /// Play kit pad `pad` (0..64) at `velocity` (0 = released).
    Play { pad: usize, velocity: u8 },
    /// Hand to the brain as before (1..=16).
    Forward { pad: u8, velocity: u8 },
    /// Hand to the brain as a chop tap (1..=16).
    Tap { pad: u8, velocity: u8 },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PadRouter {
    pub role: PadRole,
    /// 0..4: A to D.
    pub bank: u8,
    pub shift: bool,
}

impl PadRouter {
    /// A pad event, PAD 1..=16.
    pub fn pad(&self, pad: u8, velocity: u8) -> PadAction {
        match self.role {
            PadRole::Samples if !self.shift => Self::play(self.bank, pad, velocity),
            PadRole::Chop => PadAction::Tap { pad, velocity },
            _ => PadAction::Forward { pad, velocity },
        }
    }

    fn play(bank: u8, pad: u8, velocity: u8) -> PadAction {
        PadAction::Play { pad: bank as usize * 16 + pad.clamp(1, 16) as usize - 1, velocity }
    }

    /// PAD BANK A-D (0..4) pressed: true when the router took it (Samples role).
    pub fn bank_button(&mut self, bank: u8) -> bool {
        if self.role == PadRole::Samples && bank < 4 {
            self.bank = bank;
            return true;
        }
        false
    }

}

impl PadRole {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> PadRole {
        match c {
            1 => PadRole::Samples,
            2 => PadRole::Chop,
            _ => PadRole::Steps,
        }
    }
}

/// A kit on its way to the render loop: the `Box` as an address, so it can ride in `ToRender`.
pub fn kit_to_addr(k: Box<Kit>) -> usize {
    Box::into_raw(k) as usize
}

/// Take back a kit sent with `kit_to_addr`.
///
/// # Safety
/// `addr` must come from `kit_to_addr` and be taken back exactly once.
pub unsafe fn kit_from_addr(addr: usize) -> Box<Kit> {
    Box::from_raw(addr as *mut Kit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_play_by_bank_and_shift_gives_steps() {
        let mut r = PadRouter { role: PadRole::Samples, ..Default::default() };
        assert_eq!(r.pad(1, 100), PadAction::Play { pad: 0, velocity: 100 });
        assert!(r.bank_button(2));
        assert_eq!(r.pad(16, 0), PadAction::Play { pad: 47, velocity: 0 });
        r.shift = true;
        assert_eq!(r.pad(3, 90), PadAction::Forward { pad: 3, velocity: 90 });
    }

    #[test]
    fn steps_and_chop_go_to_the_brain() {
        let mut r = PadRouter::default();
        assert_eq!(r.pad(5, 80), PadAction::Forward { pad: 5, velocity: 80 });
        assert!(!r.bank_button(1), "banks stay the brain's outside Samples");
        r.role = PadRole::Chop;
        assert_eq!(r.pad(5, 80), PadAction::Tap { pad: 5, velocity: 80 });
    }

    #[test]
    fn a_kit_survives_the_trip() {
        let mut k = Kit::default();
        k.gain = 0.5;
        let back = unsafe { kit_from_addr(kit_to_addr(Box::new(k))) };
        assert_eq!(back.gain, 0.5);
    }
}
