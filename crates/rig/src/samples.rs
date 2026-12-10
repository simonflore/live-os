// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Samples on pads (`docs/samples.md`): what a song or step puts on its pads, the commands the
//! Samples, Chop and Clean screens send, and what they show. The sample library itself and the
//! analysis live in the `samples` crate; the engine's player in `engine::sampler`.

use serde::{Deserialize, Serialize};

/// Pads a song can fill: banks A to D of 16.
pub const PADS: u8 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadMode {
    #[default]
    OneShot,
    Hold,
    Toggle,
    Loop,
}

/// One pad: a slice of a sample in the library and how it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PadAssign {
    /// 0..64: bank A is 0..16, PAD 1 first.
    pub pad: u8,
    /// The sample's id (its folder in the library).
    pub sample: String,
    /// Index into the sample's slices (0 for a sample without slices).
    #[serde(default)]
    pub slice: usize,
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub level_db: f32,
    /// Semitones.
    #[serde(default, skip_serializing_if = "is_zero_i")]
    pub pitch: i8,
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub pan: f32,
    #[serde(default)]
    pub mode: PadMode,
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub choke: u8,
}

fn is_zero_f(v: &f32) -> bool {
    *v == 0.0
}
fn is_zero_i(v: &i8) -> bool {
    *v == 0
}
fn is_zero_u(v: &u8) -> bool {
    *v == 0
}

impl PadAssign {
    pub fn new(pad: u8, sample: &str, slice: usize) -> PadAssign {
        PadAssign { pad, sample: sample.into(), slice, level_db: 0.0, pitch: 0, pan: 0.0, mode: PadMode::OneShot, choke: 0 }
    }
}

/// The pads that play: the song's, with each pad the step sets replaced by the step's.
pub fn effective(song: &[PadAssign], step: &[PadAssign]) -> Vec<PadAssign> {
    let mut v: Vec<PadAssign> = song.iter().filter(|p| !step.iter().any(|s| s.pad == p.pad)).cloned().collect();
    v.extend(step.iter().cloned());
    v.sort_by_key(|p| p.pad);
    v
}

/// Put `assign` in `pads`, replacing what that pad held.
pub fn put(pads: &mut Vec<PadAssign>, assign: PadAssign) {
    pads.retain(|p| p.pad != assign.pad);
    pads.push(assign);
    pads.sort_by_key(|p| p.pad);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChopMode {
    #[default]
    Tap,
    Transient,
    Grid,
    Even,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dest {
    /// Slice 1 on the chosen pad, onward.
    Pads,
    /// The whole sample (trimmed, cleaned) on the chosen pad.
    One,
    /// The whole sample on the chosen pad, looping.
    Loop,
}

/// What the Samples, Chop and Clean screens ask for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SampleOp {
    /// Show this source: "usb", "sd", "web" (the drop inbox), "library".
    Source { source: String },
    /// Open the entry (a folder: go in; a file: hear it).
    Open { index: usize },
    /// Up one folder.
    Up,
    Tick { index: usize },
    TickAll,
    /// Copy the ticked files (or the selected one) into the library and open the first in Chop.
    Import,
    /// Open a library sample in Chop.
    Edit { id: String },
    /// Hear a slice (None: the whole sample from the start); a second press stops it.
    Play { slice: Option<usize> },
    Stop,
    Mode { mode: ChopMode },
    /// The mode's setting by steps: sensitivity (Transient), beats per slice (Grid), parts (Even).
    Setting { delta: i32 },
    /// A marker at the preview's position (or this frame), as a pad hit in Tap mode does.
    Tap { frame: Option<u64> },
    Select { slice: usize },
    Remove,
    /// Move the selected slice's start (`end` false) or end by frames.
    Nudge { end: bool, frames: i64 },
    /// The selected slice's start to the nearest zero crossing.
    Snap,
    Zoom { delta: i32 },
    Undo,
    Redo,
    /// Clean tools act on the whole sample (true) or the selected slice.
    Whole { whole: bool },
    /// "trim", "silence", "normalize", "reverse", "mono", "reset"; or with `delta`: "gain"
    /// (0.5 dB steps), "fade_in" and "fade_out" (10 ms steps).
    Tool { tool: String, #[serde(default)] delta: i32 },
    /// Put the sample on pads from `pad` (0..64), for the whole song or the current step.
    Send { dest: Dest, pad: u8, song: bool },
    /// Move a library sample to the trash.
    Delete { id: String },
    /// Leave the editor (stops the preview).
    Close,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SourceView {
    pub source: String,
    pub label: String,
    pub detail: String,
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EntryView {
    pub name: String,
    pub folder: bool,
    pub ticked: bool,
    /// For library samples: the id; "" for files on a drive.
    #[serde(default)]
    pub id: String,
    /// "7.1 s", or "" when unknown (a file not yet looked at).
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CleanView {
    pub gain_db: f32,
    pub normalize: bool,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    pub reverse: bool,
    pub mono: bool,
    /// The whole sample is trimmed.
    pub trimmed: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EditView {
    pub id: String,
    pub name: String,
    pub frames: u64,
    pub seconds: f32,
    pub channels: u16,
    pub tempo: Option<f32>,
    /// The used range (the whole sample's trim), frames.
    pub range: (u64, u64),
    /// Slices as frame ranges.
    pub slices: Vec<(u64, u64)>,
    pub selected: usize,
    pub mode: ChopMode,
    /// The mode's setting as shown ("62 %", "1 beat", "8 parts", "" for Tap).
    pub setting: String,
    /// The view's window into the sample (zoom), frames.
    pub window: (u64, u64),
    /// Clean tools on the whole sample.
    pub whole: bool,
    pub clean: CleanView,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Everything the sample screens show. Sent whole when it changes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SamplesView {
    pub sources: Vec<SourceView>,
    pub source: String,
    /// Where in the source ("KINGSTON / Breaks").
    pub path: String,
    pub entries: Vec<EntryView>,
    pub selected: usize,
    pub edit: Option<EditView>,
    /// The web drop address ("http://mpc.local:8790/drop").
    pub drop_url: String,
    pub message: String,
}

/// The waveform, sent apart from the view only when the sample or the window changes: pairs of
/// (low, high) in -1..1 across the window.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Wave {
    pub id: String,
    pub window: (u64, u64),
    pub columns: Vec<(f32, f32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_overrides_single_pads_of_the_song() {
        let song = vec![PadAssign::new(0, "kick", 0), PadAssign::new(1, "snare", 0)];
        let step = vec![PadAssign::new(1, "clap", 0), PadAssign::new(5, "hey", 0)];
        let e = effective(&song, &step);
        assert_eq!(e.iter().map(|p| (p.pad, p.sample.as_str())).collect::<Vec<_>>(), vec![(0, "kick"), (1, "clap"), (5, "hey")]);
    }

    #[test]
    fn ops_travel_as_tagged_json() {
        let c = SampleOp::Tool { tool: "gain".into(), delta: 2 };
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(j, r#"{"op":"tool","tool":"gain","delta":2}"#);
        let back: SampleOp = serde_json::from_str(r#"{"op":"tool","tool":"reverse"}"#).unwrap();
        assert_eq!(back, SampleOp::Tool { tool: "reverse".into(), delta: 0 });
    }

    #[test]
    fn plain_pad_is_short() {
        let j = serde_json::to_string(&PadAssign::new(3, "amen", 2)).unwrap();
        assert_eq!(j, r#"{"pad":3,"sample":"amen","slice":2,"mode":"one_shot"}"#);
    }
}
