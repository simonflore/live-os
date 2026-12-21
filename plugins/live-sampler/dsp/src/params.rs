// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sampler's controls: what each is called, how its 0..1 value reads and what it shows. The
//! engine, the host's parameter list and the Live OS panel (`liveos-panel.json`) all go by these.
//! Indices never move once released: saved sounds keep values by index.

pub use live_dsp::curves::*;

pub const PARAMS: usize = 37;

pub const VOLUME: usize = 0;
pub const OCTAVE: usize = 1;
pub const TRANSPOSE: usize = 2;
pub const FINE: usize = 3;
pub const VOICE_MODE: usize = 4;
pub const GLIDE: usize = 5;
pub const BEND: usize = 6;
pub const VIBRATO: usize = 7;
pub const VIB_RATE: usize = 8;
pub const VIB_DEPTH: usize = 9;
pub const START: usize = 10;
pub const AMP_VEL: usize = 11;
pub const A_ATTACK: usize = 12;
pub const A_DECAY: usize = 13;
pub const A_SUSTAIN: usize = 14;
pub const A_RELEASE: usize = 15;
pub const FILTER_TYPE: usize = 16;
pub const CUTOFF: usize = 17;
pub const RESONANCE: usize = 18;
pub const KB_TRACK: usize = 19;
pub const FENV_AMT: usize = 20;
pub const FENV_VEL: usize = 21;
pub const F_ATTACK: usize = 22;
pub const F_DECAY: usize = 23;
pub const F_SUSTAIN: usize = 24;
pub const F_RELEASE: usize = 25;
pub const LFO_SHAPE: usize = 26;
pub const LFO_RATE: usize = 27;
pub const LFO_AMOUNT: usize = 28;
pub const LFO_DEST: usize = 29;
pub const LFO_SYNC: usize = 30;
pub const LFO_KEY: usize = 31;
pub const TAPE: usize = 32;
pub const HISS: usize = 33;
pub const TAPE_LIMIT: usize = 34;
pub const PAN: usize = 35;
pub const WIDTH: usize = 36;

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
    /// Fine tune: -50 to +50 cents.
    Fine,
}

pub struct Spec {
    pub name: &'static str,
    pub kind: Kind,
    pub default: f32,
}

pub const FILTERS: &[&str] = &["Off", "LP12", "LP24", "HP", "BP"];
pub const DESTS: &[&str] = &["Pitch", "Filter", "Amp", "Pan"];
pub const LIMITS: &[&str] = &["Off", "8 s"];

