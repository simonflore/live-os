// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The 52 unit types and their knobs. Ours: the list and its order are the ones Live OS's rack
//! screens know (`rig::fxunits::TYPES`), so a unit's Type parameter means the same type here as
//! in any rack Live OS drives, and saved racks keep their types. The knobs are ours: at most
//! six per type, the ones that matter first (the Q-Links show four at a time).

use crate::dsp::{division, expo, lin};

/// How a knob's value (0..=1) reads and what it stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum K {
    /// 0..100 %.
    Pct,
    /// -range..+range dB, 0 at the middle.
    Db(f32),
    /// Hz, log scale.
    Hz(f32, f32),
    /// Milliseconds, linear.
    Ms(f32, f32),
    /// Seconds, log scale.
    Sec(f32, f32),
    /// A time in ms (log scale), or a note value when the unit follows the tempo.
    Time(f32, f32),
    /// A rate in Hz (log scale), or a note value per cycle when the unit follows the tempo.
    Rate(f32, f32),
    /// Stop, Slow, Fast.
    Speed3,
    /// Slow, Fast.
    Speed2,
    /// -100..+100 %, 0 at the middle.
    Bi,
}

impl K {
    /// The value it stands for: %, dB, Hz, ms or s as named; Speed as 0, 1, 2.
    pub fn value(self, v: f32) -> f32 {
        match self {
            K::Pct => v.clamp(0.0, 1.0),
            K::Db(r) => crate::dsp::bipolar(v) * r,
            K::Hz(lo, hi) | K::Sec(lo, hi) | K::Time(lo, hi) | K::Rate(lo, hi) => expo(v, lo, hi),
            K::Ms(lo, hi) => lin(v, lo, hi),
            K::Speed3 => (v.clamp(0.0, 1.0) * 2.999).floor(),
            K::Speed2 => (v >= 0.5) as u8 as f32,
            K::Bi => crate::dsp::bipolar(v),
        }
    }

    /// What the screen shows. `clocked`: the unit follows the tempo.
    pub fn display(self, v: f32, clocked: bool) -> String {
        let x = self.value(v);
        match self {
            K::Pct => format!("{:.0} %", x * 100.0),
            K::Db(_) => format!("{x:+.1} dB"),
            K::Time(..) | K::Rate(..) if clocked => division(v).1.to_string(),
            K::Hz(..) | K::Rate(..) => {
                if x >= 1000.0 {
                    format!("{:.1} kHz", x / 1000.0)
                } else if x >= 10.0 {
                    format!("{x:.0} Hz")
                } else {
                    format!("{x:.2} Hz")
                }
            }
            K::Ms(..) | K::Time(..) => format!("{x:.0} ms"),
            K::Sec(..) => format!("{x:.1} s"),
            K::Speed3 => ["Stop", "Slow", "Fast"][x as usize].to_string(),
            K::Speed2 => ["Slow", "Fast"][x as usize].to_string(),
            K::Bi => format!("{:+.0} %", x * 100.0),
        }
    }

    /// The knob follows the tempo when its unit does.
    pub fn clockable(self) -> bool {
        matches!(self, K::Time(..) | K::Rate(..))
    }
}

/// A reverb's character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// The delay network's size, 1 a hall.
    pub size: f32,
    /// Decay at the knob's ends, seconds.
    pub decay: (f32, f32),
    /// Pre-delay added before the knob's, ms.
    pub pre: f32,
    /// Early reflections, 0..1.
    pub early: f32,
    /// Modulation of the network, in samples at 48 kHz: more is a chorale.
    pub wobble: f32,
    /// A spring tank (dispersion), with its loop in ms.
    pub spring: Option<f32>,
}

const fn room(size: f32, decay: (f32, f32), pre: f32, early: f32, wobble: f32) -> Room {
    Room { size, decay, pre, early, wobble, spring: None }
}

