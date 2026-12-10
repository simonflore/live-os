// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Tempo detection on import, for Grid and later Stretch: the onset curve's autocorrelation over
//! 70-180 BPM; a loop whose length is a whole number of bars at about that tempo snaps to it.

use crate::chop::{onset_curve, HOP};

pub fn detect(mono: &[f32], rate: u32) -> Option<f32> {
    let d = onset_curve(mono);
    if d.len() < 64 {
        return None;
    }
    let hop_s = HOP as f32 / rate as f32;
    let lag_of = |bpm: f32| 60.0 / bpm / hop_s;
    let (lo, hi) = (lag_of(180.0).floor() as usize, lag_of(70.0).ceil() as usize);
    if hi + 1 >= d.len() {
        return None;
    }
    let mean = d.iter().sum::<f32>() / d.len() as f32;
    let x: Vec<f32> = d.iter().map(|v| v - mean).collect();
    let ac = |lag: usize| -> f32 { (0..x.len() - lag).map(|i| x[i] * x[i + lag]).sum::<f32>() / (x.len() - lag) as f32 };
    let vals: Vec<(usize, f32)> = (lo..=hi).map(|l| (l, ac(l))).collect();
    let &(best, top) = vals.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    if top <= 0.0 {
        return None;
    }
    // Parabolic refinement around the peak.
    let (a, c) = (ac(best - 1), ac(best + 1));
    let den = a - 2.0 * top + c;
    let off = if den.abs() > 1e-12 { 0.5 * (a - c) / den } else { 0.0 };
    let mut bpm = 60.0 / ((best as f32 + off.clamp(-0.5, 0.5)) * hop_s);
    // A loop of a whole number of bars: take the exact tempo that fits.
    let secs = mono.len() as f32 / rate as f32;
    let beats = (secs * bpm / 60.0).round();
    if beats >= 4.0 && beats % 4.0 == 0.0 {
        let exact = beats * 60.0 / secs;
        if (exact - bpm).abs() / bpm < 0.03 {
            bpm = exact;
        }
    }
    Some((bpm * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chop::tests::hits;

    #[test]
    fn finds_a_steady_beat() {
        let rate = 44100;
        // 120 BPM: a hit every 0.5 s for 4 s (two bars), alternating loud and soft.
        let at: Vec<(f32, f32)> = (0..8).map(|k| (k as f32 * 0.5, if k % 2 == 0 { 0.9 } else { 0.5 })).collect();
        let v = hits(rate, 4.0, &at);
        let bpm = detect(&v, rate).unwrap();
        assert!((bpm - 120.0).abs() < 0.5, "{bpm}");
    }

    #[test]
    fn silence_has_no_tempo() {
        assert_eq!(detect(&vec![0.0; 44100 * 2], 44100), None);
    }
}
