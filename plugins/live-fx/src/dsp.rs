// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The building blocks the units are made of. Ours: delay lines carved from one memory pool per
//! unit (so changing a unit's type never allocates on the audio thread), one-pole filters,
//! biquads after the Audio EQ Cookbook (R. Bristow-Johnson), a state-variable filter after
//! A. Zavalishin's "The Art of VA Filter Design" (trapezoidal integration), LFOs and an
//! envelope follower.

use std::f32::consts::{PI, TAU};

/// Values this small are taken as silence, so feedback paths never run on denormals.
#[inline]
pub fn flush(x: f32) -> f32 {
    if x.abs() < 1e-18 {
        0.0
    } else {
        x
    }
}

/// dB to a gain.
#[inline]
pub fn db(d: f32) -> f32 {
    10f32.powf(d / 20.0)
}

/// A knob (0..=1, where 64/127 is the middle) as -1..=1, exactly 0 at the middle, so a knob left
/// where it starts adds nothing.
#[inline]
pub fn bipolar(v: f32) -> f32 {
    ((v * 127.0 - 64.0) / 63.0).clamp(-1.0, 1.0)
}

/// `lo..=hi` on a log scale.
#[inline]
pub fn expo(v: f32, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf(v.clamp(0.0, 1.0))
}

/// `lo..=hi` linearly.
#[inline]
pub fn lin(v: f32, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * v.clamp(0.0, 1.0)
}

/// The dry and wet gains for a Mix knob: the dry stays whole up to the middle, the wet is whole
/// from the middle on, so the middle is both at full level, as on a pedal.
#[inline]
pub fn mix_gains(m: f32) -> (f32, f32) {
    let m = m.clamp(0.0, 1.0);
    ((2.0 * (1.0 - m)).min(1.0), (2.0 * m).min(1.0))
}

/// The dry and wet gains for the Mix knob of a moving-copy effect (phaser, chorus, wah...): a
/// crossfade, so the middle is the classic half and half (a phaser's deepest notches), and all
/// the way is the wet alone (vibrato). Equal power: the copies are mostly unlike each other, so
/// the middle keeps the level that came in.
#[inline]
pub fn blend(m: f32) -> (f32, f32) {
    let m = m.clamp(0.0, 1.0);
    let n = ((1.0 - m) * (1.0 - m) + m * m).sqrt();
    ((1.0 - m) / n, m / n)
}

