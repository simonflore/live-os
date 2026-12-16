// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The level and wah units: auto-pan, tremolo, ring modulator, auto-wah, wah and pump. Ours.
//! Their rates follow the tempo when the unit's clock is on. A pedal type's Pedal knob is
//! meant for the expression pedal or a Q-Link.

use super::Ctx;
use crate::dsp::{blend, expo, soft, Follower, Lfo, Smooth, Svf};
use crate::types::K;
use std::f32::consts::{FRAC_PI_4, SQRT_2, TAU};

const LFO_RATE: K = K::Rate(0.1, 12.0);

/// A sine, or one pushed towards a square ("hard"), -1..1.
#[inline]
fn shape(lfo: &Lfo, offset: f32, hard: bool) -> f32 {
    let s = lfo.sin(offset);
    if hard {
        soft(3.0 * s) / soft(3.0)
    } else {
        s
    }
}

/// Auto-pan and tremolo.
pub struct Wave {
    pan: bool,
    hard: bool,
    rate: f32,
    lfo: Lfo,
    depth: Smooth,
}

impl Wave {
    pub fn new(rate: f32, pan: bool, hard: bool) -> Wave {
        let mut depth = Smooth::new(0.0);
        depth.set_time(rate, 20.0);
        Wave { pan, hard, rate, lfo: Lfo::default(), depth }
    }

    /// Knobs: rate, depth.
    pub fn process(&mut self, k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let hz = ctx.hz(LFO_RATE, k[0]);
        let dt = k[1].clamp(0.0, 1.0);
        for n in 0..l.len() {
            self.lfo.step(hz, self.rate);
            let d = self.depth.next(dt);
            let w = shape(&self.lfo, 0.0, self.hard);
            if self.pan {
                // Equal power, the middle at unity.
                let a = (d * w + 1.0) * FRAC_PI_4;
                l[n] *= a.cos() * SQRT_2;
                r[n] *= a.sin() * SQRT_2;
            } else {
                let g = 1.0 - d * (0.5 - 0.5 * w);
                l[n] *= g;
                r[n] *= g;
            }
        }
    }
}

/// A ring modulator: the sound times a sine; stereo puts the right side's sine a quarter turn
/// on.
pub struct Ring {
    stereo: bool,
    rate: f32,
    phase: f32,
    hz: Smooth,
    dry: Smooth,
    wet: Smooth,
}

impl Ring {
    pub fn new(rate: f32, stereo: bool) -> Ring {
        let mut hz = Smooth::new(200.0);
        hz.set_time(rate, 30.0);
        let (mut dry, mut wet) = (Smooth::new(1.0), Smooth::new(0.0));
        dry.set_time(rate, 20.0);
        wet.set_time(rate, 20.0);
        Ring { stereo, rate, phase: 0.0, hz, dry, wet }
    }

    /// Knobs: frequency, mix.
    pub fn process(&mut self, k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let target = K::Hz(20.0, 2000.0).value(k[0]);
        let (dt, wt) = blend(k[1]);
        for n in 0..l.len() {
            self.phase += self.hz.next(target) / self.rate;
            self.phase -= self.phase.floor();
            let (s, c) = (TAU * self.phase).sin_cos();
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            l[n] = l[n] * dg + l[n] * s * wg;
            r[n] = r[n] * dg + r[n] * if self.stereo { c } else { s } * wg;
        }
    }
}

/// The wahs: a resonant band-pass (Cry, the wahs) or low-pass (Envelope) moved by the playing's
/// level, an LFO, or the Pedal knob.
pub struct Wah {
    mode: WahMode,
    rate: f32,
    svf: [Svf; 2],
    env: Follower,
    lfo: Lfo,
    pos: Smooth,
    dry: Smooth,
    wet: Smooth,
}

#[derive(Clone, Copy, PartialEq)]
pub enum WahMode {
    Cry,
    Envelope,
    Lfo,
    Pedal,
}

