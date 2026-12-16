// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The delays. Ours: a stereo echo whose repeats pass a low-pass (Tone), so they darken, and
//! cross over between the sides as much as Ping-Pong says. The time glides to a new value, so a
//! tempo change never clicks. Analog adds what a bucket-brigade echo does: a darker loop, a
//! slight wow, and repeats that saturate instead of growing.

use super::Ctx;
use crate::dsp::{expo, flush, mix_gains, soft, Carve, Lfo, Line, OnePole, Smooth};
use crate::types::K;

/// Longest echo, seconds.
pub const MAX_S: f32 = 2.0;
const TIME: K = K::Time(20.0, 2000.0);

pub struct Delay {
    analog: bool,
    rate: f32,
    line: [Line; 2],
    lp: [OnePole; 2],
    hp: [OnePole; 2],
    /// No block yet: the time starts where it is set, not gliding from elsewhere.
    fresh: bool,
    time: Smooth,
    wow: Lfo,
    dry: Smooth,
    wet: Smooth,
}

impl Delay {
    pub fn new(c: &mut Carve, rate: f32, analog: bool) -> Delay {
        let n = (MAX_S * rate * 1.01) as usize + 8;
        let mut hp = [OnePole::default(); 2];
        for h in &mut hp {
            h.set(rate, if analog { 90.0 } else { 30.0 });
        }
        let mut time = Smooth::new(0.3 * rate);
        time.set_time(rate, 120.0);
        let mut dry = Smooth::new(1.0);
        let mut wet = Smooth::new(0.0);
        dry.set_time(rate, 20.0);
        wet.set_time(rate, 20.0);
        Delay { analog, rate, line: [c.line(n), c.line(n)], lp: [OnePole::default(); 2], hp, fresh: true, time, wow: Lfo::default(), dry, wet }
    }

    /// Knobs: time, feedback, tone, mix, ping-pong.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let rate = self.rate;
        let secs = ctx.seconds(TIME, k[0]).min(MAX_S);
        let target = secs * rate;
        let fb = k[1].clamp(0.0, 1.0) * 0.95;
        let tone = if self.analog { expo(k[2], 700.0, 6000.0) } else { expo(k[2], 1200.0, 18_000.0) };
        for lp in &mut self.lp {
            lp.set(rate, tone);
        }
        let (dry_t, wet_t) = mix_gains(k[3]);
        let pp = k[4].clamp(0.0, 1.0);
        if self.fresh {
            self.fresh = false;
            self.time.v = target;
        }
        for n in 0..l.len() {
            let (xl, xr) = (l[n], r[n]);
            let mut d = self.time.next(target);
            if self.analog {
                self.wow.step(0.45, rate);
                d *= 1.0 + 0.0015 * self.wow.sin(0.0);
            }
            let out = [self.line[0].tap(pool, d), self.line[1].tap(pool, d)];
            let mut fbk = [out[0] * (1.0 - pp) + out[1] * pp, out[1] * (1.0 - pp) + out[0] * pp];
            for s in 0..2 {
                fbk[s] = self.hp[s].hp(self.lp[s].lp(fbk[s] * fb));
                if self.analog {
                    fbk[s] = soft(fbk[s]);
                }
            }
            let mono = 0.5 * (xl + xr);
            let in_l = xl * (1.0 - pp) + mono * pp;
            let in_r = xr * (1.0 - pp);
            self.line[0].push(pool, flush(in_l + fbk[0]));
            self.line[1].push(pool, flush(in_r + fbk[1]));
            let (dg, wg) = (self.dry.next(dry_t), self.wet.next(wet_t));
            l[n] = xl * dg + out[0] * wg;
            r[n] = xr * dg + out[1] * wg;
        }
    }
}
