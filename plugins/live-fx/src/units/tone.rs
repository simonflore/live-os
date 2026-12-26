// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The units that shape level and tone: compressor, 3-band EQ, amps and the 24 dB filters.
//! Ours.

use super::Ctx;
use crate::dsp::{db, expo, flush, AdaaCubic, AdaaTanh, Biquad, Follower, Shape, Smooth, Svf};
use crate::types::K;

/// A feed-forward compressor, both sides linked so the image never moves. Amount sets the
/// threshold and the ratio together (more is lower and steeper), with a soft knee and some
/// make-up gain of its own.
pub struct Comp {
    fast: bool,
    rate: f32,
    gr: f32,
    level: Smooth,
}

impl Comp {
    pub fn new(rate: f32, fast: bool) -> Comp {
        let mut level = Smooth::new(1.0);
        level.set_time(rate, 20.0);
        Comp { fast, rate, gr: 0.0, level }
    }

    /// Knobs: amount, attack, release, level.
    pub fn process(&mut self, k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let a = k[0].clamp(0.0, 1.0);
        let thr = -36.0 * a;
        let ratio = 1.5 + 6.5 * a;
        let knee = 6.0;
        let att_ms = if self.fast { expo(k[1], 0.05, 4.0) } else { expo(k[1], 1.0, 40.0) };
        let rel_ms = K::Ms(30.0, 800.0).value(k[2]);
        let coef = |ms: f32| (-1.0 / (self.rate * ms * 0.001)).exp();
        let (ca, cr) = (coef(att_ms), coef(rel_ms));
        // Tamed auto-makeup so quiet passages and idle noise don't jump +12 dB at high Amount.
        let makeup = -thr * (1.0 - 1.0 / ratio) * 0.22 + K::Db(12.0).value(k[3]);
        let out_t = db(makeup);
        for n in 0..l.len() {
            let peak = l[n].abs().max(r[n].abs()).max(1e-6);
            let x = 20.0 * peak.log10();
            let over = x - thr;
            // Gain reduction wanted, dB (soft knee).
            let want = if over <= -knee / 2.0 {
                0.0
            } else if over >= knee / 2.0 {
                over * (1.0 - 1.0 / ratio)
            } else {
                let o = over + knee / 2.0;
                (1.0 - 1.0 / ratio) * o * o / (2.0 * knee)
            };
            let c = if want > self.gr { ca } else { cr };
            self.gr = flush(want + (self.gr - want) * c);
            let g = db(-self.gr) * self.level.next(out_t);
            l[n] *= g;
            r[n] *= g;
        }
    }
}

/// Bass and treble shelves and a sweepable mid, then a level.
pub struct Eq {
    rate: f32,
    bq: [[Biquad; 3]; 2],
    level: Smooth,
}

impl Eq {
    pub fn new(rate: f32) -> Eq {
        let mut level = Smooth::new(1.0);
        level.set_time(rate, 20.0);
        Eq { rate, bq: [[Biquad::default(); 3]; 2], level }
    }

    /// Knobs: bass, mid, treble, mid frequency, level.
    pub fn process(&mut self, k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let g = |i: usize| K::Db(15.0).value(k[i]);
        let mid_hz = K::Hz(200.0, 5000.0).value(k[3]);
        for side in &mut self.bq {
            side[0].set(Shape::LowShelf, self.rate, 110.0, 0.707, g(0));
            side[1].set(Shape::Peak, self.rate, mid_hz, 0.9, g(1));
            side[2].set(Shape::HighShelf, self.rate, 7000.0, 0.707, g(2));
        }
        let out = db(K::Db(12.0).value(k[4]));
        for n in 0..l.len() {
            let lv = self.level.next(out);
            for (x, side) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let mut y = *x;
                for b in &mut self.bq[side] {
                    y = b.process(y);
                }
                *x = y * lv;
            }
        }
    }
}

/// An amp model: how hard it drives, how it clips, and its speaker.
struct Model {
    drive_db: f32,
    bias: f32,
    /// Solid state: a harder clip.
    hard: bool,
    hp: f32,
    lp: f32,
    peak: (f32, f32),
}

const MODELS: [Model; 7] = [
    Model { drive_db: 18.0, bias: 0.0, hard: false, hp: 60.0, lp: 9000.0, peak: (2000.0, 0.0) },
    Model { drive_db: 30.0, bias: 0.12, hard: false, hp: 70.0, lp: 5500.0, peak: (2500.0, 3.0) },
    Model { drive_db: 40.0, bias: 0.22, hard: false, hp: 90.0, lp: 4800.0, peak: (1800.0, 4.0) },
    Model { drive_db: 24.0, bias: 0.0, hard: true, hp: 80.0, lp: 6500.0, peak: (3000.0, 2.0) },
    Model { drive_db: 36.0, bias: 0.05, hard: true, hp: 80.0, lp: 6000.0, peak: (2600.0, 3.0) },
    Model { drive_db: 30.0, bias: 0.1, hard: false, hp: 250.0, lp: 4000.0, peak: (1200.0, 4.0) },
    Model { drive_db: 30.0, bias: 0.1, hard: false, hp: 500.0, lp: 3000.0, peak: (1500.0, 5.0) },
];

