// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sound: a two-operator FM electric piano, 16 voices. Pure and allocation-free after
//! `Synth::new`, so it runs in the render call and is tested without a host.
//!
//! Ours (2026-12-09): a tine-like tone (modulator at the note's pitch, its depth falling as the
//! note decays, so the attack is bright and the tail round), plus a short high "bell" partial
//! for the hammer. Low notes ring longer than high ones, as on a real electric piano.

use std::f32::consts::TAU;

pub const VOICES: usize = 16;
/// Parameters, 0..1: what the host sees.
pub const PARAMS: usize = 5;
pub const NAMES: [&str; PARAMS] = ["Volume", "Tone", "Decay", "Bell", "Release"];
pub const DEFAULTS: [f32; PARAMS] = [0.8, 0.45, 0.5, 0.35, 0.3];

#[derive(Clone, Copy, Default)]
struct Voice {
    note: u8,
    on: bool,
    /// Key released while the sustain pedal is down: release when the pedal comes up.
    held: bool,
    vel: f32,
    phase_c: f32,
    phase_m: f32,
    phase_b: f32,
    amp: f32,
    /// Per-sample multipliers of the decay (key down) and release (key up).
    decay: f32,
    index: f32,
    bell: f32,
    releasing: bool,
    attack: f32,
    age: u64,
}

pub struct Synth {
    pub params: [f32; PARAMS],
    sr: f32,
    voices: [Voice; VOICES],
    sustain: bool,
    clock: u64,
}

/// The text a parameter shows, without needing voice state.
pub fn display_param(params: &[f32; PARAMS], i: usize) -> String {
    let v = params.get(i).copied().unwrap_or(0.0);
    match i {
        0 => {
            if v <= 0.0 {
                "-inf dB".into()
            } else {
                format!("{:.1} dB", 20.0 * (v * v).log10())
            }
        }
        2 => format!("{:.1} s", decay_seconds_for(params[2], 60)),
        4 => format!("{:.0} ms", release_seconds_for(params[4]) * 1000.0),
        _ => format!("{:.0}%", v * 100.0),
    }
}

fn decay_seconds_for(param: f32, note: u8) -> f32 {
    // 1.5 s to 12 s at middle C, longer below and shorter above.
    let base = 1.5 * 8f32.powf(param);
    base * 2f32.powf((60.0 - note as f32) / 24.0)
}

fn release_seconds_for(param: f32) -> f32 {
    0.03 + 0.8 * param * param
}

impl Synth {
    pub fn new(sr: f32) -> Synth {
        let sr = if sr.is_finite() && sr > 0.0 { sr } else { 44100.0 };
        Synth { params: DEFAULTS, sr, voices: [Voice::default(); VOICES], sustain: false, clock: 0 }
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        if sr.is_finite() && sr > 0.0 {
            self.sr = sr;
        }
    }

    /// The text a parameter shows.
    pub fn display(&self, i: usize) -> String {
        display_param(&self.params, i)
    }

    fn decay_seconds(&self, note: u8) -> f32 {
        decay_seconds_for(self.params[2], note)
    }

    fn release_seconds(&self) -> f32 {
        release_seconds_for(self.params[4])
    }

    /// A per-sample multiplier that falls 60 dB in `secs`.
    fn per_sample(&self, secs: f32) -> f32 {
        (-6.9078 / (secs.max(0.001) * self.sr)).exp()
    }

    /// A MIDI message (status, data1, data2).
    pub fn midi(&mut self, m: [u8; 3]) {
        match (m[0] & 0xf0, m[2]) {
            (0x90, v) if v > 0 => self.note_on(m[1], v),
            (0x80, _) | (0x90, _) => self.note_off(m[1]),
            (0xb0, v) if m[1] == 64 => {
                self.sustain = v >= 64;
                if !self.sustain {
                    for i in 0..VOICES {
                        if self.voices[i].held {
                            self.voices[i].held = false;
                            self.release(i);
                        }
                    }
                }
            }
            // All sound off: silence now. All notes off: release.
            (0xb0, _) if m[1] == 120 => {
                for v in &mut self.voices {
                    *v = Voice::default();
                }
            }
            (0xb0, _) if m[1] == 123 => {
                self.sustain = false;
                for i in 0..VOICES {
                    self.voices[i].held = false;
                    if self.voices[i].on {
                        self.release(i);
                    }
                }
            }
            _ => {}
        }
    }

