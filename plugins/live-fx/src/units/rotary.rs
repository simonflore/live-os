// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The rotary speaker and its two rotors alone (Spin). Ours: a crossover at 800 Hz splits the
//! sound between a horn and a drum; each rotor is a delay whose length follows the rotor's angle
//! (the Doppler shift of a moving source) and a level that follows it too (the source turning
//! away), heard by two microphones on opposite sides. The rotors speed up and slow down with
//! their own inertia, the horn quickly, the heavy drum slowly; Stop lets them coast to rest.

use super::Ctx;
use crate::dsp::{blend, db, expo, AdaaTanh, Biquad, Carve, Line, Shape, Smooth};
use crate::types::K;
use std::f32::consts::TAU;

/// Slow and fast, Hz: horn, drum.
const HORN_HZ: (f32, f32) = (0.83, 6.7);
const DRUM_HZ: (f32, f32) = (0.67, 5.6);
/// Inertia: seconds to get most of the way to a new speed, at the Accel knob's middle.
const HORN_S: f32 = 0.6;
const DRUM_S: f32 = 2.8;

struct Rotor {
    line: Line,
    angle: f32,
    speed: f32,
    /// Doppler swing and centre, ms; level swing, 0..1.
    swing_ms: f32,
    centre_ms: f32,
    am: f32,
}

impl Rotor {
    fn new(c: &mut Carve, rate: f32, swing_ms: f32, centre_ms: f32, am: f32) -> Rotor {
        Rotor { line: c.line(((centre_ms + swing_ms) * 0.001 * rate) as usize + 16), angle: 0.0, speed: 0.0, swing_ms, centre_ms, am }
    }

    /// Moves the rotor towards `target` Hz with inertia `k` (per sample), then gives what each
    /// microphone hears of `x`, at `depth` (0..1).
    #[inline]
    fn process(&mut self, pool: &mut [f32], x: f32, target: f32, k: f32, rate: f32, depth: f32) -> (f32, f32) {
        self.speed += (target - self.speed) * k;
        self.angle += self.speed / rate;
        self.angle -= self.angle.floor();
        self.line.push(pool, x);
        let (s0, c0) = (TAU * self.angle).sin_cos();
        // Second mic offset by 105 deg (not 180 deg) so stereo stays wide while summing to mono
        // keeps classic Leslie AM pulse instead of cancelling out completely.
        let (s1, c1) = (TAU * (self.angle + 105.0 / 360.0)).sin_cos();
        let ms = 0.001 * rate;
        let mut out = [0.0; 2];
        for (m, o) in out.iter_mut().enumerate() {
            let (sm, cm) = if m == 0 { (s0, c0) } else { (s1, c1) };
            let d = (self.centre_ms + self.swing_ms * depth * sm) * ms;
            *o = self.line.tap_cubic(pool, d + 2.0) * (1.0 - self.am * depth * (0.5 - 0.5 * cm));
        }
        (out[0], out[1])
    }
}

fn inertia(rate: f32, secs: f32) -> f32 {
    1.0 - (-1.0 / (rate * secs.max(0.05))).exp()
}

/// The whole cabinet: horn and drum.
pub struct Rotary {
    rate: f32,
    horn: Rotor,
    drum: Rotor,
    xo: [Biquad; 2],
    /// Leslie 122 horn driver roll-off (~5.5 kHz) so driven overdrive stays warm on PA tweeters.
    horn_lp: Biquad,
    sat: AdaaTanh,
    drive: Smooth,
}

impl Rotary {
    pub fn new(c: &mut Carve, rate: f32) -> Rotary {
        let mut xo = [Biquad::default(); 2];
        xo[0].set(Shape::Low, rate, 800.0, 0.6, 0.0);
        xo[1].set(Shape::High, rate, 800.0, 0.6, 0.0);
        let mut horn_lp = Biquad::default();
        horn_lp.set(Shape::Low, rate, 5500.0, 0.707, 0.0);
        let mut drive = Smooth::new(1.0);
        drive.set_time(rate, 20.0);
        Rotary { rate, horn: Rotor::new(c, rate, 0.9, 1.6, 0.55), drum: Rotor::new(c, rate, 0.35, 1.0, 0.3), xo, horn_lp, sat: AdaaTanh::default(), drive }
    }

    /// Knobs: speed (stop, slow, fast), drive, balance (±: drum..horn), accel, width.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], l: &mut [f32], r: &mut [f32]) {
        let rate = self.rate;
        let sp = K::Speed3.value(k[0]) as usize;
        let pick = |hz: (f32, f32)| [0.0, hz.0, hz.1][sp];
        let (ht, dt) = (pick(HORN_HZ), pick(DRUM_HZ));
        let accel = expo(1.0 - k[3].clamp(0.0, 1.0), 0.3, 3.0);
        let (hk, dk) = (inertia(rate, HORN_S * accel), inertia(rate, DRUM_S * accel));
        let pre = db(k[1].clamp(0.0, 1.0) * 24.0);
        let comp = 1.0 / pre.sqrt();
        let bal = K::Bi.value(k[2]);
        let (hg, dg) = ((1.0 + bal).min(1.0), (1.0 - bal).min(1.0));
        let width = k[4].clamp(0.0, 1.0);
        for n in 0..l.len() {
            let g = self.drive.next(pre);
            let x = self.sat.process(0.5 * (l[n] + r[n]) * g) * comp;
            let lo = self.xo[0].process(x);
            let hi = self.horn_lp.process(self.xo[1].process(x));
            let (h0, h1) = self.horn.process(pool, hi, ht, hk, rate, 1.0);
            let (d0, d1) = self.drum.process(pool, lo, dt, dk, rate, 1.0);
            let (a, b) = (h0 * hg + d0 * dg, h1 * hg + d1 * dg);
            let (mid, side) = (0.5 * (a + b), 0.5 * (a - b));
            l[n] = mid + side * width;
            r[n] = mid - side * width;
        }
    }
}

/// One rotor alone over the whole sound: Spin Treble (the horn) or Spin Bass (the drum).
pub struct Spin {
    rate: f32,
    rotor: Rotor,
    hz: (f32, f32),
    secs: f32,
    dry: Smooth,
    wet: Smooth,
}

impl Spin {
    pub fn new(c: &mut Carve, rate: f32, bass: bool) -> Spin {
        let rotor = if bass { Rotor::new(c, rate, 0.35, 1.0, 0.3) } else { Rotor::new(c, rate, 0.9, 1.6, 0.55) };
        let (mut dry, mut wet) = (Smooth::new(1.0), Smooth::new(0.0));
        dry.set_time(rate, 20.0);
        wet.set_time(rate, 20.0);
        Spin { rate, rotor, hz: if bass { DRUM_HZ } else { HORN_HZ }, secs: if bass { DRUM_S } else { HORN_S }, dry, wet }
    }

    /// Knobs: speed (slow, fast), depth, mix.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], _ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let target = if K::Speed2.value(k[0]) > 0.5 { self.hz.1 } else { self.hz.0 };
        let kk = inertia(self.rate, self.secs);
        let depth = k[1].clamp(0.0, 1.0);
        let (dt, wt) = blend(k[2]);
        for n in 0..l.len() {
            let (a, b) = self.rotor.process(pool, 0.5 * (l[n] + r[n]), target, kk, self.rate, depth);
            let (dg, wg) = (self.dry.next(dt), self.wet.next(wt));
            l[n] = l[n] * dg + a * wg;
            r[n] = r[n] * dg + b * wg;
        }
    }
}
