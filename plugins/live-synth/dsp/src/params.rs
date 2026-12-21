// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The synth's controls: what each is called, how its 0..1 value reads, and what it shows. The
//! engine, the host's parameter list, the presets and the Live OS panel (`liveos-panel.json`) all
//! go by these. Indices never move once released: saved sounds keep values by index.

use crate::osc;

pub use live_dsp::curves::*;

pub const PARAMS: usize = 39;

pub const VOLUME: usize = 0;
pub const OSC_TYPE: usize = 1;
pub const OSC_CAT: usize = 2;
pub const OSC_WAVE: usize = 3;
pub const OSC_CTRL: usize = 4;
pub const PITCH: usize = 5;
pub const FINE: usize = 6;
pub const UNISON: usize = 7;
pub const VOICE_MODE: usize = 8;
pub const GLIDE: usize = 9;
pub const VIBRATO: usize = 10;
pub const VIB_RATE: usize = 11;
pub const VIB_DEPTH: usize = 12;
pub const VIB_DELAY: usize = 13;
pub const OCTAVE: usize = 14;
pub const BEND: usize = 15;
pub const FILTER_TYPE: usize = 16;
pub const CUTOFF: usize = 17;
pub const RESONANCE: usize = 18;
pub const KB_TRACK: usize = 19;
pub const DRIVE: usize = 20;
pub const FENV_AMT: usize = 21;
pub const FENV_VEL: usize = 22;
pub const F_ATTACK: usize = 23;
pub const F_DECAY: usize = 24;
pub const F_SUSTAIN: usize = 25;
pub const F_RELEASE: usize = 26;
pub const A_ATTACK: usize = 27;
pub const A_DECAY: usize = 28;
pub const A_SUSTAIN: usize = 29;
pub const A_RELEASE: usize = 30;
pub const AMP_VEL: usize = 31;
pub const LFO_SHAPE: usize = 32;
pub const LFO_RATE: usize = 33;
pub const LFO_AMOUNT: usize = 34;
pub const LFO_DEST: usize = 35;
pub const PAN: usize = 36;
pub const LFO_SYNC: usize = 37;
pub const LFO_KEY: usize = 38;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// A level in dB from `min` to `max`; 0 is silence.
    Db { min: f32, max: f32 },
    /// One of these, spread evenly over 0..1.
    Choice(&'static [&'static str]),
    Switch,
    /// 0..100 %.
    Unit,
    /// -100..100, 0 in the middle.
    Signed,
    /// A whole number from `min` to `max`.
    Int { min: i32, max: i32 },
    /// An envelope time: 1 ms at 0, 100 ms in the middle, 10 s at 1.
    Time,
    /// The cutoff: 20 Hz at 0, 20 kHz at 1, evenly by octaves.
    Hz,
    /// The glide time: off at 0, up to 2 s.
    Glide,
    /// The LFO's rate: 0.05 Hz to 20 Hz.
    Rate,
    /// The vibrato's rate: 3 Hz to 9 Hz.
    VibRate,
    /// The vibrato's depth in cents: 0 to 60.
    Cents,
    /// The vibrato's delay: 0 to 2 s.
    Delay,
    /// Fine tune: -50 to +50 cents.
    Fine,
    /// The oscillator's category or wave: a choice whose names (and how many) depend on the type
    /// above it.
    Osc,
}

pub struct Spec {
    pub name: &'static str,
    pub kind: Kind,
    pub default: f32,
}

pub const TYPES: &[&str] = &["Analog", "Super", "Wave", "FM"];
pub const UNISONS: &[&str] = &["Off", "1", "2", "3"];
pub const FILTERS: &[&str] = &["LP12", "LP24", "HP", "BP"];
pub const DESTS: &[&str] = &["Pitch", "Filter", "Osc Ctrl", "Amp"];