/// What a unit does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Algo {
    Off,
    Reverb(Room),
    Delay { analog: bool },
    Comp { fast: bool },
    Eq,
    /// Drive curve and cabinet: 0 clean, 1-2 twin, 3-4 jazz chorus, 5 small, 6 tiny speaker.
    Amp(u8),
    Filter { high: bool },
    Pan { hard: bool },
    Trem { hard: bool },
    Ring { stereo: bool },
    AutoWah { touch: bool },
    Wah { pedal: bool },
    Pump { pedal: bool },
    Phaser { stages: u8 },
    Flanger { stereo: bool },
    Chorus { analog: bool },
    Vibe { stereo: bool },
    Ensemble { stereo: bool },
    Spin { bass: bool },
    Rotary,
}

pub struct Ty {
    pub name: &'static str,
    pub algo: Algo,
    pub knobs: &'static [(&'static str, K)],
}

const REVERB: &[(&str, K)] = &[("Decay", K::Pct), ("Tone", K::Pct), ("Pre-delay", K::Ms(0.0, 200.0)), ("Mix", K::Pct)];
const DELAY: &[(&str, K)] = &[("Time", K::Time(20.0, 2000.0)), ("Feedback", K::Pct), ("Tone", K::Pct), ("Mix", K::Pct), ("Ping-Pong", K::Pct)];
const COMP: &[(&str, K)] = &[("Amount", K::Pct), ("Attack", K::Pct), ("Release", K::Ms(30.0, 800.0)), ("Level", K::Db(12.0))];
const EQ: &[(&str, K)] = &[("Bass", K::Db(15.0)), ("Mid", K::Db(15.0)), ("Treble", K::Db(15.0)), ("Mid Freq", K::Hz(200.0, 5000.0)), ("Level", K::Db(12.0))];
const AMP: &[(&str, K)] = &[("Drive", K::Pct), ("Bass", K::Db(12.0)), ("Mid", K::Db(12.0)), ("Treble", K::Db(12.0)), ("Level", K::Db(12.0))];
const FILTER: &[(&str, K)] = &[("Cutoff", K::Hz(40.0, 18_000.0)), ("Resonance", K::Pct), ("Env", K::Bi), ("Drive", K::Pct)];
const LFO: &[(&str, K)] = &[("Rate", K::Rate(0.1, 12.0)), ("Depth", K::Pct)];
const RING: &[(&str, K)] = &[("Freq", K::Hz(20.0, 2000.0)), ("Mix", K::Pct)];
const AUTOWAH: &[(&str, K)] = &[("Sens", K::Pct), ("Freq", K::Pct), ("Resonance", K::Pct), ("Mix", K::Pct)];
const WAH_LFO: &[(&str, K)] = &[("Rate", K::Rate(0.1, 10.0)), ("Depth", K::Pct), ("Resonance", K::Pct), ("Mix", K::Pct)];
const WAH_PEDAL: &[(&str, K)] = &[("Pedal", K::Pct), ("Resonance", K::Pct), ("Mix", K::Pct)];
const PUMP_LFO: &[(&str, K)] = &[("Rate", K::Rate(0.25, 8.0)), ("Depth", K::Pct), ("Shape", K::Pct)];
const PUMP_PEDAL: &[(&str, K)] = &[("Pedal", K::Pct), ("Depth", K::Pct)];
const PHASER: &[(&str, K)] = &[("Rate", K::Rate(0.05, 8.0)), ("Depth", K::Pct), ("Feedback", K::Pct), ("Mix", K::Pct)];
const FLANGER: &[(&str, K)] = &[("Rate", K::Rate(0.05, 5.0)), ("Depth", K::Pct), ("Feedback", K::Bi), ("Manual", K::Pct), ("Mix", K::Pct)];
const CHORUS: &[(&str, K)] = &[("Rate", K::Hz(0.1, 6.0)), ("Depth", K::Pct), ("Mix", K::Pct)];
const VIBE: &[(&str, K)] = &[("Rate", K::Hz(0.3, 10.0)), ("Depth", K::Pct), ("Mix", K::Pct)];
const SPIN: &[(&str, K)] = &[("Speed", K::Speed2), ("Depth", K::Pct), ("Mix", K::Pct)];
const ROTARY: &[(&str, K)] = &[("Speed", K::Speed3), ("Drive", K::Pct), ("Balance", K::Bi), ("Accel", K::Pct), ("Width", K::Pct)];

