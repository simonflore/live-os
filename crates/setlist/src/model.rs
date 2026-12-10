// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Set: a setlist as the device keeps it, whatever source it came from (a file, an extension).

use serde::{Deserialize, Serialize};

/// Version of the cached file. Bump it when a field changes meaning; adding an optional field does not need it.
pub const FORMAT: u32 = 1;

/// One gig's setlist, read-only, as the setlist source gave it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Set {
    pub format: u32,
    /// The source's id for the setlist .
    pub setlist_id: String,
    pub name: String,
    /// "YYYY-MM-DD", the gig's date.
    pub date: Option<String>,
    /// When this copy was fetched, UTC ("YYYY-MM-DDTHH:MM:SSZ"). None until a sync stamps it.
    #[serde(default)]
    pub synced_at: Option<String>,
    /// Continuous-set mode: boundaries between songs and groups do not stop the clock.
    #[serde(default)]
    pub medley_mode: bool,
    /// The MIDI device whose program changes became the steps' `program`, if any.
    pub device: String,
    /// The running order: songs, and the note rows between them (breaks, cue cards, plain lines).
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    Song(Song),
    Note(Note),
}

/// A note row in the running order. Visual only on stage, but breaks and cue cards stop a medley.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// The source's id for the row.
    pub note_id: String,
    pub text: String,
    #[serde(rename = "note_kind")]
    pub kind: NoteKind,
    pub break_seconds: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// A plain inline note.
    Line,
    /// A cue card (a stop).
    Cue,
    /// A break (a stop).
    Break,
}

impl NoteKind {
    /// The source's row kind ("break", "cue"), plus the rule that a plain line starting with the word
    /// break, pauze or pause is a break too.
    pub fn classify(entry_kind: &str, text: &str) -> NoteKind {
        match entry_kind {
            "break" => return NoteKind::Break,
            "cue" => return NoteKind::Cue,
            _ => {}
        }
        let t = text.trim_start();
        for w in ["break", "pauze", "pause"] {
            if t.len() >= w.len() && t.is_char_boundary(w.len()) && t[..w.len()].eq_ignore_ascii_case(w) {
                let next = t[w.len()..].chars().next();
                if !next.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    return NoteKind::Break;
                }
            }
        }
        NoteKind::Line
    }

    pub fn is_stop(self) -> bool {
        matches!(self, NoteKind::Cue | NoteKind::Break)
    }
}

/// A song in the set. Title, key and tempo come from the source; our sounds hang off its steps' ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Song {
    /// The source's id for this row: tells two placements of one song apart.
    pub entry_id: String,
    /// The source's id for the song: the key our sounds are saved under.
    pub song_id: String,
    pub title: String,
    /// The key as played (the chord chart's key with the member's transpose, else the song's key).
    pub key: Option<String>,
    /// BPM, up to two decimals.
    pub tempo: Option<f64>,
    pub meter: Option<Meter>,
    /// None = not set; see `count_in()`.
    pub count_in_bars: Option<u8>,
    pub end_rule: EndRule,
    /// The song's step definitions, each once, in sequence order of first use.
    pub steps: Vec<Step>,
    /// The step sequence as step ids; a step can repeat (Verse, Chorus, Verse).
    pub step_sequence: Vec<String>,
    /// For a song without steps: the device's program for the whole song, if any.
    pub program: Option<Program>,
    /// Chords-only chart, lines split by \n.
    pub chords: Option<String>,
    /// Section marker of the row ("SET 1", "90s Medley", "Encore").
    pub section_marker: Option<String>,
    /// The placed library group this row belongs to (a medley or a bundle).
    pub group: Option<GroupRef>,
    /// Per-placement medley override: None = inherit, true = continuous, false = stop.
    pub medley_override: Option<bool>,
}

impl Song {
    /// Count-in bars, one bar when unset.
    pub fn count_in(&self) -> u8 {
        self.count_in_bars.unwrap_or(1)
    }

    /// The meter, 4/4 when unset.
    pub fn meter_or_default(&self) -> Meter {
        self.meter.unwrap_or(Meter { beats: 4, unit: 4 })
    }

