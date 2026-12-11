// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Summing a slot's block into the output.

pub fn add(out: &mut [f32], src: &[f32]) {
    for (o, s) in out.iter_mut().zip(src) {
        *o += s;
    }
}

/// The largest sample a unit with feedback takes in: +40 dBFS, far above any sound and far
/// below what overflows a filter's state.
pub const SANE_PEAK: f32 = 100.0;

/// `x` as a unit with feedback (reverb, delay, EQ) may take it in: a NaN is silence, and
/// anything else, an infinity too, is held within ±`SANE_PEAK`. One NaN or infinity in such a
/// unit's state would stay there for good and silence the whole output.
#[inline]
pub fn sane(x: f32) -> f32 {
    if x.is_nan() {
        0.0
    } else {
        x.clamp(-SANE_PEAK, SANE_PEAK)
    }
}
