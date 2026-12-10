// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The delay FX unit: a stereo echo with feedback through a gentle low-pass, so repeats darken
//! as tape echoes do. Ours. It takes the layers' delay sends and returns only the echoes. The
//! time glides to a new value (no click when a song with another tempo starts).

/// Longest echo, seconds.
pub const MAX_S: f32 = 2.0;

pub struct Delay {
    rate: f32,
    buf: [Vec<f32>; 2],
    w: usize,
    /// Delay in samples now, and where it glides to.
    time: f32,
    target: f32,
    feedback: f32,
    lp: [f32; 2],
}

impl Delay {
    pub fn new(rate: f32) -> Delay {
        let len = (rate * MAX_S) as usize + 2;
        let t = rate * 0.5;
        Delay { rate, buf: [vec![0.0; len], vec![0.0; len]], w: 0, time: t, target: t, feedback: 0.35, lp: [0.0; 2] }
    }

    /// Time in ms (clamped to the buffer) and feedback 0..=0.9.
    pub fn set(&mut self, ms: f32, feedback: f32) {
        let max = (self.buf[0].len() - 2) as f32;
        self.target = (ms / 1000.0 * self.rate).clamp(1.0, max);
        self.feedback = feedback.clamp(0.0, 0.9);
    }

    /// Adds the echoes of `in_*` to `out_*`, scaled by `level`.
    pub fn process(&mut self, in_l: &[f32], in_r: &[f32], level: f32, out_l: &mut [f32], out_r: &mut [f32]) {
        let len = self.buf[0].len();
        let glide = 1.0 / (0.05 * self.rate); // about 50 ms to settle on a new time
        for i in 0..in_l.len() {
            self.time += (self.target - self.time) * glide.min(1.0);
            let pos = self.w as f32 + len as f32 - self.time;
            let (a, frac) = (pos.floor() as usize % len, pos.fract());
            let b = (a + 1) % len;
            for (ch, (x, out)) in [(in_l[i], &mut out_l[i]), (in_r[i], &mut out_r[i])].into_iter().enumerate() {
                let y = self.buf[ch][a] * (1.0 - frac) + self.buf[ch][b] * frac;
                self.lp[ch] += 0.45 * (y - self.lp[ch]);
                self.buf[ch][self.w] = x + self.lp[ch] * self.feedback;
                *out += y * level;
            }
            self.w = (self.w + 1) % len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_impulse_comes_back_after_the_time_and_fades() {
        let rate = 1000.0;
        let mut d = Delay::new(rate);
        d.set(100.0, 0.5);
        d.time = d.target; // no glide for the test
        let n = 1000;
        let mut x = vec![0.0; n];
        x[0] = 1.0;
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        d.process(&x, &x, 1.0, &mut l, &mut r);
        let first = (0..n).find(|&i| l[i].abs() > 0.1).unwrap();
        assert!((99..=101).contains(&first), "first echo at {first}");
        let second = (first + 50..n).find(|&i| l[i].abs() > 0.01).unwrap();
        assert!((195..=205).contains(&second), "second echo at {second}");
        assert!(l[second].abs() < l[first].abs(), "quieter");
        assert_eq!(l, r);
    }

    #[test]
    fn a_new_time_glides_without_a_jump() {
        let mut d = Delay::new(44_100.0);
        d.set(500.0, 0.0);
        let before = d.time;
        d.set(250.0, 0.0);
        let z = vec![0.0; 64];
        let (mut l, mut r) = (vec![0.0; 64], vec![0.0; 64]);
        d.process(&z, &z, 1.0, &mut l, &mut r);
        assert!(d.time < before && d.time > d.target);
    }
}
