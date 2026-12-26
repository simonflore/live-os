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
        name: "Chameleon Funk",
        category: "Bass",
        set: &[("Volume", 3.8), ("Osc Category", 3.0), ("Osc Ctrl", 65.0), ("Voice Mode", 1.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 300.0), ("Resonance", 22.0), ("KB Track", 1.0), ("Drive", 15.0), ("Filter Env Amt", 55.0), ("Filter Decay", 280.0), ("Filter Sustain", 10.0), ("Filter Release", 140.0), ("Amp Decay", 850.0), ("Amp Release", 80.0)],
    },
    Preset {
        name: "Sweet Dreams Pulse",
        category: "Bass",
        set: &[("Volume", 4.7), ("Osc Category", 3.0), ("Osc Wave", 1.0), ("Osc Ctrl", 72.0), ("Voice Mode", 1.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 340.0), ("Resonance", 14.0), ("KB Track", 1.0), ("Drive", 12.0), ("Filter Env Amt", 48.0), ("Filter Decay", 210.0), ("Filter Sustain", 12.0), ("Filter Release", 110.0), ("Amp Decay", 700.0), ("Amp Release", 75.0)],
    },
    Preset {
        name: "Around the Funk",
        category: "Bass",
        set: &[("Volume", 4.4), ("Osc Category", 2.0), ("Osc Ctrl", 32.0), ("Voice Mode", 2.0), ("Glide", 35.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 520.0), ("Resonance", 26.0), ("Drive", 22.0), ("Filter Env Amt", 55.0), ("Filter Decay", 220.0), ("Filter Sustain", 20.0), ("Amp Release", 85.0)],
    },
    Preset {
        name: "Upside Down Arp",
        category: "Bass",
        set: &[("Volume", 5.2), ("Unison", 1.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 240.0), ("Resonance", 24.0), ("KB Track", 1.0), ("Drive", 14.0), ("Filter Env Amt", 62.0), ("Filter Decay", 240.0), ("Filter Sustain", 10.0), ("Filter Release", 140.0), ("Amp Decay", 540.0), ("Amp Sustain", 28.0), ("Amp Release", 140.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "Nightcall Sub",
        category: "Bass",
        set: &[("Volume", 4.6), ("Osc Category", 3.0), ("Osc Ctrl", 55.0), ("Voice Mode", 1.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Cutoff", 260.0), ("Resonance", 16.0), ("KB Track", 1.0), ("Drive", 20.0), ("Filter Env Amt", 42.0), ("Filter Decay", 340.0), ("Filter Sustain", 18.0), ("Amp Release", 100.0)],
    },
    Preset {
        name: "Bad Sub Drone",
        category: "Bass",
        set: &[("Volume", 6.0), ("Osc Wave", 3.0), ("Osc Ctrl", 40.0), ("Voice Mode", 2.0), ("Glide", 35.0), ("Octave", -1.0), ("Vibrato", 0.0), ("Filter Type", 0.0), ("Cutoff", 1400.0), ("Resonance", 0.0), ("Drive", 28.0), ("Filter Env Amt", 0.0), ("Amp Release", 110.0)],
    },
    // Lead
    Preset {
        name: "Lucky Glide",
        category: "Lead",
        set: &[("Volume", 3.8), ("Osc Category", 1.0), ("Osc Ctrl", 45.0), ("Unison", 1.0), ("Voice Mode", 2.0), ("Glide", 110.0), ("Vibrato", 1.0), ("Vib Delay", 350.0), ("Vib Depth", 22.0), ("Cutoff", 2600.0), ("Resonance", 18.0), ("Drive", 15.0), ("Filter Env Amt", 22.0), ("Filter Decay", 320.0), ("Amp Release", 200.0)],
    },
    Preset {
        name: "Cars Unison",
        category: "Lead",
        set: &[("Volume", 3.8), ("Osc Category", 2.0), ("Osc Ctrl", 42.0), ("Unison", 1.0), ("Voice Mode", 2.0), ("Glide", 55.0), ("Cutoff", 4200.0), ("Resonance", 18.0), ("Drive", 18.0), ("Filter Env Amt", 25.0), ("LFO Dest", 2.0), ("LFO Amount", 18.0), ("LFO Rate", 0.35), ("Vib Depth", 28.0), ("Amp Release", 190.0)],
    },
    Preset {
        name: "Sandstorm Super",
        category: "Lead",
        set: &[("Volume", 3.8), ("Osc Type", 1.0), ("Osc Ctrl", 42.0), ("Voice Mode", 1.0), ("Glide", 25.0), ("Cutoff", 5200.0), ("Resonance", 28.0), ("Drive", 12.0), ("Filter Env Amt", 32.0), ("Filter Decay", 180.0), ("Filter Sustain", 35.0), ("Amp Release", 120.0)],
    },
    Preset {
        name: "Time to Pretend",
        category: "Lead",
        set: &[("Volume", -7.9), ("Osc Category", 1.0), ("Osc Ctrl", 35.0), ("Unison", 2.0), ("Vibrato", 1.0), ("Vib Delay", 250.0), ("Vib Depth", 16.0), ("Filter Type", 0.0), ("Cutoff", 7500.0), ("Resonance", 12.0), ("Filter Env Amt", 20.0), ("Amp Release", 180.0)],
    },
    Preset {
        name: "Stadium Nation",
        category: "Lead",
        set: &[("Volume", 4.8), ("Osc Category", 2.0), ("Osc Wave", 1.0), ("Osc Ctrl", 38.0), ("Unison", 2.0), ("Voice Mode", 1.0), ("Glide", 30.0), ("Cutoff", 4800.0), ("Resonance", 22.0), ("Drive", 30.0), ("Filter Env Amt", 24.0), ("Amp Release", 110.0)],
    },
    Preset {
        name: "Kids Anthem Saw",
        category: "Lead",
        set: &[("Volume", 5.4), ("Osc Category", 3.0), ("Osc Ctrl", 50.0), ("Unison", 1.0), ("Voice Mode", 2.0), ("Glide", 45.0), ("Cutoff", 3800.0), ("Resonance", 18.0), ("Drive", 35.0), ("Filter Env Amt", 30.0), ("Filter Decay", 300.0), ("Amp Release", 170.0)],
    },
    Preset {
        name: "Blinding Lights",
        category: "Lead",
        set: &[("Volume", -1.7), ("Unison", 2.0), ("Cutoff", 2800.0), ("Resonance", 12.0), ("Drive", 10.0), ("Filter Env Amt", 42.0), ("Filter Decay", 260.0), ("Filter Sustain", 45.0), ("Amp Release", 160.0)],
    },
    // Pad
    Preset {
        name: "Midnight Super Pad",
        category: "Pad",
        set: &[("Volume", -6.1), ("Osc Type", 1.0), ("Osc Ctrl", 62.0), ("Cutoff", 2000.0), ("Resonance", 14.0), ("Filter Env Amt", 26.0), ("Filter Attack", 700.0), ("Filter Decay", 1800.0), ("Filter Sustain", 55.0), ("Filter Release", 1600.0), ("Amp Attack", 550.0), ("Amp Release", 1600.0), ("LFO Dest", 1.0), ("LFO Amount", 14.0), ("LFO Rate", 0.2), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Shine On Pad",
        category: "Pad",
        set: &[("Volume", -1.4), ("Osc Category", 1.0), ("Osc Wave", 1.0), ("Osc Ctrl", 45.0), ("Unison", 2.0), ("Filter Type", 0.0), ("Cutoff", 1400.0), ("Resonance", 12.0), ("Filter Env Amt", 18.0), ("Filter Attack", 1100.0), ("Filter Decay", 2400.0), ("Filter Sustain", 55.0), ("Filter Release", 2200.0), ("Amp Attack", 950.0), ("Amp Release", 2400.0), ("LFO Dest", 1.0), ("LFO Amount", 14.0), ("LFO Rate", 0.16), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Blue Monday Choir",
        category: "Pad",
        set: &[("Volume", -5.7), ("Osc Type", 2.0), ("Osc Wave", 5.0), ("Osc Ctrl", 15.0), ("Unison", 2.0), ("Filter Type", 0.0), ("Cutoff", 3800.0), ("Resonance", 8.0), ("Filter Env Amt", 0.0), ("Vibrato", 1.0), ("Vib Delay", 550.0), ("Vib Depth", 14.0), ("Amp Attack", 420.0), ("Amp Release", 2000.0), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Children Glass Pad",
        category: "Pad",
        set: &[("Volume", -7.9), ("Osc Type", 2.0), ("Osc Wave", 6.0), ("Osc Ctrl", 25.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 5500.0), ("Filter Env Amt", 0.0), ("Amp Attack", 450.0), ("Amp Release", 2500.0), ("LFO Dest", 1.0), ("LFO Amount", 12.0), ("LFO Rate", 0.25), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Tears in Rain",
        category: "Pad",
        set: &[("Volume", -8.1), ("Osc Type", 1.0), ("Osc Ctrl", 38.0), ("Vibrato", 3.0), ("Vib Rate", 5.2), ("Vib Depth", 28.0), ("Cutoff", 480.0), ("Resonance", 16.0), ("Filter Env Amt", 58.0), ("Filter Attack", 650.0), ("Filter Decay", 2200.0), ("Filter Sustain", 52.0), ("Filter Release", 2400.0), ("Amp Attack", 420.0), ("Amp Release", 2400.0), ("Amp Velocity", 1.0)],
    },
    // Brass
    Preset {
        name: "1984 Leap",
        category: "Brass",
        set: &[("Volume", -6.0), ("Osc Type", 1.0), ("Osc Ctrl", 34.0), ("Cutoff", 720.0), ("Resonance", 10.0), ("Drive", 12.0), ("Filter Env Amt", 60.0), ("Filter Attack", 18.0), ("Filter Decay", 420.0), ("Filter Sustain", 48.0), ("Filter Release", 240.0), ("Amp Attack", 12.0), ("Amp Release", 260.0)],
    },
    Preset {
        name: "Countdown Horn",
        category: "Brass",
        set: &[("Volume", -6.6), ("Unison", 2.0), ("Cutoff", 560.0), ("Resonance", 14.0), ("Drive", 15.0), ("Filter Env Amt", 68.0), ("Filter Attack", 55.0), ("Filter Decay", 520.0), ("Filter Sustain", 42.0), ("Filter Release", 240.0), ("Amp Attack", 25.0), ("Amp Release", 240.0)],
    },
    Preset {
        name: "Africa Poly Brass",
        category: "Brass",
        set: &[("Volume", -4.2), ("Osc Category", 1.0), ("Osc Wave", 1.0), ("Osc Ctrl", 65.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 620.0), ("Resonance", 8.0), ("Filter Env Amt", 52.0), ("Filter Attack", 70.0), ("Filter Decay", 600.0), ("Filter Sustain", 45.0), ("Amp Attack", 35.0), ("Amp Release", 320.0)],
    },
    // Strings
    Preset {
        name: "Oxygene Strings",
        category: "Strings",
        set: &[("Volume", -10.4), ("Osc Type", 2.0), ("Osc Wave", 4.0), ("Osc Ctrl", 10.0), ("Unison", 3.0), ("Filter Type", 0.0), ("Cutoff", 4600.0), ("Resonance", 8.0), ("Filter Env Amt", 0.0), ("Amp Attack", 320.0), ("Amp Release", 1400.0), ("Amp Velocity", 1.0)],
    },
    Preset {
        name: "Adagio Trance Saw",
        category: "Strings",
        set: &[("Volume", -5.6), ("Osc Type", 1.0), ("Osc Ctrl", 72.0), ("Cutoff", 3400.0), ("Resonance", 12.0), ("Filter Env Amt", 18.0), ("Filter Attack", 500.0), ("Amp Attack", 480.0), ("Amp Release", 1800.0), ("Amp Velocity", 1.0)],
    },
    // Keys
    Preset {
        name: "Pale Shade Organ",
        category: "Keys",
        set: &[("Volume", -7.9), ("Osc Type", 2.0), ("Osc Wave", 0.0), ("Osc Ctrl", 12.0), ("Filter Type", 0.0), ("Cutoff", 14000.0), ("Resonance", 0.0), ("Filter Env Amt", 0.0), ("Amp Attack", 4.0), ("Amp Release", 55.0), ("Amp Velocity", 0.0), ("Vibrato", 1.0), ("Vib Depth", 10.0), ("Vib Rate", 6.2)],
    },
    Preset {
        name: "Show Me Organ",
        category: "Keys",
        set: &[("Volume", -5.3), ("Osc Type", 3.0), ("Osc Wave", 2.0), ("Osc Ctrl", 48.0), ("Filter Type", 0.0), ("Cutoff", 9500.0), ("Resonance", 0.0), ("Filter Env Amt", 0.0), ("Amp Attack", 1.0), ("Amp Decay", 420.0), ("Amp Sustain", 0.0), ("Amp Release", 140.0), ("Amp Velocity", 2.0), ("Vibrato", 0.0)],
    },
    Preset {
        name: "Everything in Place",
        category: "Keys",
        set: &[("Volume", -4.8), ("Osc Category", 1.0), ("Osc Ctrl", 42.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 820.0), ("Resonance", 12.0), ("Drive", 14.0), ("Filter Env Amt", 34.0), ("Filter Decay", 900.0), ("Filter Sustain", 32.0), ("Amp Attack", 12.0), ("Amp Decay", 2200.0), ("Amp Sustain", 45.0), ("Amp Release", 450.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "Currents Psych Keys",
        category: "Keys",
        set: &[("Volume", 1.4), ("Osc Category", 1.0), ("Osc Wave", 1.0), ("Osc Ctrl", 55.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 1400.0), ("Resonance", 20.0), ("Filter Env Amt", 32.0), ("Filter Decay", 650.0), ("Filter Sustain", 30.0), ("LFO Dest", 0.0), ("LFO Rate", 2.4), ("LFO Amount", 6.0), ("Amp Decay", 1800.0), ("Amp Sustain", 55.0), ("Amp Release", 380.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "As It Was Bell",
        category: "Keys",
        set: &[("Volume", -9.0), ("Osc Type", 3.0), ("Osc Wave", 4.0), ("Osc Ctrl", 42.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 13000.0), ("Filter Env Amt", 0.0), ("Amp Attack", 1.0), ("Amp Decay", 1400.0), ("Amp Sustain", 15.0), ("Amp Release", 350.0), ("Amp Velocity", 2.0), ("Vibrato", 0.0)],
    },
    // Pluck
    Preset {
        name: "Take On Pluck",
        category: "Pluck",
        set: &[("Volume", -8.1), ("Osc Type", 3.0), ("Osc Wave", 3.0), ("Osc Ctrl", 44.0), ("Unison", 1.0), ("Filter Type", 0.0), ("Cutoff", 10000.0), ("Filter Env Amt", 0.0), ("Amp Attack", 1.0), ("Amp Decay", 520.0), ("Amp Sustain", 12.0), ("Amp Release", 220.0), ("Amp Velocity", 2.0), ("Vibrato", 0.0)],
    },
    Preset {
        name: "Axel Synth Pluck",
        category: "Pluck",
        set: &[("Volume", -9.6), ("Osc Wave", 1.0), ("Unison", 1.0), ("Cutoff", 340.0), ("Resonance", 28.0), ("Filter Env Amt", 68.0), ("Filter Decay", 220.0), ("Filter Sustain", 8.0), ("Amp Decay", 550.0), ("Amp Sustain", 0.0), ("Amp Release", 220.0), ("Amp Velocity", 2.0)],
    },
    Preset {
        name: "Strobe Pluck",
        category: "Pluck",
        set: &[("Volume", -2.3), ("Osc Type", 1.0), ("Osc Ctrl", 30.0), ("Cutoff", 220.0), ("Resonance", 22.0), ("Filter Env Amt", 65.0), ("Filter Decay", 240.0), ("Filter Sustain", 0.0), ("Amp Decay", 620.0), ("Amp Sustain", 0.0), ("Amp Release", 340.0), ("Amp Velocity", 2.0)],
    },
    // FX
    Preset {
        name: "Oxygene Wind",
        category: "FX",
        set: &[("Volume", 5.0), ("Osc Wave", 4.0), ("Filter Type", 3.0), ("Cutoff", 320.0), ("Resonance", 72.0), ("KB Track", 0.0), ("Filter Env Amt", 62.0), ("Filter Attack", 2800.0), ("Filter Sustain", 100.0), ("Amp Attack", 1400.0), ("Amp Release", 2200.0), ("Vibrato", 0.0)],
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
