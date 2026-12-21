// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The oscillator: its types, categories and waves (what the panel's oscillator picker shows), and
//! the band-limited waves themselves.
//!
//! Saws and squares are naive waves with a polynomial step correction at each jump (polyBLEP);
//! the wave tables are sums of harmonics, one table per octave so no harmonic passes half the
//! sample rate.

use std::f32::consts::TAU;
use std::sync::OnceLock;

/// One oscillator type: its categories, each with what Osc Ctrl does and its waves.
pub struct Type {
    pub name: &'static str,
    pub cats: &'static [Cat],
}

pub struct Cat {
    pub name: &'static str,
    pub ctrl: &'static str,
    pub waves: &'static [&'static str],
}

pub const ANALOG: usize = 0;
pub const SUPER: usize = 1;
pub const WAVE: usize = 2;
pub const FM: usize = 3;

/// Analog categories.
pub const PURE: usize = 0;
pub const SHAPE: usize = 1;
pub const SYNC: usize = 2;
pub const SUB: usize = 3;

pub const TYPES: &[Type] = &[
    Type {
        name: "Analog",
        cats: &[
            Cat { name: "Pure", ctrl: "drive", waves: &["Saw", "Square", "Triangle", "Sine", "Noise"] },
            Cat { name: "Shape", ctrl: "pulse width (Square), lean towards a saw (Triangle)", waves: &["Square", "Triangle"] },
            Cat { name: "Sync", ctrl: "the synced oscillator's pitch", waves: &["Saw", "Square"] },
            Cat { name: "Sub Osc", ctrl: "level of the octave below", waves: &["Square Saw", "Sine Saw"] },
        ],
    },
    Type { name: "Super", cats: &[Cat { name: "Super", ctrl: "detune spread", waves: &["Saw", "Square"] }] },
    Type {
        name: "Wave",
        cats: &[Cat { name: "Waves", ctrl: "blend into the next wave", waves: &["Organ", "Flute", "Clarinet", "Sax", "Strings", "Vox", "Glass"] }],
    },
    Type {
        name: "FM",
        cats: &[
            Cat { name: "2-op", ctrl: "modulation depth (brightness)", waves: &["×0.5", "×1", "×2", "×3", "×4", "×5", "×7"] },
            Cat { name: "3-op chain", ctrl: "modulation depth (brightness)", waves: &["×1", "×2", "×3"] },
        ],
    },
];

/// The most categories and waves any type has: the range of Osc Category and Osc Wave.
pub const MAX_CATS: usize = 4;
pub const MAX_WAVES: usize = 7;

/// The type, category and wave a setting names, each kept in range for the one above it.
pub fn pick(ty: usize, cat: usize, wave: usize) -> (usize, usize, usize) {
    let ty = ty.min(TYPES.len() - 1);
    let cat = cat.min(TYPES[ty].cats.len() - 1);
    let wave = wave.min(TYPES[ty].cats[cat].waves.len() - 1);
    (ty, cat, wave)
}

/// The frequency ratio of an FM wave ("×2").
pub fn fm_ratio(wave: &str) -> f32 {
    wave.trim_start_matches('×').parse().unwrap_or(1.0)
}

/// The `osc` answer the panel's oscillator picker reads (docs/EXTENSIONS.md).
pub fn answer() -> serde_json::Value {
    let types: Vec<serde_json::Value> = TYPES
        .iter()
        .map(|t| {
            let cats: Vec<serde_json::Value> = t.cats.iter().map(|c| serde_json::json!({"name": c.name, "ctrl": c.ctrl, "waves": c.waves})).collect();
            serde_json::json!({"name": t.name, "categories": cats})
        })
        .collect();
    serde_json::json!({"ok": true, "waves_known": true, "types": types})
}

/// The step correction for a jump of +2 (a saw's reset) at phase `t` with increment `dt`.
#[inline]
pub fn blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[inline]
pub fn saw(t: f32, dt: f32) -> f32 {
    2.0 * t - 1.0 - blep(t, dt)
}