    fn note_on(&mut self, note: u8, vel: u8) {
        self.clock += 1;
        // The same key again takes its own voice; else a free one; else the oldest.
        let i = (0..VOICES)
            .find(|&i| self.voices[i].on && self.voices[i].note == note)
            .or_else(|| (0..VOICES).find(|&i| !self.voices[i].on))
            .unwrap_or_else(|| (0..VOICES).min_by_key(|&i| self.voices[i].age).unwrap_or(0));
        let vel = vel as f32 / 127.0;
        let decay = self.per_sample(self.decay_seconds(note));
        let v = &mut self.voices[i];
        let same_sounding = v.on && v.note == note;
        *v = Voice {
            note,
            on: true,
            vel,
            phase_c: if same_sounding { v.phase_c } else { 0.0 },
            phase_m: if same_sounding { v.phase_m } else { 0.0 },
            phase_b: if same_sounding { v.phase_b } else { 0.0 },
            amp: if same_sounding { v.amp } else { 0.0 },
            decay,
            index: 0.6 + 4.0 * self.params[1] * (0.4 + 0.6 * vel),
            bell: self.params[3] * vel,
            attack: 0.0,
            age: self.clock,
            ..Voice::default()
        };
    }

    fn note_off(&mut self, note: u8) {
        for i in 0..VOICES {
            let v = self.voices[i];
            if v.on && v.note == note && !v.releasing {
                if self.sustain {
                    self.voices[i].held = true;
                } else {
                    self.release(i);
                }
            }
        }
    }

    fn release(&mut self, i: usize) {
        let r = self.per_sample(self.release_seconds());
        let v = &mut self.voices[i];
        v.releasing = true;
        v.decay = v.decay.min(r);
    }

    /// The voices playing now (for tests).
    pub fn active(&self) -> usize {
        self.voices.iter().filter(|v| v.on).count()
    }

