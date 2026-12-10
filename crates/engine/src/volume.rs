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
}
