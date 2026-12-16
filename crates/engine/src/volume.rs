// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The master volume: MAIN VOLUME's 0..=127 to a gain, and how fast the gain may move.
//!
//! Ours: 0 is silence, 1..=127 runs linearly in dB from -60 dB to 0 dB. The engine starts at
//! `START_GAIN_DB` until the knob reports (lived starts at the knob's last kept value instead,
//! `live::volume`), and ramps to every new value over at most
//! `RAMP_FRAMES` (50 ms from silence to full), so a jump never clicks.

/// The gain before the knob has reported.
pub const START_GAIN_DB: f32 = -20.0;
/// Frames for a ramp from 0 to 1; smaller moves take proportionally less.
pub const RAMP_FRAMES: usize = 2205;

/// The gain for knob value `v` (values above 127 count as 127).
pub fn gain(v: u8) -> f32 {
    match v.min(127) {
        0 => 0.0,
        v => db_to_gain(-60.0 + 60.0 * (v - 1) as f32 / 126.0),
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// The output boost steps, dB: Settings cycles through them. Ours (2026-12-16): many plugins
/// (like hardware that leaves headroom for its analog stage) peak 6-9 dB under full scale, so with the
/// knob at max the main out can sound quiet next to other gear. The boost sits after the mix and
/// FX and before the master EQ and limiter, so the limiter still holds every peak at -1 dBFS.
pub const BOOSTS_DB: [f32; 3] = [0.0, 6.0, 12.0];

/// The boost after `db` in `BOOSTS_DB`, back to 0 after the last (an unknown value goes to 0).
pub fn next_boost(db: f32) -> f32 {
    match BOOSTS_DB.iter().position(|b| (b - db).abs() < 0.01) {
        Some(i) => BOOSTS_DB[(i + 1) % BOOSTS_DB.len()],
        None => 0.0,
    }
}

/// The nearest boost step at or under `db` (a hand-edited global.json can't ask for more).
pub fn boost_step(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    BOOSTS_DB.iter().copied().filter(|b| *b <= db + 0.01).fold(0.0, f32::max)
}

/// The output boost as it plays: a gain that ramps like the master volume (`RAMP_FRAMES` for a
/// change of 1.0), so switching it never clicks.
pub struct Boost {
    gain: f32,
    target: f32,
}

impl Boost {
    pub fn new() -> Boost {
        Boost { gain: 1.0, target: 1.0 }
    }

    /// Ramps to `db` (taken as `boost_step`).
    pub fn set_db(&mut self, db: f32) {
        self.target = db_to_gain(boost_step(db));
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Applies the boost to a block. No allocation.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.gain == self.target && self.gain == 1.0 {
            return;
        }
        let step = 1.0 / RAMP_FRAMES as f32;
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let d = self.target - self.gain;
            self.gain = if d.abs() <= step { self.target } else { self.gain + step.copysign(d) };
            *x *= self.gain;
            *y *= self.gain;
        }
    }
}

impl Default for Boost {
    fn default() -> Boost {
        Boost::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_ends_and_middle() {
        assert_eq!(gain(0), 0.0);
        assert_eq!(gain(127), 1.0);
        assert!((gain(1) - 0.001).abs() < 1e-6, "{}", gain(1));
        assert!((gain(64) - 10f32.powf(-30.0 / 20.0)).abs() < 1e-4, "{}", gain(64));
        for v in 0..127u8 {
            assert!(gain(v + 1) > gain(v), "not monotonic at {v}");
        }
    }

    #[test]
    fn boost_cycles_and_snaps_to_its_steps() {
        assert_eq!(next_boost(0.0), 6.0);
        assert_eq!(next_boost(6.0), 12.0);
        assert_eq!(next_boost(12.0), 0.0);
        assert_eq!(next_boost(3.0), 0.0);
        assert_eq!(boost_step(7.5), 6.0);
        assert_eq!(boost_step(40.0), 12.0);
        assert_eq!(boost_step(-3.0), 0.0);
        assert_eq!(boost_step(f32::NAN), 0.0);
    }

    #[test]
    fn boost_ramps_without_a_jump_and_lands_on_its_gain() {
        let mut b = Boost::new();
        let mut l = vec![1.0f32; 64];
        let mut r = vec![1.0f32; 64];
        b.process(&mut l, &mut r);
        assert!(l.iter().all(|x| *x == 1.0), "0 dB leaves the block alone");
        b.set_db(6.0);
        let mut last = 1.0f32;
        for _ in 0..200 {
            let mut l = vec![1.0f32; 64];
            let mut r = vec![1.0f32; 64];
            b.process(&mut l, &mut r);
            for x in &l {
                assert!(*x >= last && *x - last <= 1.0 / RAMP_FRAMES as f32 + 1e-6, "{last} -> {x}");
                last = *x;
            }
        }
        assert!((b.gain() - db_to_gain(6.0)).abs() < 1e-6);
        b.set_db(0.0);
        for _ in 0..200 {
            b.process(&mut [0.5; 64], &mut [0.5; 64]);
        }
        assert_eq!(b.gain(), 1.0);
    }
}