    /// Adds `n` frames into `l` and `r` from `from`.
    pub fn render(&mut self, l: &mut [f32], r: &mut [f32], from: usize, n: usize) {
        let end = from.saturating_add(n).min(l.len()).min(r.len());
        if from >= end {
            return;
        }
        let gain = self.params[0] * self.params[0] * 0.35;
        let sr = self.sr;
        let att = 1.0 / (0.002 * sr);
        let index_fall = (-1.0 / (0.35 * sr)).exp();
        let bell_fall = (-1.0 / (0.04 * sr)).exp();
        for v in self.voices.iter_mut().filter(|v| v.on) {
            let hz = 440.0 * 2f32.powf((v.note as f32 - 69.0) / 12.0);
            let (dc, db) = (hz / sr, hz * 14.0 / sr);
            // Keys at the left and right of the keyboard sit a little left and right.
            let pan = ((v.note as f32 - 64.0) / 48.0).clamp(-1.0, 1.0) * 0.3;
            let (gl, gr) = (gain * (1.0 - pan), gain * (1.0 + pan));
            for f in from..end {
                if v.attack < 1.0 {
                    v.attack = (v.attack + att).min(1.0);
                    v.amp = v.amp.max(v.attack * v.vel);
                } else {
                    v.amp *= v.decay;
                }
                v.index *= index_fall.max(v.decay);
                v.bell *= bell_fall;
                v.phase_m = (v.phase_m + dc).fract();
                v.phase_b = (v.phase_b + db).fract();
                let m = (v.phase_m * TAU).sin() * v.index;
                v.phase_c = (v.phase_c + dc).fract();
                let s = ((v.phase_c * TAU + m).sin() + (v.phase_b * TAU).sin() * v.bell * 0.5) * v.amp;
                l[f] += s * gl;
                r[f] += s * gr;
            }
            if v.amp < 0.0001 && v.attack >= 1.0 {
                *v = Voice::default();
            }
        }
        // A soft ceiling, so a big chord bends instead of clipping.
        for x in l[from..end].iter_mut().chain(r[from..end].iter_mut()) {
            *x /= (1.0 + *x * *x).sqrt();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn run(s: &mut Synth, frames: usize) -> Vec<f32> {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        s.render(&mut l, &mut r, 0, frames);
        l
    }

    #[test]
    fn a_key_sounds_decays_and_stops_after_its_release() {
        let mut s = Synth::new(44100.0);
        assert_eq!(rms(&run(&mut s, 512)), 0.0, "silent before a key");
        s.midi([0x90, 60, 100]);
        let a = rms(&run(&mut s, 4410));
        let b = rms(&run(&mut s, 44100));
        assert!(a > 0.05 && b < a, "sounds, then decays: {a} {b}");
        s.midi([0x80, 60, 0]);
        run(&mut s, 44100);
        assert_eq!(s.active(), 0, "the voice is free after its release");
    }

    #[test]
    fn the_pedal_holds_released_keys_until_it_comes_up() {
        let mut s = Synth::new(44100.0);
        s.midi([0xb0, 64, 127]);
        s.midi([0x90, 48, 90]);
        s.midi([0x80, 48, 0]);
        run(&mut s, 22050);
        assert_eq!(s.active(), 1, "held by the pedal");
        s.midi([0xb0, 64, 0]);
        run(&mut s, 44100);
        assert_eq!(s.active(), 0);
    }

    #[test]
    fn more_keys_than_voices_take_the_oldest_and_never_clip() {
        let mut s = Synth::new(44100.0);
        for n in 30..60 {
            s.midi([0x90, n, 127]);
        }
        assert_eq!(s.active(), VOICES);
        let out = run(&mut s, 4410);
        assert!(out.iter().all(|x| x.abs() < 1.0), "the ceiling holds");
        s.midi([0xb0, 120, 0]);
        assert_eq!(s.active(), 0, "all sound off");
    }

    #[test]
    fn velocity_makes_it_louder_and_low_keys_ring_longer() {
        let mut soft = Synth::new(44100.0);
        soft.midi([0x90, 60, 30]);
        let mut hard = Synth::new(44100.0);
        hard.midi([0x90, 60, 120]);
        assert!(rms(&run(&mut hard, 4410)) > 2.0 * rms(&run(&mut soft, 4410)));
        let s = Synth::new(44100.0);
        assert!(s.decay_seconds(36) > s.decay_seconds(84));
        assert_eq!(s.display(0), "-3.9 dB");
    }

    #[test]
    fn non_finite_or_non_positive_sample_rate_is_ignored() {
        let mut s = Synth::new(44100.0);
        s.set_sample_rate(f32::NAN);
        s.set_sample_rate(f32::INFINITY);
        s.set_sample_rate(-44100.0);
        s.set_sample_rate(0.0);
        s.midi([0x90, 60, 100]);
        let out = run(&mut s, 512);
        assert!(out.iter().all(|v| v.is_finite()) && rms(&out) > 0.01);
    }

    #[test]
    fn retriggering_same_note_preserves_phase_without_hard_click() {
        let mut s = Synth::new(44100.0);
        // Zero bell and low tone so the carrier phase continuity is cleanly visible.
        s.params[1] = 0.0;
        s.params[3] = 0.0;
        s.midi([0x90, 60, 100]);
        let a = run(&mut s, 200);
        let last = *a.last().unwrap();
        s.midi([0x90, 60, 100]);
        let b = run(&mut s, 64);
        assert!((b[0] - last).abs() < 0.05, "hard click on retrigger: last={last} first={}", b[0]);
    }
}
