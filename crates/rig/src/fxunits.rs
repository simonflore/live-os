// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! An FX rack plugin's unit types, grouped so a player picks a family first and then one of
//! its few variants, instead of turning one Type knob through all 52. Ours (2026-12-08:
//! "one dial to scroll over all FX" was too hard to work with).
//!
//! The list mirrors the rack plugin's own list of kinds in its order: a unit's
//! Type parameter is `index / (TYPES.len() - 1)`. Its names are the plugin's own Type displays,
//! so the view can also find a type by what the plugin shows. The families are ours: the plugin's
//! MOD 1 and MOD 2 become "Trem · Wah" and "Chorus", and its AMP/EQ section is split into Amp
//! and EQ · Filter, so that every family fits on one screen of tiles.

use crate::params::Section;

/// Units in one rack, and its parameters per unit (Type, then six knobs).
pub const UNITS: usize = crate::sounds::RACK_UNITS;
pub const PER_UNIT: usize = crate::sounds::RACK_PER_UNIT;

/// About what each unit that is on adds to a chain's latency, ms (46 samples at 48 kHz,
/// measured on the Mac; see docs/shaping-sounds.md).
pub const UNIT_MS: f32 = 0.96;

/// A family of unit types: what the picker shows first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Family {
    /// Short name on its tile.
    pub name: &'static str,
    /// The icon in `ui/icons.slint`.
    pub icon: &'static str,
    /// Its colour on the screen and the pads ([r, g, b], 0..127 as the pads take it).
    pub rgb: [u8; 3],
}

/// The families, Off first (index 0, no tile). Ours.
pub const FAMILIES: [Family; 9] = [
    Family { name: "Off", icon: "", rgb: [30, 30, 30] },
    Family { name: "Reverb", icon: "fx-reverb", rgb: [40, 70, 127] },
    Family { name: "Delay", icon: "fx-delay", rgb: [0, 120, 110] },
    Family { name: "Chorus", icon: "fx-chorus", rgb: [100, 40, 127] },
    Family { name: "Trem · Wah", icon: "fx-trem", rgb: [127, 40, 90] },
    Family { name: "Amp", icon: "fx-amp", rgb: [127, 50, 10] },
    Family { name: "Comp", icon: "fx-comp", rgb: [120, 110, 0] },
    Family { name: "EQ · Filter", icon: "fx-eq", rgb: [40, 120, 30] },
    Family { name: "Rotary", icon: "fx-rotary", rgb: [127, 90, 30] },
];

/// One unit type: the plugin's name for it, its family, and the name the player sees. Ours
/// (2026-12-08): plain names, not the plugin's abbreviations ("Booth Pre", "JC Type I").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitType {
    pub name: &'static str,
    pub family: u8,
    pub label: &'static str,
}

const fn t(name: &'static str, family: u8, label: &'static str) -> UnitType {
    UnitType { name, family, label }
}