#[inline]
pub fn pulse(t: f32, dt: f32, width: f32) -> f32 {
    let mut t2 = t + 1.0 - width;
    if t2 >= 1.0 {
        t2 -= 1.0;
    }
    // A saw minus a saw shifted by the width: -1 for `width` of the cycle, then +1, both edges
    // corrected.
    saw(t, dt) - saw(t2, dt) - (2.0 * width - 1.0)
}

#[inline]
pub fn tri(t: f32) -> f32 {
    let x = 4.0 * t;
    if t < 0.25 {
        x
    } else if t < 0.75 {
        2.0 - x
    } else {
        x - 4.0
    }
}

const SINE_N: usize = 4096;

fn sine_table() -> &'static [f32] {
    static T: OnceLock<Vec<f32>> = OnceLock::new();
    T.get_or_init(|| (0..=SINE_N).map(|i| (TAU * i as f32 / SINE_N as f32).sin()).collect())
}

/// sin(2π t) for any t, from a table.
#[inline]
pub fn sine(t: f32) -> f32 {
    let t = t - t.floor();
    let x = t * SINE_N as f32;
    let i = (x as usize).min(SINE_N - 1);
    let f = x - i as f32;
    let s = sine_table();
    s[i] + (s[i + 1] - s[i]) * f
}

/// The wave tables: a cycle of `TABLE` samples per wave per octave level.
pub const TABLE: usize = 2048;
/// Level `l` holds harmonics up to `64 >> l`.
const LEVELS: usize = 7;
const TOP_HARMONIC: usize = 64;

/// The harmonics of a Wave-type wave by number (1-based) as amplitudes.
fn recipe(name: &str) -> Vec<f32> {
    let mut a = vec![0.0f32; TOP_HARMONIC + 1];
    match name {
        // Drawbars 16' 8' 5 1/3' 4' 2 2/3' 2' out: fundamental and the octaves and fifths above.
        "Organ" => {
            for (h, g) in [(1, 1.0), (2, 0.8), (3, 0.6), (4, 0.5), (6, 0.35), (8, 0.3), (10, 0.15), (12, 0.12), (16, 0.1)] {
                a[h] = g;
            }
        }
        "Flute" => {
            for (h, g) in [(1, 1.0), (2, 0.3), (3, 0.12), (4, 0.05), (5, 0.02)] {
                a[h] = g;
            }
        }
        "Clarinet" => {
            for h in (1..=TOP_HARMONIC).step_by(2) {
                a[h] = 1.0 / (h as f32).powf(1.1);
            }
            a[2] = 0.05;
        }
        "Sax" => {
            for h in 1..=TOP_HARMONIC {
                // A bright reed with a hump around the 3rd-5th harmonic.
                let hump = (-((h as f32 - 4.0) / 3.0).powi(2)).exp();
                a[h] = (0.6 / h as f32 + 0.5 * hump).min(1.0);
            }
        }
        "Strings" => {
            for h in 1..=TOP_HARMONIC {
                // A saw with its very top rolled off and the low-mid body raised.
                a[h] = (1.0 / h as f32) * (1.0 + 0.6 * (-((h as f32 - 3.0) / 2.5).powi(2)).exp()) * (-(h as f32) / 40.0).exp();
            }
        }
        "Vox" => {
            // "Ah": two formant humps, near 700 Hz and 1.2 kHz at a 110 Hz voice.
            for h in 1..=TOP_HARMONIC {
                let f = h as f32 * 110.0;
                let f1 = (-((f - 700.0) / 180.0).powi(2)).exp();
                let f2 = 0.7 * (-((f - 1200.0) / 220.0).powi(2)).exp();
                let f3 = 0.25 * (-((f - 2600.0) / 300.0).powi(2)).exp();
                a[h] = 0.25 / h as f32 + f1 + f2 + f3;
            }
        }
        "Glass" => {
            for (h, g) in [(1, 1.0), (4, 0.5), (7, 0.35), (11, 0.25), (16, 0.15), (23, 0.1)] {
                a[h] = g;
            }
        }
        _ => {
            for h in 1..=TOP_HARMONIC {
                a[h] = 1.0 / h as f32;
            }
        }
    }
    a
}

