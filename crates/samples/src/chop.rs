// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Chop: where slices go. Tap (a marker where a pad was hit), Transient (where hits start),
//! Grid (beats from the tempo) and Even (equal parts), plus snapping a marker to a zero crossing.
//! All positions are frames into the sample's audio.

use crate::meta::Slice;

/// Analysis step for transients, frames (5.8 ms at 44.1 kHz).
pub const HOP: usize = 256;
const WIN: usize = 512;

/// `n` equal slices over `a..b`.
pub fn even(a: u64, b: u64, n: usize) -> Vec<Slice> {
    let n = n.max(1) as u64;
    let len = b.saturating_sub(a);
    (0..n).map(|k| Slice { start: a + len * k / n, end: a + len * (k + 1) / n, clean: None }).collect()
}

/// Slices of `beats` beats each at `bpm` from `a`, the last one ending at `b`.
pub fn grid(a: u64, b: u64, rate: u32, bpm: f32, beats: f32) -> Vec<Slice> {
    let step = (rate as f64 * 60.0 / bpm.max(1.0) as f64 * beats.max(1.0 / 16.0) as f64).max(1.0);
    let mut out = Vec::new();
    let mut k = 0u64;
    loop {
        let s = a + (k as f64 * step).round() as u64;
        if s >= b {
            break;
        }
        let e = (a + ((k + 1) as f64 * step).round() as u64).min(b);
        // A last sliver shorter than a quarter of a slice joins the one before.
        if e == b && (e - s) as f64 * 4.0 < step && !out.is_empty() {
            let last: &mut Slice = out.last_mut().unwrap();
            last.end = b;
            break;
        }
        out.push(Slice { start: s, end: e, clean: None });
        k += 1;
    }
    out
}

/// Slices starting at each marker (sorted, deduplicated), each ending at the next, the last at `b`.
pub fn from_markers(markers: &[u64], b: u64) -> Vec<Slice> {
    let mut m: Vec<u64> = markers.iter().copied().filter(|&x| x < b).collect();
    m.sort_unstable();
    m.dedup();
    m.iter().enumerate().map(|(i, &s)| Slice { start: s, end: m.get(i + 1).copied().unwrap_or(b), clean: None }).collect()
}

/// Tap: a new slice starts at `pos` and runs to the next slice's start (or `b`); the slice it
/// falls in now ends there. Returns the new slice's index, or the existing one's if a slice
/// already starts within 10 ms (a double hit).
pub fn tap(slices: &mut Vec<Slice>, pos: u64, b: u64, rate: u32) -> usize {
    let near = rate as u64 / 100;
    if let Some(i) = slices.iter().position(|s| s.start.abs_diff(pos) <= near) {
        return i;
    }
    let i = slices.iter().position(|s| s.start > pos).unwrap_or(slices.len());
    let end = slices.get(i).map_or(b, |s| s.start);
    if i > 0 {
        let prev = &mut slices[i - 1];
        if prev.end > pos {
            prev.end = pos;
        }
    }
    slices.insert(i, Slice { start: pos, end, clean: None });
    i
}

/// Remove slice `i`; the one before takes over its frames.
pub fn remove(slices: &mut Vec<Slice>, i: usize) {
    if i >= slices.len() {
        return;
    }
    let s = slices.remove(i);
    if i > 0 {
        let prev = &mut slices[i - 1];
        if prev.end == s.start {
            prev.end = s.end;
        }
    }
}

/// The zero crossing nearest `pos` within `radius` frames, or `pos` if there is none.
pub fn snap_zero(mono: &[f32], pos: usize, radius: usize) -> usize {
    if mono.len() < 2 {
        return pos;
    }
    let pos = pos.min(mono.len() - 1);
    for d in 0..=radius {
        for p in [pos.checked_sub(d), Some(pos + d)].into_iter().flatten() {
            if p >= 1 && p < mono.len() && (mono[p - 1] <= 0.0) != (mono[p] <= 0.0) {
                return p;
            }
        }
    }
    pos
}

/// The onset strength per hop: the rise in log energy of the signal's first difference (which
/// weighs the bright attack of a hit over the body of a sound).
pub fn onset_curve(mono: &[f32]) -> Vec<f32> {
    let hops = mono.len() / HOP;
    let mut prev = f32::NAN;
    (0..hops)
        .map(|k| {
            let a = (k * HOP).max(1);
            let b = (k * HOP + WIN).min(mono.len());
            let e: f32 = (a..b).map(|n| (mono[n] - mono[n - 1]).powi(2)).sum::<f32>() / WIN as f32;
            let l = (e + 1e-10).ln();
            let d = if prev.is_nan() { 0.0 } else { (l - prev).max(0.0) };
            prev = l;
            d
        })
        .collect()
}