/// A smooth saturation, about unity for small signals.
#[inline]
pub fn soft(x: f32) -> f32 {
    // A rational tanh: close enough and cheap.
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

/// Sanitizes a sample for ADAA evaluation in `f64`: NaN -> 0, ±Inf -> finite saturated rail so
/// `(f - f1) / d` never produces `inf / inf = NaN` and poisons downstream IIR filters.
#[inline]
fn adaa_in(x: f32) -> f64 {
    if x.is_finite() {
        x as f64
    } else if x.is_nan() {
        0.0
    } else {
        x.signum() as f64 * 1e4
    }
}

/// First-order antiderivative antialiasing (ADAA) for `tanh(x)` in `f64`: cuts high-frequency
/// aliasing on driven amps, filters and rotary speakers at 44.1 kHz without oversampling latency
/// or `f32` catastrophic cancellation on quiet tails.
#[derive(Clone, Copy, Default)]
pub struct AdaaTanh {
    x1: f64,
    f1: f64,
}

impl AdaaTanh {
    /// Starts primed at DC level `init_x` (e.g. an amp's bias), avoiding a sample-0 pop on silence.
    pub fn new(init_x: f32) -> AdaaTanh {
        let x1 = adaa_in(init_x);
        AdaaTanh { x1, f1: Self::anti(x1) }
    }

    #[inline]
    fn anti(x: f64) -> f64 {
        // ln(cosh(x)) = |x| + ln(1 + exp(-2|x|)) - ln(2), overflow-free for all finite x.
        let a = x.abs();
        a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = adaa_in(x);
        let f = Self::anti(x);
        let d = x - self.x1;
        let y = if d.abs() < 1e-4 { (0.5 * (x + self.x1)).tanh() } else { (f - self.f1) / d };
        self.x1 = x;
        self.f1 = f;
        y as f32
    }
}

/// First-order ADAA for cubic hard clip (`1.5x - 0.5x^3` on `[-1, 1]`, clamped outside) in `f64`.
#[derive(Clone, Copy, Default)]
pub struct AdaaCubic {
    x1: f64,
    f1: f64,
}

impl AdaaCubic {
    /// Starts primed at DC level `init_x`, avoiding a sample-0 pop on biased amp models.
    pub fn new(init_x: f32) -> AdaaCubic {
        let x1 = adaa_in(init_x);
        AdaaCubic { x1, f1: Self::anti(x1) }
    }

    #[inline]
    pub fn eval(x: f32) -> f32 {
        Self::eval_f64(adaa_in(x)) as f32
    }

    #[inline]
    fn eval_f64(x: f64) -> f64 {
        let x = x.clamp(-1.0, 1.0);
        1.5 * x - 0.5 * x * x * x
    }

    #[inline]
    fn anti(x: f64) -> f64 {
        let a = x.abs();
        if a <= 1.0 {
            let x2 = a * a;
            0.75 * x2 - 0.125 * x2 * x2
        } else {
            a - 0.375
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = adaa_in(x);
        let f = Self::anti(x);
        let d = x - self.x1;
        let y = if d.abs() < 1e-4 { Self::eval_f64(0.5 * (x + self.x1)) } else { (f - self.f1) / d };
        self.x1 = x;
        self.f1 = f;
        y as f32
    }
}

/// A one-pole smoother for a value set per block and used per sample.
#[derive(Clone, Copy, Default)]
pub struct Smooth {
    pub v: f32,
    k: f32,
}

impl Smooth {
    pub fn new(v: f32) -> Smooth {
        Smooth { v, k: 0.0 }
    }
    /// About `ms` to settle at `rate`.
    pub fn set_time(&mut self, rate: f32, ms: f32) {
        self.k = 1.0 - (-1.0 / (rate * ms * 0.001).max(1.0)).exp();
    }
    #[inline]
    pub fn next(&mut self, target: f32) -> f32 {
        self.v += (target - self.v) * self.k;
        self.v
    }
}

/// Hands out pieces of a unit's memory pool.
pub struct Carve {
    next: usize,
    cap: usize,
}

impl Carve {
    pub fn new(cap: usize) -> Carve {
        Carve { next: 0, cap }
    }
    /// A delay line holding `n` samples (at least 4), or a tiny one when the pool is full (never
    /// happens with the sizes the units ask for: a test checks the worst case).
    pub fn line(&mut self, n: usize) -> Line {
        let n = n.max(4);
        if self.next + n > self.cap {
            return Line { off: 0, len: 4, w: 0 };
        }
        let l = Line { off: self.next, len: n, w: 0 };
        self.next += n;
        l
    }
    /// How much of the pool is handed out: what a new type clears.
    pub fn used(&self) -> usize {
        self.next
    }
}

/// A delay line in a pool.
#[derive(Clone, Copy, Default)]
pub struct Line {
    off: usize,
    len: usize,
    w: usize,
}

impl Line {
    pub fn len(&self) -> usize {
        self.len
    }
    /// Writes the next sample.
    #[inline]
    pub fn push(&mut self, pool: &mut [f32], x: f32) {
        pool[self.off + self.w] = x;
        self.w += 1;
        if self.w == self.len {
            self.w = 0;
        }
    }
    /// The sample written `d` pushes ago (1 = the last one), whole samples.
    #[inline]
    pub fn at(&self, pool: &[f32], d: usize) -> f32 {
        let d = d.clamp(1, self.len);
        let i = if self.w >= d { self.w - d } else { self.w + self.len - d };
        pool[self.off + i]
    }
    /// `d` pushes ago, between samples (linear).
    #[inline]
    pub fn tap(&self, pool: &[f32], d: f32) -> f32 {
        let d = d.clamp(1.0, (self.len - 1) as f32);
        let i = d as usize;
        let f = d - i as f32;
        let a = self.at(pool, i);
        let b = self.at(pool, i + 1);
        a + (b - a) * f
    }
    /// `d` pushes ago, between samples (cubic Hermite): for modulated lines, which a linear read
    /// would dull.
    #[inline]
    pub fn tap_cubic(&self, pool: &[f32], d: f32) -> f32 {
        let d = d.clamp(2.0, (self.len - 3) as f32);
        let i = d as usize;
        let f = d - i as f32;
        let (xm1, x0, x1, x2) = (self.at(pool, i - 1), self.at(pool, i), self.at(pool, i + 1), self.at(pool, i + 2));
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * f + c2) * f + c1) * f + x0
    }
}

