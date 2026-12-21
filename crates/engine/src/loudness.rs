// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Perceived loudness, as ITU-R BS.1770 measures it (LUFS): the K-weighting filter the render
//! loop runs on the mix, 100 ms hops of its mean square, 400 ms blocks overlapping by 75%, and
//! the gated integrated loudness over a histogram of those blocks.
//!
//! Ours (2026-12-16, docs/set-levelling.md): Level match measures what each song plays while the
//! player rehearses, so its level can be matched to the rest of the set. A piano's attack peaks
//! high but sounds quieter than a held organ at the same peak, so peaks alone would mislead.
//! The filter's coefficients follow the standard's analog prototypes for any sample rate (as
//! libebur128 does), since the MPC runs at 44.1 kHz and the standard lists them for 48 kHz.

use serde::{Deserialize, Serialize};

/// Hops in a block: 400 ms blocks moved by 100 ms.
pub const HOPS_PER_BLOCK: usize = 4;
/// A block below this is silence, never counted (the standard's absolute gate).
pub const ABSOLUTE_GATE: f32 = -70.0;
/// Blocks this far under the ungated loudness are left out (the standard's relative gate).
pub const RELATIVE_GATE: f32 = -10.0;
/// The histogram's top, LUFS: a louder block counts as this.
pub const HIST_TOP: f32 = 10.0;
/// Histogram bins per dB.
pub const BINS_PER_DB: f32 = 4.0;
const BINS: usize = ((HIST_TOP - ABSOLUTE_GATE) * BINS_PER_DB) as usize;

/// Mean square (left plus right, K-weighted) to LUFS.
pub fn lufs(ms: f64) -> f32 {
    if ms <= 0.0 || !ms.is_finite() {
        return f32::NEG_INFINITY;
    }
    (-0.691 + 10.0 * ms.log10()) as f32
}

/// LUFS to mean square.
pub fn mean_square(lufs: f32) -> f64 {
    10f64.powf((lufs as f64 + 0.691) / 10.0)
}

#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        // Transposed direct form II.
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The K-weighting filter for one channel: a high shelf (the head), then a high pass (RLB).
#[derive(Debug, Clone, Copy)]
struct KChannel {
    shelf: Biquad,
    high: Biquad,
}

impl KChannel {
    fn new(rate: f64) -> KChannel {
        use std::f64::consts::PI;
        let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
        let k = (PI * f0 / rate).tan();
        let vh = 10f64.powf(g / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        let shelf = Biquad {
            b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        };
        let (f0, q) = (38.13547087602444, 0.5003270373238773);
        let k = (PI * f0 / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        let high = Biquad { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0], z: [0.0; 2] };
        KChannel { shelf, high }
    }

    fn run(&mut self, x: f32) -> f64 {
        self.high.run(self.shelf.run(x as f64))
    }
}

/// The render loop's meter: K-weights the mix and gives each 100 ms hop's mean square. No
/// allocation.
pub struct HopMeter {
    /// The filter as it starts, to start again from without working it out (`process`).
    fresh: KChannel,
    ch: [KChannel; 2],
    hop: usize,
    n: usize,
    sum: f64,
    peak: f32,
    /// Some block of this hop was not to be counted.
    spoiled: bool,
}

/// One 100 ms hop: its K-weighted mean square (left plus right) and its sample peak, both as the
/// sound is before the master volume. `ms` is NaN for a hop that is not to be counted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hop {
    pub ms: f32,
    pub peak: f32,
}

impl Default for Hop {
    fn default() -> Hop {
        Hop { ms: f32::NAN, peak: 0.0 }
    }
}

impl HopMeter {
    pub fn new(rate: f32) -> HopMeter {
        let r = rate as f64;
        let k = KChannel::new(r);
        HopMeter { fresh: k, ch: [k, k], hop: (rate / 10.0).round().max(1.0) as usize, n: 0, sum: 0.0, peak: 0.0, spoiled: false }
    }

    /// Takes a block played at master gain `gain` (taken out again, so the knob's position does
    /// not change what is measured). A gain under -40 dB spoils the hop: too little to tell.
    /// Calls `hop` for each hop finished.
    pub fn process(&mut self, l: &[f32], r: &[f32], gain: f32, mut hop: impl FnMut(Hop)) {
        let ok = gain.is_finite() && gain >= 0.01;
        let inv = if ok { 1.0 / gain } else { 0.0 };
        if !ok {
            self.spoiled = true;
        }
        for (&x, &y) in l.iter().zip(r) {
            let (x, y) = (x * inv, y * inv);
            let (a, b) = (self.ch[0].run(x), self.ch[1].run(y));
            if !(a.is_finite() && b.is_finite()) {
                // A NaN in the mix (a plugin's bad block that got through) must not stay in the
                // filter: it starts again, and this hop is not counted.
                self.ch = [self.fresh, self.fresh];
                self.spoiled = true;
            } else {
                self.sum += a * a + b * b;
            }
            self.peak = self.peak.max(x.abs()).max(y.abs());
            self.n += 1;
            if self.n == self.hop {
                let ms = if self.spoiled { f32::NAN } else { (self.sum / self.hop as f64) as f32 };
                hop(Hop { ms, peak: self.peak });
                self.n = 0;
                self.sum = 0.0;
                self.peak = 0.0;
                self.spoiled = !ok;
            }
        }
    }
}