/// Where hits start, as frames. `sensitivity` 0..1: higher finds softer hits.
pub fn onsets(mono: &[f32], rate: u32, sensitivity: f32) -> Vec<usize> {
    let d = onset_curve(mono);
    let delta = 0.6 + (1.0 - sensitivity.clamp(0.0, 1.0)) * 3.0;
    let gap = (rate as usize / 20).div_ceil(HOP); // 50 ms
    let quiet = 10f32.powf(-50.0 / 20.0);
    let mut out: Vec<usize> = Vec::new();
    let mut last: Option<usize> = None;
    for k in 1..d.len() {
        let lo = k.saturating_sub(16);
        let hi = (k + 17).min(d.len());
        let mean = d[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        let peak = (k.saturating_sub(3)..(k + 4).min(d.len())).all(|j| d[j] <= d[k]);
        if !peak || d[k] < mean + delta {
            continue;
        }
        if last.is_some_and(|l| k - l < gap) {
            continue;
        }
        let a = k * HOP;
        let b = (a + WIN).min(mono.len());
        let top = mono[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if top < quiet {
            continue;
        }
        // The first sample in the window that reaches a quarter of its peak, then back to the
        // zero crossing before it (at most 2 ms) so the slice starts cleanly.
        let first = (a..b).find(|&i| mono[i].abs() >= top * 0.25).unwrap_or(a);
        let back = rate as usize / 500;
        let mut s = first;
        while s > first.saturating_sub(back) && s > 0 && (mono[s - 1] <= 0.0) == (mono[s] <= 0.0) {
            s -= 1;
        }
        out.push(s);
        last = Some(k);
    }
    out
}

/// Transient slices over `a..b`: one starting at `a`, then one per hit found inside.
pub fn transients(mono: &[f32], rate: u32, a: u64, b: u64, sensitivity: f32) -> Vec<Slice> {
    let (ua, ub) = (a as usize, (b as usize).min(mono.len()));
    let mut m = vec![a];
    let min = rate as u64 / 50; // nothing within 20 ms of the start
    for o in onsets(&mono[ua.min(ub)..ub], rate, sensitivity) {
        let p = a + o as u64;
        if p >= a + min {
            m.push(p);
        }
    }
    from_markers(&m, b)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Decaying noise bursts (drum-like hits) at the given times in seconds.
    pub(crate) fn hits(rate: u32, secs: f32, at: &[(f32, f32)]) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        let mut v = vec![0.0f32; n];
        let mut s: u64 = 12345;
        for &(t, level) in at {
            let start = (t * rate as f32) as usize;
            for i in 0..(rate as usize / 4) {
                if start + i >= n {
                    break;
                }
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let r = ((s >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0;
                v[start + i] += r * level * (-(i as f32) / (rate as f32 * 0.04)).exp();
            }
        }
        v
    }

    #[test]
    fn even_and_grid_cover_the_range() {
        let e = even(100, 1100, 4);
        assert_eq!(e.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(100, 350), (350, 600), (600, 850), (850, 1100)]);
        // 120 BPM, one beat = 22050 frames; 2 s = 4 beats.
        let g = grid(0, 88200, 44100, 120.0, 1.0);
        assert_eq!(g.len(), 4);
        assert_eq!(g[1].start, 22050);
        assert_eq!(g[3].end, 88200);
        // A sliver at the end joins the last slice.
        let g = grid(0, 88200 + 1000, 44100, 120.0, 1.0);
        assert_eq!(g.len(), 4);
        assert_eq!(g[3].end, 89200);
    }

    #[test]
    fn tap_splits_and_ignores_a_double_hit() {
        let mut s = Vec::new();
        assert_eq!(tap(&mut s, 0, 10000, 44100), 0);
        assert_eq!(tap(&mut s, 5000, 10000, 44100), 1);
        assert_eq!(tap(&mut s, 2000, 10000, 44100), 1);
        assert_eq!(s.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(0, 2000), (2000, 5000), (5000, 10000)]);
        assert_eq!(tap(&mut s, 2100, 10000, 44100), 1, "within 10 ms is the same slice");
        remove(&mut s, 1);
        assert_eq!(s.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(0, 5000), (5000, 10000)]);
    }

    #[test]
    fn snap_finds_the_nearest_crossing() {
        let v = [0.5, 0.4, 0.3, -0.1, -0.2, -0.3, -0.2, 0.1];
        assert_eq!(snap_zero(&v, 1, 4), 3);
        assert_eq!(snap_zero(&v, 6, 4), 7);
        assert_eq!(snap_zero(&[0.5; 8], 4, 2), 4);
    }

    #[test]
    fn transients_find_each_hit_within_five_ms() {
        let rate = 44100;
        let at = [(0.1, 0.9), (0.6, 0.5), (1.1, 0.8), (1.35, 0.3), (1.9, 0.7)];
        let v = hits(rate, 2.5, &at);
        let o = onsets(&v, rate, 0.5);
        assert_eq!(o.len(), at.len(), "{o:?}");
        for (f, (t, _)) in o.iter().zip(at) {
            let want = (t * rate as f32) as i64;
            assert!((*f as i64 - want).abs() < rate as i64 / 200, "{f} vs {want}");
        }
        let s = transients(&v, rate, 0, v.len() as u64, 0.5);
        assert_eq!(s.len(), 6, "a slice from the start plus one per hit");
        assert_eq!(s[0].start, 0);
        assert_eq!(s.last().unwrap().end, v.len() as u64);
    }

    #[test]
    fn low_sensitivity_skips_soft_hits() {
        let rate = 44100;
        let v = hits(rate, 2.0, &[(0.2, 0.9), (0.7, 0.9), (1.2, 0.02)]);
        let hard = onsets(&v, rate, 0.0).len();
        let soft = onsets(&v, rate, 1.0).len();
        assert!(hard <= soft, "{hard} {soft}");
        assert_eq!(soft, 3);
    }
}
