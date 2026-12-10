// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Clean: what the tools do to a slice when it is rendered for playing, plus the analysis
//! behind Silence and Normalize.

use crate::meta::Clean;
use crate::Audio;

/// Normalize aims here (dBFS peak), leaving room for inter-sample peaks.
pub const NORMALIZE_DB: f32 = -0.3;
/// Silence counts as below this (dBFS).
pub const SILENCE_DB: f32 = -50.0;

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn gain_to_db(g: f32) -> f32 {
    if g <= 0.0 { -120.0 } else { 20.0 * g.log10() }
}

/// The first and last frame (end exclusive) in `a..b` louder than `SILENCE_DB`, padded by 5 ms on
/// each side so an attack isn't clipped. All silent: `(a, a)`.
pub fn silence_bounds(audio: &Audio, a: usize, b: usize) -> (usize, usize) {
    let thr = db_to_gain(SILENCE_DB);
    let b = b.min(audio.frames());
    let loud = |i: usize| audio.chans.iter().any(|c| c[i].abs() > thr);
    let Some(first) = (a..b).find(|&i| loud(i)) else { return (a, a) };
    let last = (a..b).rev().find(|&i| loud(i)).unwrap_or(first);
    let pad = audio.rate as usize / 200;
    (first.saturating_sub(pad).max(a), (last + 1 + pad).min(b))
}

/// Render frames `a..b` of `audio` with `clean`: mono, reverse, normalize and gain, then fades.
pub fn render(audio: &Audio, a: usize, b: usize, clean: &Clean) -> Audio {
    let b = b.min(audio.frames());
    let a = a.min(b);
    let mut chans: Vec<Vec<f32>> = if clean.mono && audio.channels() > 1 {
        let n = audio.channels() as f32;
        vec![(a..b).map(|i| audio.chans.iter().map(|c| c[i]).sum::<f32>() / n).collect()]
    } else {
        audio.chans.iter().map(|c| c[a..b].to_vec()).collect()
    };
    if clean.reverse {
        chans.iter_mut().for_each(|c| c.reverse());
    }
    let mut out = Audio { rate: audio.rate, chans };
    let mut g = db_to_gain(clean.gain_db);
    if clean.normalize {
        let p = out.peak(0, out.frames());
        if p > 1e-6 {
            g *= db_to_gain(NORMALIZE_DB) / p;
        }
    }
    let n = out.frames();
    let fi = (clean.fade_in as usize).min(n);
    let fo = (clean.fade_out as usize).min(n);
    for c in out.chans.iter_mut() {
        for (i, v) in c.iter_mut().enumerate() {
            let mut k = g;
            if i < fi {
                k *= fade(i as f32 / fi as f32);
            }
            if n - i <= fo {
                k *= fade((n - i - 1) as f32 / fo as f32);
            }
            *v *= k;
        }
    }
    out
}

/// A quarter-sine fade shape: 0 at the start, 1 at the end, gentle at both.
fn fade(t: f32) -> f32 {
    (t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Audio {
        Audio::new(44100, vec![(0..n).map(|i| i as f32 / n as f32 * 0.5).collect(), vec![0.1; n]])
    }

    #[test]
    fn silence_bounds_find_the_sound_with_a_little_pad() {
        let mut c = vec![0.0f32; 44100];
        for v in c[10000..20000].iter_mut() {
            *v = 0.5;
        }
        let a = Audio::new(44100, vec![c]);
        let (s, e) = silence_bounds(&a, 0, 44100);
        assert_eq!(s, 10000 - 220);
        assert_eq!(e, 20000 + 220);
        assert_eq!(silence_bounds(&Audio::new(44100, vec![vec![0.0; 100]]), 0, 100), (0, 0));
    }

    #[test]
    fn normalize_reaches_minus_point_three_then_gain_applies() {
        let a = ramp(1000);
        let r = render(&a, 0, 1000, &Clean { normalize: true, ..Default::default() });
        assert!((gain_to_db(r.peak(0, 1000)) - NORMALIZE_DB).abs() < 0.01);
        let r = render(&a, 0, 1000, &Clean { normalize: true, gain_db: -6.0, ..Default::default() });
        assert!((gain_to_db(r.peak(0, 1000)) - (NORMALIZE_DB - 6.0)).abs() < 0.01);
    }

    #[test]
    fn reverse_mono_and_fades() {
        let a = ramp(1000);
        let r = render(&a, 100, 200, &Clean { reverse: true, mono: true, ..Default::default() });
        assert_eq!(r.channels(), 1);
        assert_eq!(r.frames(), 100);
        assert!(r.chans[0][0] > r.chans[0][99]);
        let r = render(&a, 0, 1000, &Clean { fade_in: 100, fade_out: 100, ..Default::default() });
        assert_eq!(r.chans[1][0], 0.0);
        assert_eq!(r.chans[1][999], 0.0);
        assert!((r.chans[1][500] - 0.1).abs() < 1e-6);
        assert!(r.chans[1][50] > 0.0 && r.chans[1][50] < 0.1);
    }
}
