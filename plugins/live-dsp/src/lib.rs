// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What Live Synth and Live Sampler play alike: the envelopes, the filter, the output's soft
//! clip, the LFO, the keybed's controllers and the controls' curves. Each engine keeps its own
//! voices (oscillators or samples) and puts these around them.

pub mod curves;

/// Where an envelope is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    Attack,
    Decay,
    Release,
    Off,
}

/// Attack rises in a straight line, decay and release fall exponentially (to -60 dB in their
/// time). A new key starts the attack from where the level is: a restruck note does not click.
#[derive(Clone, Copy, Debug)]
pub struct Env {
    pub level: f32,
    pub stage: Stage,
}

impl Default for Env {
    fn default() -> Self {
        Env::new()
    }
}

impl Env {
    pub const fn new() -> Env {
        Env { level: 0.0, stage: Stage::Off }
    }

    /// One step of `shape`.
    #[inline]
    pub fn run(&mut self, shape: &Shape) -> f32 {
        match self.stage {
            Stage::Attack => {
                self.level += shape.up;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                let s = shape.sustain;
                self.level = s + (self.level - s) * shape.decay;
                if (self.level - s).abs() < 1e-6 {
                    // Settled: no endless tail of ever smaller (and slow, subnormal) numbers.
                    self.level = s;
                }
            }
            Stage::Release => {
                self.level *= shape.release;
                if self.level < 1e-4 {
                    self.level = 0.0;
                    self.stage = Stage::Off;
                }
            }
            Stage::Off => {}
        }
        self.level
    }
}

/// An envelope's settings as one step of `n` frames: worked out once a block, not per sample.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    up: f32,
    sustain: f32,
    decay: f32,
    release: f32,
}

impl Shape {
    /// Attack, decay and release in seconds, sustain 0..1, a step of `n` frames at rate `sr`.
    pub fn new(n: f32, sr: f32, a: f32, d: f32, s: f32, r: f32) -> Shape {
        Shape { up: n / (a * sr), sustain: s, decay: (-6.9 * n / (d * sr)).exp(), release: (-6.9 * n / (r * sr)).exp() }
    }
}

/// A state-variable filter (trapezoidal integration): low, band and high out of one.
#[derive(Clone, Copy, Default, Debug)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    /// `x` through the filter at `g` (the cutoff's tan) and damping `k`: (low, band, high).
    #[inline]
    pub fn run(&mut self, x: f32, g: f32, k: f32) -> (f32, f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + g * a1 * v3;
        let v2 = self.ic2 + g * v1;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        let hp = x - k * v1 - v2;
        (v2, v1, hp)
    }
}

/// Leaves the signal alone up to -1 dBFS, then bends it smoothly so it never passes 0 dBFS.
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.89;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        x.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh())
    }
}

/// A small, fast random source (xorshift): the same numbers every run, so a render is repeatable.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u32);

impl Default for Rng {
    fn default() -> Self {
        Rng(0x1234_5678)
    }
}

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// 0..1.
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }

    /// -1..1.
    pub fn bipolar(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

/// The LFO all voices share: a phase 0..1 and, for S/H, the level it holds this cycle.
#[derive(Clone, Copy, Debug, Default)]
pub struct Lfo {
    pub phase: f32,
    pub held: f32,
}

impl Lfo {
    /// The level now, -1..1, for shape `shape` of `curves::SHAPES`.
    pub fn value(&self, shape: usize) -> f32 {
        let t = self.phase;
        match shape {
            0 => {
                if t < 0.5 {
                    4.0 * t - 1.0
                } else {
                    3.0 - 4.0 * t
                }
            }
            1 => 1.0 - 2.0 * t,
            2 => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            _ => self.held,
        }
    }

    /// Moves on `cycles` (rate × time); a new cycle draws S/H a new level.
    pub fn advance(&mut self, cycles: f32, rng: &mut Rng) {
        self.phase += cycles;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
            self.held = rng.bipolar();
        }
    }

    /// Starts a cycle now (a key, with LFO Key on).
    pub fn restart(&mut self, rng: &mut Rng) {
        self.phase = 0.0;
        self.held = rng.bipolar();
    }
}

/// What a MIDI message asks of the voices, once the controllers have taken theirs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Midi {
    /// Key, velocity 1..127.
    On(u8, u8),
    Off(u8),
    /// The sustain pedal went down (true) or up.
    Pedal(bool),
    /// Every key lets go; `true` cuts the sound too (all sound off).
    AllOff(bool),
}

/// The keybed's controllers as the voices read them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Controls {
    pub pedal: bool,
    /// The mod wheel, 0..1.
    pub wheel: f32,
    /// Channel pressure, 0..1.
    pub pressure: f32,
    /// Pitch bend, -1..1.
    pub bend: f32,
}

impl Controls {
    /// Every controller back to rest.
    pub fn reset(&mut self) {
        *self = Controls::default();
    }