const fn ty(name: &'static str, algo: Algo, knobs: &'static [(&'static str, K)]) -> Ty {
    Ty { name, algo, knobs }
}

/// Every type, in the order Live OS knows them, Off first.
pub const TYPES: [Ty; 52] = [
    ty("Off", Algo::Off, &[]),
    ty("Reverb Spring", Algo::Reverb(Room { size: 0.35, decay: (0.6, 4.0), pre: 0.0, early: 0.0, wobble: 1.0, spring: Some(37.0) }), REVERB),
    ty("Reverb Spring2", Algo::Reverb(Room { size: 0.45, decay: (0.8, 5.0), pre: 0.0, early: 0.0, wobble: 1.0, spring: Some(53.0) }), REVERB),
    ty("Reverb Booth", Algo::Reverb(room(0.22, (0.2, 1.4), 0.0, 0.8, 2.0)), REVERB),
    ty("Reverb Booth Predelay", Algo::Reverb(room(0.22, (0.2, 1.4), 25.0, 0.8, 2.0)), REVERB),
    ty("Reverb Room", Algo::Reverb(room(0.42, (0.3, 2.5), 0.0, 0.7, 3.0)), REVERB),
    ty("Reverb Room Predelay", Algo::Reverb(room(0.42, (0.3, 2.5), 35.0, 0.7, 3.0)), REVERB),
    ty("Reverb Stage", Algo::Reverb(room(0.7, (0.6, 4.5), 10.0, 0.5, 4.0)), REVERB),
    ty("Reverb Stage Chorale", Algo::Reverb(room(0.7, (0.6, 4.5), 10.0, 0.5, 24.0)), REVERB),
    ty("Reverb Hall", Algo::Reverb(room(1.0, (1.0, 7.0), 20.0, 0.4, 5.0)), REVERB),
    ty("Reverb Hall Chorale", Algo::Reverb(room(1.0, (1.0, 7.0), 20.0, 0.4, 30.0)), REVERB),
    ty("Reverb Cathedral", Algo::Reverb(room(1.5, (2.0, 12.0), 40.0, 0.3, 6.0)), REVERB),
    ty("Reverb Cathedral Chorale", Algo::Reverb(room(1.5, (2.0, 12.0), 40.0, 0.3, 36.0)), REVERB),
    ty("Delay Normal", Algo::Delay { analog: false }, DELAY),
    ty("Delay Analog", Algo::Delay { analog: true }, DELAY),
    ty("Comp Normal", Algo::Comp { fast: false }, COMP),
    ty("Comp Fast", Algo::Comp { fast: true }, COMP),
    ty("3-Band EQ", Algo::Eq, EQ),
    ty("Amp Clean", Algo::Amp(0), AMP),
    ty("Amp Twin Type I", Algo::Amp(1), AMP),
    ty("Amp Twin Type II", Algo::Amp(2), AMP),
    ty("Amp JC Type I", Algo::Amp(3), AMP),
    ty("Amp JC Type II", Algo::Amp(4), AMP),
    ty("Amp Small Speaker", Algo::Amp(5), AMP),
    ty("Amp Very Small Speaker", Algo::Amp(6), AMP),
    ty("Filter LP24", Algo::Filter { high: false }, FILTER),
    ty("Filter HP24", Algo::Filter { high: true }, FILTER),
    ty("Mod1 Auto-Pan Soft", Algo::Pan { hard: false }, LFO),
    ty("Mod1 Auto-Pan Hard", Algo::Pan { hard: true }, LFO),
    ty("Mod1 Tremolo Soft", Algo::Trem { hard: false }, LFO),
    ty("Mod1 Tremolo Hard", Algo::Trem { hard: true }, LFO),
    ty("Mod1 Ring Mod", Algo::Ring { stereo: false }, RING),
    ty("Mod1 Ring Mod Stereo", Algo::Ring { stereo: true }, RING),
    ty("Mod1 A-Wah Cry", Algo::AutoWah { touch: false }, AUTOWAH),
    ty("Mod1 A-Wah Envelope", Algo::AutoWah { touch: true }, AUTOWAH),
    ty("Mod1 Wah-Wah (LFO)", Algo::Wah { pedal: false }, WAH_LFO),
    ty("Mod1 Wah-Wah (Pedal)", Algo::Wah { pedal: true }, WAH_PEDAL),
    ty("Mod1 Pump (LFO)", Algo::Pump { pedal: false }, PUMP_LFO),
    ty("Mod1 Pump (Pedal)", Algo::Pump { pedal: true }, PUMP_PEDAL),
    ty("Mod2 Phaser Type I", Algo::Phaser { stages: 4 }, PHASER),
    ty("Mod2 Phaser Type II", Algo::Phaser { stages: 8 }, PHASER),
    ty("Mod2 Flanger Stereo", Algo::Flanger { stereo: true }, FLANGER),
    ty("Mod2 Flanger Mono", Algo::Flanger { stereo: false }, FLANGER),
    ty("Mod2 Chorus", Algo::Chorus { analog: false }, CHORUS),
    ty("Mod2 Chorus Analog", Algo::Chorus { analog: true }, CHORUS),
    ty("Mod2 Vibe Stereo", Algo::Vibe { stereo: true }, VIBE),
    ty("Mod2 Vibe Mono", Algo::Vibe { stereo: false }, VIBE),
    ty("Mod2 Ensemble Stereo", Algo::Ensemble { stereo: true }, CHORUS),
    ty("Mod2 Ensemble Mono", Algo::Ensemble { stereo: false }, CHORUS),
    ty("Mod2 Spin Treble", Algo::Spin { bass: false }, SPIN),
    ty("Mod2 Spin Bass", Algo::Spin { bass: true }, SPIN),
    ty("Rotary", Algo::Rotary, ROTARY),
];

/// The type a Type parameter's value stands for (as Live OS rounds it).
pub fn type_of(value: f32) -> usize {
    ((value.clamp(0.0, 1.0) * (TYPES.len() - 1) as f32).round() as usize).min(TYPES.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_the_one_live_os_knows() {
        assert_eq!(TYPES.len(), rig::fxunits::TYPES.len());
        for (i, (ours, theirs)) in TYPES.iter().zip(rig::fxunits::TYPES.iter()).enumerate() {
            assert_eq!(ours.name, theirs.name, "type {i}");
            assert_eq!(type_of(rig::fxunits::type_value(i)), i);
        }
    }

    #[test]
    fn every_type_but_off_has_knobs_and_at_most_six() {
        for t in &TYPES[1..] {
            assert!((1..=6).contains(&t.knobs.len()), "{}", t.name);
            for (n, _) in t.knobs {
                assert!(!n.contains("Knob"), "{n}: Live OS takes \"Knob\" for a knob a type does not use");
            }
        }
    }

    #[test]
    fn knobs_read_as_they_should() {
        assert_eq!(K::Db(12.0).display(64.0 / 127.0, false), "+0.0 dB");
        assert_eq!(K::Speed3.display(0.0, false), "Stop");
        assert_eq!(K::Speed3.display(64.0 / 127.0, false), "Slow");
        assert_eq!(K::Speed3.display(1.0, false), "Fast");
        assert_eq!(K::Time(20.0, 2000.0).display(0.0, false), "20 ms");
        assert_eq!(K::Time(20.0, 2000.0).display(0.6, true), "1/4");
        assert_eq!(K::Rate(0.1, 12.0).display(1.0, false), "12 Hz");
        assert_eq!(K::Hz(40.0, 18_000.0).display(1.0, false), "18.0 kHz");
    }
}