/// Every type in the plugin's order, Off first.
pub const TYPES: [UnitType; 52] = [
    t("Off", 0, "Off"),
    t("Reverb Spring", 1, "Spring"),
    t("Reverb Spring2", 1, "Spring 2"),
    t("Reverb Booth", 1, "Booth"),
    t("Reverb Booth Predelay", 1, "Booth Pre-delay"),
    t("Reverb Room", 1, "Room"),
    t("Reverb Room Predelay", 1, "Room Pre-delay"),
    t("Reverb Stage", 1, "Stage"),
    t("Reverb Stage Chorale", 1, "Stage + Chorus"),
    t("Reverb Hall", 1, "Hall"),
    t("Reverb Hall Chorale", 1, "Hall + Chorus"),
    t("Reverb Cathedral", 1, "Cathedral"),
    t("Reverb Cathedral Chorale", 1, "Cathedral + Chorus"),
    t("Delay Normal", 2, "Digital Delay"),
    t("Delay Analog", 2, "Analog Delay"),
    t("Comp Normal", 6, "Compressor"),
    t("Comp Fast", 6, "Fast Compressor"),
    t("3-Band EQ", 7, "3-Band EQ"),
    t("Amp Clean", 5, "Clean Amp"),
    t("Amp Twin Type I", 5, "Twin Amp 1"),
    t("Amp Twin Type II", 5, "Twin Amp 2"),
    t("Amp JC Type I", 5, "Jazz Chorus Amp 1"),
    t("Amp JC Type II", 5, "Jazz Chorus Amp 2"),
    t("Amp Small Speaker", 5, "Small Speaker"),
    t("Amp Very Small Speaker", 5, "Tiny Speaker"),
    t("Filter LP24", 7, "Low-pass Filter"),
    t("Filter HP24", 7, "High-pass Filter"),
    t("Mod1 Auto-Pan Soft", 4, "Auto-Pan Soft"),
    t("Mod1 Auto-Pan Hard", 4, "Auto-Pan Hard"),
    t("Mod1 Tremolo Soft", 4, "Tremolo Soft"),
    t("Mod1 Tremolo Hard", 4, "Tremolo Hard"),
    t("Mod1 Ring Mod", 4, "Ring Modulator"),
    t("Mod1 Ring Mod Stereo", 4, "Ring Modulator Stereo"),
    t("Mod1 A-Wah Cry", 4, "Auto-Wah Cry"),
    t("Mod1 A-Wah Envelope", 4, "Auto-Wah Touch"),
    t("Mod1 Wah-Wah (LFO)", 4, "Wah Sweep"),
    t("Mod1 Wah-Wah (Pedal)", 4, "Wah Pedal"),
    t("Mod1 Pump (LFO)", 4, "Pump Sweep"),
    t("Mod1 Pump (Pedal)", 4, "Pump Pedal"),
    t("Mod2 Phaser Type I", 3, "Phaser 1"),
    t("Mod2 Phaser Type II", 3, "Phaser 2"),
    t("Mod2 Flanger Stereo", 3, "Flanger Stereo"),
    t("Mod2 Flanger Mono", 3, "Flanger"),
    t("Mod2 Chorus", 3, "Chorus"),
    t("Mod2 Chorus Analog", 3, "Analog Chorus"),
    t("Mod2 Vibe Stereo", 3, "Vibe Stereo"),
    t("Mod2 Vibe Mono", 3, "Vibe"),
    t("Mod2 Ensemble Stereo", 3, "Ensemble Stereo"),
    t("Mod2 Ensemble Mono", 3, "Ensemble"),
    t("Mod2 Spin Treble", 3, "Rotor Treble"),
    t("Mod2 Spin Bass", 3, "Rotor Bass"),
    t("Rotary", 8, "Rotary Speaker"),
];

/// A Type parameter's value for type `index`.
pub fn type_value(index: usize) -> f32 {
    index.min(TYPES.len() - 1) as f32 / (TYPES.len() - 1) as f32
}

/// A rack with every unit off and its knobs in the middle, as the plugin starts: what a step
/// without units of its own gives a rack.
pub fn clean_state() -> vst2::PluginState {
    let mut st = vst2::PluginState { program: 0, chunk: None, params: (0..UNITS * PER_UNIT).map(|i| (i as i32, if i % PER_UNIT == 0 { 0.0 } else { 64.0 / 127.0 })).collect() };
    with_clocks(&mut st);
    st
}

/// Where the rack plugin's Clocks start, one per unit after the units' parameters (1: the
/// unit's time follows the host's tempo), in rack plugins from 2026-12-13 on. Ours.
pub const CLOCKS: usize = UNITS * PER_UNIT;

/// A rack state built from parameters gets every Clock it does not set, off: the plugin keeps
/// what it is not given, so a unit would otherwise go on following the tempo after a step
/// whose unit did. A rack plugin from before has no Clocks and is not given them (the host
/// sets only the parameters a plugin has).
pub fn with_clocks(st: &mut vst2::PluginState) {
    if st.chunk.is_some() || !st.params.iter().any(|(i, _)| (*i as usize) < CLOCKS) {
        return;
    }
    for u in 0..UNITS {
        let i = (CLOCKS + u) as i32;
        if !st.params.iter().any(|(p, _)| *p == i) {
            st.params.push((i, 0.0));
        }
    }
}

