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

pub use crate::parts::Launch;

/// How a loop pad keeps time with the song (MPC OS's BPM Sync and Warp, per pad).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sync {
    /// Its own speed and length; it still starts on its boundary.
    Off,
    /// Played faster or slower to fit its bars at the song's tempo: the pitch moves with it.
    Repitch,
    /// Stretched live to the song's tempo: the pitch stays.
    Warp,
}

impl Sync {
    pub const ALL: [Sync; 3] = [Sync::Off, Sync::Repitch, Sync::Warp];

    pub fn label(self) -> &'static str {
        match self {
            Sync::Off => "Off",
            Sync::Repitch => "Repitch",
            Sync::Warp => "Warp",
        }
    }
}

/// What a pad does after it plays (MPC OS's follow actions, on the pad).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Then {
    /// Nothing follows.
    #[default]
    Stop,
    /// The next pad plays; after the last pad of its bank, nothing.
    Next,
    /// The next pad plays; after the last pad of its bank, the first pad of the bank.
    NextOrFirst,
    /// `PadAssign::goto` plays.
    GoTo,
    /// The song moves to its next step, as the footswitch does.
    NextStep,
}

impl Then {
    pub const ALL: [Then; 5] = [Then::Stop, Then::Next, Then::NextOrFirst, Then::GoTo, Then::NextStep];

    pub fn label(self) -> &'static str {
        match self {
            Then::Stop => "Stop",
            Then::Next => "To Next",
            Then::NextOrFirst => "Next or First",
            Then::GoTo => "Go To Pad",
            Then::NextStep => "Next Step",
        }
    }
}

/// A loop pad's press while it plays: MPC OS's clip Launch Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    /// Starts it, the next press stops it (on its boundary).
    #[default]
    Toggle,
    /// Each press starts it again from the top (on its boundary).
    Trigger,
}

/// What a MIDI pad sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiKind {
    /// Bank select (when set), then program `number`.
    #[default]
    Program,
    /// Controller `number` at `value`; a toggle pad sends `value`, then `off` on its next press.
    Cc,
    /// Note `number` at the pad's velocity, off when the pad is let go.
    Note,
}

impl MidiKind {
    pub const ALL: [MidiKind; 3] = [MidiKind::Program, MidiKind::Cc, MidiKind::Note];

    pub fn label(self) -> &'static str {
        match self {
            MidiKind::Program => "Program",
            MidiKind::Cc => "CC",
            MidiKind::Note => "Note",
        }
    }
}

/// A pad that sends a MIDI message instead of playing a sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PadMidi {
    /// The device, by name, as MIDI out layers name it (`midi::DIN` for MIDI OUT).
    pub device: String,
    /// 1-16.
    pub channel: u8,
    #[serde(default)]
    pub kind: MidiKind,
    /// The program (0-127, shown 1-128), controller or note.
    #[serde(default)]
    pub number: u8,
    /// The controller's value (CC).
    #[serde(default = "full")]
    pub value: u8,
    /// A toggle CC pad's second value.
    #[serde(default)]
    pub off: u8,
    /// Bank select for a program (controllers 0 and 32).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msb: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsb: Option<u8>,
}

fn full() -> u8 {
    127
}

impl PadMidi {
    pub fn new(device: &str) -> PadMidi {
        PadMidi { device: device.into(), channel: 1, kind: MidiKind::Program, number: 0, value: 127, off: 0, msb: None, lsb: None }
    }

    /// The messages a press sends (`second`: a toggle CC pad's second press), each with its
    /// length.
    pub fn press(&self, second: bool) -> Vec<([u8; 3], u8)> {
        let ch = self.channel.clamp(1, 16) - 1;
        let n = self.number.min(127);
        match self.kind {
            MidiKind::Program => {
                let mut v = Vec::new();
                if let Some(m) = self.msb {
                    v.push(([0xB0 | ch, 0, m.min(127)], 3));
                }
                if let Some(l) = self.lsb {
                    v.push(([0xB0 | ch, 32, l.min(127)], 3));
                }
                v.push(([0xC0 | ch, n, 0], 2));
                v
            }
            MidiKind::Cc => vec![([0xB0 | ch, n, if second { self.off } else { self.value }.min(127)], 3)],
            MidiKind::Note => vec![([0x90 | ch, n, 100], 3)],
        }
    }

