// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The master limiter: the last thing before the outputs, so a hot preset, a stacked layer or a
//! loud line in never clips the PA.
//!
//! Ours: stereo-linked, no lookahead (no added latency). The gain drops at once to keep every
//! sample at or under the ceiling, then recovers over `RELEASE_S`. Under the ceiling it does
//! nothing: the gain stays at exactly 1.

/// -1 dBFS.
pub const CEILING: f32 = 0.891;
pub const RELEASE_S: f32 = 0.15;

pub struct Limiter {
    /// 1 - gain, kept as such: a gain near 1 can't hold the small steps of the release.
    cut: f32,
    release: f32,
    /// The lowest gain since the last `take_reduction`, for the screen.
    lowest: f32,
    pub on: bool,
}

impl Limiter {
    pub fn new(rate: f32) -> Limiter {
        Limiter { cut: 0.0, release: 1.0 - (-1.0 / (RELEASE_S * rate)).exp(), lowest: 1.0, on: true }
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        if !self.on {
            self.cut = 0.0;
            return;
        }
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            // A NaN or an infinity is no sound: it leaves as silence, and it does not duck the
            // rest (an infinity would set the gain to 0 and make a NaN of itself).
            if !a.is_finite() {
                *a = 0.0;
            }
            if !b.is_finite() {
                *b = 0.0;
            }
            let peak = a.abs().max(b.abs());
            self.cut *= 1.0 - self.release;
            if self.cut < 1e-5 {
                self.cut = 0.0;
            }
            let mut gain = 1.0 - self.cut;
            if peak * gain > CEILING {
                gain = CEILING / peak;
                self.cut = 1.0 - gain;
            }
            self.lowest = self.lowest.min(gain);
            if self.cut > 0.0 {
                *a *= gain;
                *b *= gain;
            }
        }
    }

    /// The deepest gain reduction since the last call, in dB (0 or negative).
    pub fn take_reduction_db(&mut self) -> f32 {
        let db = 20.0 * self.lowest.max(1e-6).log10();
        self.lowest = 1.0 - self.cut;
        db
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (i as f32 * 0.05).sin()).collect()
    }

    #[test]
    fn quiet_signals_pass_untouched() {
        let mut lim = Limiter::new(44100.0);
        let (mut l, mut r) = (sine(0.5, 4410), sine(0.5, 4410));
        let orig = l.clone();
        lim.process(&mut l, &mut r);
        assert_eq!(l, orig);
        assert_eq!(lim.take_reduction_db(), 0.0);
    }

    #[test]
    fn loud_signals_never_pass_the_ceiling_and_recover() {
        let mut lim = Limiter::new(44100.0);
        let (mut l, mut r) = (sine(3.0, 4410), sine(0.1, 4410));
        lim.process(&mut l, &mut r);
        assert!(l.iter().chain(r.iter()).all(|x| x.abs() <= CEILING + 1e-6));
        assert!(lim.take_reduction_db() < -9.0);
        // Within two seconds of quiet: back to unity.
        let (mut l, mut r) = (sine(0.2, 88200), sine(0.2, 88200));
        lim.process(&mut l, &mut r);
        let tail = &l[80000..];
        let orig = &sine(0.2, 88200)[80000..];
        assert_eq!(tail, orig);
    }

    #[test]
    fn off_is_off() {
        let mut lim = Limiter::new(44100.0);
        lim.on = false;
        let (mut l, mut r) = (sine(3.0, 100), sine(3.0, 100));
        let orig = l.clone();
        lim.process(&mut l, &mut r);
        assert_eq!(l, orig);
    }

    #[test]
    fn garbage_in_leaves_as_silence_and_the_gain_recovers() {
        let mut lim = Limiter::new(44100.0);
        let mut l = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5];
        let mut r = vec![0.5, f32::NAN, f32::INFINITY, f32::NAN];
        lim.process(&mut l, &mut r);
        assert_eq!(l, vec![0.0, 0.0, 0.0, 0.5], "a NaN or an infinity is no sound");
        assert_eq!(r, vec![0.5, 0.0, 0.0, 0.0]);
        assert_eq!(lim.take_reduction_db(), 0.0, "and it does not duck what plays beside it");
        // A huge sample is held at the ceiling, and the gain is back within two seconds.
        let (mut l, mut r) = (vec![1e30, -1e30], vec![-1e30, 0.0]);
        lim.process(&mut l, &mut r);
        assert!(l.iter().chain(r.iter()).all(|x| x.abs() <= CEILING + 1e-6));
        let (mut l, mut r) = (sine(0.2, 88200), sine(0.2, 88200));
        lim.process(&mut l, &mut r);
        assert_eq!(&l[84000..], &sine(0.2, 88200)[84000..]);
    }
}