/// All Wave-type waves, `[wave][level]`, each normalised to a peak of 1.
pub fn tables() -> &'static [Vec<Vec<f32>>] {
    static T: OnceLock<Vec<Vec<Vec<f32>>>> = OnceLock::new();
    T.get_or_init(|| {
        TYPES[WAVE].cats[0]
            .waves
            .iter()
            .map(|w| {
                let amps = recipe(w);
                let full = build(&amps, TOP_HARMONIC);
                let peak = full.iter().fold(0.0f32, |m, x| m.max(x.abs())).max(1e-6);
                (0..LEVELS)
                    .map(|l| {
                        let mut t = if l == 0 { full.clone() } else { build(&amps, (TOP_HARMONIC >> l).max(1)) };
                        t.iter_mut().for_each(|x| *x /= peak);
                        t.push(t[0]);
                        t
                    })
                    .collect()
            })
            .collect()
    })
}

fn build(amps: &[f32], top: usize) -> Vec<f32> {
    let mut t = vec![0.0f32; TABLE];
    for (h, &g) in amps.iter().enumerate().take(top + 1).skip(1) {
        if g == 0.0 {
            continue;
        }
        for (i, x) in t.iter_mut().enumerate() {
            *x += g * sine((h * i) as f32 / TABLE as f32);
        }
    }
    t
}

/// The table level for a phase increment: the first whose top harmonic stays under Nyquist.
#[inline]
pub fn level(dt: f32) -> usize {
    let max_h = 0.5 / dt.max(1e-9);
    let mut l = 0;
    while l + 1 < LEVELS && ((TOP_HARMONIC >> l) as f32) > max_h {
        l += 1;
    }
    l
}

#[inline]
pub fn table_at(t: &[f32], phase: f32) -> f32 {
    let x = phase * TABLE as f32;
    let i = (x as usize).min(TABLE - 1);
    let f = x - i as f32;
    t[i] + (t[i + 1] - t[i]) * f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_lands_on_a_real_wave() {
        assert_eq!(pick(9, 9, 9), (FM, 1, 2));
        assert_eq!(pick(SUPER, 3, 0), (SUPER, 0, 0));
        let most_cats = TYPES.iter().map(|t| t.cats.len()).max().unwrap();
        let most_waves = TYPES.iter().flat_map(|t| t.cats.iter()).map(|c| c.waves.len()).max().unwrap();
        assert_eq!((most_cats, most_waves), (MAX_CATS, MAX_WAVES));
        assert_eq!(fm_ratio("×0.5"), 0.5);
    }

    #[test]
    fn the_waves_are_band_limited() {
        let tables = tables();
        assert_eq!(tables.len(), TYPES[WAVE].cats[0].waves.len());
        // A high note picks a table with few harmonics.
        assert_eq!(level(440.0 / 48000.0), 1);
        assert_eq!(level(2000.0 / 48000.0), 3);
        assert_eq!(level(55.0 / 48000.0), 0);
        for w in tables {
            let peak = w[0].iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!((peak - 1.0).abs() < 1e-3);
        }
        // A corrected saw stays inside ±1.1 and averages to zero.
        let dt = 1000.0 / 48000.0;
        let mut t = 0.0;
        let mut sum = 0.0;
        for _ in 0..48000 {
            let s = saw(t, dt);
            assert!(s.abs() < 1.1);
            sum += s;
            t += dt;
            if t >= 1.0 {
                t -= 1.0;
            }
        }
        assert!((sum / 48000.0).abs() < 0.01);
    }
}