    /// What the pad shows: "PC 12", "CC 64 127/0", "Note C3".
    pub fn short(&self) -> String {
        match self.kind {
            MidiKind::Program => {
                let bank = match (self.msb, self.lsb) {
                    (None, None) => String::new(),
                    (m, l) => format!(" bank {}/{}", m.unwrap_or(0), l.unwrap_or(0)),
                };
                format!("PC {}{bank}", self.number as u16 + 1)
            }
            MidiKind::Cc => format!("CC {} = {}", self.number, self.value),
            MidiKind::Note => format!("Note {}{}", crate::harmony::NAMES[self.number as usize % 12], self.number as i32 / 12 - 1),
        }
    }
}

/// One pad: a slice of a sample in the library and how it plays, or a MIDI message.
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
    /// When a press lands; None: loops on the bar, the rest at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Launch>,
    /// A loop pad pressed while it plays: stop it, or start it again.
    #[serde(default, skip_serializing_if = "is_toggle")]
    pub press: Press,
    /// How a loop keeps the song's tempo; None: Warp for loops, Off for the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<Sync>,
    /// A loop's length in bars (0: worked out from the sample's tempo).
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub bars: f32,
    /// What follows when it has played.
    #[serde(default, skip_serializing_if = "is_stop")]
    pub then: Then,
    /// When that follows: after this many bars (0: when the sample ends).
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub after: u16,
    /// The pad `Then::GoTo` plays (0..64).
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub goto: u8,
    /// A MIDI pad: this message instead of a sample (`sample` is then empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi: Option<PadMidi>,
}

fn is_toggle(p: &Press) -> bool {
    *p == Press::Toggle
}
fn is_stop(t: &Then) -> bool {
    *t == Then::Stop
}
fn is_zero_u16(v: &u16) -> bool {
    *v == 0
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
        PadAssign {
            pad,
            sample: sample.into(),
            slice,
            level_db: 0.0,
            pitch: 0,
            pan: 0.0,
            mode: PadMode::OneShot,
            choke: 0,
            start: None,
            press: Press::Toggle,
            sync: None,
            bars: 0.0,
            then: Then::Stop,
            after: 0,
            goto: 0,
            midi: None,
        }
    }

    /// A MIDI pad.
    pub fn midi(pad: u8, midi: PadMidi) -> PadAssign {
        PadAssign { midi: Some(midi), ..PadAssign::new(pad, "", 0) }
    }

    /// When a press lands, with the default filled in.
    pub fn start(&self) -> Launch {
        self.start.unwrap_or(if self.mode == PadMode::Loop { Launch::Bar } else { Launch::Now })
    }

    /// How it keeps tempo, with the default filled in (only loops keep it).
    pub fn sync(&self) -> Sync {
        if self.mode != PadMode::Loop {
            return Sync::Off;
        }
        self.sync.unwrap_or(Sync::Warp)
    }

    /// The pad a follow action plays after this one (None: nothing follows, or the next step).
    pub fn follow_pad(&self) -> Option<u8> {
        let bank_end = (self.pad / 16) * 16 + 15;
        match self.then {
            Then::Stop | Then::NextStep => None,
            Then::Next => (self.pad < bank_end).then_some(self.pad + 1),
            Then::NextOrFirst => Some(if self.pad < bank_end { self.pad + 1 } else { bank_end - 15 }),
            Then::GoTo => Some(self.goto.min(PADS - 1)),
        }
    }
}

/// A loop's length in bars from its length in seconds and its tempo: the nearest of 1/4, 1/2,
/// 1, 2, 4, 8, 16 and 32 bars. 1 bar without a tempo.
pub fn loop_bars(seconds: f32, tempo: Option<f32>, bar_beats: f32) -> f32 {
    let Some(t) = tempo.filter(|t| t.is_finite() && *t > 0.0) else { return 1.0 };
    if !seconds.is_finite() || seconds <= 0.0 || bar_beats <= 0.0 {
        return 1.0;
    }
    let bars = seconds * t / 60.0 / bar_beats;
    const CHOICES: [f32; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
    CHOICES.into_iter().min_by(|a, b| (bars / a).ln().abs().total_cmp(&(bars / b).ln().abs())).unwrap_or(1.0)
}

/// Bar lengths a loop pad steps through.
pub const BAR_CHOICES: [f32; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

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
    /// Hear a sound library preview (a file in its `.previews` folder); Stop ends it.
    Hear { path: String },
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
    /// The pad board: show pad `pad` (0..64).
    PadSelect { pad: u8 },
    /// The pad board: one of pad `pad`'s settings by steps (`BoardField::key`).
    PadSet { pad: u8, field: String, delta: i32 },
    /// The pad board: pad `pad` sends MIDI (made for the whole song when it is empty).
    PadMidi { pad: u8 },
    /// The pad board: pad `pad` emptied where it is set (the step's, else the song's).
    PadClear { pad: u8 },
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

/// A pad on the pad board.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BoardPad {
    pub pad: u8,
    /// What it plays: the sample's name (with its slice), or the MIDI message ("PC 12").
    pub label: String,
    pub midi: bool,
    #[serde(default)]
    pub looping: bool,
    /// Something follows it.
    #[serde(default)]
    pub follows: bool,
    /// The step sets it (over the song's).
    #[serde(default)]
    pub step: bool,
}

/// One setting of the selected pad: a step down and a step up.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BoardField {
    /// What `SampleOp::PadSet` names.
    pub key: String,
    pub label: String,
    pub value: String,
}

