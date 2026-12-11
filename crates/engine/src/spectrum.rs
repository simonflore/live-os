// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The main out's spectrum for the Mixer page: a Hann-windowed FFT over the last 2048 samples,
//! read as 32 bands spaced evenly in octaves from 40 Hz to 16 kHz. Not real-time: the render
//! loop hands samples over a ring and the brain thread analyses them between views.
//!
//! Levels are dBFS of the strongest component in each band, so a full-scale sine reads 0 dB.
//! Bands fall back slowly (`FALL_DB` per reading), like a hardware analyser, and rise at once.

/// Samples per analysis.
pub const SIZE: usize = 2048;
pub const BANDS: usize = 32;
pub const LOW_HZ: f32 = 40.0;
pub const HIGH_HZ: f32 = 16_000.0;
/// The floor shown: anything quieter reads this.
pub const FLOOR_DB: f32 = -90.0;
/// How far a band may fall per reading (about 30 readings a second).
pub const FALL_DB: f32 = 2.5;

pub struct Analyzer {
    rate: f32,
    /// The last `SIZE` samples, oldest first from `pos`.
    hist: Vec<f32>,
    pos: usize,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    shown: [f32; BANDS],
}

/// A band's edges in Hz.
pub fn band_edges(b: usize) -> (f32, f32) {
    let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / BANDS as f32);
    (LOW_HZ * ratio.powi(b as i32), LOW_HZ * ratio.powi(b as i32 + 1))
}

/// The band a frequency falls in, if any.
pub fn band_of(hz: f32) -> Option<usize> {
    (0..BANDS).find(|&b| {
        let (lo, hi) = band_edges(b);
        hz >= lo && hz < hi
    })
}

impl Analyzer {
    pub fn new(rate: f32) -> Analyzer {
        let window = (0..SIZE).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / SIZE as f32).cos()).collect();
        Analyzer { rate, hist: vec![0.0; SIZE], pos: 0, window, re: vec![0.0; SIZE], im: vec![0.0; SIZE], shown: [FLOOR_DB; BANDS] }
    }

    pub fn push(&mut self, x: f32) {
        self.hist[self.pos] = x;
        self.pos = (self.pos + 1) % SIZE;
    }

    /// The bands of the last `SIZE` samples, without the fall-back.
    pub fn raw(&mut self) -> [f32; BANDS] {
        for i in 0..SIZE {
            self.re[i] = self.hist[(self.pos + i) % SIZE] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);
        // A full-scale sine peaks at N/4 through a Hann window.
        let scale = 4.0 / SIZE as f32;
        let mag = |k: usize| (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() * scale;
        let bin_hz = self.rate / SIZE as f32;
        let mut out = [FLOOR_DB; BANDS];
        for (b, o) in out.iter_mut().enumerate() {
            let (lo, hi) = band_edges(b);
            let (k0, k1) = ((lo / bin_hz).ceil() as usize, ((hi / bin_hz).ceil() as usize).min(SIZE / 2));
            // A band narrower than a bin reads the bin nearest its middle.
            let peak = if k1 > k0 { (k0..k1).map(mag).fold(0.0, f32::max) } else { mag((((lo * hi).sqrt() / bin_hz).round() as usize).min(SIZE / 2)) };
            *o = if peak > 0.0 { (20.0 * peak.log10()).max(FLOOR_DB) } else { FLOOR_DB };
        }
        out
    }

    /// The bands as shown: each rises at once and falls at most `FALL_DB` per reading.
    pub fn read(&mut self) -> [f32; BANDS] {
        let raw = self.raw();
        for (s, r) in self.shown.iter_mut().zip(raw) {
            *s = if r >= *s { r } else { (*s - FALL_DB).max(r) };
        }
        self.shown
    }
}

/// In-place iterative radix-2 FFT; `re.len()` must be a power of two.
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * cr - im[b] * ci, re[b] * ci + im[b] * cr);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let nr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = nr;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(a: &mut Analyzer, hz: f32, amp: f32) {
        for i in 0..SIZE {
            a.push(amp * (2.0 * std::f32::consts::PI * hz * i as f32 / 44_100.0).sin());
        }
    }

    #[test]
    fn bands_cover_40_hz_to_16_khz_in_even_steps() {
        assert!((band_edges(0).0 - 40.0).abs() < 0.01);
        assert!((band_edges(BANDS - 1).1 - 16_000.0).abs() < 1.0);
        assert_eq!(band_of(1000.0), Some(17));
        assert_eq!(band_of(20.0), None);
    }

    #[test]
    fn a_full_scale_sine_reads_near_0_db_in_its_band_only() {
        let mut a = Analyzer::new(44_100.0);
        sine(&mut a, 1000.0, 1.0);
        let r = a.raw();
        let b = band_of(1000.0).unwrap();
        assert!(r[b] > -1.5 && r[b] < 0.5, "1 kHz band reads {}", r[b]);
        assert!(r[b - 4] < -40.0 && r[b + 4] < -40.0, "leaks: {} {}", r[b - 4], r[b + 4]);
    }

    #[test]
    fn half_scale_reads_6_db_lower_and_low_bands_are_not_empty() {
        let mut a = Analyzer::new(44_100.0);
        sine(&mut a, 55.0, 1.0);
        let b = band_of(55.0).unwrap();
        let full = a.raw()[b];
        assert!(full > -3.0, "55 Hz at full scale reads {full}");
        sine(&mut a, 55.0, 0.5);
        let half = a.raw()[b];
        assert!((full - half - 6.02).abs() < 0.1, "full {full}, half {half}");
    }

    #[test]
    fn silence_reads_the_floor_and_bands_fall_back_slowly() {
        let mut a = Analyzer::new(44_100.0);
        assert!(a.read().iter().all(|&x| x == FLOOR_DB));
        sine(&mut a, 1000.0, 1.0);
        let b = band_of(1000.0).unwrap();
        let loud = a.read()[b];
        for _ in 0..SIZE {
            a.push(0.0);
        }
        assert!((a.read()[b] - (loud - FALL_DB)).abs() < 1e-3);
    }
}