pub const SPECS: [Spec; PARAMS] = [
    Spec { name: "Volume", kind: Kind::Db { min: VOLUME_DB.0, max: VOLUME_DB.1 }, default: 34.0 / 46.0 },
    Spec { name: "Octave", kind: Kind::Int { min: -2, max: 2 }, default: 0.5 },
    Spec { name: "Transpose", kind: Kind::Int { min: -12, max: 12 }, default: 0.5 },
    Spec { name: "Fine", kind: Kind::Fine, default: 0.5 },
    Spec { name: "Voice Mode", kind: Kind::Choice(MODES), default: 0.0 },
    Spec { name: "Glide", kind: Kind::Glide, default: 0.0 },
    Spec { name: "Bend Range", kind: Kind::Int { min: 0, max: 12 }, default: 2.0 / 12.0 },
    Spec { name: "Vibrato", kind: Kind::Choice(VIBRATOS), default: 2.0 / 3.0 },
    Spec { name: "Vib Rate", kind: Kind::VibRate, default: 0.5 },
    Spec { name: "Vib Depth", kind: Kind::Cents, default: 0.35 },
    Spec { name: "Start", kind: Kind::Unit, default: 0.0 },
    Spec { name: "Amp Velocity", kind: Kind::Choice(VELOCITIES), default: 1.0 },
    Spec { name: "Amp Attack", kind: Kind::Time, default: 0.0 },
    Spec { name: "Amp Decay", kind: Kind::Time, default: 0.75 },
    Spec { name: "Amp Sustain", kind: Kind::Unit, default: 1.0 },
    Spec { name: "Amp Release", kind: Kind::Time, default: 0.55 },
    Spec { name: "Filter Type", kind: Kind::Choice(FILTERS), default: 0.0 },
    Spec { name: "Cutoff", kind: Kind::Hz, default: 1.0 },
    Spec { name: "Resonance", kind: Kind::Unit, default: 0.1 },
    Spec { name: "KB Track", kind: Kind::Choice(TRACKS), default: 2.0 / 3.0 },
    Spec { name: "Filter Env Amt", kind: Kind::Signed, default: 0.5 },
    Spec { name: "Filter Velocity", kind: Kind::Switch, default: 1.0 },
    Spec { name: "Filter Attack", kind: Kind::Time, default: 0.0 },
    Spec { name: "Filter Decay", kind: Kind::Time, default: 0.6 },
    Spec { name: "Filter Sustain", kind: Kind::Unit, default: 0.5 },
    Spec { name: "Filter Release", kind: Kind::Time, default: 0.55 },
    Spec { name: "LFO Shape", kind: Kind::Choice(SHAPES), default: 0.0 },
    Spec { name: "LFO Rate", kind: Kind::Rate, default: 0.55 },
    Spec { name: "LFO Amount", kind: Kind::Unit, default: 0.0 },
    Spec { name: "LFO Dest", kind: Kind::Choice(DESTS), default: 1.0 / 3.0 },
    Spec { name: "LFO Sync", kind: Kind::Choice(SYNCS), default: 0.0 },
    Spec { name: "LFO Key", kind: Kind::Choice(LFO_KEYS), default: 0.0 },
    Spec { name: "Tape", kind: Kind::Unit, default: 0.0 },
    Spec { name: "Hiss", kind: Kind::Unit, default: 0.0 },
    Spec { name: "Tape Limit", kind: Kind::Choice(LIMITS), default: 0.0 },
    Spec { name: "Pan", kind: Kind::Signed, default: 0.5 },
    Spec { name: "Width", kind: Kind::Unit, default: 1.0 },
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

/// The number a control shows in its own units ("plain" in the panel's answer).
pub fn plain(i: usize, v: f32) -> f32 {
    match SPECS[i].kind {
        Kind::Db { .. } => volume_db(v),
        Kind::Choice(c) => step(v, c.len()) as f32,
        Kind::Switch => (v >= 0.5) as i32 as f32,
        Kind::Unit => v.clamp(0.0, 1.0) * 100.0,
        Kind::Signed => signed(v) * 100.0,
        Kind::Int { min, max } => int(v, min, max) as f32,
        Kind::Time => time_s(v) * 1000.0,
        Kind::Hz => cutoff_hz(v),
        Kind::Glide => glide_s(v) * 1000.0,
        Kind::Rate => lfo_hz(v),
        Kind::VibRate => vib_hz(v),
        Kind::Cents => vib_cents(v),
        Kind::Fine => fine_cents(v),
    }
}

/// The 0..1 value that shows `p` in a control's own units (the inverse of `plain`).
pub fn from_plain(i: usize, p: f32) -> f32 {
    let inv_log = |x: f32, lo: f32, ratio: f32| ((x.max(lo) / lo).ln() / ratio.ln()).clamp(0.0, 1.0);
    match SPECS[i].kind {
        Kind::Db { min, max } => ((p - min) / (max - min)).clamp(0.0, 1.0),
        Kind::Choice(c) => value_of(p.round().max(0.0) as usize, c.len()),
        Kind::Switch => (p >= 0.5) as i32 as f32,
        Kind::Unit => (p / 100.0).clamp(0.0, 1.0),
        Kind::Signed => (p / 200.0 + 0.5).clamp(0.0, 1.0),
        Kind::Int { min, max } => value_of((p.round() as i32 - min).max(0) as usize, (max - min + 1) as usize),
        Kind::Time => inv_log(p / 1000.0, 0.001, 10000.0),
        Kind::Hz => inv_log(p, 20.0, 1000.0),
        Kind::Glide => (p / 2000.0).max(0.0).sqrt().clamp(0.0, 1.0),
        Kind::Rate => inv_log(p, 0.05, 400.0),
        Kind::VibRate => ((p - 3.0) / 6.0).clamp(0.0, 1.0),
        Kind::Cents => (p / 60.0).clamp(0.0, 1.0),
        Kind::Fine => (p / 100.0 + 0.5).clamp(0.0, 1.0),
    }
}

/// What control `i` shows; `p` is every control (a synced LFO shows its note length).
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

/// Where a kit starts the controls: how strings, pads or keys usually want their envelopes, as
/// `(control, value in its own units)`. Applied when a kit is picked. A kit that doesn't hold its
/// notes (plucks, pizzicato, staccato, mallets) plays out whatever its category.
pub fn kit_defaults(category: &str, holds: bool) -> &'static [(usize, f32)] {
    // Keys, mallets, plucks, bells, short articulations: the sample's own decay, a short release.
    const PLAYS_OUT: &[(usize, f32)] = &[(A_ATTACK, 1.0), (A_DECAY, 2000.0), (A_SUSTAIN, 100.0), (A_RELEASE, 400.0)];
    if !holds {
        return PLAYS_OUT;
    }
    match category {
        "Strings" => &[(A_ATTACK, 120.0), (A_DECAY, 2000.0), (A_SUSTAIN, 100.0), (A_RELEASE, 700.0)],
        "Pad" => &[(A_ATTACK, 400.0), (A_DECAY, 3000.0), (A_SUSTAIN, 100.0), (A_RELEASE, 1500.0)],
        "Organ" | "Winds" | "Brass" => &[(A_ATTACK, 15.0), (A_DECAY, 2000.0), (A_SUSTAIN, 100.0), (A_RELEASE, 250.0)],
        _ => PLAYS_OUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_read_as_they_show() {
        let d = defaults();
        assert_eq!(display(VOLUME, &d), "-6.0 dB");
        assert_eq!(display(OCTAVE, &d), "0");
        assert_eq!(display(TRANSPOSE, &d), "0");
        assert_eq!(display(FILTER_TYPE, &d), "Off");
        assert_eq!(display(CUTOFF, &d), "20.0 kHz");
        assert_eq!(display(PAN, &d), "Centre");
        assert_eq!(display(TAPE_LIMIT, &d), "Off");
        for i in 0..PARAMS {
            let back = from_plain(i, plain(i, d[i]));
            assert!((back - d[i]).abs() < 0.02 || matches!(SPECS[i].kind, Kind::Choice(_) | Kind::Int { .. }), "{}", SPECS[i].name);
        }
    }

    #[test]
    fn names_are_unique_and_short() {
        for (i, s) in SPECS.iter().enumerate() {
            assert!(s.name.len() < 16, "{}", s.name);
            assert_eq!(index(s.name), Some(i));
        }
    }
}