/// Builds 400 ms blocks from hops: each new hop finishes a block with the three before it.
#[derive(Debug, Clone, Default)]
pub struct Blocks {
    last: [f32; HOPS_PER_BLOCK],
    have: usize,
}

impl Blocks {
    /// The block this hop finishes, LUFS, once four countable hops are in a row.
    pub fn push(&mut self, ms: f32) -> Option<f32> {
        if !ms.is_finite() {
            self.have = 0;
            return None;
        }
        self.last.rotate_left(1);
        self.last[HOPS_PER_BLOCK - 1] = ms;
        self.have = (self.have + 1).min(HOPS_PER_BLOCK);
        (self.have == HOPS_PER_BLOCK).then(|| lufs(self.last.iter().map(|&m| m as f64).sum::<f64>() / HOPS_PER_BLOCK as f64))
    }

    /// Starts again: the next block takes only hops from now on.
    pub fn clear(&mut self) {
        self.have = 0;
    }
}

/// The blocks of one measurement counted by loudness (a quarter dB a bin), so the integrated
/// loudness can be gated over any length of playing and two measurements simply add up.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(from = "SparseHist", into = "SparseHist")]
pub struct Hist {
    bins: Vec<u32>,
}

/// As written to a file: only the bins with blocks in them, `[bin, count]`.
#[derive(Serialize, Deserialize)]
struct SparseHist(Vec<(u16, u32)>);

impl From<SparseHist> for Hist {
    fn from(s: SparseHist) -> Hist {
        let mut h = Hist::default();
        for (b, n) in s.0 {
            if (b as usize) < BINS {
                h.grow();
                h.bins[b as usize] = h.bins[b as usize].saturating_add(n);
            }
        }
        h
    }
}

impl From<Hist> for SparseHist {
    fn from(h: Hist) -> SparseHist {
        SparseHist(h.bins.iter().enumerate().filter(|(_, &n)| n > 0).map(|(b, &n)| (b as u16, n)).collect())
    }
}

impl Hist {
    fn grow(&mut self) {
        if self.bins.len() < BINS {
            self.bins.resize(BINS, 0);
        }
    }

    fn centre(b: usize) -> f32 {
        ABSOLUTE_GATE + (b as f32 + 0.5) / BINS_PER_DB
    }