pub const SPECS: [Spec; PARAMS] = [
    Spec { name: "Volume", kind: Kind::Db { min: VOLUME_DB.0, max: VOLUME_DB.1 }, default: 34.0 / 46.0 },
    Spec { name: "Osc Type", kind: Kind::Choice(TYPES), default: 0.0 },
    Spec { name: "Osc Category", kind: Kind::Osc, default: 0.0 },
    Spec { name: "Osc Wave", kind: Kind::Osc, default: 0.0 },
    Spec { name: "Osc Ctrl", kind: Kind::Unit, default: 0.0 },
    Spec { name: "Pitch", kind: Kind::Int { min: -24, max: 24 }, default: 0.5 },
    Spec { name: "Fine", kind: Kind::Fine, default: 0.5 },
    Spec { name: "Unison", kind: Kind::Choice(UNISONS), default: 0.0 },
    Spec { name: "Voice Mode", kind: Kind::Choice(MODES), default: 0.0 },
    Spec { name: "Glide", kind: Kind::Glide, default: 0.0 },
    Spec { name: "Vibrato", kind: Kind::Choice(VIBRATOS), default: 2.0 / 3.0 },
    Spec { name: "Vib Rate", kind: Kind::VibRate, default: 0.5 },
    Spec { name: "Vib Depth", kind: Kind::Cents, default: 0.35 },
    Spec { name: "Vib Delay", kind: Kind::Delay, default: 0.0 },
    Spec { name: "Octave", kind: Kind::Int { min: -2, max: 2 }, default: 0.5 },
    Spec { name: "Bend Range", kind: Kind::Int { min: 0, max: 12 }, default: 2.0 / 12.0 },
    Spec { name: "Filter Type", kind: Kind::Choice(FILTERS), default: 1.0 / 3.0 },
    Spec { name: "Cutoff", kind: Kind::Hz, default: 0.7 },
    Spec { name: "Resonance", kind: Kind::Unit, default: 0.15 },
    Spec { name: "KB Track", kind: Kind::Choice(TRACKS), default: 2.0 / 3.0 },
    Spec { name: "Drive", kind: Kind::Unit, default: 0.0 },
    Spec { name: "Filter Env Amt", kind: Kind::Signed, default: 0.65 },
    Spec { name: "Filter Velocity", kind: Kind::Switch, default: 1.0 },
    Spec { name: "Filter Attack", kind: Kind::Time, default: 0.0 },
    Spec { name: "Filter Decay", kind: Kind::Time, default: 0.6 },
    Spec { name: "Filter Sustain", kind: Kind::Unit, default: 0.3 },
    Spec { name: "Filter Release", kind: Kind::Time, default: 0.55 },
    Spec { name: "Amp Attack", kind: Kind::Time, default: 0.0 },
    Spec { name: "Amp Decay", kind: Kind::Time, default: 0.7 },
    Spec { name: "Amp Sustain", kind: Kind::Unit, default: 1.0 },
    Spec { name: "Amp Release", kind: Kind::Time, default: 0.5 },
    Spec { name: "Amp Velocity", kind: Kind::Choice(VELOCITIES), default: 0.5 },
    Spec { name: "LFO Shape", kind: Kind::Choice(SHAPES), default: 0.0 },
    Spec { name: "LFO Rate", kind: Kind::Rate, default: 0.55 },
    Spec { name: "LFO Amount", kind: Kind::Unit, default: 0.0 },
    Spec { name: "LFO Dest", kind: Kind::Choice(DESTS), default: 1.0 / 3.0 },
    Spec { name: "Pan", kind: Kind::Signed, default: 0.5 },
    Spec { name: "LFO Sync", kind: Kind::Choice(SYNCS), default: 0.0 },
    Spec { name: "LFO Key", kind: Kind::Choice(LFO_KEYS), default: 0.0 },
];

/// The LFO's rate: its own Rate when Free, else a note length at the song's tempo.
pub fn lfo_rate_hz(p: &[f32; PARAMS], bpm: f32) -> f32 {
    lfo_rate(p[LFO_RATE], p[LFO_SYNC], bpm)
}

pub fn defaults() -> [f32; PARAMS] {
    std::array::from_fn(|i| SPECS[i].default)
}

pub fn index(name: &str) -> Option<usize> {
    SPECS.iter().position(|s| s.name == name)
}

pub fn vib_delay_s(v: f32) -> f32 {
    2.0 * v.clamp(0.0, 1.0)
}

/// The number a control shows in its own units ("plain" in the panel's answer).
pub fn plain(i: usize, v: f32) -> f32 {
    match SPECS[i].kind {
        Kind::Db { .. } => volume_db(v),
        Kind::Choice(c) => step(v, c.len()) as f32,
        Kind::Switch => (v >= 0.5) as i32 as f32,
        Kind::Unit => v.clamp(0.0, 1.0) * 100.0,
        Kind::Signed => signed(v) * 100.0,
        Kind::Int { min, max } => int(v, min, max) as f32,
        // Depends on the type: `describe` and `osc_pick` read it with every control at hand.
        Kind::Osc => v,
        Kind::Time => time_s(v) * 1000.0,
        Kind::Hz => cutoff_hz(v),
        Kind::Glide => glide_s(v) * 1000.0,
        Kind::Rate => lfo_hz(v),
        Kind::VibRate => vib_hz(v),
        Kind::Cents => vib_cents(v),
        Kind::Delay => vib_delay_s(v) * 1000.0,
        Kind::Fine => fine_cents(v),
    }
}

