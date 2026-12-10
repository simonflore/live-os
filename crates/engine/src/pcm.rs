// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine's float output in the codec's format. Seen 2026-12-06: the codec takes only
//! S32_LE, 2 channels, 44.1 kHz, interleaved.

/// Interleaves `l` and `r` into `out` as S32, clamping to [-1, 1]. `out` holds 2 × `l.len()`.
pub fn to_s32_interleaved(l: &[f32], r: &[f32], out: &mut [i32]) {
    debug_assert_eq!(l.len(), r.len());
    debug_assert_eq!(out.len(), 2 * l.len());
    for (i, (a, b)) in l.iter().zip(r).enumerate() {
        out[2 * i] = to_s32(*a);
        out[2 * i + 1] = to_s32(*b);
    }
}

fn to_s32(x: f32) -> i32 {
    // NaN maps to 0 (`as` saturates and maps NaN to 0); f64 keeps the full 32-bit range.
    (x.clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_scales_and_clamps() {
        let mut out = [7i32; 8];
        to_s32_interleaved(&[0.0, 1.0, -1.0, 2.0], &[0.5, -2.0, f32::NAN, -0.5], &mut out);
        assert_eq!(out[0], 0);
        assert_eq!(out[1], (0.5f64 * i32::MAX as f64) as i32);
        assert_eq!(out[2], i32::MAX);
        assert_eq!(out[3], -i32::MAX, "clamped");
        assert_eq!(out[4], -i32::MAX);
        assert_eq!(out[5], 0, "NaN is silence");
        assert_eq!(out[6], i32::MAX, "clamped");
        assert_eq!(out[7], (-0.5f64 * i32::MAX as f64) as i32);
    }
}
