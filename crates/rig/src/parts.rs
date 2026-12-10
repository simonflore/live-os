// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A song's sequencer parts: MIDI lines (bass, riff, pad swell, drum loop) that play the song's
//! sounds in time with the song transport. Design: docs/sequencer.md.
//!
//! Ours (2026-12-10): a part plays into one of the step's layers, found by name, so it follows
//! the song's sounds. Each part has clips; each step says per part: start a clip, keep playing,
//! or stop. Changes land on the part's launch boundary (the next bar by default). Times are
//! ticks of `PPQN` per quarter note. A song without parts saves none of this.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Parts a song can have (pads 1-8).
pub const MAX_PARTS: usize = 8;
/// Ticks per quarter note in clips (the transport's too).
pub const PPQN: u32 = 960;
/// Notes a clip keeps at most (a long imported drum part fits; the render thread's buffers stay
/// bounded).
pub const MAX_NOTES: usize = 8192;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Parts {
    #[serde(default)]
    pub list: Vec<Part>,
    /// Per step id: what each part does when the step starts, by part index. A step without an
    /// entry keeps every part as it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cues: BTreeMap<String, Vec<Cue>>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    /// The name of the step layer it plays into ("" or no such layer in a step: silent there).
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    #[serde(default, skip_serializing_if = "Launch::is_bar")]
    pub launch: Launch,
}

/// When a part's change (a step's cue, a mute) lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Launch {
    Now,
    Beat,
    #[default]
    Bar,
    TwoBars,
}

impl Launch {
    fn is_bar(&self) -> bool {
        *self == Launch::Bar
    }

