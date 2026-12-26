// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The reverbs. Ours: a pre-delay with early reflections tapped from it, four allpasses that
//! diffuse the input, then an eight-line feedback delay network with a Householder matrix
//! (every line feeds every other, no line louder than the rest), each line damped by a one-pole
//! and set to the decay time, its length slowly wobbling so the tail never rings metallic. A
//! chorale wobbles far more. A spring is a loop with a chain of first-order allpasses in it,
//! the chirp a real tank makes, feeding a small network for its body.

use super::Ctx;
use crate::dsp::{db, expo, flush, lin, mix_gains, Allpass, Ap1, Carve, Lfo, Line, OnePole, Smooth};
use crate::types::Room;

const N: usize = 8;
/// The lines at size 1, ms: no two share a factor that would let their echoes line up.
const BASE_MS: [f32; N] = [31.7, 37.3, 41.9, 47.3, 53.1, 59.9, 67.3, 73.7];
const DIFF_MS: [f32; 4] = [4.77, 3.59, 12.73, 9.31];
/// Early reflections, ms at size 1, and their gains (left on even, right on odd).
const EARLY_MS: [f32; 6] = [7.1, 11.3, 17.9, 23.3, 29.9, 37.7];
const EARLY_GAIN: [f32; 6] = [0.8, 0.7, 0.6, 0.5, 0.42, 0.35];
const OUT_L: [f32; N] = [1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
const OUT_R: [f32; N] = [1.0, -1.0, 1.0, -1.0, -1.0, 1.0, -1.0, 1.0];
const MAX_PRE_MS: f32 = 260.0;
const SPRING_STAGES: usize = 12;

struct Spring {
    line: Line,
    chain: [Ap1; SPRING_STAGES],
    lp: OnePole,
    hp: OnePole,
    loop_s: f32,
}

impl Spring {
    fn new(c: &mut Carve, rate: f32, ms: f32) -> Spring {
        let loop_s = ms * 0.001 * rate;
        let mut lp = OnePole::default();
        lp.set(rate, 4200.0);
        let mut hp = OnePole::default();
        hp.set(rate, 160.0);
        Spring { line: c.line(loop_s as usize + 8), chain: [Ap1::default(); SPRING_STAGES], lp, hp, loop_s }
    }

    #[inline]
    fn process(&mut self, pool: &mut [f32], x: f32, fb: f32) -> f32 {
        let mut s = x + fb * self.line.tap(pool, self.loop_s);
        for a in &mut self.chain {
            s = a.process(s, -0.62);
        }
        s = self.hp.hp(self.lp.lp(s));
        self.line.push(pool, flush(s));
        s
    }
}

pub struct Reverb {
    room: Room,
    rate: f32,
    pre: Line,
    diff: [Allpass; 4],
    diff_len: [usize; 4],
    lines: [Line; N],
    len: [f32; N],
    damp: [OnePole; N],
    gain: [f32; N],
    lfo: [Lfo; 2],
    wobble: f32,
    early: [usize; 6],
    springs: Option<[Spring; 2]>,
    spring_fb: [f32; 2],
    /// Input high-pass (140 Hz) on the FDN tank so sub-bass piano/synth energy doesn't muddy PA subs.
    in_hp: OnePole,
    dry: Smooth,
    wet: Smooth,
    pre_s: Smooth,
}

impl Reverb {
    pub fn new(c: &mut Carve, rate: f32, room: Room) -> Reverb {
        let ms = |m: f32| m * 0.001 * rate;
        let wobble = room.wobble * rate / 48_000.0;
        let size = room.size;
        let pre = c.line(ms(MAX_PRE_MS + room.pre + EARLY_MS[5] * size) as usize + 8);
        let mut diff = [Allpass::default(); 4];
        let mut diff_len = [0; 4];
        for (i, d) in diff.iter_mut().enumerate() {
            diff_len[i] = (ms(DIFF_MS[i] * size.sqrt()) as usize).max(2);
            d.line = c.line(diff_len[i] + 1);
            d.g = if i < 2 { 0.72 } else { 0.62 };
        }
        let mut lines = [Line::default(); N];
        let mut len = [0.0; N];
        for i in 0..N {
            len[i] = ms(BASE_MS[i] * size);
            lines[i] = c.line((len[i] + 2.0 * wobble) as usize + 8);
        }
        let early = std::array::from_fn(|i| ms(EARLY_MS[i] * size.max(0.3)) as usize);
        let springs = room.spring.map(|m| [Spring::new(c, rate, m), Spring::new(c, rate, m * 1.13)]);
        let mut in_hp = OnePole::default();
        in_hp.set(rate, 140.0);
        let mut dry = Smooth::new(1.0);
        let mut wet = Smooth::new(0.0);
        let mut pre_s = Smooth::new(ms(room.pre));
        for s in [&mut dry, &mut wet, &mut pre_s] {
            s.set_time(rate, 30.0);
        }
        Reverb { room, rate, pre, diff, diff_len, lines, len, damp: [OnePole::default(); N], gain: [0.0; N], lfo: [Lfo { phase: 0.0 }, Lfo { phase: 0.5 }], wobble, early, springs, spring_fb: [0.0; 2], in_hp, dry, wet, pre_s }
    }

    /// Knobs: decay, tone, pre-delay, mix.
    pub fn process(&mut self, pool: &mut [f32], k: &[f32; 6], _ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let rate = self.rate;
        let t60 = expo(k[0], self.room.decay.0, self.room.decay.1);
        let tone_hz = expo(k[1], 1800.0, 16_000.0);
        for i in 0..N {
            self.gain[i] = 10f32.powf(-3.0 * self.len[i] / (t60 * rate));
            self.damp[i].set(rate, tone_hz);
        }
        if let Some(sp) = &self.springs {
            for (j, s) in sp.iter().enumerate() {
                self.spring_fb[j] = 10f32.powf(-3.0 * s.loop_s / (t60 * rate)).min(0.92);
            }
        }
        let pre_target = (self.room.pre + lin(k[2], 0.0, 200.0)) * 0.001 * rate;
        let (dry_t, wet_t) = mix_gains(k[3]);
        let early_g = self.room.early * 0.35;
        // A bigger network is quieter per line: keep the tail at about the input's level.
        let out_g = db(-3.0) / (N as f32).sqrt();
        for n in 0..l.len() {
            let (xl, xr) = (l[n], r[n]);
            let mut m = 0.5 * (xl + xr);
            if let Some(sp) = &mut self.springs {
                let a = sp[0].process(pool, m, self.spring_fb[0]);
                let b = sp[1].process(pool, m, self.spring_fb[1]);
                m = 0.5 * (a + b);
            } else {
                m = self.in_hp.hp(m);
            }
            self.pre.push(pool, m);
            let pre = self.pre_s.next(pre_target).max(1.0);
            let mut x = self.pre.tap(pool, pre);
            for (d, &len) in self.diff.iter_mut().zip(&self.diff_len) {
                x = d.process(pool, x, len);
            }
            // The lines now, read with their wobble.
            self.lfo[0].step(0.37, rate);
            self.lfo[1].step(0.53, rate);
            let mut y = [0.0f32; N];
            let mut sum = 0.0;
            for i in 0..N {
                let w = self.wobble * self.lfo[i & 1].sin(i as f32 / N as f32);
                y[i] = self.lines[i].tap_cubic(pool, self.len[i] + self.wobble + w);
                sum += y[i];
            }
            let s = sum * (2.0 / N as f32);
            let (mut wl, mut wr) = (0.0, 0.0);
            for i in 0..N {
                let inject = if i & 1 == 0 { x } else { -x };
                let fb = self.damp[i].lp((y[i] - s) * self.gain[i]);
                self.lines[i].push(pool, flush(fb + inject * 0.6));
                wl += y[i] * OUT_L[i];
                wr += y[i] * OUT_R[i];
            }
            wl *= out_g;
            wr *= out_g;
            if early_g > 0.0 {
                for (j, &d) in self.early.iter().enumerate() {
                    let e = self.pre.at(pool, (pre as usize + d).min(self.pre.len())) * EARLY_GAIN[j] * early_g;
                    if j & 1 == 0 {
                        wl += e;
                    } else {
                        wr += e;
                    }
                }
            }
            let (dg, wg) = (self.dry.next(dry_t), self.wet.next(wet_t));
            l[n] = xl * dg + wl * wg;
            r[n] = xr * dg + wr * wg;
        }
    }
}
