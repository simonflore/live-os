// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! One unit of the rack: its type's processing, built in the unit's own memory pool.

pub mod chorus;
pub mod delay;
pub mod modulation;
pub mod reverb;
pub mod rotary;
pub mod tone;

use crate::dsp::{division, Carve};
use crate::types::{Algo, K, TYPES};

/// What a unit needs to know besides its knobs.
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub rate: f32,
    /// The host's tempo.
    pub bpm: f32,
    /// The unit's time follows the tempo (its Clock).
    pub clocked: bool,
}

impl Ctx {
    /// A Time knob in seconds: its ms, or its note value at the tempo.
    pub fn seconds(&self, k: K, v: f32) -> f32 {
        if self.clocked && k.clockable() {
            division(v).0 * 60.0 / self.bpm.clamp(20.0, 300.0)
        } else {
            k.value(v) * 0.001
        }
    }
    /// A Rate knob in Hz: its Hz, or one cycle per its note value at the tempo.
    pub fn hz(&self, k: K, v: f32) -> f32 {
        if self.clocked && k.clockable() {
            self.bpm.clamp(20.0, 300.0) / 60.0 / division(v).0
        } else {
            k.value(v)
        }
    }
}

/// Seconds of samples a unit's pool holds: the two sides of the longest delay, with room to
/// spare. Every type fits (a test checks each one).
pub const POOL_S: f32 = 4.1;

enum Dsp {
    Off,
    Reverb(reverb::Reverb),
    Delay(delay::Delay),
    Comp(tone::Comp),
    Eq(tone::Eq),
    Amp(tone::Amp),
    Filter(tone::Filter),
    Wave(modulation::Wave),
    Ring(modulation::Ring),
    Wah(modulation::Wah),
    Pump(modulation::Pump),
    Phaser(chorus::Phaser),
    Flanger(chorus::Flanger),
    Chorus(chorus::Chorus),
    Vibe(chorus::Vibe),
    Ensemble(chorus::Ensemble),
    Spin(rotary::Spin),
    Rotary(rotary::Rotary),
}

pub struct Unit {
    pool: Vec<f32>,
    rate: f32,
    ty: usize,
    dsp: Dsp,
}

impl Unit {
    pub fn new(rate: f32) -> Unit {
        Unit { pool: vec![0.0; pool_len(rate)], rate, ty: 0, dsp: Dsp::Off }
    }

    pub fn ty(&self) -> usize {
        self.ty
    }

    /// Makes the unit type `t`, starting from silence. Allocates nothing: it runs on the audio
    /// thread when a unit's Type moves.
    pub fn set_type(&mut self, t: usize) {
        let t = t.min(TYPES.len() - 1);
        if t == self.ty {
            return;
        }
        self.ty = t;
        let mut c = Carve::new(self.pool.len());
        let rate = self.rate;
        self.dsp = match TYPES[t].algo {
            Algo::Off => Dsp::Off,
            Algo::Reverb(room) => Dsp::Reverb(reverb::Reverb::new(&mut c, rate, room)),
            Algo::Delay { analog } => Dsp::Delay(delay::Delay::new(&mut c, rate, analog)),
            Algo::Comp { fast } => Dsp::Comp(tone::Comp::new(rate, fast)),
            Algo::Eq => Dsp::Eq(tone::Eq::new(rate)),
            Algo::Amp(m) => Dsp::Amp(tone::Amp::new(rate, m)),
            Algo::Filter { high } => Dsp::Filter(tone::Filter::new(rate, high)),
            Algo::Pan { hard } => Dsp::Wave(modulation::Wave::new(rate, true, hard)),
            Algo::Trem { hard } => Dsp::Wave(modulation::Wave::new(rate, false, hard)),
            Algo::Ring { stereo } => Dsp::Ring(modulation::Ring::new(rate, stereo)),
            Algo::AutoWah { touch } => Dsp::Wah(modulation::Wah::new(rate, if touch { modulation::WahMode::Envelope } else { modulation::WahMode::Cry })),
            Algo::Wah { pedal } => Dsp::Wah(modulation::Wah::new(rate, if pedal { modulation::WahMode::Pedal } else { modulation::WahMode::Lfo })),
            Algo::Pump { pedal } => Dsp::Pump(modulation::Pump::new(rate, pedal)),
            Algo::Phaser { stages } => Dsp::Phaser(chorus::Phaser::new(rate, stages)),
            Algo::Flanger { stereo } => Dsp::Flanger(chorus::Flanger::new(&mut c, rate, stereo)),
            Algo::Chorus { analog } => Dsp::Chorus(chorus::Chorus::new(&mut c, rate, analog)),
            Algo::Vibe { stereo } => Dsp::Vibe(chorus::Vibe::new(rate, stereo)),
            Algo::Ensemble { stereo } => Dsp::Ensemble(chorus::Ensemble::new(&mut c, rate, stereo)),
            Algo::Spin { bass } => Dsp::Spin(rotary::Spin::new(&mut c, rate, bass)),
            Algo::Rotary => Dsp::Rotary(rotary::Rotary::new(&mut c, rate)),
        };
        self.pool[..c.used()].fill(0.0);
    }