/// The 0..1 value that shows `p` in a control's own units (the inverse of `plain`), for presets.
pub fn from_plain(i: usize, p: f32) -> f32 {
    let inv_log = |x: f32, lo: f32, ratio: f32| ((x.max(lo) / lo).ln() / ratio.ln()).clamp(0.0, 1.0);
    match SPECS[i].kind {
        Kind::Db { min, max } => ((p - min) / (max - min)).clamp(0.0, 1.0),
        Kind::Choice(c) => value_of(p.round().max(0.0) as usize, c.len()),
        Kind::Switch => (p >= 0.5) as i32 as f32,
        Kind::Unit => (p / 100.0).clamp(0.0, 1.0),
        Kind::Signed => (p / 200.0 + 0.5).clamp(0.0, 1.0),
        Kind::Int { min, max } => value_of((p.round() as i32 - min).max(0) as usize, (max - min + 1) as usize),
        // Depends on the type: presets set these with `osc_value`.
        Kind::Osc => p.clamp(0.0, 1.0),
        Kind::Time => inv_log(p / 1000.0, 0.001, 10000.0),
        Kind::Hz => inv_log(p, 20.0, 1000.0),
        Kind::Glide => (p / 2000.0).max(0.0).sqrt().clamp(0.0, 1.0),
        Kind::Rate => inv_log(p, 0.05, 400.0),
        Kind::VibRate => ((p - 3.0) / 6.0).clamp(0.0, 1.0),
        Kind::Cents => (p / 60.0).clamp(0.0, 1.0),
        Kind::Delay => (p / 2000.0).clamp(0.0, 1.0),
        Kind::Fine => (p / 100.0 + 0.5).clamp(0.0, 1.0),
    }
}

/// The oscillator's type, category and wave as the controls `p` set them. Category and wave
/// spread their choices over 0..1 like any choice, as many as the type (and category) has.
pub fn osc_pick(p: &[f32; PARAMS]) -> (usize, usize, usize) {
    let ty = step(p[OSC_TYPE], TYPES.len()).min(osc::TYPES.len() - 1);
    let cats = osc::TYPES[ty].cats;
    let cat = step(p[OSC_CAT], cats.len());
    let wave = step(p[OSC_WAVE], cats[cat].waves.len());
    (ty, cat, wave)
}

/// The names Osc Category (or Osc Wave) chooses from with the type (and category) `p` set.
pub fn osc_choices(i: usize, p: &[f32; PARAMS]) -> Vec<&'static str> {
    let (t, c, _) = osc_pick(p);
    let ty = &osc::TYPES[t];
    if i == OSC_CAT {
        ty.cats.iter().map(|c| c.name).collect()
    } else {
        ty.cats[c].waves.to_vec()
    }
}

/// The 0..1 values of Osc Category and Osc Wave that pick category `cat` and wave `wave` of type
/// `ty`.
pub fn osc_value(ty: usize, cat: usize, wave: usize) -> (f32, f32) {
    let (ty, cat, wave) = osc::pick(ty, cat, wave);
    let cats = osc::TYPES[ty].cats;
    (value_of(cat, cats.len()), value_of(wave, cats[cat].waves.len()))
}

/// What control `i` shows; `p` is every control (a wave's name depends on the type above it).
pub fn display(i: usize, p: &[f32; PARAMS]) -> String {
    let v = p[i];
    match SPECS[i].kind {
        Kind::Db { .. } => {
            if volume_gain(v) <= 0.0 {
                "Off".into()
            } else {
                format!("{:.1} dB", volume_db(v))
            }
        }
        Kind::Choice(c) => c[step(v, c.len())].into(),
        Kind::Rate if step(p[LFO_SYNC], SYNCS.len()) > 0 => SYNCS[step(p[LFO_SYNC], SYNCS.len())].into(),
        Kind::Switch => if v >= 0.5 { "On" } else { "Off" }.into(),
        Kind::Unit => format!("{:.0}%", v.clamp(0.0, 1.0) * 100.0),
        Kind::Signed if i == PAN => {
            let x = signed(v) * 100.0;
            if x.abs() < 0.5 {
                "Centre".into()
            } else if x < 0.0 {
                format!("L{:.0}", -x)
            } else {
                format!("R{x:.0}")
            }
        }
        Kind::Signed => format!("{:+.0}", signed(v) * 100.0),
        Kind::Int { min, max } => {
            let n = int(v, min, max);
            if min < 0 && n > 0 {
                format!("+{n}")
            } else {
                n.to_string()
            }
        }
        Kind::Osc => {
            let (t, c, w) = osc_pick(p);
            let ty = &osc::TYPES[t];
            if i == OSC_CAT { ty.cats[c].name } else { ty.cats[c].waves[w] }.into()
        }
        Kind::Time => ms(time_s(v) * 1000.0),
        Kind::Hz => hz(cutoff_hz(v)),
        Kind::Glide => {
            if glide_s(v) <= 0.0 {
                "Off".into()
            } else {
                ms(glide_s(v) * 1000.0)
            }
        }
        Kind::Rate => format!("{:.2} Hz", lfo_hz(v)),
        Kind::VibRate => format!("{:.1} Hz", vib_hz(v)),
        Kind::Cents => format!("{:.0} ct", vib_cents(v)),
        Kind::Delay => ms(vib_delay_s(v) * 1000.0),
        Kind::Fine => format!("{:+.0} ct", fine_cents(v)),
    }
}

