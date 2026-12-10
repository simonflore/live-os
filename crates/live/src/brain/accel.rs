// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Q-Link acceleration, and what a double tap brings a parameter back to.
//!
//! Seen (docs/HARDWARE.md): the Q-Links send relative ticks, one per message when turned slowly
//! and larger counts when turned fast; the surface accelerates by itself. What it cannot do is
//! go finer than one tick, and at `KNOB_STEP` a tick was too coarse to land on an exact value.
//! Ours: a single tick that comes slowly (a careful turn) moves a fraction of a step; ticks that
//! come quickly move a whole step each, and the surface's own multi-tick messages are left as
//! they are, so a fast sweep still covers the range. SHIFT held is finer still and ignores speed.

use std::time::Instant;

/// A single tick this long or more after the last one on the same Q-Link is a careful turn.
pub const SLOW_MS: f32 = 120.0;
/// Single ticks this close together move a whole step each.
pub const FAST_MS: f32 = 30.0;
/// What a careful tick moves, as a share of a whole step.
pub const FINE: f32 = 0.2;
/// SHIFT held: what any tick moves, as a share of a whole step, whatever the speed.
pub const SHIFT_FINE: f32 = 0.05;

/// When each Q-Link last ticked.
#[derive(Default)]
pub struct Accel {
    last: [Option<Instant>; 4],
}

impl Accel {
    /// The share of a whole step that each of `ticks` moves, for a turn of Q-Link `knob` (1..=4)
    /// that arrived at `now`.
    pub fn gain(&mut self, knob: u8, ticks: i32, now: Instant) -> f32 {
        let Some(last) = self.last.get_mut(usize::from(knob).wrapping_sub(1)) else { return 1.0 };
        let prev = last.replace(now);
        if ticks.abs() >= 2 {
            return 1.0; // the surface already says it is a fast turn
        }
        let Some(prev) = prev else { return FINE };
        let ms = now.saturating_duration_since(prev).as_secs_f32() * 1000.0;
        if ms >= SLOW_MS {
            FINE
        } else if ms <= FAST_MS {
            1.0
        } else {
            FINE + (1.0 - FINE) * (SLOW_MS - ms) / (SLOW_MS - FAST_MS)
        }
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
    use std::time::Duration;

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    #[test]
    fn a_careful_turn_moves_a_fraction_of_a_step() {
        let mut a = Accel::default();
        let t = Instant::now();
        assert_eq!(a.gain(1, 1, t), FINE, "the first tick after a rest");
        assert_eq!(a.gain(1, 1, ms(t, 200)), FINE);
        assert_eq!(a.gain(1, -1, ms(t, 400)), FINE, "back the other way, as carefully");
    }

    #[test]
    fn quick_ticks_move_a_whole_step() {
        let mut a = Accel::default();
        let t = Instant::now();
        a.gain(2, 1, t);
        assert_eq!(a.gain(2, 1, ms(t, 10)), 1.0);
        assert_eq!(a.gain(2, 1, ms(t, 40)), 1.0, "30 ms apart");
    }

    #[test]
    fn speed_in_between_blends() {
        let mut a = Accel::default();
        let t = Instant::now();
        a.gain(1, 1, t);
        let g = a.gain(1, 1, ms(t, 75)); // half way from 30 to 120 ms
        assert!((g - (FINE + 1.0) / 2.0).abs() < 0.01, "{g}");
        // Slower is never more.
        let mut last = 2.0;
        for gap in [20, 40, 60, 80, 100, 120, 200] {
            let mut a = Accel::default();
            a.gain(1, 1, t);
            let g = a.gain(1, 1, ms(t, gap));
            assert!(g <= last, "{gap} ms: {g} after {last}");
            last = g;
        }
    }

    #[test]
    fn the_surfaces_own_fast_counts_pass_as_they_are() {
        let mut a = Accel::default();
        let t = Instant::now();
        assert_eq!(a.gain(3, 5, t), 1.0);
        assert_eq!(a.gain(3, -8, ms(t, 500)), 1.0);
    }

    #[test]
    fn each_qlink_keeps_its_own_time() {
        let mut a = Accel::default();
        let t = Instant::now();
        a.gain(1, 1, t);
        assert_eq!(a.gain(1, 1, ms(t, 5)), 1.0);
        assert_eq!(a.gain(4, 1, ms(t, 6)), FINE, "Q4 was at rest");
        assert_eq!(a.gain(9, 1, t), 1.0, "no such Q-Link: left alone");
    }

    #[test]
    fn a_full_sweep_still_fits_a_turn() {
        // A careful tick is a fifth of a step, so the fine end is five times finer, and a quick
        // sweep is as before.
        let mut a = Accel::default();
        let t = Instant::now();
        let mut moved = 0.0;
        for i in 0..200 {
            moved += a.gain(1, 1, ms(t, i * 15));
        }
        assert!(moved > 199.0, "{moved}");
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
