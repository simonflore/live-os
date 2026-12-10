// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The footswitch: a tap moves on, a hold goes back.
//!
//! Ours (after Gig Performer's positional part changes and Camelot users' wish to step with a
//! pedal): one switch does both. A press shorter than the hold time is Next when it is let go; a
//! press held that long is Prev at once, and its release does nothing. A switch is a message
//! (status and first data byte): a controller (64 or more = down) or a note (note-on = down). The
//! keybed's FS jack (CC 69 by default, `--footswitch-cc`) and a footswitch on DIN
//! (`--next-din`, spec: the footswitch stays on the keyboard) each get one. Neither reaches the sounds.
//! Seen: not yet tried with real pedals.

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Next,
    Prev,
}

pub struct Footswitch {
    status: u8,
    d1: u8,
    hold_frames: u64,
    down_at: Option<u64>,
    held: bool,
}

impl Footswitch {
    /// A controller on channel 1 of the keybed's port.
    pub fn new(cc: u8, hold_frames: u64) -> Footswitch {
        Footswitch::message(0xB0, cc, hold_frames)
    }

    /// Any message: `status` with channel (0xB0 = CC on channel 1, 0x90 = note on channel 1).
    pub fn message(status: u8, d1: u8, hold_frames: u64) -> Footswitch {
        Footswitch { status, d1, hold_frames, down_at: None, held: false }
    }

    /// Whether this message is the footswitch (so it goes nowhere else). For a note, its note-off.
    pub fn is_mine(&self, m: [u8; 3]) -> bool {
        let same = m[0] == self.status || (self.status & 0xF0 == 0x90 && m[0] == (0x80 | (self.status & 0x0F)));
        same && m[1] == self.d1
    }

    /// A footswitch message at `frame`: Next on a short press's release.
    pub fn on_msg(&mut self, m: [u8; 3], frame: u64) -> Option<Action> {
        let down = match m[0] & 0xF0 {
            0x90 => m[2] > 0,
            0x80 => false,
            _ => m[2] >= 64,
        };
        match (down, self.down_at) {
            (true, None) => {
                self.down_at = Some(frame);
                self.held = false;
                None
            }
            (false, Some(_)) => {
                self.down_at = None;
                (!std::mem::take(&mut self.held)).then_some(Action::Next)
            }
            _ => None, // repeats of the same state
        }
    }

    /// Every period: Prev once when a press has lasted the hold time.
    pub fn poll(&mut self, frame: u64) -> Option<Action> {
        match self.down_at {
            Some(t) if !self.held && frame.saturating_sub(t) >= self.hold_frames => {
                self.held = true;
                Some(Action::Prev)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CC: u8 = 69;

    #[test]
    fn a_tap_is_next_on_release() {
        let mut f = Footswitch::new(CC, 100);
        assert!(f.is_mine([0xB0, CC, 127]));
        assert!(!f.is_mine([0xB0, 64, 127]));
        assert_eq!(f.on_msg([0xB0, CC, 127], 0), None);
        assert_eq!(f.poll(50), None);
        assert_eq!(f.on_msg([0xB0, CC, 0], 60), Some(Action::Next));
    }

    #[test]
    fn a_hold_is_prev_once_and_its_release_is_nothing() {
        let mut f = Footswitch::new(CC, 100);
        f.on_msg([0xB0, CC, 127], 0);
        assert_eq!(f.poll(99), None);
        assert_eq!(f.poll(100), Some(Action::Prev));
        assert_eq!(f.poll(300), None);
        assert_eq!(f.on_msg([0xB0, CC, 0], 400), None);
        // and the next tap is a tap again
        f.on_msg([0xB0, CC, 127], 500);
        assert_eq!(f.on_msg([0xB0, CC, 0], 510), Some(Action::Next));
    }

    #[test]
    fn a_note_switch_on_another_channel() {
        let mut f = Footswitch::message(0x91, 60, 100);
        assert!(f.is_mine([0x91, 60, 100]) && f.is_mine([0x81, 60, 0]));
        assert!(!f.is_mine([0x90, 60, 100]));
        f.on_msg([0x91, 60, 100], 0);
        assert_eq!(f.on_msg([0x81, 60, 0], 10), Some(Action::Next));
    }

    #[test]
    fn repeated_values_while_down_change_nothing() {
        let mut f = Footswitch::new(CC, 100);
        f.on_msg([0xB0, CC, 127], 0);
        assert_eq!(f.on_msg([0xB0, CC, 100], 10), None);
        assert_eq!(f.on_msg([0xB0, CC, 0], 20), Some(Action::Next));
        assert_eq!(f.on_msg([0xB0, CC, 0], 30), None, "a second up is no second tap");
    }
}