/// The control as the Live OS panel reads it (`params` answer, docs/EXTENSIONS.md).
pub fn describe(i: usize, p: &[f32; PARAMS]) -> serde_json::Value {
    let s = &SPECS[i];
    let v = p[i];
    let mut o = serde_json::json!({"index": i, "name": s.name, "field": s.name, "value": v, "display": display(i, p), "plain": plain(i, v)});
    let ty = match s.kind {
        Kind::Db { min, max } => {
            o["min"] = min.into();
            o["max"] = max.into();
            "db"
        }
        Kind::Choice(c) => {
            o["choices"] = serde_json::json!(c);
            "choice"
        }
        Kind::Switch => "bool",
        Kind::Int { min, max } => {
            o["min"] = min.into();
            o["max"] = max.into();
            "int"
        }
        Kind::Osc => {
            let (_, c, w) = osc_pick(p);
            o["plain"] = (if i == OSC_CAT { c } else { w } as f32).into();
            o["choices"] = serde_json::json!(osc_choices(i, p));
            "choice"
        }
        Kind::Signed | Kind::Fine => {
            // Signed: the panel draws these from a centre line.
            let m = if s.kind == Kind::Fine { 50.0 } else { 100.0 };
            o["min"] = (-m).into();
            o["max"] = m.into();
            "float"
        }
        _ => "float",
    };
    o["type"] = ty.into();
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_read_as_they_show() {
        let d = defaults();
        assert_eq!(display(VOLUME, &d), "-6.0 dB");
        assert_eq!(display(OSC_TYPE, &d), "Analog");
        assert_eq!(display(OSC_CAT, &d), "Pure");
        assert_eq!(display(OSC_WAVE, &d), "Saw");
        assert_eq!(display(PITCH, &d), "0");
        assert_eq!(display(OCTAVE, &d), "0");
        assert_eq!(display(BEND, &d), "2");
        assert_eq!(display(FILTER_TYPE, &d), "LP24");
        assert_eq!(display(A_ATTACK, &d), "1 ms");
        assert_eq!(display(PAN, &d), "Centre");
        assert_eq!(display(GLIDE, &d), "Off");
        assert_eq!(display(VIBRATO, &d), "Wheel");
        // Category and wave choose among what the type has.
        let mut p = d;
        p[OSC_TYPE] = value_of(3, TYPES.len());
        (p[OSC_CAT], p[OSC_WAVE]) = osc_value(3, 1, 2);
        assert_eq!(display(OSC_CAT, &p), "3-op chain");
        assert_eq!(display(OSC_WAVE, &p), "×3");
        assert_eq!(describe(OSC_WAVE, &p)["choices"].as_array().unwrap().len(), 3);
        assert_eq!(describe(OSC_WAVE, &p)["plain"], 2.0);
    }

    #[test]
    fn presets_write_values_back_through_their_units() {
        for i in 0..PARAMS {
            for v in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
                let back = from_plain(i, plain(i, v));
                if SPECS[i].kind == Kind::Osc {
                    continue;
                }
                let stepped = matches!(SPECS[i].kind, Kind::Choice(_) | Kind::Switch | Kind::Int { .. });
                if stepped {
                    assert_eq!(plain(i, back), plain(i, v), "{}", SPECS[i].name);
                } else {
                    assert!((back - v).abs() < 1e-3, "{} {v} -> {back}", SPECS[i].name);
                }
            }
        }
        assert!((cutoff_hz(from_plain(CUTOFF, 1000.0)) - 1000.0).abs() < 1.0);
    }
}