/// A preamp that clips, a bass/mid/treble stack and a speaker cabinet.
pub struct Amp {
    m: usize,
    rate: f32,
    stack: [[Biquad; 3]; 2],
    cab: [[Biquad; 4]; 2],
    dc: [Biquad; 2],
    soft_sat: [AdaaTanh; 2],
    hard_sat: [AdaaCubic; 2],
    drive: Smooth,
    level: Smooth,
}

impl Amp {
    pub fn new(rate: f32, model: u8) -> Amp {
        let m = (model as usize).min(MODELS.len() - 1);
        let md = &MODELS[m];
        let mut cab = [[Biquad::default(); 4]; 2];
        let mut dc = [Biquad::default(); 2];
        for s in 0..2 {
            cab[s][0].set(Shape::High, rate, md.hp, 0.707, 0.0);
            cab[s][1].set(Shape::Low, rate, md.lp, 0.8, 0.0);
            cab[s][2].set(Shape::Low, rate, md.lp * 1.4, 0.6, 0.0);
            cab[s][3].set(Shape::Peak, rate, md.peak.0, 1.2, md.peak.1);
            dc[s].set(Shape::High, rate, 15.0, 0.707, 0.0);
        }
        let mut drive = Smooth::new(1.0);
        drive.set_time(rate, 20.0);
        let mut level = Smooth::new(1.0);
        level.set_time(rate, 20.0);
        Amp {
            m,
            rate,
            stack: [[Biquad::default(); 3]; 2],
            cab,
            dc,
            soft_sat: [AdaaTanh::new(md.bias); 2],
            hard_sat: [AdaaCubic::new(md.bias); 2],
            drive,
            level,
        }
    }

    /// Knobs: drive, bass, mid, treble, level.
    pub fn process(&mut self, k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let md = &MODELS[self.m];
        let pre = db(k[0].clamp(0.0, 1.0) * md.drive_db);
        // Louder drive is held near the same loudness: the clip, not the level, changes.
        let comp = 1.0 / pre.sqrt();
        for side in &mut self.stack {
            side[0].set(Shape::LowShelf, self.rate, 120.0, 0.707, K::Db(12.0).value(k[1]));
            side[1].set(Shape::Peak, self.rate, 700.0, 0.8, K::Db(12.0).value(k[2]));
            side[2].set(Shape::HighShelf, self.rate, 3000.0, 0.707, K::Db(12.0).value(k[3]));
        }
        // The speaker's presence peak is not a level change: it is taken back out.
        let out = db(K::Db(12.0).value(k[4]) - md.peak.1 * 0.7);
        let off = if md.hard { AdaaCubic::eval(md.bias) } else { md.bias.tanh() };
        for n in 0..l.len() {
            let (g, lv) = (self.drive.next(pre), self.level.next(out * comp.max(0.1)));
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let driven = *x * g + md.bias;
                let shaped = if md.hard { self.hard_sat[s].process(driven) } else { self.soft_sat[s].process(driven) };
                let mut y = self.dc[s].process(shaped - off);
                for b in &mut self.stack[s] {
                    y = b.process(y);
                }
                for b in &mut self.cab[s] {
                    y = b.process(y);
                }
                *x = y * lv;
            }
        }
    }
}

/// A 24 dB low- or high-pass: two state-variable stages, the second resonant, its cutoff
/// moved by the playing's level (Env) and driven before it.
pub struct Filter {
    high: bool,
    rate: f32,
    svf: [[Svf; 2]; 2],
    sat: [AdaaTanh; 2],
    env: Follower,
    cut: Smooth,
}

impl Filter {
    pub fn new(rate: f32, high: bool) -> Filter {
        let mut env = Follower::default();
        env.set(rate, 4.0, 160.0);
        let mut cut = Smooth::new(1000.0);
        cut.set_time(rate, 15.0);
        Filter { high, rate, svf: [[Svf::default(); 2]; 2], sat: [AdaaTanh::default(); 2], env, cut }
    }

    /// Knobs: cutoff, resonance, env (±), drive.
    pub fn process(&mut self, k: &[f32; 6], _ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let base = K::Hz(40.0, 18_000.0).value(k[0]);
        let res = k[1].clamp(0.0, 1.0) * 0.94;
        let env_amt = K::Bi.value(k[2]);
        let drive = db(k[3].clamp(0.0, 1.0) * 24.0);
        let comp = 1.0 / drive.sqrt();
        for n in 0..l.len() {
            let e = (self.env.process(0.5 * (l[n] + r[n])) * 4.0).min(1.0);
            let hz = self.cut.next(base * 2f32.powf(env_amt * e * 4.0)).clamp(20.0, self.rate * 0.45);
            if n % 8 == 0 {
                for side in &mut self.svf {
                    side[0].set(self.rate, hz, 0.0);
                    side[1].set(self.rate, hz, res);
                }
            }
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let d = self.sat[s].process(*x * drive) * comp;
                let (lo1, _, hi1) = self.svf[s][0].process(d);
                let (lo2, _, hi2) = self.svf[s][1].process(if self.high { hi1 } else { lo1 });
                *x = if self.high { hi2 } else { lo2 };
            }
        }
    }
}
