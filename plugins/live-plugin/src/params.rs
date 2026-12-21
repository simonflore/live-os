// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A plugin's parameter values, shared by the control side and the audio thread without locks.

use std::sync::atomic::{AtomicU32, Ordering};

/// `N` values in 0..1, each an f32 kept in an atomic.
pub struct Params<const N: usize>([AtomicU32; N]);

impl<const N: usize> Params<N> {
    pub fn new(start: [f32; N]) -> Params<N> {
        Params(start.map(|v| AtomicU32::new(v.to_bits())))
    }

    /// Value `i`; 0 past the last.
    pub fn get(&self, i: usize) -> f32 {
        self.0.get(i).map_or(0.0, |a| f32::from_bits(a.load(Ordering::Relaxed)))
    }

    /// Value `i` to `v`, kept to 0..1. One past the last, or not a number, changes nothing.
    pub fn set(&self, i: usize, v: f32) {
        if let (Some(a), true) = (self.0.get(i), v.is_finite()) {
            a.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn all(&self) -> [f32; N] {
        std::array::from_fn(|i| self.get(i))
    }

    /// Every value, comma-separated: a state chunk's `params=` line.
    pub fn text(&self) -> String {
        self.all().iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")
    }

    /// The values in `text` (as `text` writes them), but those `skip` says to leave.
    pub fn set_text(&self, text: &str, skip: impl Fn(usize) -> bool) {
        for (i, v) in text.split(',').enumerate() {
            if let Ok(x) = v.trim().parse::<f32>() {
                if !skip(i) {
                    self.set(i, x);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_stay_in_range_and_bad_ones_change_nothing() {
        let p = Params::new([0.5, 0.25]);
        p.set(0, 1.5);
        p.set(1, f32::NAN);
        p.set(2, 0.3);
        assert_eq!(p.all(), [1.0, 0.25]);
        assert_eq!(p.get(2), 0.0);
    }

    #[test]
    fn text_goes_round() {
        let p = Params::new([0.1, 0.2, 0.3]);
        let q = Params::new([0.0; 3]);
        q.set_text(&p.text(), |i| i == 1);
        assert_eq!(q.all(), [0.1, 0.0, 0.3]);
        q.set_text("x, 0.7", |_| false);
        assert_eq!(q.all(), [0.1, 0.7, 0.3]);
    }
}