/// A Schroeder allpass on a pool line: diffuses without colouring.
#[derive(Clone, Copy, Default)]
pub struct Allpass {
    pub line: Line,
    pub g: f32,
}

impl Allpass {
    #[inline]
    pub fn process(&mut self, pool: &mut [f32], x: f32, delay: usize) -> f32 {
        let d = self.line.at(pool, delay.min(self.line.len()));
        let v = x + self.g * d;
        self.line.push(pool, flush(v));
        d - self.g * v
    }
}

/// A one-pole low-pass.
#[derive(Clone, Copy, Default)]
pub struct OnePole {
    pub z: f32,
    a: f32,
}

impl OnePole {
    pub fn set(&mut self, rate: f32, hz: f32) {
        self.a = (-TAU * hz.clamp(1.0, rate * 0.49) / rate).exp();
    }
    #[inline]
    pub fn lp(&mut self, x: f32) -> f32 {
        self.z = flush(x + (self.z - x) * self.a);
        self.z
    }
    #[inline]
    pub fn hp(&mut self, x: f32) -> f32 {
        x - self.lp(x)
    }
}

/// A first-order allpass (phasers, the vibe, a spring's dispersion).
#[derive(Clone, Copy, Default)]
pub struct Ap1 {
    z: f32,
}

impl Ap1 {
    /// `a` from `coef`.
    #[inline]
    pub fn process(&mut self, x: f32, a: f32) -> f32 {
        let y = a * x + self.z;
        self.z = flush(x - a * y);
        y
    }
    /// The coefficient that puts the 90° point at `hz`.
    #[inline]
    pub fn coef(rate: f32, hz: f32) -> f32 {
        let t = (PI * hz.clamp(10.0, rate * 0.45) / rate).tan();
        (t - 1.0) / (t + 1.0)
    }
}

/// A biquad, transposed direct form II.
#[derive(Clone, Copy)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Default for Biquad {
    fn default() -> Biquad {
        Biquad { b: [1.0, 0.0, 0.0], a: [0.0, 0.0], z: [0.0; 2] }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Low,
    High,
    Band,
    Peak,
    LowShelf,
    HighShelf,
}

impl Biquad {
    /// Sets the coefficients (the state is kept, so a sweep does not click).
    pub fn set(&mut self, shape: Shape, rate: f32, hz: f32, q: f32, gain_db: f32) {
        let w = TAU * hz.clamp(10.0, rate * 0.45) / rate;
        let (sn, cs) = w.sin_cos();
        let q = q.max(0.1);
        let alpha = sn / (2.0 * q);
        let a = 10f32.powf(gain_db / 40.0);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Low => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            Shape::High => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            Shape::Band => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            Shape::Peak => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
            Shape::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (a * ((a + 1.0) - (a - 1.0) * cs + s), 2.0 * a * ((a - 1.0) - (a + 1.0) * cs), a * ((a + 1.0) - (a - 1.0) * cs - s), (a + 1.0) + (a - 1.0) * cs + s, -2.0 * ((a - 1.0) + (a + 1.0) * cs), (a + 1.0) + (a - 1.0) * cs - s)
            }
            Shape::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (a * ((a + 1.0) + (a - 1.0) * cs + s), -2.0 * a * ((a - 1.0) + (a + 1.0) * cs), a * ((a + 1.0) + (a - 1.0) * cs - s), (a + 1.0) - (a - 1.0) * cs + s, 2.0 * ((a - 1.0) - (a + 1.0) * cs), (a + 1.0) - (a - 1.0) * cs - s)
            }
        };
        self.b = [b0 / a0, b1 / a0, b2 / a0];
        self.a = [a1 / a0, a2 / a0];
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = flush(self.b[1] * x - self.a[0] * y + self.z[1]);
        self.z[1] = flush(self.b[2] * x - self.a[1] * y);
        y
    }
}

