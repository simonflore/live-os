// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A plugin's parameters in sections, so hundreds of them can be reached with eight pads and four
//! knobs. Ours: a section is a run of parameters that share their name's family, the first word, or
//! the first two when the second is a part letter or number ("Organ A Volume" is in "Organ A",
//! "OA Delay Mix" in "OA"). Parameters without a family of at least `MIN_SECTION` are gathered in
//! runs named after their first parameter. Sections are contiguous index ranges, in plugin order.

use serde::{Deserialize, Serialize};

/// A family needs this many parameters in a row to be its own section.
pub const MIN_SECTION: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

impl Section {
    pub fn len(&self) -> usize {
        self.end - self.start
    }
    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }
    /// Pages of four knobs.
    pub fn pages(&self) -> usize {
        self.len().div_ceil(4).max(1)
    }
}

/// The family a parameter name belongs to.
pub fn family(name: &str) -> String {
    let mut w = name.split_whitespace();
    let Some(first) = w.next() else { return String::new() };
    match w.next() {
        // A part: "A", "B", "2", "B3"; not a word in capitals like "EQ" or "LFO".
        Some(second)
            if (second.len() == 1 && second.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
                || (second.len() == 2 && second.chars().any(|c| c.is_ascii_digit())) =>
        {
            format!("{first} {second}")
        }
        Some(_) => first.to_string(),
        None => String::new(), // a one-word name has no family
    }
}

pub fn sections(names: &[String]) -> Vec<Section> {
    let fams: Vec<String> = names.iter().map(|n| family(n)).collect();
    let mut runs: Vec<Section> = Vec::new();
    let mut i = 0;
    while i < fams.len() {
        let mut j = i + 1;
        while j < fams.len() && fams[j] == fams[i] {
            j += 1;
        }
        let own = !fams[i].is_empty() && j - i >= MIN_SECTION;
        match runs.last_mut() {
            Some(last) if !own && last.name.is_empty() && last.end == i => last.end = j,
            _ => runs.push(Section { name: if own { fams[i].clone() } else { String::new() }, start: i, end: j }),
        }
        i = j;
    }
    // A run without a family is named after its first parameter.
    for s in runs.iter_mut().filter(|s| s.name.is_empty()) {
        let first: String = names[s.start].chars().take(14).collect();
        s.name = if s.len() > 1 { format!("{first}…") } else { first };
    }
    runs
}

/// The sections a single-layer device shows (`devices::DeviceTable`): the first (Volume and
/// Program), its one layer's and that layer's effects ("Piano B", "PB"), and for an organ the
/// organ's shared settings (rotary, key click, tone wheels, swell). Ours: the layer is the first of
/// its kind whose "<layer> On" is on, as the plugin keeps it; the others are hidden.
pub fn device_sections(kind: &str, sections: Vec<Section>, params: &[(String, f32)]) -> Vec<Section> {
    let layers: &[&str] = match kind {
        "organ" => &["Organ A", "Organ B"],
        "piano" => &["Piano A", "Piano B"],
        "synth" => &["Synth A", "Synth B", "Synth C"],
        _ => return sections,
    };
    let on = |l: &str| params.iter().any(|(n, v)| *n == format!("{l} On") && *v > 0.5);
    let keep = layers.iter().copied().find(|l| on(l)).unwrap_or(layers[0]);
    let abbrev: String = keep.split_whitespace().filter_map(|w| w.chars().next()).collect();
    let organ_shared = ["Rotary", "Key Click", "Tone", "Swell"];
    sections
        .into_iter()
        .enumerate()
        .filter(|(i, s)| *i == 0 || s.name == keep || s.name == abbrev || (kind == "organ" && organ_shared.iter().any(|p| s.name.starts_with(p))))
        .map(|(_, s)| s)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn families_by_part_letter_or_first_word() {
        assert_eq!(family("Organ A Volume"), "Organ A");
        assert_eq!(family("OA Delay Mix"), "OA");
        assert_eq!(family("OA EQ Bass"), "OA");
        assert_eq!(family("Sample Slot 12"), "Sample");
        assert_eq!(family("Synth C Filter Env Amt"), "Synth C");
        assert_eq!(family("Rotary Speed"), "Rotary");
        assert_eq!(family("Volume"), "");
    }

    #[test]
    fn stage_keyboard_names_make_sections() {
        let n = v(&[
            "Volume", "Program", "Organ A On", "Organ A Volume", "Organ A 8'", "Rotary Speed", "Rotary Drive", "Rotary Stop",
            "Key Click", "Swell", "OA Delay On", "OA Delay Mix", "OA Reverb On",
        ]);
        let s = sections(&n);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Volume…", "Organ A", "Rotary", "Key Click…", "OA"]);
        assert_eq!((s[3].start, s[3].end), (8, 10));
        assert_eq!(s.iter().map(|s| s.len()).sum::<usize>(), n.len());
    }

    #[test]
    fn flat_names_are_one_main_section() {
        let s = sections(&v(&["Cutoff", "Resonance", "Attack", "Decay", "Sustain"]));
        assert_eq!(s, vec![Section { name: "Cutoff…".into(), start: 0, end: 5 }]);
        assert_eq!(s[0].pages(), 2);
    }

    #[test]
    fn a_device_shows_only_its_own_layer() {
        let n = v(&[
            "Volume", "Program", "Organ A On", "Organ A Volume", "Organ A 8'", "Rotary Speed", "Rotary Drive", "Rotary Stop",
            "Piano A On", "Piano A Volume", "Piano A Timbre", "Piano B On", "Piano B Volume", "Piano B Timbre",
            "PB Delay On", "PB Delay Mix", "PB Reverb On", "PA Delay On", "PA Delay Mix", "PA Reverb On",
        ]);
        let vals: Vec<(String, f32)> = n.iter().map(|x| (x.clone(), if x == "Piano B On" { 1.0 } else { 0.0 })).collect();
        let names = |k: &str| device_sections(k, sections(&n), &vals).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names("piano"), ["Volume…", "Piano B", "PB"]);
        assert_eq!(names("organ"), ["Volume…", "Organ A", "Rotary"], "no organ on: layer A");
        assert_eq!(names("drums").len(), sections(&n).len(), "not a device: all");
    }
}
