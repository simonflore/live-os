// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Q-Link acceleration, and what a double tap brings a parameter back to.
//!
//! Seen (docs/HARDWARE.md, dumps/step2/live3-2026-12-07/midi.log): the Q-Links report every
//! 10 ms or so, one tick per message when turned slowly and counts of 2 to 4 when turned fast.
//! The surface accelerates by itself (its counts), but cannot go finer than one tick. Ours: how
//! fast single ticks come, measured over the last `WINDOW_MS`, sets what each moves: a careful
//! turn a fraction of a step (to land on 0 dB), a normal one a whole step; the surface's own
//! counts move a whole step a tick, so a fast sweep still covers the range as before. SHIFT held
//! is finest at any speed.
//! Stepped parameters (a program, a choice) move by counted ticks (`Brain::nudge`), so a fine
//! tick never rounds back to where it was.
//! Tried first (2026-12-09): a fifth of a step for any tick 120 ms after the last, the first tick
//! of every turn included, with no care for stepped parameters: on the unit (2026-12-10) stepped
//! parameters never moved up and the Q-Links felt dead.

use std::time::{Duration, Instant};

/// How far back a Q-Link's speed is measured.
pub const WINDOW_MS: u64 = 250;
/// The shortest time a speed is measured over.
pub const MIN_SPAN_MS: f32 = 100.0;
/// At or below this speed (ticks a second) a tick moves `FINE` of a step: a careful turn.
pub const SLOW_RATE: f32 = 12.0;
/// At this speed a tick moves a whole step.
pub const NORMAL_RATE: f32 = 60.0;
/// What a careful tick moves, as a share of a whole step (about 0.05 dB on a level).
pub const FINE: f32 = 0.15;
/// SHIFT held: what any tick moves, as a share of a whole step, whatever the speed.
pub const SHIFT_FINE: f32 = 0.05;

/// The ticks each Q-Link turned lately, for its speed.
#[derive(Default)]
pub struct Accel {
    recent: [Vec<(Instant, i32)>; 4],
}

impl Accel {
    /// The share of a whole step that each of `ticks` moves, for a turn of Q-Link `knob` (1..=4)
    /// that arrived at `now`.
    pub fn gain(&mut self, knob: u8, ticks: i32, now: Instant) -> f32 {
        let Some(r) = self.recent.get_mut(usize::from(knob).wrapping_sub(1)) else { return 1.0 };
        let window = Duration::from_millis(WINDOW_MS);
        // A turn back the other way starts afresh: its speed is its own.
        r.retain(|&(t, d)| now.saturating_duration_since(t) < window && d.signum() == ticks.signum());
        r.push((now, ticks));
        if ticks.abs() >= 2 {
            return 1.0; // the surface already says it is a fast turn
        }
        // Ticks over the time they took, at least `MIN_SPAN_MS`: a turn reaches its speed within
        // a few ticks, and a single quick pair in a careful turn does not jump to a whole step.
        let n: i32 = r.iter().map(|&(_, d)| d.abs()).sum();
        let span = r.first().map_or(0.0, |&(t, _)| now.saturating_duration_since(t).as_secs_f32() * 1000.0);
        gain_at(n as f32 * 1000.0 / span.max(MIN_SPAN_MS))
    }
}

/// What a tick moves, in whole steps, at `rate` ticks a second.
pub fn gain_at(rate: f32) -> f32 {
    if rate <= SLOW_RATE {
        FINE
    } else if rate < NORMAL_RATE {
        FINE + (1.0 - FINE) * (rate - SLOW_RATE) / (NORMAL_RATE - SLOW_RATE)
    } else {
        1.0
    }
}

/// Where a plugin parameter with no range information goes on a double tap: its middle when its
/// name or its display says it has one (pan, tune, a signed value), otherwise nowhere.
pub fn generic_centre(name: &str, display: &str) -> Option<f32> {
    let n = name.to_ascii_lowercase();
    let centred = ["pan", "balance", "tune", "detune", "fine", "pitch", "semi", "cent", "offset", "bend"];
    if n.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| centred.iter().any(|c| w.starts_with(c))) {
        return Some(0.5);
    }
    // A signed number ("-12", "+3 st"): a value with a zero in its range. dB is left out, because
    // a level's 0 dB is rarely its middle.
    let d = display.trim();
    let signed = d.starts_with(['-', '+', '−']) && d.chars().nth(1).is_some_and(|c| c.is_ascii_digit());
    (signed && !d.to_ascii_lowercase().contains("db")).then_some(0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn a_careful_turn_moves_fine_steps() {
        let mut a = Accel::default();
        let t = Instant::now();
        assert_eq!(a.gain(1, 1, t), FINE, "the first tick after a rest");
        assert_eq!(a.gain(1, 1, at(t, 200)), FINE, "two ticks in a quarter second");
        assert_eq!(a.gain(1, 1, at(t, 500)), FINE);
    }

    #[test]
    fn a_turn_picks_up_speed_within_a_few_ticks() {
        // Single ticks 15 ms apart (seen at a brisk turn): a whole step by the sixth.
        let mut a = Accel::default();
        let t = Instant::now();
        let g: Vec<f32> = (0..6).map(|i| a.gain(2, 1, at(t, i * 15))).collect();
        assert!(g[5] >= 1.0, "{g:?}");
        assert!(g.windows(2).all(|w| w[1] >= w[0]), "never slower while speeding up: {g:?}");
    }

    #[test]
    fn the_surfaces_own_fast_counts_pass_as_they_are() {
        let mut a = Accel::default();
        let t = Instant::now();
        assert_eq!(a.gain(3, 5, t), 1.0);
        assert_eq!(a.gain(3, -8, at(t, 500)), 1.0);
    }

    #[test]
    fn a_turn_back_starts_afresh() {
        let mut a = Accel::default();
        let t = Instant::now();
        for i in 0..20 {
            a.gain(1, 1, at(t, i * 10));
        }
        assert_eq!(a.gain(1, -1, at(t, 205)), FINE, "the other way, carefully");
    }

    #[test]
    fn each_qlink_keeps_its_own_speed() {
        let mut a = Accel::default();
        let t = Instant::now();
        for i in 0..20 {
            a.gain(1, 1, at(t, i * 10));
        }
        assert_eq!(a.gain(4, 1, at(t, 200)), FINE, "Q4 was at rest");
        assert_eq!(a.gain(9, 1, t), 1.0, "no such Q-Link: left alone");
    }

    #[test]
    fn the_speeds_blend_without_jumps() {
        let mut last = FINE;
        for r in 0..100 {
            let g = gain_at(r as f32);
            assert!(g >= last && g - last < 0.05, "{r}: {g} after {last}");
            last = g;
        }
    }

    #[test]
    fn centres_by_name_and_by_sign() {
        assert_eq!(generic_centre("Pan", "C"), Some(0.5));
        assert_eq!(generic_centre("Osc2 Fine Tune", "0 ct"), Some(0.5));
        assert_eq!(generic_centre("Detune", "12"), Some(0.5));
        assert_eq!(generic_centre("Filter Env Amt", "-24"), Some(0.5));
        assert_eq!(generic_centre("Mod", "+3 st"), Some(0.5));
        assert_eq!(generic_centre("Cutoff", "1200 Hz"), None);
        assert_eq!(generic_centre("Volume", "-6.0 dB"), None, "a level's 0 dB is not its middle");
        assert_eq!(generic_centre("Release", "-"), None);
        assert_eq!(generic_centre("Attack", "40 ms"), None, "\"attack\" holds no centred word");
        assert_eq!(generic_centre("Expand", "on"), None, "\"pan\" only at a word's start");
    }
}
