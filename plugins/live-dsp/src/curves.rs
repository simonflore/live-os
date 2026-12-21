// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! How a control's 0..1 value reads in its own units, and the choices both instruments offer.
//! Saved sounds keep the 0..1 values: a curve here never changes once released.

pub const MODES: &[&str] = &["Poly", "Mono", "Legato"];
pub const VIBRATOS: &[&str] = &["Off", "On", "Wheel", "AfterTouch"];
pub const VELOCITIES: &[&str] = &["Off", "Light", "Full"];
pub const TRACKS: &[&str] = &["Off", "1/3", "2/3", "1"];
pub const SHAPES: &[&str] = &["Triangle", "Saw", "Square", "S/H"];
pub const SYNCS: &[&str] = &["Free", "2 Bars", "1 Bar", "1/2", "1/4", "1/4 T", "1/8", "1/8 T", "1/16"];
/// Beats per LFO cycle for each of `SYNCS` (after Free).
const SYNC_BEATS: [f32; 8] = [8.0, 4.0, 2.0, 1.0, 2.0 / 3.0, 0.5, 1.0 / 3.0, 0.25];
pub const LFO_KEYS: &[&str] = &["Free", "Key"];
pub const VOLUME_DB: (f32, f32) = (-40.0, 6.0);

/// The step a 0..1 value is on, of `n` steps.
pub fn step(v: f32, n: usize) -> usize {
    if n <= 1 {
        0
    } else {
        ((v.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize).min(n - 1)
    }
}

/// The 0..1 value of step `i` of `n`.
pub fn value_of(i: usize, n: usize) -> f32 {
    if n <= 1 {
        0.0
    } else {
        i.min(n - 1) as f32 / (n - 1) as f32
    }
}

pub fn volume_db(v: f32) -> f32 {
    VOLUME_DB.0 + v.clamp(0.0, 1.0) * (VOLUME_DB.1 - VOLUME_DB.0)
}

/// The Volume control as a gain; 0 at the bottom.
pub fn volume_gain(v: f32) -> f32 {
    if v <= 0.001 {
        0.0
    } else {
        10f32.powf(volume_db(v) / 20.0)
    }
}

/// Seconds of an envelope stage.
pub fn time_s(v: f32) -> f32 {
    0.001 * 10000f32.powf(v.clamp(0.0, 1.0))
}

pub fn cutoff_hz(v: f32) -> f32 {
    20.0 * 1000f32.powf(v.clamp(0.0, 1.0))
}

pub fn glide_s(v: f32) -> f32 {
    if v <= 0.001 {
        0.0
    } else {
        2.0 * v.clamp(0.0, 1.0).powi(2)
    }
}

pub fn lfo_hz(v: f32) -> f32 {
    0.05 * 400f32.powf(v.clamp(0.0, 1.0))
}

/// The LFO's rate: Rate (`rate`) when Sync (`sync`) is Free, else a note length at the song's
/// tempo.
pub fn lfo_rate(rate: f32, sync: f32, bpm: f32) -> f32 {
    match step(sync, SYNCS.len()) {
        0 => lfo_hz(rate),
        s => bpm.clamp(20.0, 300.0) / 60.0 / SYNC_BEATS[s - 1],
    }
}

pub fn vib_hz(v: f32) -> f32 {
    3.0 + 6.0 * v.clamp(0.0, 1.0)
}

pub fn vib_cents(v: f32) -> f32 {
    60.0 * v.clamp(0.0, 1.0)
}

pub fn fine_cents(v: f32) -> f32 {
    (v.clamp(0.0, 1.0) - 0.5) * 100.0
}

/// -1..1 for a Signed control.
pub fn signed(v: f32) -> f32 {
    (v.clamp(0.0, 1.0) - 0.5) * 2.0
}

pub fn int(v: f32, min: i32, max: i32) -> i32 {
    min + step(v, (max - min + 1) as usize) as i32
}

/// A time as a control shows it: "250 ms", "1.5 s".
pub fn ms(x: f32) -> String {
    if x < 1000.0 {
        format!("{x:.0} ms")
    } else {
        format!("{:.1} s", x / 1000.0)
    }
}

/// A cutoff as a control shows it: "800 Hz", "2.5 kHz".
pub fn hz(f: f32) -> String {
    if f < 1000.0 {
        format!("{f:.0} Hz")
    } else {
        format!("{:.1} kHz", f / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_their_values_go_both_ways() {
        for n in 1..10 {
            for i in 0..n {
                assert_eq!(step(value_of(i, n), n), i);
            }
        }
        assert_eq!(int(0.5, -2, 2), 0);
    }

    #[test]
    fn a_synced_lfo_follows_the_tempo() {
        assert_eq!(lfo_rate(0.0, 0.0, 120.0), lfo_hz(0.0));
        // 1/4 at 120 BPM: two cycles a second.
        assert_eq!(lfo_rate(0.0, value_of(4, SYNCS.len()), 120.0), 2.0);
    }
}
