// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Sounds to start from. Each names only the controls it moves from the defaults, in the
//! controls' own units (Hz, ms, %, steps), the way the panel shows them.

use crate::params::{defaults, from_plain, index, osc_value, step, OSC_CAT, OSC_TYPE, OSC_WAVE, PARAMS, TYPES};

pub struct Preset {
    pub name: &'static str,
    pub category: &'static str,
    pub set: &'static [(&'static str, f32)],
}

// Oscillator settings by number: Osc Type 0 Analog, 1 Super, 2 Wave, 3 FM. Analog categories:
// 0 Pure (Saw, Square, Triangle, Sine, Noise), 1 Shape (Square, Triangle), 2 Sync (Saw, Square),
// 3 Sub Osc (Square Saw, Sine Saw). Wave: Organ, Flute, Clarinet, Sax, Strings, Vox, Glass.
// FM 2-op: ×0.5 ×1 ×2 ×3 ×4 ×5 ×7. Filter Type 0 LP12, 1 LP24, 2 HP, 3 BP.
pub const PRESETS: &[Preset] = &[
    Preset { name: "Init", category: "Init", set: &[] },
    // Bass
    Preset {
        name: "Fat Bass",
        category: "Bass",
        set: &[("Volume", 0.7), ("Osc Category", 3.0), ("Osc Ctrl", 60.0), ("Voice Mode", 1.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 280.0), ("Resonance", 20.0), ("KB Track", 1.0), ("Filter Env Amt", 45.0), ("Filter Decay", 320.0), ("Filter Sustain", 10.0), ("Filter Release", 150.0), ("Amp Decay", 900.0), ("Amp Release", 80.0)],
    },
    Preset {
        name: "Sync Bass",
        category: "Bass",
        set: &[("Volume", 5e+00), ("Osc Category", 2.0), ("Osc Ctrl", 25.0), ("Voice Mode", 2.0), ("Glide", 40.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 600.0), ("Resonance", 15.0), ("Filter Env Amt", 50.0), ("Filter Decay", 250.0), ("Filter Sustain", 25.0), ("Amp Release", 90.0), ("Drive", 25.0)],
    },
    Preset {
        name: "FM Bass",
        category: "Bass",
        set: &[("Volume", 3e+00), ("Osc Type", 3.0), ("Osc Wave", 1.0), ("Osc Ctrl", 45.0), ("Voice Mode", 1.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Filter Type", 0.0), ("Cutoff", 6000.0), ("Filter Env Amt", 0.0), ("Amp Decay", 450.0), ("Amp Sustain", 35.0), ("Amp Release", 90.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "Sine Sub",
        category: "Bass",
        set: &[("Volume", 2e+00), ("Osc Wave", 3.0), ("Osc Ctrl", 35.0), ("Voice Mode", 2.0), ("Glide", 30.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 2000.0), ("Resonance", 0.0), ("Filter Env Amt", 0.0), ("Amp Release", 120.0)],
    },
    // Lead
    Preset {
        name: "Sync Lead",
        category: "Lead",
        set: &[("Volume", 1e+00), ("Osc Category", 2.0), ("Osc Ctrl", 40.0), ("Voice Mode", 2.0), ("Glide", 60.0), ("Cutoff", 6000.0), ("Resonance", 10.0), ("Filter Env Amt", 20.0), ("LFO Dest", 2.0), ("LFO Amount", 25.0), ("LFO Rate", 0.3), ("Vib Depth", 30.0), ("Amp Release", 200.0)],
    },
    Preset {
        name: "Square Lead",
        category: "Lead",
        set: &[("Volume", -2e+00), ("Osc Category", 1.0), ("Osc Ctrl", 30.0), ("Unison", 1.0), ("Voice Mode", 2.0), ("Glide", 80.0), ("Vibrato", 1.0), ("Vib Delay", 400.0), ("Vib Depth", 25.0), ("Cutoff", 4500.0), ("Filter Env Amt", 15.0), ("Amp Release", 180.0)],
    },
    Preset {
        name: "Soft Lead",
        category: "Lead",
        set: &[("Volume", 3e+00), ("Osc Wave", 2.0), ("Voice Mode", 2.0), ("Glide", 50.0), ("Vibrato", 1.0), ("Vib Delay", 300.0), ("Vib Depth", 20.0), ("Filter Type", 0.0), ("Cutoff", 3000.0), ("Filter Env Amt", 0.0), ("Amp Attack", 15.0), ("Amp Release", 250.0)],
    },
    Preset {
        name: "Super Lead",
        category: "Lead",
        set: &[("Volume", 0.6), ("Osc Type", 1.0), ("Osc Ctrl", 50.0), ("Voice Mode", 2.0), ("Glide", 50.0), ("Cutoff", 9000.0), ("Resonance", 15.0), ("Filter Env Amt", 10.0), ("Amp Release", 220.0)],
    },
    // Pad
    Preset {
        name: "Super Pad",
        category: "Pad",
        set: &[("Volume", -6e+00), ("Osc Type", 1.0), ("Osc Ctrl", 60.0), ("Cutoff", 2200.0), ("Resonance", 10.0), ("Filter Env Amt", 20.0), ("Filter Attack", 800.0), ("Filter Decay", 2000.0), ("Filter Sustain", 60.0), ("Filter Release", 1500.0), ("Amp Attack", 600.0), ("Amp Release", 1500.0), ("LFO Dest", 1.0), ("LFO Amount", 15.0), ("LFO Rate", 0.2), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Warm Pad",
        category: "Pad",
        set: &[("Volume", -2e+00), ("Osc Category", 1.0), ("Osc Wave", 1.0), ("Osc Ctrl", 40.0), ("Unison", 2.0), ("Cutoff", 1500.0), ("Resonance", 10.0), ("Filter Env Amt", 10.0), ("Amp Attack", 800.0), ("Amp Release", 2000.0), ("Filter Release", 2000.0), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Glass Pad",
        category: "Pad",
        set: &[("Volume", -8e+00), ("Osc Type", 2.0), ("Osc Wave", 6.0), ("Osc Ctrl", 30.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 6000.0), ("Filter Env Amt", 0.0), ("Amp Attack", 400.0), ("Amp Release", 2500.0), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Vox Pad",
        category: "Pad",
        set: &[("Volume", -7e+00), ("Osc Type", 2.0), ("Osc Wave", 5.0), ("Unison", 2.0), ("Filter Type", 0.0), ("Cutoff", 4000.0), ("Filter Env Amt", 0.0), ("Vibrato", 1.0), ("Vib Delay", 600.0), ("Vib Depth", 15.0), ("Amp Attack", 500.0), ("Amp Release", 2000.0), ("Amp Velocity", 1.0)],
    },
    // Brass
    Preset {
        name: "Synth Brass",
        category: "Brass",
        set: &[("Volume", -1e+01), ("Unison", 1.0), ("Cutoff", 600.0), ("Resonance", 10.0), ("Filter Env Amt", 55.0), ("Filter Attack", 60.0), ("Filter Decay", 500.0), ("Filter Sustain", 40.0), ("Filter Release", 250.0), ("Amp Attack", 30.0), ("Amp Release", 250.0)],
    },
    Preset {
        name: "Poly Brass",
        category: "Brass",
        set: &[("Volume", -8e+00), ("Osc Type", 1.0), ("Osc Ctrl", 30.0), ("Cutoff", 500.0), ("Filter Env Amt", 60.0), ("Filter Attack", 80.0), ("Filter Decay", 600.0), ("Filter Sustain", 45.0), ("Amp Attack", 40.0), ("Amp Release", 300.0)],
    },
    Preset {
        name: "Brass Stab",
        category: "Brass",
        set: &[("Volume", -7e+00), ("Unison", 2.0), ("Cutoff", 400.0), ("Filter Env Amt", 70.0), ("Filter Decay", 250.0), ("Filter Sustain", 20.0), ("Amp Decay", 600.0), ("Amp Sustain", 60.0), ("Amp Release", 200.0)],
    },
    // Strings
    Preset {
        name: "String Machine",
        category: "Strings",
        set: &[("Volume", -1e+01), ("Osc Type", 2.0), ("Osc Wave", 4.0), ("Unison", 3.0), ("Filter Type", 0.0), ("Cutoff", 5000.0), ("Filter Env Amt", 0.0), ("Amp Attack", 300.0), ("Amp Release", 1200.0), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Slow Strings",
        category: "Strings",
        set: &[("Volume", -8e+00), ("Osc Type", 1.0), ("Osc Ctrl", 35.0), ("Cutoff", 3500.0), ("Filter Env Amt", 5.0), ("Amp Attack", 700.0), ("Amp Release", 1800.0), ("Vibrato", 1.0), ("Vib Delay", 800.0), ("Vib Depth", 12.0), ("Amp Velocity", 1.0)],
    },
    // Keys
    Preset {
        name: "Poly Keys",
        category: "Keys",
        set: &[("Volume", -1e+01), ("Osc Wave", 1.0), ("Unison", 1.0), ("Cutoff", 900.0), ("Filter Env Amt", 50.0), ("Filter Decay", 600.0), ("Filter Sustain", 20.0), ("Amp Decay", 2000.0), ("Amp Sustain", 0.0), ("Amp Release", 400.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "FM E-Piano",
        category: "Keys",
        set: &[("Volume", -6e+00), ("Osc Type", 3.0), ("Osc Wave", 1.0), ("Osc Ctrl", 35.0), ("Filter Type", 0.0), ("Cutoff", 12000.0), ("Filter Env Amt", 0.0), ("Amp Decay", 3000.0), ("Amp Sustain", 0.0), ("Amp Release", 300.0), ("Amp Velocity", 2.0), ("Vibrato", 0.0)],
    },
    Preset {
        name: "FM Bell",
        category: "Keys",
        set: &[("Volume", -6e+00), ("Osc Type", 3.0), ("Osc Wave", 5.0), ("Osc Ctrl", 50.0), ("Filter Type", 0.0), ("Cutoff", 14000.0), ("Filter Env Amt", 0.0), ("Amp Decay", 4000.0), ("Amp Sustain", 0.0), ("Amp Release", 2000.0), ("Amp Velocity", 2.0), ("Vibrato", 0.0)],
    },
    Preset {
        name: "Organ Wave",
        category: "Keys",
        set: &[("Volume", -8e+00), ("Osc Type", 2.0), ("Osc Wave", 0.0), ("Filter Type", 0.0), ("Cutoff", 20000.0), ("Resonance", 0.0), ("Filter Env Amt", 0.0), ("Amp Attack", 5.0), ("Amp Release", 60.0), ("Amp Velocity", 0.0), ("Vibrato", 1.0), ("Vib Depth", 10.0), ("Vib Rate", 6.5)],
    },
    // Pluck
    Preset {
        name: "Saw Pluck",
        category: "Pluck",
        set: &[("Volume", -6e+00), ("Unison", 1.0), ("Cutoff", 250.0), ("Filter Env Amt", 70.0), ("Filter Decay", 250.0), ("Filter Sustain", 0.0), ("Amp Decay", 700.0), ("Amp Sustain", 0.0), ("Amp Release", 300.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "Hollow Pluck",
        category: "Pluck",
        set: &[("Volume", -9e+00), ("Osc Category", 1.0), ("Osc Ctrl", 55.0), ("Filter Type", 0.0), ("Cutoff", 400.0), ("Resonance", 30.0), ("Filter Env Amt", 60.0), ("Filter Decay", 200.0), ("Filter Sustain", 0.0), ("Amp Decay", 500.0), ("Amp Sustain", 0.0), ("Amp Release", 250.0)],
    },
    // FX
    Preset {
        name: "Noise Sweep",
        category: "FX",
        set: &[("Volume", 6e+00), ("Osc Wave", 4.0), ("Filter Type", 3.0), ("Cutoff", 300.0), ("Resonance", 70.0), ("KB Track", 0.0), ("Filter Env Amt", 60.0), ("Filter Attack", 3000.0), ("Filter Sustain", 100.0), ("Amp Attack", 1500.0), ("Amp Release", 2000.0), ("Vibrato", 0.0)],
    },
];

/// Every control of a preset as 0..1 values.
pub fn values(p: &Preset) -> [f32; PARAMS] {
    let mut v = defaults();
    let (mut cat, mut wave) = (0, 0);
    for &(name, x) in p.set {
        match index(name) {
            Some(OSC_CAT) => cat = x as usize,
            Some(OSC_WAVE) => wave = x as usize,
            Some(i) => v[i] = from_plain(i, x),
            None => {}
        }
    }
    (v[OSC_CAT], v[OSC_WAVE]) = osc_value(step(v[OSC_TYPE], TYPES.len()), cat, wave);
    v
}

/// The categories in the order their first preset comes.
pub fn categories() -> Vec<&'static str> {
    let mut c: Vec<&str> = Vec::new();
    for p in PRESETS {
        if !c.contains(&p.category) {
            c.push(p.category);
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;

    #[test]
    fn every_preset_names_real_controls() {
        for p in PRESETS {
            for (name, _) in p.set {
                assert!(index(name).is_some(), "{}: no control {name}", p.name);
            }
        }
        assert_eq!(categories()[0], "Init");
    }

    #[test]
    fn every_preset_sounds_and_stays_under_full_scale() {
        for p in PRESETS {
            let mut e = Engine::new(48000.0);
            e.params = values(p);
            // A four-note chord, held, then let go.
            for n in [48u8, 55, 60, 64] {
                e.midi([0x90, n, 110]);
            }
            let mut l = vec![0.0f32; 96000];
            let mut r = vec![0.0f32; 96000];
            let mut at = 0;
            while at < 96000 {
                if at == 72000 {
                    for n in [48u8, 55, 60, 64] {
                        e.midi([0x80, n, 0]);
                    }
                }
                e.render(&mut l, &mut r, at, 128);
                at += 128;
            }
            let peak = l.iter().chain(&r).fold(0.0f32, |m, x| m.max(x.abs()));
            let rms = (l.iter().map(|x| x * x).sum::<f32>() / l.len() as f32).sqrt();
            assert!(peak < 1.0, "{} peaks at {peak}", p.name);
            assert!(rms > 0.01, "{} is too quiet ({rms})", p.name);
        }
    }
}
