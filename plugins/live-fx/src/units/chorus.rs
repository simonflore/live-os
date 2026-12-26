// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The moving-copy units: phasers, flangers, choruses, the vibe and the string ensemble. Ours.
//! The middle of a Mix knob is the classic sound (dry and wet half and half: the notches of a
//! phaser, the chorus of a vibe); all the way is vibrato.

use super::Ctx;
use crate::dsp::{blend, expo, flush, lin, soft, Ap1, Carve, Lfo, Line, OnePole, Smooth};
use crate::types::K;

fn mixers(rate: f32) -> (Smooth, Smooth) {
    let (mut d, mut w) = (Smooth::new(1.0), Smooth::new(0.0));
    d.set_time(rate, 20.0);
    w.set_time(rate, 20.0);
    (d, w)
}

/// Phaser: 4 or 8 first-order allpasses swept by an LFO, with feedback.
pub struct Phaser {
    stages: usize,
    rate: f32,
    ap: [[Ap1; 8]; 2],
    fb: [f32; 2],
    lfo: Lfo,
    dry: Smooth,
    wet: Smooth,
}

impl Phaser {
    pub fn new(rate: f32, stages: u8) -> Phaser {
        let (dry, wet) = mixers(rate);
        Phaser { stages: (stages as usize).clamp(2, 8), rate, ap: [[Ap1::default(); 8]; 2], fb: [0.0; 2], lfo: Lfo::default(), dry, wet }
    }

    /// Knobs: rate, depth, feedback, mix.
    pub fn process(&mut self, k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let hz = ctx.hz(K::Rate(0.05, 8.0), k[0]);
        let depth = k[1].clamp(0.0, 1.0);
        let fb = k[2].clamp(0.0, 1.0) * 0.8;
        let (lo, hi) = if self.stages > 4 { (100.0, 4000.0) } else { (180.0, 2500.0) };
        let (dt, wt) = blend(k[3]);
        let mut a = [0.0f32; 2];
        for n in 0..l.len() {
            self.lfo.step(hz, self.rate);
            if n % 4 == 0 {
                for (s, c) in a.iter_mut().enumerate() {
                    let p = 0.5 + 0.5 * depth * self.lfo.sin(s as f32 * 0.25);
                    *c = Ap1::coef(self.rate, expo(p, lo, hi));
                }
            }
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let mut y = *x + self.fb[s] * fb;
                for ap in self.ap[s].iter_mut().take(self.stages) {
                    y = ap.process(y, a[s]);
                }
                self.fb[s] = flush(y);
                *x = *x * dg + y * wg;
            }
        }
    }
}

/// Flanger: a short delay swept by an LFO around Manual, fed back (either polarity).
pub struct Flanger {
    stereo: bool,
    rate: f32,
    line: [Line; 2],
    fb: [f32; 2],
    lfo: Lfo,
    base: Smooth,
    dry: Smooth,
    wet: Smooth,
}

impl Flanger {
    pub fn new(c: &mut Carve, rate: f32, stereo: bool) -> Flanger {
        let n = (0.02 * rate) as usize + 8;
        let (dry, wet) = mixers(rate);
        let mut base = Smooth::new(2.0);
        base.set_time(rate, 40.0);
        Flanger { stereo, rate, line: [c.line(n), c.line(n)], fb: [0.0; 2], lfo: Lfo::default(), base, dry, wet }
    }

    /// Knobs: rate, depth, feedback (±), manual, mix.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let hz = ctx.hz(K::Rate(0.05, 5.0), k[0]);
        let depth = k[1].clamp(0.0, 1.0) * 0.9;
        let fb = K::Bi.value(k[2]) * 0.9;
        let manual = lin(k[3], 0.4, 7.0);
        let (dt, wt) = blend(k[4]);
        let ms = 0.001 * self.rate;
        for n in 0..l.len() {
            self.lfo.step(hz, self.rate);
            let b = self.base.next(manual);
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let off = if self.stereo && s == 1 { 0.25 } else { 0.0 };
                let d = (b * (1.0 + depth * self.lfo.tri(off))).max(0.1) * ms;
                let y = self.line[s].tap_cubic(pool, d + 2.0);
                self.line[s].push(pool, flush(*x + y * fb));
                self.fb[s] = y;
                *x = *x * dg + y * wg;
            }
        }
    }
}

/// Chorus: two voices a side (Analog: one, darker and rounder), each a delay swept slowly.
pub struct Chorus {
    analog: bool,
    rate: f32,
    line: [Line; 2],
    lp: [OnePole; 2],
    /// High-pass on the wet chorus voice (120 Hz) so bass stays punchy and avoids +3 dB low swell.
    hp: [OnePole; 2],
    lfo: Lfo,
    dry: Smooth,
    wet: Smooth,
}