    /// Runs the unit over the block, in place.
    pub fn process(&mut self, k: &[f32; 6], ctx: &Ctx, l: &mut [f32], r: &mut [f32]) {
        let pool = &mut self.pool[..];
        match &mut self.dsp {
            Dsp::Off => {}
            Dsp::Reverb(d) => d.process(pool, k, ctx, l, r),
            Dsp::Delay(d) => d.process(pool, k, ctx, l, r),
            Dsp::Comp(d) => d.process(k, l, r),
            Dsp::Eq(d) => d.process(k, l, r),
            Dsp::Amp(d) => d.process(k, l, r),
            Dsp::Filter(d) => d.process(k, ctx, l, r),
            Dsp::Wave(d) => d.process(k, ctx, l, r),
            Dsp::Ring(d) => d.process(k, l, r),
            Dsp::Wah(d) => d.process(k, ctx, l, r),
            Dsp::Pump(d) => d.process(k, ctx, l, r),
            Dsp::Phaser(d) => d.process(k, ctx, l, r),
            Dsp::Flanger(d) => d.process(pool, k, ctx, l, r),
            Dsp::Chorus(d) => d.process(pool, k, l, r),
            Dsp::Vibe(d) => d.process(k, l, r),
            Dsp::Ensemble(d) => d.process(pool, k, l, r),
            Dsp::Spin(d) => d.process(pool, k, ctx, l, r),
            Dsp::Rotary(d) => d.process(pool, k, l, r),
        }
    }
}

/// The pool's length at `rate`.
pub fn pool_len(rate: f32) -> usize {
    (POOL_S * rate) as usize + 64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much of a pool each type takes.
    fn carved(t: usize, rate: f32) -> usize {
        let mut u = Unit::new(rate);
        u.set_type(t);
        let mut c = Carve::new(usize::MAX);
        // Build the type again on an unbounded carve to see what it asks for.
        let _ = match TYPES[t].algo {
            Algo::Reverb(room) => drop(reverb::Reverb::new(&mut c, rate, room)),
            Algo::Delay { analog } => drop(delay::Delay::new(&mut c, rate, analog)),
            Algo::Flanger { stereo } => drop(chorus::Flanger::new(&mut c, rate, stereo)),
            Algo::Chorus { analog } => drop(chorus::Chorus::new(&mut c, rate, analog)),
            Algo::Ensemble { stereo } => drop(chorus::Ensemble::new(&mut c, rate, stereo)),
            Algo::Spin { bass } => drop(rotary::Spin::new(&mut c, rate, bass)),
            Algo::Rotary => drop(rotary::Rotary::new(&mut c, rate)),
            _ => (),
        };
        c.used()
    }

    #[test]
    fn every_type_fits_its_pool() {
        for rate in [44_100.0, 48_000.0, 96_000.0] {
            for t in 0..TYPES.len() {
                assert!(carved(t, rate) <= pool_len(rate), "{} at {rate}", TYPES[t].name);
            }
        }
    }

    #[test]
    fn a_clocked_time_is_a_note_value_at_the_tempo() {
        let c = Ctx { rate: 48_000.0, bpm: 120.0, clocked: true };
        assert!((c.seconds(K::Time(20.0, 2000.0), 0.6) - 0.5).abs() < 1e-6, "a quarter at 120");
        assert!((c.hz(K::Rate(0.1, 10.0), 0.6) - 2.0).abs() < 1e-6);
        let free = Ctx { clocked: false, ..c };
        assert!((free.seconds(K::Time(20.0, 2000.0), 0.0) - 0.02).abs() < 1e-6);
        assert!((free.seconds(K::Ms(0.0, 200.0), 1.0) - 0.2).abs() < 1e-6, "an Ms knob never follows the tempo");
    }
}