/// A state-variable filter (trapezoidal): low, band and high at once, stable under fast sweeps.
#[derive(Clone, Copy, Default)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
    g: f32,
    k: f32,
}

impl Svf {
    /// `res` 0..1: from no resonance (Q 0.5) to close to ringing.
    pub fn set(&mut self, rate: f32, hz: f32, res: f32) {
        self.g = (PI * hz.clamp(15.0, rate * 0.45) / rate).tan();
        self.k = 2.0 - 1.96 * res.clamp(0.0, 1.0);
    }
    /// (low, band, high).
    #[inline]
    pub fn process(&mut self, x: f32) -> (f32, f32, f32) {
        let (g, k) = (self.g, self.k);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + g * a1 * v3;
        let v2 = self.ic2 + g * v1;
        self.ic1 = flush(2.0 * v1 - self.ic1);
        self.ic2 = flush(2.0 * v2 - self.ic2);
        (v2, v1, x - k * v1 - v2)
    }
}

/// An LFO: a phase 0..1 and its shapes.
#[derive(Clone, Copy, Default)]
pub struct Lfo {
    pub phase: f32,
}

impl Lfo {
    #[inline]
    pub fn step(&mut self, hz: f32, rate: f32) {
        self.phase += hz / rate;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
        }
    }
    /// Sine, -1..1, at `offset` (0..1) from the phase.
    #[inline]
    pub fn sin(&self, offset: f32) -> f32 {
        (TAU * (self.phase + offset)).sin()
    }
    /// Triangle, -1..1.
    #[inline]
    pub fn tri(&self, offset: f32) -> f32 {
        let p = (self.phase + offset).fract();
        4.0 * (p - 0.5).abs() - 1.0
    }
}

/// An envelope follower: the level of what comes in, rising in `attack` and falling in
/// `release`.
#[derive(Clone, Copy, Default)]
pub struct Follower {
    pub env: f32,
    att: f32,
    rel: f32,
}

impl Follower {
    pub fn set(&mut self, rate: f32, attack_ms: f32, release_ms: f32) {
        let k = |ms: f32| (-1.0 / (rate * ms.max(0.01) * 0.001)).exp();
        self.att = k(attack_ms);
        self.rel = k(release_ms);
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x.abs();
        let k = if x > self.env { self.att } else { self.rel };
        self.env = flush(x + (self.env - x) * k);
        self.env
    }
}

/// Note values a unit's time takes when it follows the tempo, in beats, with their names.
pub const DIVISIONS: [(f32, &str); 16] = [
    (0.125, "1/32"),
    (1.0 / 6.0, "1/16T"),
    (0.1875, "1/32D"),
    (0.25, "1/16"),
    (1.0 / 3.0, "1/8T"),
    (0.375, "1/16D"),
    (0.5, "1/8"),
    (2.0 / 3.0, "1/4T"),
    (0.75, "1/8D"),
    (1.0, "1/4"),
    (4.0 / 3.0, "1/2T"),
    (1.5, "1/4D"),
    (2.0, "1/2"),
    (3.0, "1/2D"),
    (4.0, "1/1"),
    (8.0, "2/1"),
];

