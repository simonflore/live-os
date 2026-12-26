// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The piano's controls: what each is called, how its 0..1 value reads, and what it shows. The
//! engine, the host's parameter list and the Live OS panel (`liveos-panel.json`) all go by these.

/// How many controls the host sees.
pub const PARAMS: usize = 11;
pub const VOLUME: usize = 0;
pub const TIMBRE: usize = 1;
pub const TOUCH: usize = 2;
pub const COMP: usize = 3;
pub const RELEASE: usize = 4;
pub const SOFT_RELEASE: usize = 5;
pub const SUSTAIN: usize = 6;
pub const STRING_RES: usize = 7;
pub const PEDAL_NOISE: usize = 8;
pub const OCTAVE: usize = 9;
pub const KIT: usize = 10;

/// What a control is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// A level in dB from `min` to `max`; 0 is silence.
    Db { min: f32, max: f32 },
    /// One of these, spread evenly over 0..1.
    Choice(&'static [&'static str]),
    Switch,
    /// A time factor: a quarter at 0, 1x at the middle, 4x at 1.
    Factor,
    /// A whole number from `min` to `max`.
    Int { min: i32, max: i32 },
    /// The kit: a choice whose names are the installed kits.
    Kit,
}

pub struct Spec {
    pub name: &'static str,
    pub kind: Kind,
    pub default: f32,
}

pub use live_dsp::curves::{step, value_of, volume_db, volume_gain, VOLUME_DB};

pub const TIMBRES: &[&str] = &["Soft", "Natural", "Mid", "Bright"];
pub const TOUCHES: &[&str] = &["Light", "Medium", "Heavy"];
pub const COMPS: &[&str] = &["Off", "1", "2", "3"];

pub const SPECS: [Spec; PARAMS] = [
    // -6 dB: room for chords.
    Spec { name: "Volume", kind: Kind::Db { min: VOLUME_DB.0, max: VOLUME_DB.1 }, default: 34.0 / 46.0 },
    Spec { name: "Timbre", kind: Kind::Choice(TIMBRES), default: 1.0 / 3.0 },
    Spec { name: "Touch", kind: Kind::Choice(TOUCHES), default: 0.5 },
    Spec { name: "Dyn Comp", kind: Kind::Choice(COMPS), default: 0.0 },
    Spec { name: "Release", kind: Kind::Factor, default: 0.5 },
    Spec { name: "Soft Release", kind: Kind::Switch, default: 0.0 },
    Spec { name: "Sustain", kind: Kind::Switch, default: 0.0 },
    Spec { name: "String Res", kind: Kind::Switch, default: 1.0 },
    Spec { name: "Pedal Noise", kind: Kind::Switch, default: 1.0 },
    Spec { name: "Octave", kind: Kind::Int { min: -2, max: 2 }, default: 0.5 },
    Spec { name: "Kit", kind: Kind::Kit, default: 0.0 },
];

pub fn defaults() -> [f32; PARAMS] {
    std::array::from_fn(|i| SPECS[i].default)
}

/// Release time factor: a quarter at 0, as recorded at the middle, 4x at 1.
pub fn release_factor(r: f32) -> f32 {
    2f32.powf((r.clamp(0.0, 1.0) - 0.5) * 4.0)
}

/// The octave the Octave control shifts by.
pub fn octave(v: f32) -> i32 {
    step(v, 5) as i32 - 2
}

/// How a key's strike becomes loudness for each Touch: the velocity is raised to this power
/// (Light needs less force for the same level, Heavy more).
pub fn touch_power(v: f32) -> f32 {
    [0.62, 1.0, 1.45][step(v, TOUCHES.len())]
}

/// What the control shows; the kit's name comes from the caller (`kits`).
pub fn display(i: usize, v: f32, kits: &[String]) -> String {
    let Some(s) = SPECS.get(i) else { return String::new() };
    match s.kind {
        Kind::Db { .. } => {
            if volume_gain(v) <= 0.0 {
                "Off".into()
            } else {
                format!("{:.1} dB", volume_db(v))
            }
        }
        Kind::Choice(c) => c[step(v, c.len())].into(),
        Kind::Switch => if v >= 0.5 { "On" } else { "Off" }.into(),
        Kind::Factor => format!("x{:.2}", release_factor(v)),
        Kind::Int { min, max } => {
            let n = min + step(v, (max - min + 1) as usize) as i32;
            if n > 0 { format!("+{n}") } else { n.to_string() }
        }
        Kind::Kit => kits.get(step(v, kits.len())).cloned().unwrap_or_else(|| "No kit".into()),
    }
}

/// The control as the Live OS panel reads it (`params` answer, docs/EXTENSIONS.md).
pub fn describe(i: usize, v: f32, kits: &[String]) -> serde_json::Value {
    let s = &SPECS[i];
    let mut o = serde_json::json!({"index": i, "name": s.name, "field": s.name, "value": v, "display": display(i, v, kits)});
    let (ty, plain) = match s.kind {
        Kind::Db { min, max } => {
            o["min"] = min.into();
            o["max"] = max.into();
            ("db", volume_db(v))
        }
        Kind::Choice(c) => {
            o["choices"] = serde_json::json!(c);
            ("choice", step(v, c.len()) as f32)
        }
        Kind::Switch => ("bool", if v >= 0.5 { 1.0 } else { 0.0 }),
        Kind::Factor => ("float", release_factor(v)),
        Kind::Int { min, max } => {
            o["min"] = min.into();
            o["max"] = max.into();
            ("int", (min + step(v, (max - min + 1) as usize) as i32) as f32)
        }
        Kind::Kit => {
            o["choices"] = serde_json::json!(kits);
            ("choice", step(v, kits.len()) as f32)
        }
    };
    o["type"] = ty.into();
    o["plain"] = plain.into();
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_read_as_they_show() {
        let d = defaults();
        assert_eq!(display(VOLUME, d[VOLUME], &[]), "-6.0 dB");
        assert!((volume_gain(d[VOLUME]) - 0.501).abs() < 0.01);
        assert_eq!(volume_gain(0.0), 0.0);
        assert_eq!(display(TIMBRE, d[TIMBRE], &[]), "Natural");
        assert_eq!(display(TOUCH, d[TOUCH], &[]), "Medium");
        assert_eq!(display(COMP, 1.0, &[]), "3");
        assert_eq!(display(OCTAVE, d[OCTAVE], &[]), "0");
        assert_eq!(display(OCTAVE, 1.0, &[]), "+2");
        assert_eq!(octave(0.0), -2);
        assert_eq!(display(RELEASE, 0.5, &[]), "x1.00");
        let kits = vec!["A".to_string(), "B".into()];
        assert_eq!(display(KIT, 1.0, &kits), "B");
        // A choice's value round-trips through its step, as the panel sets it.
        for n in [3usize, 4, 5] {
            for i in 0..n {
                assert_eq!(step(value_of(i, n), n), i);
            }
        }
        let j = describe(OCTAVE, 0.75, &[]);
        assert_eq!(j["type"], "int");
        assert_eq!(j["plain"], 1.0);
    }
}
