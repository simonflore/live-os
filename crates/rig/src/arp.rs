// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A layer's arpeggiator, as the step file keeps it (`Layer::arp`), and the fixed-size copy the
//! render thread plays (`ArpSettings`).
//!
//! Ours (design "Live OS arpeggiator", 2026-12-09): an arp is a setting on one layer, saved in
//! the step. A mode picks the next note from the keys held; a pattern lane of 1 to 32 steps gives
//! rhythm, accents, octave jumps, note choice and ratchets; the fill knob thins or fills the lane
//! the same way every time. Fixed melodic lines belong to the sequencer, not here.

use serde::{Deserialize, Serialize};

/// The most steps a lane has.
pub const MAX_LANE: usize = 32;

/// How the next note is picked from the keys held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Up,
    Down,
    /// Up then down; the top and bottom notes play once.
    UpDown,
    /// In the order the keys were pressed.
    AsPlayed,
    /// Any held note but the one just played.
    Random,
    /// All held notes together, in the lane's rhythm (gated pads, stabs).
    Chord,
    /// The lowest note between each of the others: low a low b low c.
    Thumb,
}

impl Mode {
    pub const ALL: [Mode; 7] = [Mode::Up, Mode::Down, Mode::UpDown, Mode::AsPlayed, Mode::Random, Mode::Chord, Mode::Thumb];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Up => "Up",
            Mode::Down => "Down",
            Mode::UpDown => "Up-Down",
            Mode::AsPlayed => "As played",
            Mode::Random => "Random",
            Mode::Chord => "Chord",
            Mode::Thumb => "Thumb",
        }
    }
}

/// The note value one lane step lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rate {
    Quarter,
    QuarterT,
    EighthD,
    Eighth,
    EighthT,
    SixteenthD,
    #[default]
    Sixteenth,
    SixteenthT,
    ThirtySecond,
}

impl Rate {
    /// Slowest to fastest: the order a Q-Link steps through.
    pub const ALL: [Rate; 9] = [
        Rate::Quarter,
        Rate::EighthD,
        Rate::QuarterT,
        Rate::Eighth,
        Rate::SixteenthD,
        Rate::EighthT,
        Rate::Sixteenth,
        Rate::SixteenthT,
        Rate::ThirtySecond,
    ];

    /// Its length in quarter notes.
    pub fn beats(self) -> f64 {
        match self {
            Rate::Quarter => 1.0,
            Rate::QuarterT => 2.0 / 3.0,
            Rate::EighthD => 0.75,
            Rate::Eighth => 0.5,
            Rate::EighthT => 1.0 / 3.0,
            Rate::SixteenthD => 0.375,
            Rate::Sixteenth => 0.25,
            Rate::SixteenthT => 1.0 / 6.0,
            Rate::ThirtySecond => 0.125,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Rate::Quarter => "1/4",
            Rate::QuarterT => "1/4T",
            Rate::EighthD => "1/8.",
            Rate::Eighth => "1/8",
            Rate::EighthT => "1/8T",
            Rate::SixteenthD => "1/16.",
            Rate::Sixteenth => "1/16",
            Rate::SixteenthT => "1/16T",
            Rate::ThirtySecond => "1/32",
        }
    }

    /// The rate `ticks` Q-Link detents faster (positive) or slower, held at the ends.
    pub fn step(self, ticks: i32) -> Rate {
        let i = Rate::ALL.iter().position(|&r| r == self).unwrap_or(6) as i32;
        Rate::ALL[(i + ticks).clamp(0, Rate::ALL.len() as i32 - 1) as usize]
    }
}

/// Which way the octaves are walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OctaveDir {
    #[default]
    Up,
    Down,
    UpDown,
}

/// Where the velocity of an arp note comes from, before the lane's accent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Velocity {
    AsPlayed,
    Fixed(u8),
}

impl Default for Velocity {
    fn default() -> Self {
        Velocity::AsPlayed
    }
}

/// Where the lane starts again from its first step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Restart {
    /// Never: it follows the bar grid (the Grid default).
    Never,
    /// On a new chord after all keys were up (the Free default).
    #[default]
    NewChord,
    /// Every bar.
    Bar,
}