/// The type a Type parameter's value stands for, as the plugin rounds it.
pub fn type_of(value: f32) -> usize {
    ((value.clamp(0.0, 1.0) * (TYPES.len() - 1) as f32).round() as usize).min(TYPES.len() - 1)
}

/// The type the plugin shows as `display`, if it is one of ours.
pub fn by_name(display: &str) -> Option<usize> {
    TYPES.iter().position(|t| t.name == display)
}

/// The types of family `f`, in order.
pub fn of_family(f: u8) -> Vec<usize> {
    (0..TYPES.len()).filter(|&i| TYPES[i].family == f).collect()
}

/// The type `delta` places on from `index` within its family, round; Off stays Off.
pub fn step_in_family(index: usize, delta: i32) -> usize {
    let fam = of_family(TYPES[index.min(TYPES.len() - 1)].family);
    let Some(at) = fam.iter().position(|&i| i == index) else { return index };
    fam[(at as i32 + delta).rem_euclid(fam.len() as i32) as usize]
}

/// The parameters are the FX rack plugin's: "Unit 1 Type" first, as the plugin names them
/// (its Clocks after the units, in plugins from 2026-12-13 on).
pub fn is_rack(names: &[String]) -> bool {
    names.len() >= UNITS * PER_UNIT && names.first().is_some_and(|n| n == "Unit 1 Type")
}

/// A knob the unit's type uses: the plugin names the others "Unit N Knob K".
pub fn knob_used(name: &str) -> bool {
    !name.contains(" Knob ")
}

/// A rack's sections: one per unit, holding only the knobs its type uses (not its Type, which
/// the picker sets), so the Q-Links turn what matters. Ours.
pub fn sections(names: &[String]) -> Vec<Section> {
    (0..UNITS)
        .map(|u| {
            let start = u * PER_UNIT + 1;
            let used = names[start..start + PER_UNIT - 1].iter().take_while(|n| knob_used(n)).count();
            Section { name: format!("Unit {}", u + 1), start, end: start + used }
        })
        .collect()
}

/// A rack's units by type (`TYPES` index), from its parameter values.
pub fn unit_types(values: &[f32]) -> Vec<usize> {
    (0..UNITS).map(|u| values.get(u * PER_UNIT).map_or(0, |&v| type_of(v))).collect()
}