/// The note value a knob picks.
pub fn division(v: f32) -> (f32, &'static str) {
    DIVISIONS[((v.clamp(0.0, 1.0) * (DIVISIONS.len() - 1) as f32).round() as usize).min(DIVISIONS.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_of_a_knob_is_zero_and_its_ends_are_one() {
        assert_eq!(bipolar(64.0 / 127.0), 0.0);
        assert_eq!(bipolar(0.0), -1.0);
        assert_eq!(bipolar(1.0), 1.0);
        assert_eq!(mix_gains(0.0), (1.0, 0.0));
        assert_eq!(mix_gains(0.5), (1.0, 1.0));
        assert_eq!(mix_gains(1.0), (0.0, 1.0));
    }

    #[test]
    fn a_line_gives_back_what_went_in_after_its_delay() {
        let mut pool = vec![0.0; 64];
        let mut c = Carve::new(64);
        let mut l = c.line(10);
        for i in 0..30 {
            l.push(&mut pool, i as f32);
        }
        assert_eq!(l.at(&pool, 1), 29.0);
        assert_eq!(l.at(&pool, 5), 25.0);
        assert!((l.tap(&pool, 2.5) - 27.5).abs() < 1e-6);
        assert!((l.tap_cubic(&pool, 4.5) - 25.5).abs() < 1e-4, "a ramp is read exactly");
        let full = c.line(100);
        assert_eq!(full.len(), 4, "the pool is not overrun");
    }

    fn gain_at(shape: Shape, hz: f32, at: f32, db_: f32) -> f32 {
        let rate = 48_000.0;
        let mut b = Biquad::default();
        b.set(shape, rate, hz, 0.707, db_);
        let mut peak = 0.0f32;
        for i in 0..48_000 {
            let y = b.process((TAU * at * i as f32 / rate).sin());
            if i > 24_000 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn biquads_pass_and_cut_where_they_should() {
        assert!(gain_at(Shape::Low, 1000.0, 100.0, 0.0) > 0.95);
        assert!(gain_at(Shape::Low, 1000.0, 10_000.0, 0.0) < 0.05);
        assert!(gain_at(Shape::High, 1000.0, 100.0, 0.0) < 0.05);
        assert!((gain_at(Shape::LowShelf, 200.0, 50.0, 12.0) - db(12.0)).abs() < 0.3);
        assert!((gain_at(Shape::Peak, 1000.0, 1000.0, -12.0) - db(-12.0)).abs() < 0.05);
    }

    #[test]
    fn divisions_cover_the_knob() {
        assert_eq!(division(0.0).1, "1/32");
        assert_eq!(division(1.0).1, "2/1");
        assert_eq!(division(0.6).1, "1/4");
    }

    #[test]
    fn adaa_is_quiet_clean_bounded_at_high_drive_and_inf_safe() {
        // Quiet -60 dBFS sine: f64 ADAA keeps quantization error far below -100 dBFS.
        let mut s = AdaaTanh::default();
        let amp = 1e-3f32;
        let mut max_err = 0.0f32;
        let mut prev = 0.0f32;
        for i in 0..4096 {
            let x = amp * (TAU * 440.0 * i as f32 / 44_100.0).sin();
            let y = s.process(x);
            if i > 1 {
                // Linear region: 1st-order ADAA equals 0.5*(x + prev) within tiny cubic term.
                max_err = max_err.max((y - 0.5 * (x + prev)).abs());
            }
            prev = x;
        }
        assert!(max_err < 1e-7, "quiet signal cancellation error too large: {max_err}");

        // High drive across step sizes near 1e-4 must never overshoot ±1.0.
        let mut s = AdaaTanh::new(10.0);
        for i in 0..2000 {
            let x = 10.0 + i as f32 * 0.000105;
            let y = s.process(x);
            assert!(y.is_finite() && y.abs() <= 1.000001, "overshoot at x={x}: y={y}");
        }

        // ±Inf and NaN never produce NaN or poison subsequent samples.
        let mut st = AdaaTanh::default();
        let mut sc = AdaaCubic::default();
        for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 0.25, -0.25] {
            let yt = st.process(bad);
            let yc = sc.process(bad);
            assert!(yt.is_finite() && yt.abs() <= 1.000001, "AdaaTanh({bad}) = {yt}");
            assert!(yc.is_finite() && yc.abs() <= 1.000001, "AdaaCubic({bad}) = {yc}");
        }

        // Primed at bias: sample 0 on DC bias gives exact tanh(bias) / eval(bias) (no pop).
        let mut sb = AdaaTanh::new(0.22);
        assert!((sb.process(0.22) - 0.22f32.tanh()).abs() < 1e-6);
        let mut cb = AdaaCubic::new(0.05);
        assert!((cb.process(0.05) - AdaaCubic::eval(0.05)).abs() < 1e-6);
    }
}