/// What a lane step plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Play,
    Rest,
    /// Lengthens the note before it.
    Tie,
}

/// Which note a lane step takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    /// The mode's next note.
    #[default]
    Auto,
    /// The nth held note from the bottom, 1-based (1-3-2-4 figures).
    Held(u8),
    /// Every held note.
    Chord,
}

/// One step of the pattern lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub kind: Kind,
    /// -1 soft, 0 normal, 1 accent.
    pub accent: i8,
    /// -2..=2 octaves on top of the mode.
    pub octave: i8,
    pub pick: Pick,
    /// Rings for the whole step, past the gate.
    pub long: bool,
    /// 1..=4 repeats inside the step (0 reads as 1).
    pub ratchet: u8,
}

impl Step {
    pub fn ratchets(&self) -> u8 {
        self.ratchet.clamp(1, 4)
    }
}

/// A layer's arpeggiator as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arp {
    /// The ARP button's state, saved with the step. Off, the layer plays straight.
    pub on: bool,
    pub mode: Mode,
    pub rate: Rate,
    /// How long a note sounds, as a part of its step, 0.05..=1.
    pub gate: f32,
    pub octaves: u8,
    pub octave_dir: OctaveDir,
    /// Swing on top of the song's, in percent points (the song's 50 is straight).
    pub swing: f32,
    /// 0.5 plays the lane as written; lower thins it, higher fills it.
    pub fill: f32,
    pub velocity: Velocity,
    /// Velocity an accent adds and a soft step takes away.
    pub accent_amount: u8,
    pub latch: bool,
    /// The sustain pedal latches.
    pub pedal_latches: bool,
    pub restart: Restart,
    pub lane: Vec<Step>,
}

impl Default for Arp {
    fn default() -> Self {
        Arp {
            on: true,
            mode: Mode::Up,
            rate: Rate::Sixteenth,
            gate: 0.5,
            octaves: 1,
            octave_dir: OctaveDir::Up,
            swing: 0.0,
            fill: 0.5,
            velocity: Velocity::AsPlayed,
            accent_amount: 20,
            latch: false,
            pedal_latches: false,
            restart: Restart::NewChord,
            lane: vec![Step::default(); 16],
        }
    }
}

impl Arp {
    /// The copy the render thread plays: fixed size, every value in range.
    pub fn settings(&self) -> ArpSettings {
        let mut lane = [Step::default(); MAX_LANE];
        let n = self.lane.len().clamp(1, MAX_LANE);
        for (d, s) in lane.iter_mut().zip(self.lane.iter()) {
            *d = Step { accent: s.accent.clamp(-1, 1), octave: s.octave.clamp(-2, 2), ratchet: s.ratchets(), ..*s };
        }
        if self.lane.is_empty() {
            lane[0] = Step::default();
        }
        ArpSettings {
            on: self.on,
            mode: self.mode,
            rate: self.rate,
            gate: if self.gate.is_finite() { self.gate.clamp(0.05, 1.0) } else { 0.5 },
            octaves: self.octaves.clamp(1, 4),
            octave_dir: self.octave_dir,
            swing: if self.swing.is_finite() { self.swing.clamp(-25.0, 25.0) } else { 0.0 },
            fill: if self.fill.is_finite() { self.fill.clamp(0.0, 1.0) } else { 0.5 },
            velocity: match self.velocity {
                Velocity::Fixed(v) => Velocity::Fixed(v.clamp(1, 127)),
                v => v,
            },
            accent_amount: self.accent_amount.min(64),
            latch: self.latch,
            pedal_latches: self.pedal_latches,
            restart: self.restart,
            lane,
            lane_len: n as u8,
        }
    }
}

/// `Arp` as the render thread takes it (`Copy`, no heap).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArpSettings {
    pub on: bool,
    pub mode: Mode,
    pub rate: Rate,
    pub gate: f32,
    pub octaves: u8,
    pub octave_dir: OctaveDir,
    pub swing: f32,
    pub fill: f32,
    pub velocity: Velocity,
    pub accent_amount: u8,
    pub latch: bool,
    pub pedal_latches: bool,
    pub restart: Restart,
    pub lane: [Step; MAX_LANE],
    pub lane_len: u8,
}