    /// The step definition with this id.
    pub fn step(&self, step_id: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.step_id == step_id)
    }

    /// The step at a position in the step sequence (what a band follower calls `stepIndex`).
    pub fn step_at(&self, index: usize) -> Option<&Step> {
        self.step_sequence.get(index).and_then(|id| self.step(id))
    }

    /// Positions to move through; a song without steps plays as one.
    pub fn sequence_len(&self) -> usize {
        self.step_sequence.len().max(1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meter {
    pub beats: u8,
    pub unit: u8,
}

impl Meter {
    /// "6/8" -> 6 beats of eighths. The unit must be a power of two up to 32.
    pub fn parse(s: &str) -> Option<Meter> {
        let (b, u) = s.split_once('/')?;
        let beats: u8 = b.trim().parse().ok()?;
        let unit: u8 = u.trim().parse().ok()?;
        (beats > 0 && matches!(unit, 1 | 2 | 4 | 8 | 16 | 32)).then_some(Meter { beats, unit })
    }
}

/// What the transport does at the end of a song outside a medley .
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndRule {
    #[default]
    Stop,
    ContinueClick,
    Advance,
}

impl EndRule {
    /// Unknown or missing values are `stop`.
    pub fn parse(s: Option<&str>) -> EndRule {
        match s {
            Some("continue_click") => EndRule::ContinueClick,
            Some("advance") => EndRule::Advance,
            _ => EndRule::Stop,
        }
    }
}

/// One step of a song (Verse, Chorus): the key for our keyboard setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub step_id: String,
    pub name: Option<String>,
    /// The device's program change for this step; None = send nothing, the device keeps its patch.
    pub program: Option<Program>,
}

/// A program change for an outside MIDI device, if the source has one per step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// The device's own label for the program, e.g. "A:23".
    pub label: String,
    /// The resolved MIDI bytes, when the source knows them.
    pub wire: Option<Wire>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    /// 1..16; None = the device's channel.
    pub channel: Option<u8>,
    /// None = no bank select.
    pub msb: Option<u8>,
    pub lsb: Option<u8>,
    pub pc: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupRef {
    pub id: String,
    /// Shared by the rows of one placed copy of the group.
    pub instance_id: Option<String>,
    pub name: Option<String>,
    pub kind: Option<GroupKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    /// Runs continuously inside the group.
    Medley,
    /// Songs kept together, stopping between them.
    Bundle,
}

impl Set {
    /// A set with no songs: what lived plays when no setlist can be read, so a missing or
    /// damaged file shows on the screen instead of keeping the app from starting.
    pub fn empty(name: &str) -> Set {
        Set { format: 1, setlist_id: String::new(), name: name.into(), date: None, synced_at: None, medley_mode: false, device: String::new(), entries: Vec::new() }
    }

    pub fn songs(&self) -> impl Iterator<Item = &Song> {
        self.entries.iter().filter_map(|e| match e {
            Entry::Song(s) => Some(s),
            Entry::Note(_) => None,
        })
    }

    /// The song at this index among the songs (notes not counted).
    pub fn song(&self, index: usize) -> Option<&Song> {
        self.songs().nth(index)
    }

    /// Entry index of each song.
    fn song_entry_indices(&self) -> Vec<usize> {
        self.entries.iter().enumerate().filter(|(_, e)| matches!(e, Entry::Song(_))).map(|(i, _)| i).collect()
    }

    /// Whether song `index` runs straight into the next song: no gap, the transport keeps running.
    /// The medley rule: a cue card or break between them stops;
    /// inside one placed group its override, else its kind, decides; going in or out of a group, the setlist
    /// default; inside a run of one section marker its override, else the setlist default.
    pub fn continues_into_next(&self, index: usize) -> bool {
        let idx = self.song_entry_indices();
        let (Some(&a), Some(&b)) = (idx.get(index), idx.get(index + 1)) else { return false };
        let stop_between = self.entries[a + 1..b].iter().any(|e| matches!(e, Entry::Note(n) if n.kind.is_stop()));
        if stop_between {
            return false;
        }
        let (Entry::Song(cur), Entry::Song(next)) = (&self.entries[a], &self.entries[b]) else { return false };
        match (&cur.group, &next.group) {
            (Some(g1), Some(g2))
                if g1.instance_id.is_some() && g1.instance_id == g2.instance_id && cur.section_marker == next.section_marker =>
            {
                cur.medley_override.unwrap_or(g1.kind != Some(GroupKind::Bundle))
            }
            (Some(_), _) | (_, Some(_)) => self.medley_mode,
            (None, None) => {
                if cur.section_marker.is_some() && cur.section_marker == next.section_marker {
                    if let Some(o) = cur.medley_override {
                        return o;
                    }
                }
                self.medley_mode
            }
        }
    }

    /// The song is part of a continuous run on either side.
    pub fn in_medley(&self, index: usize) -> bool {
        (index > 0 && self.continues_into_next(index - 1)) || self.continues_into_next(index)
    }

    /// A label for the medley around song `index`: the group's name, else the
    /// section markers of the run. None when the song is not in a medley.
    pub fn medley_name(&self, index: usize) -> Option<String> {
        if !self.in_medley(index) {
            return None;
        }
        let mut first = index;
        while first > 0 && self.continues_into_next(first - 1) {
            first -= 1;
        }
        let mut last = index;
        while self.continues_into_next(last) {
            last += 1;
        }
        let run: Vec<&Song> = (first..=last).filter_map(|i| self.song(i)).collect();
        if let Some(name) = run.iter().find_map(|s| s.group.as_ref().and_then(|g| g.name.clone())) {
            return Some(name);
        }
        let mut marks: Vec<&str> = Vec::new();
        for m in run.iter().filter_map(|s| s.section_marker.as_deref()).filter(|m| !m.is_empty()) {
            if !marks.contains(&m) {
                marks.push(m);
            }
        }
        (!marks.is_empty()).then(|| marks.join(" + "))
    }
}