impl Chorus {
    pub fn new(c: &mut Carve, rate: f32, analog: bool) -> Chorus {
        let n = (0.04 * rate) as usize + 8;
        let mut lp = [OnePole::default(); 2];
        let mut hp = [OnePole::default(); 2];
        for f in &mut lp {
            f.set(rate, if analog { 5000.0 } else { 14_000.0 });
        }
        for f in &mut hp {
            f.set(rate, 120.0);
        }
        let (dry, wet) = mixers(rate);
        Chorus { analog, rate, line: [c.line(n), c.line(n)], lp, hp, lfo: Lfo::default(), dry, wet }
    }

    /// Knobs: rate, depth, mix.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let hz = K::Hz(0.1, 6.0).value(k[0]);
        let depth_ms = k[1].clamp(0.0, 1.0) * if self.analog { 3.0 } else { 4.0 };
        let (dt, wt) = blend(k[2]);
        let ms = 0.001 * self.rate;
        for n in 0..l.len() {
            self.lfo.step(hz, self.rate);
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                self.line[s].push(pool, *x);
                let off = s as f32 * 0.5;
                let y = if self.analog {
                    let d = (6.0 + depth_ms * (0.5 + 0.5 * self.lfo.tri(off))) * ms;
                    soft(self.lp[s].lp(self.line[s].tap_cubic(pool, d)))
                } else {
                    let d1 = (7.0 + depth_ms * (0.5 + 0.5 * self.lfo.sin(off))) * ms;
                    let d2 = (11.0 + depth_ms * (0.5 + 0.5 * self.lfo.sin(off + 0.33))) * ms;
                    0.7 * (self.line[s].tap_cubic(pool, d1) + self.line[s].tap_cubic(pool, d2))
                };
                let y = self.hp[s].hp(y);
                *x = *x * dg + y * wg;
            }
        }
    }
}

/// The vibe: four allpasses at staggered points, all pulled by one lamp-like LFO (quick to rise,
/// slow to fall), so the sweep throbs rather than glides.
pub struct Vibe {
    stereo: bool,
    rate: f32,
    ap: [[Ap1; 4]; 2],
    lfo: Lfo,
    dry: Smooth,
    wet: Smooth,
}

const VIBE_HZ: [f32; 4] = [60.0, 160.0, 420.0, 900.0];

impl Vibe {
    pub fn new(rate: f32, stereo: bool) -> Vibe {
        let (dry, wet) = mixers(rate);
        Vibe { stereo, rate, ap: [[Ap1::default(); 4]; 2], lfo: Lfo::default(), dry, wet }
    }

    /// Knobs: rate, depth, mix.
    pub fn process(&mut self, k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let hz = K::Hz(0.3, 10.0).value(k[0]);
        let depth = k[1].clamp(0.0, 1.0);
        let (dt, wt) = blend(k[2]);
        let mut a = [[0.0f32; 4]; 2];
        for n in 0..l.len() {
            self.lfo.step(hz, self.rate);
            if n % 4 == 0 {
                for (s, side) in a.iter_mut().enumerate() {
                    let off = if self.stereo { s as f32 * 0.15 } else { 0.0 };
                    let lamp = (0.5 + 0.5 * self.lfo.sin(off)).powf(1.7);
                    for (i, c) in side.iter_mut().enumerate() {
                        *c = Ap1::coef(self.rate, VIBE_HZ[i] * 2f32.powf(depth * 3.5 * lamp));
                    }
                }
            }
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let mut y = *x;
                for (i, ap) in self.ap[s].iter_mut().enumerate() {
                    y = ap.process(y, a[s][i]);
                }
                *x = *x * dg + y * wg;
            }
        }
    }
}

/// The string ensemble: three delays a side, each moved by a slow and a fast sine a third of a
/// turn apart, the lush wobble of the old string machines.
pub struct Ensemble {
    stereo: bool,
    rate: f32,
    line: [Line; 2],
    slow: Lfo,
    fast: Lfo,
    dry: Smooth,
    wet: Smooth,
}

impl Ensemble {
    pub fn new(c: &mut Carve, rate: f32, stereo: bool) -> Ensemble {
        let n = (0.03 * rate) as usize + 8;
        let (dry, wet) = mixers(rate);
        Ensemble { stereo, rate, line: [c.line(n), c.line(n)], slow: Lfo::default(), fast: Lfo::default(), dry, wet }
    }

    /// Knobs: rate, depth, mix.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let hz = K::Hz(0.1, 6.0).value(k[0]);
        let depth = k[1].clamp(0.0, 1.0);
        let (dt, wt) = blend(k[2]);
        let ms = 0.001 * self.rate;
        for n in 0..l.len() {
            self.slow.step(hz, self.rate);
            self.fast.step(hz * 8.0, self.rate);
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            let mono = 0.5 * (l[n] + r[n]);
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                self.line[s].push(pool, if self.stereo { *x } else { mono });
                let off = if self.stereo && s == 1 { 1.0 / 6.0 } else { 0.0 };
                let mut y = 0.0;
                for v in 0..3 {
                    let p = v as f32 / 3.0 + off;
                    let d = 10.0 + depth * (2.0 * self.slow.sin(p) + 0.3 * self.fast.sin(p));
                    y += self.line[s].tap_cubic(pool, d * ms);
                }
                *x = *x * dg + y * 0.5 * wg;
            }
        }
    }
}