impl Default for ArpSettings {
    fn default() -> Self {
        Arp::default().settings()
    }
}

fn cycle<T: Copy + PartialEq>(all: &[T], cur: T, delta: i32) -> T {
    let i = all.iter().position(|&x| x == cur).unwrap_or(0) as i32;
    all[(i + delta.signum()).rem_euclid(all.len() as i32) as usize]
}

impl Arp {
    /// One edit from the screen (`proto::Cmd::ArpEdit`), by `delta`; a switch flips on any delta.
    /// False when the field is not one of the arp's.
    pub fn edit(&mut self, field: &str, delta: i32) -> bool {
        let d = delta.signum();
        match field {
            "on" => self.on = !self.on,
            "mode" => self.mode = cycle(&Mode::ALL, self.mode, d),
            "mode_index" => self.mode = Mode::ALL[delta.clamp(0, Mode::ALL.len() as i32 - 1) as usize],
            "rate" => self.rate = self.rate.step(d),
            "gate" => self.gate = ((self.gate * 20.0).round() / 20.0 + d as f32 * 0.05).clamp(0.05, 1.0),
            "octaves" => self.octaves = (self.octaves as i32 + d).clamp(1, 4) as u8,
            "octave_dir" => self.octave_dir = cycle(&[OctaveDir::Up, OctaveDir::Down, OctaveDir::UpDown], self.octave_dir, d),
            "swing" => self.swing = (self.swing + d as f32).clamp(-25.0, 25.0),
            "fill" => self.fill = ((self.fill * 20.0).round() / 20.0 + d as f32 * 0.05).clamp(0.0, 1.0),
            "velocity" => {
                // As played, then fixed 40..=127 in steps of 8 (127 last).
                let v = match self.velocity {
                    Velocity::AsPlayed => 0,
                    Velocity::Fixed(v) => v as i32,
                };
                let n = if v == 0 { if d > 0 { 40 } else { 127 } } else if v >= 127 && d > 0 { 0 } else { v + d * 8 };
                self.velocity = if n < 40 { Velocity::AsPlayed } else { Velocity::Fixed(n.min(127) as u8) };
            }
            "accent_amount" => self.accent_amount = (self.accent_amount as i32 + d * 5).clamp(0, 60) as u8,
            "latch" => self.latch = !self.latch,
            "pedal_latches" => self.pedal_latches = !self.pedal_latches,
            "restart" => self.restart = cycle(&[Restart::Never, Restart::NewChord, Restart::Bar], self.restart, d),
            "length" => {
                let n = (self.lane.len() as i32 + d).clamp(1, MAX_LANE as i32) as usize;
                self.lane.resize(n, Step::default());
            }
            f => {
                let mut parts = f.split(':');
                let (Some("step"), Some(n), Some(what)) = (parts.next(), parts.next().and_then(|n| n.parse::<usize>().ok()), parts.next()) else {
                    return false;
                };
                let Some(s) = self.lane.get_mut(n) else { return false };
                match what {
                    "kind" => s.kind = cycle(&[Kind::Play, Kind::Rest, Kind::Tie], s.kind, d),
                    "accent" => s.accent = (s.accent as i32 + d).clamp(-1, 1) as i8,
                    "octave" => s.octave = (s.octave as i32 + d).clamp(-2, 2) as i8,
                    "long" => s.long = !s.long,
                    "ratchet" => s.ratchet = ((s.ratchets() as i32 - 1 + d).rem_euclid(4) + 1) as u8,
                    "pick" => {
                        // Auto, held 1-4, chord.
                        let all = [Pick::Auto, Pick::Held(1), Pick::Held(2), Pick::Held(3), Pick::Held(4), Pick::Chord];
                        s.pick = cycle(&all, s.pick, d);
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    /// One line for the sound list and messages: "Up · 1/16 · 1 oct · gate 50%".
    pub fn summary(&self) -> String {
        format!("{} · {} · {} oct · gate {:.0}%", self.mode.label(), self.rate.label(), self.octaves, self.gate * 100.0)
    }
}

impl Velocity {
    pub fn label(self) -> String {
        match self {
            Velocity::AsPlayed => "As played".into(),
            Velocity::Fixed(v) => v.to_string(),
        }
    }
}

impl OctaveDir {
    pub fn label(self) -> &'static str {
        match self {
            OctaveDir::Up => "Up",
            OctaveDir::Down => "Down",
            OctaveDir::UpDown => "Up-Down",
        }
    }
}

impl Restart {
    pub fn label(self) -> &'static str {
        match self {
            Restart::Never => "Never",
            Restart::NewChord => "New chord",
            Restart::Bar => "Every bar",
        }
    }
}

impl Pick {
    pub fn label(self) -> String {
        match self {
            Pick::Auto => "Auto".into(),
            Pick::Held(n) => format!("Note {n}"),
            Pick::Chord => "Chord".into(),
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arp_round_trips_through_json_and_old_files_read_with_defaults() {
        let mut a = Arp::default();
        a.lane[2] = Step { kind: Kind::Tie, ..Step::default() };
        a.lane[5] = Step { pick: Pick::Held(3), ratchet: 2, octave: 1, accent: 1, ..Step::default() };
        a.velocity = Velocity::Fixed(90);
        let j = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Arp>(&j).unwrap(), a);
        let old: Arp = serde_json::from_str(r#"{"mode":"thumb"}"#).unwrap();
        assert_eq!(old.mode, Mode::Thumb);
        assert_eq!(old.lane.len(), 16);
        assert!(old.on);
    }

    #[test]
    fn settings_hold_every_value_in_range() {
        let a = Arp { gate: 9.0, octaves: 0, fill: f32::NAN, lane: vec![Step { ratchet: 0, octave: 7, ..Step::default() }; 40], ..Arp::default() };
        let s = a.settings();
        assert_eq!(s.gate, 1.0);
        assert_eq!(s.octaves, 1);
        assert_eq!(s.fill, 0.5);
        assert_eq!(s.lane_len, 32);
        assert_eq!(s.lane[0].ratchet, 1);
        assert_eq!(s.lane[0].octave, 2);
        assert_eq!(Arp { lane: vec![], ..Arp::default() }.settings().lane_len, 1);
    }

    #[test]
    fn rates_step_in_musical_order_and_hold_at_the_ends() {
        assert_eq!(Rate::Sixteenth.step(1), Rate::SixteenthT);
        assert_eq!(Rate::Sixteenth.step(-3), Rate::Eighth);
        assert_eq!(Rate::ThirtySecond.step(5), Rate::ThirtySecond);
        assert_eq!(Rate::Quarter.step(-1), Rate::Quarter);
        assert!(Rate::ALL.windows(2).all(|w| w[0].beats() > w[1].beats()));
    }

    #[test]
    fn edits_stay_in_range() {
        let mut a = Arp::default();
        for _ in 0..10 {
            a.edit("octaves", 1);
            a.edit("gate", 1);
        }
        assert_eq!((a.octaves, a.gate), (4, 1.0));
        assert!(a.edit("mode", -1));
        assert_eq!(a.mode, Mode::Thumb);
        for _ in 0..40 {
            a.edit("length", 1);
        }
        assert_eq!(a.lane.len(), MAX_LANE);
        a.edit("step:3:kind", 1);
        a.edit("step:3:ratchet", -1);
        assert_eq!((a.lane[3].kind, a.lane[3].ratchet), (Kind::Rest, 4));
        a.edit("step:3:pick", -1);
        assert_eq!(a.lane[3].pick, Pick::Chord);
        assert!(!a.edit("step:99:kind", 1));
        assert!(!a.edit("nonsense", 1));
        a.edit("velocity", 1);
        assert_eq!(a.velocity, Velocity::Fixed(40));
        a.edit("velocity", -1);
        assert_eq!(a.velocity, Velocity::AsPlayed);
    }
}