/// The pad board (Samples sheet, PADS): every pad of the song as it plays now, and the selected
/// pad's settings in rows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BoardView {
    pub pads: Vec<BoardPad>,
    pub selected: u8,
    /// "", "sample" or "midi".
    pub kind: String,
    pub title: String,
    pub detail: String,
    /// "SONG" or "STEP": where the selected pad is set.
    pub place: String,
    /// The rows of settings, each up to three wide.
    pub rows: Vec<Vec<BoardField>>,
    /// Pads playing and waiting for their beat or bar (a bit per pad).
    pub playing: u64,
    pub waiting: u64,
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
    fn new_settings_fill_in_by_mode() {
        let mut p = PadAssign::new(0, "x", 0);
        assert_eq!((p.start(), p.sync()), (Launch::Now, Sync::Off));
        p.mode = PadMode::Loop;
        assert_eq!((p.start(), p.sync()), (Launch::Bar, Sync::Warp));
        p.sync = Some(Sync::Repitch);
        p.start = Some(Launch::Beat);
        assert_eq!((p.start(), p.sync()), (Launch::Beat, Sync::Repitch));
    }

    #[test]
    fn follow_pads_stay_in_their_bank() {
        let mut p = PadAssign::new(14, "x", 0);
        p.then = Then::Next;
        assert_eq!(p.follow_pad(), Some(15));
        p.pad = 15;
        assert_eq!(p.follow_pad(), None, "the last pad of bank A ends the chain");
        p.then = Then::NextOrFirst;
        assert_eq!(p.follow_pad(), Some(0));
        p.pad = 31;
        assert_eq!(p.follow_pad(), Some(16), "bank B wraps to its own first pad");
        p.then = Then::GoTo;
        p.goto = 200;
        assert_eq!(p.follow_pad(), Some(PADS - 1));
        p.then = Then::NextStep;
        assert_eq!(p.follow_pad(), None);
    }

    #[test]
    fn midi_pads_send_bank_then_program() {
        let mut m = PadMidi::new("DIN");
        m.channel = 2;
        m.number = 11;
        m.msb = Some(1);
        assert_eq!(m.press(false), vec![([0xB1, 0, 1], 3), ([0xC1, 11, 0], 2)]);
        assert_eq!(m.short(), "PC 12 bank 1/0");
        m.kind = MidiKind::Cc;
        m.number = 64;
        m.value = 127;
        m.off = 0;
        assert_eq!(m.press(false), vec![([0xB1, 64, 127], 3)]);
        assert_eq!(m.press(true), vec![([0xB1, 64, 0], 3)]);
        m.kind = MidiKind::Note;
        m.number = 60;
        assert_eq!(m.short(), "Note C4");
    }

    #[test]
    fn old_pads_load_and_midi_pads_round_trip() {
        let old: PadAssign = serde_json::from_str(r#"{"pad":1,"sample":"a","slice":0,"mode":"loop"}"#).unwrap();
        assert_eq!((old.start(), old.sync(), old.then, old.midi.is_none()), (Launch::Bar, Sync::Warp, Then::Stop, true));
        let m = PadAssign::midi(4, PadMidi::new("DIN"));
        let j = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<PadAssign>(&j).unwrap(), m);
    }

    #[test]
    fn loop_bars_round_to_a_musical_length() {
        // 2 s at 120 BPM in 4/4 = 1 bar; 7.9 s = 4 bars; no tempo = 1 bar.
        assert_eq!(loop_bars(2.0, Some(120.0), 4.0), 1.0);
        assert_eq!(loop_bars(7.9, Some(120.0), 4.0), 4.0);
        assert_eq!(loop_bars(3.0, None, 4.0), 1.0);
        assert_eq!(loop_bars(0.5, Some(120.0), 4.0), 0.25);
    }

    #[test]
    fn plain_pad_is_short() {
        let j = serde_json::to_string(&PadAssign::new(3, "amen", 2)).unwrap();
        assert_eq!(j, r#"{"pad":3,"sample":"amen","slice":2,"mode":"one_shot"}"#);
    }
}