impl Wah {
    pub fn new(rate: f32, mode: WahMode) -> Wah {
        let mut env = Follower::default();
        env.set(rate, 3.0, 120.0);
        let mut pos = Smooth::new(0.5);
        pos.set_time(rate, 12.0);
        let (mut dry, mut wet) = (Smooth::new(0.0), Smooth::new(1.0));
        dry.set_time(rate, 20.0);
        wet.set_time(rate, 20.0);
        Wah { mode, rate, svf: [Svf::default(); 2], env, lfo: Lfo::default(), pos, dry, wet }
    }

    /// Knobs: auto-wahs sens, freq, resonance, mix; LFO wah rate, depth, resonance, mix; pedal
    /// wah pedal, resonance, mix.
    pub fn process(&mut self, k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let (res_k, mix_k) = match self.mode {
            WahMode::Pedal => (k[1], k[2]),
            _ => (k[2], k[3]),
        };
        let res = 0.3 + 0.65 * res_k.clamp(0.0, 1.0);
        let (dt, wt) = blend(mix_k);
        let sens = expo(k[0], 1.0, 40.0);
        let hz = ctx.hz(K::Rate(0.1, 10.0), k[0]);
        for n in 0..l.len() {
            let m = 0.5 * (l[n] + r[n]);
            let (lo, hi, low_pass) = match self.mode {
                WahMode::Cry => {
                    let e = (self.env.process(m) * sens).min(1.0);
                    let base = expo(k[1], 250.0, 1200.0);
                    (base, base * 8.0, e)
                }
                WahMode::Envelope => {
                    let e = (self.env.process(m) * sens).min(1.0);
                    let base = expo(k[1], 150.0, 1500.0);
                    (base, base * 22.0, e)
                }
                WahMode::Lfo => {
                    self.lfo.step(hz, self.rate);
                    (350.0, 2200.0, 0.5 + 0.5 * k[1].clamp(0.0, 1.0) * self.lfo.sin(0.0))
                }
                WahMode::Pedal => (350.0, 2200.0, k[0].clamp(0.0, 1.0)),
            };
            let p = self.pos.next(low_pass);
            if n % 4 == 0 {
                let f = lo * (hi / lo).powf(p);
                for s in &mut self.svf {
                    s.set(self.rate, f, res);
                }
            }
            let kk = 2.0 - 1.96 * res;
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            for (x, s) in [(&mut l[n], 0), (&mut r[n], 1)] {
                let (low, band, _) = self.svf[s].process(*x);
                let w = if self.mode == WahMode::Envelope { low } else { band * kk * 3.0 };
                *x = *x * dg + w * wg;
            }
        }
    }
}

/// Pump: the level ducks and swells back, once a cycle (a sidechain's pumping, without the
/// kick), or as far as the Pedal knob says.
pub struct Pump {
    pedal: bool,
    rate: f32,
    lfo: Lfo,
    gain: Smooth,
}

impl Pump {
    pub fn new(rate: f32, pedal: bool) -> Pump {
        let mut gain = Smooth::new(1.0);
        gain.set_time(rate, if pedal { 15.0 } else { 3.0 });
        Pump { pedal, rate, lfo: Lfo::default(), gain }
    }

    /// Knobs: rate, depth, shape; or pedal, depth.
    pub fn process(&mut self, k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let depth = k[1].clamp(0.0, 1.0);
        let curve = expo(k[2], 0.5, 6.0);
        let hz = ctx.hz(K::Rate(0.25, 8.0), k[0]);
        for n in 0..l.len() {
            let target = if self.pedal {
                1.0 - depth * k[0].clamp(0.0, 1.0)
            } else {
                self.lfo.step(hz, self.rate);
                1.0 - depth * (1.0 - self.lfo.phase).powf(curve)
            };
            let g = self.gain.next(target);
            l[n] *= g;
            r[n] *= g;
        }
    }
}