    /// Takes a controller's message; what is for the voices comes back.
    pub fn midi(&mut self, m: [u8; 3]) -> Option<Midi> {
        let (d1, d2) = (m[1] & 0x7F, m[2] & 0x7F);
        match m[0] & 0xF0 {
            0x90 if d2 > 0 => return Some(Midi::On(d1, d2)),
            0x80 | 0x90 => return Some(Midi::Off(d1)),
            0xB0 => match d1 {
                1 => self.wheel = d2 as f32 / 127.0,
                64 => {
                    self.pedal = d2 >= 64;
                    return Some(Midi::Pedal(self.pedal));
                }
                120 | 123 => return Some(Midi::AllOff(d1 == 120)),
                121 => {
                    self.reset();
                    return Some(Midi::Pedal(false));
                }
                _ => {}
            },
            0xD0 => self.pressure = d1 as f32 / 127.0,
            0xE0 => {
                let v = ((d2 as i32) << 7 | d1 as i32) - 8192;
                self.bend = (v as f32 / 8192.0).clamp(-1.0, 1.0);
            }
            _ => {}
        }
        None
    }
}

/// Controls a Q-Link or a morph sweeps, followed smoothly (about 10 ms) so a turn never steps.
#[derive(Clone, Copy, Debug)]
pub struct Smooth<const N: usize> {
    /// The values as they play now; None before the first block.
    pub now: Option<[f32; N]>,
}

impl<const N: usize> Default for Smooth<N> {
    fn default() -> Self {
        Smooth { now: None }
    }
}

impl<const N: usize> Smooth<N> {
    /// Moves the controls `which` of `p` a block of `nf` frames at `sr` towards where they are
    /// set, and puts in `p` where they are now.
    pub fn apply(&mut self, p: &mut [f32; N], which: &[usize], nf: f32, sr: f32) {
        let k = 1.0 - (-nf / (0.01 * sr)).exp();
        let now = self.now.get_or_insert(*p);
        for &i in which {
            now[i] += (p[i] - now[i]) * k;
            p[i] = now[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_envelope_rises_holds_and_falls() {
        let s = Shape::new(1.0, 1000.0, 0.01, 0.1, 0.5, 0.1);
        let mut e = Env { level: 0.0, stage: Stage::Attack };
        for _ in 0..10 {
            e.run(&s);
        }
        assert_eq!(e.stage, Stage::Decay);
        for _ in 0..2000 {
            e.run(&s);
        }
        assert_eq!(e.level, 0.5, "settles on the sustain exactly");
        e.stage = Stage::Release;
        for _ in 0..2000 {
            e.run(&s);
        }
        assert_eq!((e.level, e.stage), (0.0, Stage::Off));
    }

    #[test]
    fn the_clip_never_passes_full_scale() {
        assert_eq!(soft_clip(0.5), 0.5);
        assert!(soft_clip(10.0) <= 1.0 && soft_clip(-10.0) >= -1.0);
    }

    #[test]
    fn random_numbers_stay_in_range_and_repeat() {
        let (mut a, mut b) = (Rng::default(), Rng::default());
        for _ in 0..1000 {
            let (u, p) = (a.unit(), a.bipolar());
            assert!((0.0..1.0).contains(&u) && (-1.0..1.0).contains(&p));
            assert_eq!(u, b.unit());
            b.bipolar();
        }
    }

    #[test]
    fn controllers_take_theirs_and_pass_the_rest() {
        let mut c = Controls::default();
        assert_eq!(c.midi([0x90, 60, 100]), Some(Midi::On(60, 100)));
        assert_eq!(c.midi([0x90, 60, 0]), Some(Midi::Off(60)));
        assert_eq!(c.midi([0xB0, 1, 127]), None);
        assert_eq!(c.midi([0xE0, 0, 0]), None);
        assert_eq!(c.midi([0xB0, 64, 127]), Some(Midi::Pedal(true)));
        assert!(c.pedal && c.wheel == 1.0 && c.bend == -1.0);
        assert_eq!(c.midi([0xB0, 121, 0]), Some(Midi::Pedal(false)));
        assert!(!c.pedal && c.wheel == 0.0 && c.bend == 0.0);
        assert_eq!(c.midi([0xB0, 120, 0]), Some(Midi::AllOff(true)));
    }

    #[test]
    fn smoothing_follows_a_jump() {
        let mut s = Smooth::<2>::default();
        let mut p = [0.0, 0.0];
        s.apply(&mut p, &[0], 32.0, 48000.0);
        let mut p = [1.0, 1.0];
        s.apply(&mut p, &[0], 32.0, 48000.0);
        assert!(p[0] > 0.0 && p[0] < 0.2, "{}", p[0]);
        assert_eq!(p[1], 1.0, "a control not smoothed jumps");
    }
}
