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
//!
//! A controller switch reads 64 and up as down. A normally-closed pedal (the other polarity) on a
//! keyboard that passes its contact on as it is would send 127 at rest, which reads as a press
//! held for good: every rest would be Prev. MIDI says nothing about the state at start, so lived
//! cannot tell the polarity by itself; a setting (Settings, Pedals; Ours, 2026-12-11, before
//! that the flag `--footswitch-reversed`) reads such a pedal the other way round. Whether the keybed's FS jack already does this is not seen yet.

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
    /// A controller below 64 is down (a normally-closed pedal).
    reversed: bool,
}

impl Footswitch {
    /// A controller on channel 1 of the keybed's port.
    pub fn new(cc: u8, hold_frames: u64) -> Footswitch {
        Footswitch::message(0xB0, cc, hold_frames)
    }

    /// Any message: `status` with channel (0xB0 = CC on channel 1, 0x90 = note on channel 1).
    pub fn message(status: u8, d1: u8, hold_frames: u64) -> Footswitch {
        Footswitch { status, d1, hold_frames, down_at: None, held: false, reversed: false }
    }

    /// Reads a controller switch the other way round: below 64 is down. Notes are left as they are.
    pub fn reversed(mut self, on: bool) -> Footswitch {
        self.reversed = on;
        self
    }

    /// The same, for a running footswitch: the setting changed.
    pub fn set_reversed(&mut self, on: bool) {
        self.reversed = on;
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
            _ => (m[2] >= 64) != self.reversed,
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

/// What the engine does with a press or release of a surface button before the brain sees it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ButtonRoute {
    /// Plain `+` down: the next step on the engine's fast path, through the Next lockout. The
    /// brain is not sent the button.
    Next,
    /// SHIFT + `+` down: to the brain as a button (it makes it "next song"), through the same
    /// lockout as the plain `+`.
    ForwardGated,
    /// ERASE down: Panic in the engine at once, whatever the brain does, then to the brain as a
    /// button so it does its own part of a Panic.
    Panic,
    /// Everything else, releases too: to the brain as a button.
    Forward,
}

/// Ours: `+` and ERASE are the two buttons the engine acts on itself (`shift` is SHIFT held).
pub fn button_route(button: engine::controls::Button, down: bool, shift: bool) -> ButtonRoute {
    use engine::controls::Button;
    match button {
        Button::Plus if down && shift => ButtonRoute::ForwardGated,
        Button::Plus if down => ButtonRoute::Next,
        Button::Erase if down => ButtonRoute::Panic,
        _ => ButtonRoute::Forward,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_and_erase_are_routed_by_the_engine() {
        use engine::controls::Button as B;
        // Plain + is the fast Next; with SHIFT held it goes to the brain, which makes it "next
        // song" as SHIFT + minus is "previous song".
        assert_eq!(button_route(B::Plus, true, false), ButtonRoute::Next);
        assert_eq!(button_route(B::Plus, true, true), ButtonRoute::ForwardGated);
        assert_eq!(button_route(B::Plus, false, false), ButtonRoute::Forward);
        assert_eq!(button_route(B::Plus, false, true), ButtonRoute::Forward);
        // ERASE is Panic in the engine, with or without SHIFT, and the brain is told.
        assert_eq!(button_route(B::Erase, true, false), ButtonRoute::Panic);
        assert_eq!(button_route(B::Erase, true, true), ButtonRoute::Panic);
        assert_eq!(button_route(B::Erase, false, false), ButtonRoute::Forward);
        // The rest goes to the brain as it came.
        assert_eq!(button_route(B::Minus, true, true), ButtonRoute::Forward);
        assert_eq!(button_route(B::Stop, true, false), ButtonRoute::Forward);
        assert_eq!(button_route(B::Shift, true, false), ButtonRoute::Forward);
    }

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
