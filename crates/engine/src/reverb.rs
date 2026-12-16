// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The reverb FX unit: a Schroeder-Moorer reverb in the Freeverb layout (eight damped feedback
//! combs in parallel, then four allpasses, per channel, the right channel's delays a little
//! longer for width). Ours: the tunings are Freeverb's public-domain ones, scaled from 44.1 kHz.
//! It takes the layers' reverb sends and returns only the wet sound.

const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;
/// Input scaling, as Freeverb: eight combs summed would otherwise be far louder than the send.
const INPUT_GAIN: f32 = 0.015;

struct Comb {
    buf: Vec<f32>,
    i: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Comb {
        Comb { buf: vec![0.0; len.max(1)], i: 0, store: 0.0 }
    }
    #[inline]
    fn process(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let y = self.buf[self.i];
        self.store = y * (1.0 - damp) + self.store * damp;
        self.buf[self.i] = x + self.store * feedback;
        self.i = (self.i + 1) % self.buf.len();
        y
    }
}

struct Allpass {
    buf: Vec<f32>,
    i: usize,
}

impl Allpass {
    fn new(len: usize) -> Allpass {
        Allpass { buf: vec![0.0; len.max(1)], i: 0 }
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.i];
        self.buf[self.i] = x + b * 0.5;
        self.i = (self.i + 1) % self.buf.len();
        b - x
    }
}

pub struct Reverb {
    combs: [Vec<Comb>; 2],
    allpasses: [Vec<Allpass>; 2],
    feedback: f32,
    damp: f32,
}

impl Reverb {
    pub fn new(rate: f32) -> Reverb {
        let scale = |n: usize| (n as f32 * rate / 44_100.0) as usize;
        let side = |extra: usize| -> (Vec<Comb>, Vec<Allpass>) {
            (COMBS.iter().map(|&n| Comb::new(scale(n + extra))).collect(), ALLPASSES.iter().map(|&n| Allpass::new(scale(n + extra))).collect())
        };
        let (cl, al) = side(0);
        let (cr, ar) = side(SPREAD);
        let mut r = Reverb { combs: [cl, cr], allpasses: [al, ar], feedback: 0.0, damp: 0.0 };
        r.set(0.5);
        r
    }

    /// Decay, 0..=1: from a small room to a long hall. Ours: Freeverb's room size and damping
    /// moved together (a longer tail is also a darker one).
    pub fn set(&mut self, decay: f32) {
        if decay.is_nan() {
            return; // a NaN would go into the feedback and stay in the combs for good
        }
        let d = decay.clamp(0.0, 1.0);
        self.feedback = 0.7 + 0.28 * d;
        self.damp = 0.5 - 0.3 * d;
    }

    /// Empties its tail: what it held rings no more. No allocation.
    pub fn clear(&mut self) {
        for c in self.combs.iter_mut().flatten() {
            c.buf.fill(0.0);
            c.store = 0.0;
        }
        for a in self.allpasses.iter_mut().flatten() {
            a.buf.fill(0.0);
        }
    }