/// The unit a new one goes in: the first Off unit after the last one on (so the chain grows at
/// its end), else any Off unit. `kept` units are bypassed: Off in the plugin, but taken.
pub fn free_unit(types: &[usize], kept: &[u16]) -> Option<usize> {
    let taken = |u: usize| types.get(u).copied().unwrap_or(0) != 0 || kept.get(u).copied().unwrap_or(0) != 0;
    let last = (0..UNITS).rev().find(|&u| taken(u));
    let after = last.map_or(0, |l| l + 1);
    (after..UNITS).chain(0..after).find(|&u| !taken(u))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_matches_the_plugins_kinds() {
        // The plugin's kinds: Off, 12 reverbs, 2 delays, 2 comps, the EQ, 7 amps, 2 filters,
        // 12 Mod 1, 12 Mod 2, the rotary.
        assert_eq!(TYPES.len(), 52);
        assert_eq!(TYPES[0].family, 0);
        assert_eq!(TYPES[51].name, "Rotary");
        let mut names: Vec<_> = TYPES.iter().map(|t| t.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 52);
        for f in 1..FAMILIES.len() as u8 {
            let n = of_family(f).len();
            assert!((1..=12).contains(&n), "family {f} fits on one screen: {n}");
        }
    }

    #[test]
    fn values_and_types_round_trip() {
        for i in 0..TYPES.len() {
            assert_eq!(type_of(type_value(i)), i);
        }
        assert_eq!(by_name("Amp Twin Type I"), Some(19));
    }

    #[test]
    fn stepping_stays_in_the_family() {
        let hall = by_name("Reverb Hall").unwrap();
        assert_eq!(TYPES[step_in_family(hall, 1)].name, "Reverb Hall Chorale");
        let cath = by_name("Reverb Cathedral Chorale").unwrap();
        assert_eq!(TYPES[step_in_family(cath, 1)].name, "Reverb Spring", "round");
        let lp = by_name("Filter LP24").unwrap();
        assert_eq!(TYPES[step_in_family(lp, -1)].name, "3-Band EQ", "the EQ and the filters are one family");
        assert_eq!(step_in_family(0, 1), 0);
    }

    fn rack_names(types: &[&[&str]]) -> Vec<String> {
        let mut out = Vec::new();
        for u in 0..UNITS {
            out.push(format!("Unit {} Type", u + 1));
            let knobs = types.get(u).copied().unwrap_or(&[]);
            for k in 0..PER_UNIT - 1 {
                out.push(match knobs.get(k) {
                    Some(n) => format!("Unit {} {n}", u + 1),
                    None => format!("Unit {} Knob {}", u + 1, k + 1),
                });
            }
        }
        out
    }

    #[test]
    fn a_racks_sections_hold_only_the_knobs_its_units_use() {
        let names = rack_names(&[&["Amount"], &["Drive", "Bass", "Mid", "Treble", "Mid Freq"]]);
        assert!(is_rack(&names));
        let s = sections(&names);
        assert_eq!(s.len(), 8);
        assert_eq!((s[0].start, s[0].end), (1, 2), "the comp's Amount, not its Type");
        assert_eq!((s[1].start, s[1].end), (8, 13));
        assert!(s[2].is_empty(), "an Off unit has none");
        assert!(!is_rack(&["P0".to_string()]));
    }

    #[test]
    fn a_new_unit_goes_after_the_last_one() {
        assert_eq!(free_unit(&[0; 8], &[]), Some(0));
        assert_eq!(free_unit(&[5, 0, 9, 0, 0, 0, 0, 0], &[]), Some(3));
        assert_eq!(free_unit(&[5, 0, 9, 0, 0, 0, 0, 0], &[0, 0, 0, 7]), Some(4), "a bypassed unit is taken");
        assert_eq!(free_unit(&[5, 0, 9, 9, 9, 9, 9, 9], &[]), Some(1));
        assert_eq!(free_unit(&[1; 8], &[]), None);
    }

    #[test]
    fn a_rack_state_gives_every_clock_it_does_not_set_off_so_none_stays_on_from_before() {
        let clocked = crate::sounds::rack_state_clocked(&[(1, [0; 6]), (2, [0; 6])], &[false, true]);
        let clock = |st: &vst2::PluginState, u: usize| st.params.iter().find(|(i, _)| *i == (CLOCKS + u) as i32).map(|(_, v)| *v);
        assert_eq!((clock(&clocked, 0), clock(&clocked, 1), clock(&clocked, 7)), (Some(0.0), Some(1.0), Some(0.0)));
        assert!((0..UNITS).all(|u| clock(&clean_state(), u) == Some(0.0)), "a clean rack follows no tempo");
        // A state saved from a rack plugin from before (no Clocks) gets them off; a chunk is left alone.
        let mut old = vst2::PluginState { program: 0, chunk: None, params: (0..CLOCKS as i32).map(|i| (i, 0.5)).collect() };
        with_clocks(&mut old);
        assert_eq!(old.params.len(), CLOCKS + UNITS);
        let mut chunk = vst2::PluginState { program: 0, chunk: Some(vec![1]), params: Vec::new() };
        with_clocks(&mut chunk);
        assert!(chunk.params.is_empty());
        let names: Vec<String> = (0..CLOCKS + UNITS).map(|i| if i == 0 { "Unit 1 Type".into() } else { format!("P{i}") }).collect();
        assert!(is_rack(&names), "a rack plugin with Clocks is still a rack");
    }
}