    /// The boundary in quarter notes, for a bar of `bar_beats` (0: at once).
    pub fn every(self, bar_beats: f64) -> f64 {
        match self {
            Launch::Now => 0.0,
            Launch::Beat => 1.0,
            Launch::Bar => bar_beats,
            Launch::TwoBars => 2.0 * bar_beats,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Launch {
        match c {
            0 => Launch::Now,
            1 => Launch::Beat,
            3 => Launch::TwoBars,
            _ => Launch::Bar,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    /// Length in ticks; it loops after that.
    pub len: u32,
    /// Sorted by start.
    #[serde(default)]
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Start, ticks from the clip's start.
    pub t: u32,
    pub len: u32,
    pub key: u8,
    pub vel: u8,
}

/// What a part does when a step starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cue {
    #[default]
    Keep,
    Stop,
    Start(u16),
}

impl Cue {
    /// As the render thread takes it: -1 keep, -2 stop, a clip index to start.
    pub fn code(self) -> i16 {
        match self {
            Cue::Keep => -1,
            Cue::Stop => -2,
            Cue::Start(c) => c.min(i16::MAX as u16) as i16,
        }
    }
}

impl Parts {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Part `p`'s cue for a step.
    pub fn cue(&self, step: &str, p: usize) -> Cue {
        self.cues.get(step).and_then(|c| c.get(p)).copied().unwrap_or_default()
    }

    /// The clip each part plays once `sequence[..=at]` has been walked from the song's start:
    /// what PLAY START begins with when the song is at that step.
    pub fn playing_at(&self, sequence: &[String], at: usize) -> Vec<Option<u16>> {
        let mut now = vec![None; self.list.len()];
        for step in sequence.iter().take(at + 1) {
            for (p, slot) in now.iter_mut().enumerate() {
                match self.cue(step, p) {
                    Cue::Keep => {}
                    Cue::Stop => *slot = None,
                    Cue::Start(c) => *slot = Some(c),
                }
            }
        }
        now
    }
}

/// Lower case, letters and digits only, trailing digits gone: "Verse 1" and "verse" meet.
pub fn norm(s: &str) -> String {
    let t: String = s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    t.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
}

/// What an import made, for the screen's message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Imported {
    pub parts: Parts,
    /// Steps that got their own section from a marker, by name.
    pub matched: Vec<String>,
    /// Markers that matched no step.
    pub unmatched: Vec<String>,
}

/// Parts from a MIDI file. `steps`: the song's steps in order of first use, (id, name).
/// `layers`: the layer names a part may play into; a track whose name meets one plays into it,
/// the others into the first.
///
/// Each track with notes becomes a part (the first `MAX_PARTS`). When the file's markers name
/// the song's steps, each step gets its section as a clip per part (whole bars), and a part
/// silent in a section stops there. Otherwise each part gets the whole file as one clip that
/// starts with the first step and keeps playing.
pub fn from_smf(smf: &crate::smf::Smf, steps: &[(String, String)], layers: &[String]) -> Imported {
    let scale = |t: u32| (t as u64 * PPQN as u64 / smf.ppq.max(1) as u64) as u32;
    let (beats, unit) = smf.meter.unwrap_or((4, 4));
    let bar = (PPQN as u64 * 4 * beats.max(1) as u64 / unit.max(1) as u64) as u32;
    let whole_bars = |t: u32| t.div_ceil(bar).max(1) * bar;
    let end = scale(smf.end);

    // Sections: (step id, start, end) in file ticks scaled, from markers that name a step.
    let mut sections: Vec<(String, u32, u32)> = Vec::new();
    let mut used = vec![false; smf.markers.len()];
    let mut matched = Vec::new();
    for (id, name) in steps {
        let want = norm(name);
        if want.is_empty() {
            continue;
        }
        let Some(m) = (0..smf.markers.len()).find(|&i| !used[i] && norm(&smf.markers[i].1) == want) else { continue };
        used[m] = true;
        let start = scale(smf.markers[m].0);
        let stop = smf.markers.get(m + 1).map(|(t, _)| scale(*t)).unwrap_or(end).max(start + 1);
        sections.push((id.clone(), start, stop));
        matched.push(name.clone());
    }
    let unmatched = smf.markers.iter().zip(&used).filter(|(_, u)| !**u).map(|((_, n), _)| n.clone()).collect();

    let mut parts = Parts::default();
    for (track, name, _) in smf.tracks().into_iter().take(MAX_PARTS) {
        let notes: Vec<Note> = smf
            .notes
            .iter()
            .filter(|n| n.track == track)
            .map(|n| Note { t: scale(n.start), len: scale(n.len).max(1), key: n.key, vel: n.vel.max(1) })
            .collect();
        let name = if name.is_empty() { format!("Part {}", parts.list.len() + 1) } else { name };
        let target = layers
            .iter()
            .find(|l| {
                let (a, b) = (norm(l), norm(&name));
                !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
            })
            .or(layers.first())
            .cloned()
            .unwrap_or_default();
        let p = parts.list.len();
        let mut part = Part { name, target, ..Part::default() };
        if sections.is_empty() {
            let mut notes = notes;
            notes.truncate(MAX_NOTES);
            part.clips.push(Clip { name: "Whole song".into(), len: whole_bars(end), notes });
            if let Some((first, _)) = steps.first() {
                set_cue(&mut parts.cues, first, p, Cue::Start(0));
            }
        } else {
            for (id, start, stop) in &sections {
                let len = whole_bars(stop - start);
                let mut inside: Vec<Note> = notes
                    .iter()
                    .filter(|n| n.t >= *start && n.t < *stop)
                    .map(|n| Note { t: n.t - start, len: n.len.min(len - (n.t - start)).max(1), ..*n })
                    .collect();
                inside.truncate(MAX_NOTES);
                let step_name = steps.iter().find(|(i, _)| i == id).map(|(_, n)| n.clone()).unwrap_or_default();
                let cue = if inside.is_empty() {
                    Cue::Stop
                } else {
                    part.clips.push(Clip { name: step_name, len, notes: inside });
                    Cue::Start((part.clips.len() - 1) as u16)
                };
                set_cue(&mut parts.cues, id, p, cue);
            }
        }
        parts.list.push(part);
    }
    // Every cue list as long as the parts.
    let n = parts.list.len();
    for c in parts.cues.values_mut() {
        c.resize(n, Cue::Keep);
    }
    Imported { parts, matched, unmatched }
}

fn set_cue(cues: &mut BTreeMap<String, Vec<Cue>>, step: &str, p: usize, cue: Cue) {
    let v = cues.entry(step.to_string()).or_default();
    if v.len() <= p {
        v.resize(p + 1, Cue::Keep);
    }
    v[p] = cue;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smf::{self, Note as N};

    fn steps() -> Vec<(String, String)> {
        vec![("s1".into(), "Intro".into()), ("s2".into(), "Verse".into()), ("s3".into(), "Chorus".into())]
    }

    #[test]
    fn markers_cut_each_track_into_a_clip_per_step() {
        // 480 ppq, 4/4: a bar is 1920. Intro bars 1-2, Verse 3-4, Chorus 5.
        let notes = [
            N { track: 0, channel: 0, key: 40, vel: 100, start: 0, len: 480 },
            N { track: 0, channel: 0, key: 43, vel: 90, start: 3840, len: 480 },
            N { track: 0, channel: 0, key: 45, vel: 90, start: 7680, len: 4000 },
        ];
        let smf = smf::parse(&smf::write_with_markers(480, 120.0, &notes, &[(0, "Intro"), (3840, "Verse 1"), (7680, "Chorus"), (9600, "Outro")])).unwrap();
        let got = from_smf(&smf, &steps(), &["Bass".into()]);
        assert_eq!(got.matched, vec!["Intro", "Verse", "Chorus"]);
        assert_eq!(got.unmatched, vec!["Outro"]);
        let p = &got.parts.list[0];
        assert_eq!(p.clips.len(), 3);
        assert_eq!(p.clips[1].len, 2 * 4 * PPQN, "the verse is two bars");
        assert_eq!(p.clips[1].notes[0], Note { t: 0, len: PPQN, key: 43, vel: 90 });
        assert_eq!(p.clips[2].notes[0].len, 4 * PPQN, "a note past the section is cut at its end");
        assert_eq!(got.parts.cue("s2", 0), Cue::Start(1));
        assert_eq!(p.target, "Bass");
    }

    #[test]
    fn a_part_silent_in_a_section_stops_there() {
        let notes = [N { track: 0, channel: 0, key: 40, vel: 100, start: 0, len: 480 }, N { track: 1, channel: 1, key: 60, vel: 100, start: 1920, len: 480 }];
        let smf = smf::parse(&smf::write_with_markers(480, 120.0, &notes, &[(0, "Intro"), (1920, "Verse")])).unwrap();
        // write() puts every note in one track; give them two tracks by hand.
        let mut smf = smf;
        smf.notes[1].track = 1;
        smf.names = vec!["Bass".into(), "Keys".into()];
        let got = from_smf(&smf, &steps(), &["Synth Bass".into(), "Keys".into()]);
        assert_eq!(got.parts.list.len(), 2);
        assert_eq!(got.parts.cue("s1", 1), Cue::Stop);
        assert_eq!(got.parts.cue("s2", 1), Cue::Start(0));
        assert_eq!(got.parts.cue("s2", 0), Cue::Stop);
        assert_eq!(got.parts.list[0].target, "Synth Bass");
        assert_eq!(got.parts.list[1].target, "Keys");
    }

    #[test]
    fn without_markers_the_whole_file_starts_with_the_first_step() {
        let notes = [N { track: 0, channel: 0, key: 40, vel: 100, start: 100, len: 480 }];
        let smf = smf::parse(&smf::write(480, 120.0, &notes)).unwrap();
        let got = from_smf(&smf, &steps(), &[]);
        let p = &got.parts.list[0];
        assert_eq!(p.clips.len(), 1);
        assert_eq!(p.clips[0].len, 4 * PPQN, "rounded up to a bar");
        assert_eq!(p.clips[0].notes[0].t, 200, "ticks scaled to 960 per beat");
        assert_eq!(got.parts.cue("s1", 0), Cue::Start(0));
        assert_eq!(got.parts.cue("s2", 0), Cue::Keep);
        assert_eq!(p.name, "Part 1");
    }

    #[test]
    fn what_plays_at_a_step_walks_the_cues_from_the_start() {
        let mut parts = Parts { list: vec![Part::default(), Part::default()], ..Default::default() };
        parts.cues.insert("a".into(), vec![Cue::Start(0), Cue::Keep]);
        parts.cues.insert("b".into(), vec![Cue::Keep, Cue::Start(2)]);
        parts.cues.insert("c".into(), vec![Cue::Stop, Cue::Keep]);
        let seq: Vec<String> = ["a", "b", "c", "b"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parts.playing_at(&seq, 0), vec![Some(0), None]);
        assert_eq!(parts.playing_at(&seq, 1), vec![Some(0), Some(2)]);
        assert_eq!(parts.playing_at(&seq, 2), vec![None, Some(2)]);
    }

    #[test]
    fn a_song_without_parts_saves_nothing_of_them() {
        let p = Parts::default();
        assert!(p.is_empty());
        let json = serde_json::to_string(&Part { name: "Bass".into(), ..Default::default() }).unwrap();
        assert!(!json.contains("launch") && !json.contains("mute"), "{json}");
    }
}