    /// Each bin's mean square, worked out once.
    fn energies() -> &'static [f64; BINS] {
        static E: std::sync::OnceLock<[f64; BINS]> = std::sync::OnceLock::new();
        E.get_or_init(|| std::array::from_fn(|b| mean_square(Hist::centre(b))))
    }

    /// Counts a block of `lufs` (a block under the absolute gate is not counted).
    pub fn add(&mut self, lufs: f32) {
        if !(lufs >= ABSOLUTE_GATE) {
            return;
        }
        self.grow();
        let b = (((lufs.min(HIST_TOP) - ABSOLUTE_GATE) * BINS_PER_DB) as usize).min(BINS - 1);
        self.bins[b] = self.bins[b].saturating_add(1);
    }

    /// Adds another measurement's blocks.
    pub fn merge(&mut self, o: &Hist) {
        if o.bins.is_empty() {
            return;
        }
        self.grow();
        for (a, &b) in self.bins.iter_mut().zip(&o.bins) {
            *a = a.saturating_add(b);
        }
    }

    pub fn blocks(&self) -> u64 {
        self.bins.iter().map(|&n| n as u64).sum()
    }

    /// The time measured with sound, seconds (a block every 100 ms).
    pub fn seconds(&self) -> f32 {
        self.blocks() as f32 / 10.0
    }

    pub fn is_empty(&self) -> bool {
        self.blocks() == 0
    }

    /// The integrated loudness, LUFS: the mean of the blocks over the absolute gate and over the
    /// relative gate under that mean. None without blocks.
    pub fn integrated(&self) -> Option<f32> {
        let e = Self::energies();
        let mean = |from: usize| -> Option<f64> {
            let (mut sum, mut n) = (0.0f64, 0u64);
            for (b, &c) in self.bins.iter().enumerate().skip(from) {
                sum += e[b] * c as f64;
                n += c as u64;
            }
            (n > 0).then(|| sum / n as f64)
        };
        let ungated = lufs(mean(0)?);
        let gate = ungated + RELATIVE_GATE;
        // A bin counts when its centre is at or over the gate.
        let from = (0..BINS).find(|&b| Self::centre(b) >= gate).unwrap_or(BINS);
        mean(from).map(lufs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: f32, freq: f32, amp: f32, secs: f32) -> Vec<f32> {
        (0..(rate * secs) as usize).map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate).sin()).collect()
    }

    fn measure(rate: f32, l: &[f32], r: &[f32], gain: f32) -> Hist {
        let mut m = HopMeter::new(rate);
        let mut b = Blocks::default();
        let mut h = Hist::default();
        for (cl, cr) in l.chunks(64).zip(r.chunks(64)) {
            let (gl, gr): (Vec<f32>, Vec<f32>) = (cl.iter().map(|x| x * gain).collect(), cr.iter().map(|x| x * gain).collect());
            m.process(&gl, &gr, gain, |hop| {
                if let Some(x) = b.push(hop.ms) {
                    h.add(x);
                }
            });
        }
        h
    }

    #[test]
    fn a_full_scale_1k_sine_in_both_channels_is_about_zero_lufs() {
        // BS.1770: a 0 dBFS 997 Hz sine in one channel reads -3.01 LUFS; in both, +0.0.
        for rate in [44100.0, 48000.0] {
            let s = sine(rate, 997.0, 1.0, 5.0);
            let l = measure(rate, &s, &s, 1.0).integrated().unwrap();
            assert!((l - 0.0).abs() < 0.3, "{rate}: {l}");
            let silent = vec![0.0; s.len()];
            let one = measure(rate, &s, &silent, 1.0).integrated().unwrap();
            assert!((one + 3.01).abs() < 0.3, "{rate}: {one}");
        }
    }

    #[test]
    fn twenty_db_down_reads_twenty_lu_lower_and_the_master_gain_is_taken_out() {
        let rate = 44100.0;
        let s = sine(rate, 997.0, 0.1, 4.0);
        let l = measure(rate, &s, &s, 1.0).integrated().unwrap();
        assert!((l + 20.0).abs() < 0.3, "{l}");
        // Played with the knob at -12 dB: measured the same.
        let q = measure(rate, &s, &s, 0.25).integrated().unwrap();
        assert!((q - l).abs() < 0.3, "{q} vs {l}");
    }

    #[test]
    fn low_frequencies_count_less_and_the_head_shelf_counts_highs_more() {
        let rate = 44100.0;
        let low = sine(rate, 40.0, 0.5, 4.0);
        let mid = sine(rate, 997.0, 0.5, 4.0);
        let high = sine(rate, 6000.0, 0.5, 4.0);
        let (low, mid, high) = (measure(rate, &low, &low, 1.0), measure(rate, &mid, &mid, 1.0), measure(rate, &high, &high, 1.0));
        let (low, mid, high) = (low.integrated().unwrap(), mid.integrated().unwrap(), high.integrated().unwrap());
        assert!(low < mid - 0.5, "{low} {mid}");
        assert!(high > mid + 3.0, "{high} {mid}");
    }

    #[test]
    fn silence_and_a_too_low_master_are_not_counted() {
        let rate = 44100.0;
        let silent = vec![0.0; 44100 * 2];
        assert!(measure(rate, &silent, &silent, 1.0).is_empty());
        let s = sine(rate, 997.0, 0.5, 2.0);
        assert!(measure(rate, &s, &s, 0.001).is_empty());
    }

    #[test]
    fn the_relative_gate_leaves_out_the_quiet_part() {
        // 4 s loud, 4 s 30 dB down: the quiet blocks fall under the relative gate.
        let rate = 44100.0;
        let mut s = sine(rate, 997.0, 0.5, 4.0);
        s.extend(sine(rate, 997.0, 0.5 * 0.0316, 4.0));
        let h = measure(rate, &s, &s, 1.0);
        let loud = measure(rate, &sine(rate, 997.0, 0.5, 4.0), &sine(rate, 997.0, 0.5, 4.0), 1.0).integrated().unwrap();
        assert!((h.integrated().unwrap() - loud).abs() < 0.5);
        assert!(h.seconds() > 7.0);
    }

    #[test]
    fn hists_add_up_and_survive_a_file() {
        let mut a = Hist::default();
        a.add(-20.0);
        a.add(-20.0);
        a.add(-90.0);
        a.add(30.0);
        let mut b = Hist::default();
        b.add(-10.0);
        b.merge(&a);
        assert_eq!(b.blocks(), 4);
        let text = serde_json::to_string(&b).unwrap();
        assert!(text.len() < 40, "{text}");
        let back: Hist = serde_json::from_str(&text).unwrap();
        assert_eq!(back, b);
        assert!(Hist::default().integrated().is_none());
        // Bins past the end in a hand-edited file are left out.
        let odd: Hist = serde_json::from_str("[[5000,3],[2,1]]").unwrap();
        assert_eq!(odd.blocks(), 1);
    }

    #[test]
    fn a_nan_spoils_only_its_hop() {
        let rate = 44100.0;
        let mut m = HopMeter::new(rate);
        let mut hops = Vec::new();
        let s = sine(rate, 997.0, 0.5, 0.3);
        let mut bad = s.clone();
        bad[100] = f32::NAN;
        m.process(&bad[..4410], &bad[..4410], 1.0, |h| hops.push(h));
        m.process(&s[..4410], &s[..4410], 1.0, |h| hops.push(h));
        assert_eq!(hops.len(), 2);
        assert!(hops[0].ms.is_nan());
        assert!(hops[1].ms.is_finite() && hops[1].ms > 0.0);
    }
}
