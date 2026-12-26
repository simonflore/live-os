// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The master EQ of the global layer: a low shelf, a mid bell and a high shelf, for the room the
//! band plays in tonight. Ours. Biquads after the Audio EQ Cookbook (R. Bristow-Johnson); at 0 dB
//! a band is skipped, so a flat EQ passes the signal bit for bit.

pub const LOW_HZ: f32 = 120.0;
pub const MID_HZ: f32 = 1000.0;
pub const HIGH_HZ: f32 = 8000.0;
pub const RANGE_DB: f32 = 12.0;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [[f32; 2]; 2],
}

impl Biquad {
    fn shelf(rate: f32, hz: f32, db: f32, high: bool) -> Biquad {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * std::f32::consts::PI * hz / rate;
        let (sn, cs) = w.sin_cos();
        let alpha = sn / 2.0 * std::f32::consts::SQRT_2; // S = 1
        let k = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = if high {
            (a * ((a + 1.0) + (a - 1.0) * cs + k), -2.0 * a * ((a - 1.0) + (a + 1.0) * cs), a * ((a + 1.0) + (a - 1.0) * cs - k), (a + 1.0) - (a - 1.0) * cs + k, 2.0 * ((a - 1.0) - (a + 1.0) * cs), (a + 1.0) - (a - 1.0) * cs - k)
        } else {
            (a * ((a + 1.0) - (a - 1.0) * cs + k), 2.0 * a * ((a - 1.0) - (a + 1.0) * cs), a * ((a + 1.0) - (a - 1.0) * cs - k), (a + 1.0) + (a - 1.0) * cs + k, -2.0 * ((a - 1.0) + (a + 1.0) * cs), (a + 1.0) + (a - 1.0) * cs - k)
        };
        Biquad { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0], z: [[0.0; 2]; 2] }
    }

    fn bell(rate: f32, hz: f32, db: f32, q: f32) -> Biquad {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * std::f32::consts::PI * hz / rate;
        let (sn, cs) = w.sin_cos();
        let alpha = sn / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        Biquad { b: [(1.0 + alpha * a) / a0, -2.0 * cs / a0, (1.0 - alpha * a) / a0], a: [-2.0 * cs / a0, (1.0 - alpha / a) / a0], z: [[0.0; 2]; 2] }
    }

    /// 2nd-order Butterworth high-pass (12 dB/oct, Q = 1/sqrt(2)).
    fn highpass(rate: f32, hz: f32) -> Biquad {
        let w = 2.0 * std::f32::consts::PI * hz / rate;
        let (sn, cs) = w.sin_cos();
        let alpha = sn * std::f32::consts::FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let b0 = (1.0 + cs) * 0.5 / a0;
        Biquad { b: [b0, -(1.0 + cs) / a0, b0], a: [-2.0 * cs / a0, (1.0 - alpha) / a0], z: [[0.0; 2]; 2] }
    }

    /// Transposed direct form II, channel `c`.
    #[inline]
    fn run(&mut self, c: usize, x: f32) -> f32 {
        let z = &mut self.z[c];
        let y = self.b[0] * x + z[0];
        z[0] = self.b[1] * x - self.a[0] * y + z[1];
        z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

pub struct Eq {
    rate: f32,
    hpf_hz: f32,
    hpf: Biquad,
    db: [f32; 3],
    bands: [Biquad; 3],
}

impl Eq {
    pub fn new(rate: f32) -> Eq {
        Eq { rate, hpf_hz: 0.0, hpf: Biquad::default(), db: [0.0; 3], bands: [Biquad::default(); 3] }
    }

    /// Master high-pass cutoff, Hz (0 = off, bit-for-bit bypass). Keeps filter state while on so
    /// stepping stops during soundcheck does not click.
    pub fn set_hpf(&mut self, hz: f32) {
        let hz = if !hz.is_finite() || hz <= 0.0 { 0.0 } else { hz.clamp(20.0, 400.0) };
        if hz == 0.0 {
            self.hpf_hz = 0.0;
            self.hpf.z = [[0.0; 2]; 2];
            return;
        }
        let z = if self.hpf_hz == 0.0 { [[0.0; 2]; 2] } else { self.hpf.z };
        self.hpf = Biquad::highpass(self.rate, hz);
        self.hpf.z = z;
        self.hpf_hz = hz;
    }

    /// Low, mid and high gain in dB (clamped to ±`RANGE_DB`). Keeps each band's state, so a
    /// change while playing does not click more than the new curve itself.
    pub fn set(&mut self, db: [f32; 3]) {
        // A NaN counts as flat: as a gain it would go into the band's state and stay for good.
        let db = db.map(|d| if d.is_nan() { 0.0 } else { d.clamp(-RANGE_DB, RANGE_DB) });
        let fresh = [Biquad::shelf(self.rate, LOW_HZ, db[0], false), Biquad::bell(self.rate, MID_HZ, db[1], 0.9), Biquad::shelf(self.rate, HIGH_HZ, db[2], true)];
        for (i, (old, new)) in self.bands.iter_mut().zip(fresh).enumerate() {
            let z = if db[i] == 0.0 { [[0.0; 2]; 2] } else { old.z };
            *old = new;
            old.z = z;
        }
        self.db = db;
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.hpf_hz > 0.0 {
            for x in l.iter_mut() {
                *x = self.hpf.run(0, crate::mix::sane(*x));
            }
            for x in r.iter_mut() {
                *x = self.hpf.run(1, crate::mix::sane(*x));
            }
        }
        for (i, band) in self.bands.iter_mut().enumerate() {
            if self.db[i] == 0.0 {
                band.z = [[0.0; 2]; 2];
                continue;
            }
            // `sane`: a NaN or an infinity in the mix would stay in the band's state for good.
            for x in l.iter_mut() {
                *x = band.run(0, crate::mix::sane(*x));
            }
            for x in r.iter_mut() {
                *x = band.run(1, crate::mix::sane(*x));
            }
        }
    }
}

/// Master stereo-to-mono stage right before the limiter: off (stereo, bit-for-bit bypass),
/// equal-level sum `0.5 * (L + R)`, or left-only (`L` to both outputs, for spaced-mic stereo
/// pianos that phase-cancel in `L+R`). Ramps smoothly over ~15 ms so toggling on stage never clicks.
pub struct Mono {
    /// Current 2x2 mix matrix `[l_from_l, l_from_r, r_from_l, r_from_r]`.
    cur: [f32; 4],
    target: [f32; 4],
    step: f32,
}

impl Mono {
    /// Mode codes: 0 = Off (stereo), 1 = Sum (`0.5*(L+R)`), 2 = Left (`L` to both).
    pub const OFF: u8 = 0;
    pub const SUM: u8 = 1;
    pub const LEFT: u8 = 2;

    pub fn new(rate: f32) -> Mono {
        let ramp_samples = (rate * 0.015).max(1.0);
        Mono { cur: [1.0, 0.0, 0.0, 1.0], target: [1.0, 0.0, 0.0, 1.0], step: 1.0 / ramp_samples }
    }

    pub fn set(&mut self, mode: u8) {
        self.target = match mode {
            Self::SUM => [0.5, 0.5, 0.5, 0.5],
            Self::LEFT => [1.0, 0.0, 1.0, 0.0],
            _ => [1.0, 0.0, 0.0, 1.0],
        };
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.cur == [1.0, 0.0, 0.0, 1.0] && self.target == [1.0, 0.0, 0.0, 1.0] {
            return;
        }
        let n = l.len().min(r.len());
        let step = self.step;
        for f in 0..n {
            for i in 0..4 {
                let d = self.target[i] - self.cur[i];
                if d.abs() <= step {
                    self.cur[i] = self.target[i];
                } else {
                    self.cur[i] += d.signum() * step;
                }
            }
            let (xl, xr) = (l[f], r[f]);
            l[f] = xl * self.cur[0] + xr * self.cur[1];
            r[f] = xl * self.cur[2] + xr * self.cur[3];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain_db(eq: &mut Eq, hz: f32) -> f32 {
        let n = 44100;
        let mut l: Vec<f32> = (0..n).map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / 44100.0).sin() * 0.25).collect();
        let mut r = l.clone();
        eq.process(&mut l, &mut r);
        let peak = l[n / 2..].iter().fold(0f32, |m, x| m.max(x.abs()));
        20.0 * (peak / 0.25).log10()
    }

    #[test]
    fn flat_is_bit_for_bit() {
        let mut eq = Eq::new(44100.0);
        eq.set([0.0; 3]);
        let mut l = vec![0.3, -0.2, 0.1];
        let mut r = l.clone();
        eq.process(&mut l, &mut r);
        assert_eq!(l, vec![0.3, -0.2, 0.1]);
    }

    #[test]
    fn each_band_moves_its_own_range() {
        let mut eq = Eq::new(44100.0);
        eq.set([6.0, 0.0, 0.0]);
        assert!((gain_db(&mut eq, 40.0) - 6.0).abs() < 0.5);
        assert!(gain_db(&mut eq, 5000.0).abs() < 0.3);
        let mut eq = Eq::new(44100.0);
        eq.set([0.0, -6.0, 0.0]);
        assert!((gain_db(&mut eq, 1000.0) + 6.0).abs() < 0.3);
        assert!(gain_db(&mut eq, 60.0).abs() < 0.5);
        let mut eq = Eq::new(44100.0);
        eq.set([0.0, 0.0, 6.0]);
        assert!((gain_db(&mut eq, 16000.0) - 6.0).abs() < 0.8);
        assert!(gain_db(&mut eq, 200.0).abs() < 0.3);
    }

    #[test]
    fn garbage_in_leaves_no_nan_and_the_eq_works_on() {
        let mut eq = Eq::new(44100.0);
        eq.set([6.0, -6.0, 6.0]);
        let mut l = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, f32::MAX, -f32::MAX];
        let mut r = l.clone();
        eq.process(&mut l, &mut r);
        let (mut zl, mut zr) = (vec![0.0; 44100], vec![0.0; 44100]);
        eq.process(&mut zl, &mut zr);
        assert!(l.iter().chain(&r).chain(&zl).chain(&zr).all(|v| v.is_finite()), "no NaN or infinity leaves the EQ");
        assert!(zl[22050..].iter().chain(&zr[22050..]).all(|v| v.abs() < 1e-6), "silent again");
        // A setting that is no number counts as flat, and the next real one works.
        eq.set([f32::NAN; 3]);
        let (mut xl, mut xr) = (vec![0.1; 64], vec![0.1; 64]);
        eq.process(&mut xl, &mut xr);
        assert_eq!(xl, vec![0.1; 64]);
        eq.set([6.0, 0.0, 0.0]);
        assert!((gain_db(&mut eq, 40.0) - 6.0).abs() < 0.5);
    }

    #[test]
    fn bypassed_band_clears_state_before_reenabling() {
        let mut eq = Eq::new(44100.0);
        eq.set([12.0, 0.0, 0.0]);
        let (mut l, mut r) = (vec![0.8; 64], vec![0.8; 64]);
        eq.process(&mut l, &mut r);
        // Bypass band 0, then re-enable it on silence: no stale filter energy may emerge.
        eq.set([0.0, 0.0, 0.0]);
        let (mut zl, mut zr) = (vec![0.0; 64], vec![0.0; 64]);
        eq.process(&mut zl, &mut zr);
        eq.set([12.0, 0.0, 0.0]);
        eq.process(&mut zl, &mut zr);
        assert!(zl.iter().chain(&zr).all(|&x| x == 0.0), "stale filter energy leaked: {:?}", &zl[..8]);
    }

    #[test]
    fn hpf_cuts_sub_bass_and_bypasses_when_off() {
        let mut eq = Eq::new(44100.0);
        eq.set_hpf(0.0);
        let (mut l, mut r) = (vec![0.3, -0.2, 0.1], vec![-0.1, 0.4, -0.3]);
        eq.process(&mut l, &mut r);
        assert_eq!(l, vec![0.3, -0.2, 0.1]);
        eq.set_hpf(100.0);
        assert!((gain_db(&mut eq, 100.0) + 3.0).abs() < 0.4, "-3 dB at Butterworth cutoff");
        assert!(gain_db(&mut eq, 30.0) < -18.0, "steep cut below cutoff");
        assert!(gain_db(&mut eq, 1000.0).abs() < 0.2, "passes mids untouched");
    }

    #[test]
    fn mono_sums_or_takes_left_smoothly_and_bypasses_off() {
        let mut m = Mono::new(44100.0);
        let (mut l, mut r) = (vec![0.4, -0.2], vec![-0.4, 0.6]);
        m.process(&mut l, &mut r);
        assert_eq!((l, r), (vec![0.4, -0.2], vec![-0.4, 0.6]), "stereo is bit-for-bit");

        m.set(Mono::SUM);
        let (mut l, mut r) = (vec![0.8; 2048], vec![0.2; 2048]);
        m.process(&mut l, &mut r);
        assert!((l[2047] - 0.5).abs() < 1e-5 && (r[2047] - 0.5).abs() < 1e-5, "settled L+R sum");
        // Smooth ramp: adjacent samples change gently, no step click.
        let max_jump = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_jump < 0.01, "click-free transition: {max_jump}");

        m.set(Mono::LEFT);
        let (mut l, mut r) = (vec![0.7; 2048], vec![-0.7; 2048]);
        m.process(&mut l, &mut r);
        assert!((l[2047] - 0.7).abs() < 1e-5 && (r[2047] - 0.7).abs() < 1e-5, "left-only avoids phase cancel");
    }
}
