// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MAIN VOLUME without a jump when Live OS starts.
//!
//! Seen 2026-12-07: the surface does not answer the start-up set's volume query; it reports the
//! knob only when it moves. Ours: lived keeps the knob's last report in a file on /storage and
//! starts at that level, so a knob nobody touched since the last run plays at the level it shows
//! and its first move is a step of one. A knob moved while Live OS was off (stock app, powered
//! down) would jump, so the first reports are taken over softly: the volume follows the knob only
//! once the knob comes within `TOLERANCE` of the level that plays, or passes it.

/// How far (in knob steps) a first report may be from the level that plays and still take over.
pub const TOLERANCE: u8 = 3;

/// "No report yet" in the shared byte the render loop writes and the brain saves.
pub const NONE: u8 = 255;

/// The knob value for the engine's start gain (`engine::volume::START_GAIN_DB`, -20 dB): where a
/// first run with no saved value starts.
pub fn default_start() -> u8 {
    let db = engine::volume::START_GAIN_DB;
    (1.0 + ((db + 60.0) / 60.0 * 126.0).round()).clamp(1.0, 127.0) as u8
}

/// A saved knob value: one number 0..=127 (spaces and a newline allowed).
pub fn parse(text: &str) -> Option<u8> {
    text.trim().parse::<u8>().ok().filter(|&v| v <= 127)
}

/// Soft takeover of the knob from the level lived started at.
#[derive(Clone, Debug)]
pub struct Takeover {
    /// The knob value whose gain plays (the start value until taken over).
    current: u8,
    /// The previous report while not yet taken over, to see the knob pass `current`.
    last: Option<u8>,
    taken: bool,
}

/// What a report from the knob does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// Set the volume to this value.
    Set(u8),
    /// Ignored: the knob is still away from the level that plays (this value).
    Waiting(u8),
}

impl Takeover {
    pub fn new(start: u8) -> Self {
        Self { current: start.min(127), last: None, taken: false }
    }

    pub fn feed(&mut self, v: u8) -> Report {
        let v = v.min(127);
        if !self.taken {
            let c = self.current as i16;
            let near = v.abs_diff(self.current) <= TOLERANCE;
            let passed = self.last.is_some_and(|l| (l as i16 - c) * (v as i16 - c) <= 0);
            self.last = Some(v);
            if !(near || passed) {
                return Report::Waiting(self.current);
            }
            self.taken = true;
        }
        self.current = v;
        Report::Set(v)
    }

    pub fn taken(&self) -> bool {
        self.taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_start_is_minus_20_db() {
        let v = default_start();
        assert_eq!(v, 85);
        assert!((engine::volume::gain(v) - engine::volume::db_to_gain(-20.0)).abs() < 1e-4);
    }

    #[test]
    fn parse_takes_one_value() {
        assert_eq!(parse("64\n"), Some(64));
        assert_eq!(parse(" 0 "), Some(0));
        assert_eq!(parse("127"), Some(127));
        assert_eq!(parse("128"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("loud"), None);
    }

    #[test]
    fn untouched_knob_takes_over_on_its_first_step() {
        // Saved 100 and the knob still there: its first move reports 99 or 101.
        let mut t = Takeover::new(100);
        assert_eq!(t.feed(101), Report::Set(101));
        assert!(t.taken());
        assert_eq!(t.feed(60), Report::Set(60), "after takeover it follows at once");
    }

    #[test]
    fn far_knob_waits_until_it_reaches_the_level() {
        // Plays at 40, the knob was turned to full while Live OS was off: no jump up.
        let mut t = Takeover::new(40);
        assert_eq!(t.feed(126), Report::Waiting(40));
        assert_eq!(t.feed(110), Report::Waiting(40));
        assert_eq!(t.feed(60), Report::Waiting(40));
        assert_eq!(t.feed(43), Report::Set(43));
        assert_eq!(t.feed(80), Report::Set(80));
    }

    #[test]
    fn fast_turn_past_the_level_takes_over() {
        // Reports skip values when turned fast: 20 then 70 passes 40.
        let mut t = Takeover::new(40);
        assert_eq!(t.feed(20), Report::Waiting(40));
        assert_eq!(t.feed(70), Report::Set(70));
        let mut t = Takeover::new(40);
        assert_eq!(t.feed(90), Report::Waiting(40));
        assert_eq!(t.feed(10), Report::Set(10));
    }

    #[test]
    fn a_single_far_report_never_takes_over() {
        let mut t = Takeover::new(85);
        assert_eq!(t.feed(0), Report::Waiting(85));
        assert!(!t.taken());
    }
}
