// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Pedals and foot controllers learned from any MIDI input the brain hears: a keyboard on DIN, a
//! Bluetooth controller (an M-VAVE Chocolate Plus) or a USB one. Ours, after the Gig Performer and
//! Camelot research: press = a step, hold = a song.
//!
//! A pedal is a message (status with channel, first data byte). One that sends a release
//! (a controller, 64 and up = down, or a note) gets a tap action on release and a hold action
//! after `HOLD`; a program change has no release, so it fires its tap at once. Any two actions
//! are at least `LOCKOUT` apart, so a bouncing switch moves once.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const HOLD: Duration = Duration::from_millis(700);
pub const LOCKOUT: Duration = Duration::from_millis(300);

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    NextStep,
    PrevStep,
    NextSong,
    PrevSong,
    /// Every rotary speaker of the step between slow and fast: the organ devices' and every
    /// Rotary unit in the racks and the sounds' own chains, as a stage piano's rotary pedal. Ours.
    Rotary,
    /// The step between scene I and II (`StepSounds::scene_ii`), as a stage piano's scene pedal.
    Scene,
}

impl Action {
    pub fn parse(s: &str) -> Option<Action> {
        Some(match s {
            "next_step" => Action::NextStep,
            "prev_step" => Action::PrevStep,
            "next_song" => Action::NextSong,
            "prev_song" => Action::PrevSong,
            "rotary" => Action::Rotary,
            "scene" => Action::Scene,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::NextStep => "next_step",
            Action::PrevStep => "prev_step",
            Action::NextSong => "next_song",
            Action::PrevSong => "prev_song",
            Action::Rotary => "rotary",
            Action::Scene => "scene",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::NextStep => "Next step",
            Action::PrevStep => "Previous step",
            Action::NextSong => "Next song",
            Action::PrevSong => "Previous song",
            Action::Rotary => "Rotary speed",
            Action::Scene => "Scene I/II",
        }
    }

    /// What holding the same pedal does: a step pedal held moves a song that way.
    fn held(self) -> Action {
        match self {
            Action::NextStep | Action::NextSong => Action::NextSong,
            Action::PrevStep | Action::PrevSong => Action::PrevSong,
            Action::Rotary => Action::Rotary,
            Action::Scene => Action::Scene,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    /// Status (with channel) and first data byte; a note's binding also takes its note-off.
    pub msg: [u8; 2],
    pub tap: Action,
    #[serde(default)]
    pub hold: Option<Action>,
}

impl Binding {
    fn matches(&self, m: [u8; 3]) -> bool {
        let note_off = self.msg[0] & 0xF0 == 0x90 && m[0] == 0x80 | (self.msg[0] & 0x0F);
        (m[0] == self.msg[0] || note_off) && m[1] == self.msg[1]
    }
}

/// None: not a pedal-like message (a release, clock, pitch bend…).
fn press(m: [u8; 3]) -> Option<bool> {
    match m[0] & 0xF0 {
        0x90 => Some(m[2] > 0),
        0x80 => Some(false),
        0xB0 => Some(m[2] >= 64),
        0xC0 => Some(true),
        _ => None,
    }
}

#[derive(Default)]
pub struct Pedals {
    pub bindings: Vec<Binding>,
    /// Waiting for a pedal to press for this action.
    pub learning: Option<Action>,
    down: Option<(usize, Instant, bool)>,
    last: Option<Instant>,
}

/// What a message did.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// Not a pedal: the message is for someone else.
    No,
    /// A pedal message that does nothing now (a press waiting for its release).
    Taken,
    Learned(Binding),
    Do(Action),
}

impl Pedals {
    pub fn new(bindings: Vec<Binding>) -> Pedals {
        Pedals { bindings, ..Default::default() }
    }

    pub fn is_pedal(&self, m: [u8; 3]) -> bool {
        self.bindings.iter().any(|b| b.matches(m))
    }

    pub fn on_msg(&mut self, m: [u8; 3], now: Instant) -> Heard {
        let Some(down) = press(m) else { return Heard::No };
        if let Some(action) = self.learning {
            if !down {
                return Heard::No;
            }
            self.learning = None;
            let msg = if m[0] & 0xF0 == 0x80 { [0x90 | (m[0] & 0x0F), m[1]] } else { [m[0], m[1]] };
            let hold = (m[0] & 0xF0 != 0xC0).then(|| action.held()).filter(|&h| h != action);
            let b = Binding { msg, tap: action, hold };
            self.bindings.retain(|x| x.msg != msg);
            self.bindings.push(b.clone());
            self.down = None;
            return Heard::Learned(b);
        }
        let Some(i) = self.bindings.iter().position(|b| b.matches(m)) else { return Heard::No };
        if m[0] & 0xF0 == 0xC0 {
            return self.fire(self.bindings[i].tap, now);
        }
        match (down, self.down) {
            (true, Some((j, _, _))) if j == i => Heard::Taken, // a repeat
            (true, _) => {
                self.down = Some((i, now, false));
                Heard::Taken
            }
            (false, Some((j, _, fired))) if j == i => {
                self.down = None;
                if fired { Heard::Taken } else { self.fire(self.bindings[i].tap, now) }
            }
            (false, _) => Heard::Taken,
        }
    }

    /// A pedal held long enough does its hold action once.
    pub fn tick(&mut self, now: Instant) -> Option<Action> {
        let (i, at, fired) = self.down?;
        if fired || now.duration_since(at) < HOLD {
            return None;
        }
        let hold = self.bindings.get(i)?.hold?;
        self.down = Some((i, at, true));
        match self.fire(hold, now) {
            Heard::Do(a) => Some(a),
            _ => None,
        }
    }

    fn fire(&mut self, a: Action, now: Instant) -> Heard {
        if self.last.is_some_and(|t| now.duration_since(t) < LOCKOUT) {
            return Heard::Taken;
        }
        self.last = Some(now);
        Heard::Do(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learn_then_tap_and_hold() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut p = Pedals::default();
        p.learning = Some(Action::NextStep);
        let Heard::Learned(b) = p.on_msg([0xB0, 20, 127], t0) else { panic!() };
        assert_eq!(b, Binding { msg: [0xB0, 20], tap: Action::NextStep, hold: Some(Action::NextSong) });
        p.on_msg([0xB0, 20, 0], ms(50)); // the learning press's release does nothing
        // Tap: on release.
        assert_eq!(p.on_msg([0xB0, 20, 127], ms(1000)), Heard::Taken);
        assert_eq!(p.on_msg([0xB0, 20, 0], ms(1100)), Heard::Do(Action::NextStep));
        // Hold: once, at 0.7 s; the release then does nothing.
        p.on_msg([0xB0, 20, 127], ms(2000));
        assert_eq!(p.tick(ms(2500)), None);
        assert_eq!(p.tick(ms(2700)), Some(Action::NextSong));
        assert_eq!(p.tick(ms(2900)), None);
        assert_eq!(p.on_msg([0xB0, 20, 0], ms(3000)), Heard::Taken);
        // Something else is not a pedal.
        assert_eq!(p.on_msg([0xB0, 21, 127], ms(4000)), Heard::No);
        assert!(!p.is_pedal([0x90, 60, 100]));
    }

    #[test]
    fn program_changes_fire_at_once_and_bounces_are_locked_out() {
        let t0 = Instant::now();
        let mut p = Pedals::default();
        p.learning = Some(Action::PrevStep);
        let Heard::Learned(b) = p.on_msg([0xC0, 3, 0], t0) else { panic!() };
        assert_eq!(b.hold, None, "a program change has no release, so no hold");
        assert_eq!(p.on_msg([0xC0, 3, 0], t0 + Duration::from_secs(1)), Heard::Do(Action::PrevStep));
        assert_eq!(p.on_msg([0xC0, 3, 0], t0 + Duration::from_millis(1100)), Heard::Taken);
    }

    #[test]
    fn notes_take_their_note_off_and_relearning_replaces() {
        let t0 = Instant::now();
        let mut p = Pedals::default();
        p.learning = Some(Action::NextStep);
        p.on_msg([0x91, 60, 100], t0);
        p.learning = Some(Action::PrevStep);
        p.on_msg([0x91, 60, 100], t0);
        assert_eq!(p.bindings.len(), 1);
        p.on_msg([0x91, 60, 100], t0 + Duration::from_secs(1));
        assert_eq!(p.on_msg([0x81, 60, 0], t0 + Duration::from_millis(1100)), Heard::Do(Action::PrevStep));
    }
}