    /// Adds the wet sound of `in_*` (the summed sends) to `out_*`, scaled by `level`.
    pub fn process(&mut self, in_l: &[f32], in_r: &[f32], level: f32, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = in_l.len().min(in_r.len()).min(out_l.len()).min(out_r.len());
        let level = if level.is_finite() { level } else { 0.0 };
        let (fb, damp) = (self.feedback, self.damp);
        for i in 0..n {
            // `sane`: a NaN or an infinity on the sends would ring in the combs for good, and
            // reach the output even at level 0.
            let x = crate::mix::sane(in_l[i] + in_r[i]) * INPUT_GAIN;
            for (ch, out) in [(0usize, &mut out_l[i]), (1, &mut out_r[i])] {
                let mut acc = 0.0;
                for c in &mut self.combs[ch] {
                    acc += c.process(x, fb, damp);
                }
                for a in &mut self.allpasses[ch] {
                    acc = a.process(acc);
                }
                *out += acc * level;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleared_it_rings_no_more() {
        let mut r = Reverb::new(44_100.0);
        let mut x = vec![0.0; 512];
        x[0] = 1.0;
        let (mut l, mut rr) = (vec![0.0; 512], vec![0.0; 512]);
        r.process(&x, &x, 1.0, &mut l, &mut rr);
        r.clear();
        let z = vec![0.0; 4096];
        let (mut l, mut rr) = (vec![0.0; 4096], vec![0.0; 4096]);
        r.process(&z, &z, 1.0, &mut l, &mut rr);
        assert!(l.iter().chain(&rr).all(|&v| v == 0.0));
    }

    fn tail(decay: f32) -> (f32, f32) {
        let mut r = Reverb::new(44_100.0);
        r.set(decay);
        let n = 44_100 * 3;
        let mut x = vec![0.0; n];
        x[0] = 1.0;
        let (mut l, mut rr) = (vec![0.0; n], vec![0.0; n]);
        r.process(&x, &x, 1.0, &mut l, &mut rr);
        let energy = |a: &[f32]| a.iter().map(|v| v * v).sum::<f32>();
        (energy(&l[..44_100 / 2]), energy(&l[44_100 * 2..]))
    }

    #[test]
    fn an_impulse_rings_and_dies_away_longer_with_more_decay() {
        let (early_short, late_short) = tail(0.0);
        let (_, late_long) = tail(1.0);
        assert!(early_short > 0.0, "it sounds");
        assert!(late_short < early_short * 1e-3, "a small room is gone after 2 s");
        assert!(late_long > late_short * 10.0, "a hall still rings");
        assert!(late_long.is_finite());
    }

    #[test]
    fn silence_in_silence_out_and_nothing_without_level() {
        let mut r = Reverb::new(44_100.0);
        let z = vec![0.0; 512];
        let (mut l, mut rr) = (vec![0.0; 512], vec![0.0; 512]);
        r.process(&z, &z, 1.0, &mut l, &mut rr);
        assert!(l.iter().chain(&rr).all(|&v| v == 0.0));
        let mut x = vec![0.0; 512];
        x[0] = 1.0;
        r.process(&x, &x, 0.0, &mut l, &mut rr);
        assert!(l.iter().chain(&rr).all(|&v| v == 0.0));
    }

    #[test]
    fn garbage_in_leaves_no_nan_and_the_tail_dies_away() {
        let mut r = Reverb::new(44_100.0);
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, f32::MAX, -f32::MAX];
        let (mut l, mut rr) = (vec![0.0; bad.len()], vec![0.0; bad.len()]);
        // Level 0 too: a NaN times 0 is still a NaN.
        r.process(&bad, &bad, 0.0, &mut l, &mut rr);
        r.process(&bad, &bad, 1.0, &mut l, &mut rr);
        r.set(f32::NAN); // a setting that is no number leaves the decay as it was
        let n = 44_100 * 8;
        let z = vec![0.0; n];
        let (mut tl, mut tr) = (vec![0.0; n], vec![0.0; n]);
        r.process(&z, &z, 1.0, &mut tl, &mut tr);
        assert!(l.iter().chain(&rr).chain(&tl).chain(&tr).all(|v| v.is_finite()), "no NaN or infinity leaves the reverb");
        assert!(tl[n - 4410..].iter().chain(&tr[n - 4410..]).all(|v| v.abs() < 1e-4), "silent again after 8 s");
    }

    #[test]
    fn mismatched_slices_do_not_panic() {
        let mut r = Reverb::new(44_100.0);
        let in_l = [0.5; 32];
        let in_r = [0.5; 12];
        let mut out_l = [0.0; 8];
        let mut out_r = [0.0; 24];
        r.process(&in_l, &in_r, 1.0, &mut out_l, &mut out_r);
        r.process(&in_l, &in_r, f32::NAN, &mut out_l, &mut out_r);
        assert!(out_l.iter().chain(&out_r).all(|v| v.is_finite()));
    }
}
