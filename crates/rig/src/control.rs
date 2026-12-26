// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine's control socket (`/run/mpc-live-os/control.sock`): questions and answers for a
//! program that helps shape sounds (the `live-mcp` server, `livectl --ask`). Each line is one
//! `Request` as JSON; each answer is one `Reply` line with the same id. Ours (2026-12-08):
//! Claude reads and edits songs, steps, sounds, plugin parameters and FX through the same code as
//! the screen, so an edit is heard at once and saved as a screen edit is.
//!
//! Unlike the screen's socket (`proto`), everything here is absolute: a sound by its place in the
//! step, a parameter by its index or name, a value 0..=1. Edits apply to the step playing now
//! (`Goto` moves there first), so nothing changes out of earshot.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use vst2::PluginState;

pub const CONTROL_SOCK: &str = "/run/mpc-live-os/control.sock";

/// What an edit is aimed at: a sound of the current step (its plugin), its own effect chain, or
/// one of the show's FX racks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Sound { layer: usize },
    Insert { layer: usize },
    Rack { rack: usize },
}

/// A parameter by its index, or by its name (exact, case ignored; else the one name containing it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamRef {
    Index(i32),
    Name(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamValue {
    pub param: ParamRef,
    /// 0..=1, as the plugin takes it.
    pub value: f32,
}

/// The settings of a sound that `SetSound` changes; the ones left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Level in the mix, dB, -40..=12.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_db: Option<f32>,
    /// Lowest and highest key, MIDI notes (60 = C4, middle C).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lo: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hi: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transpose: Option<i8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mute: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vel_lo: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vel_hi: Option<u8>,
    /// "soft", "normal", "hard".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
    /// 0 the MPC's own keys, 1..=16 an external keyboard's channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// The device its channel comes from, by name ("" any input, "MIDI" MIDI IN).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// Played by the aux keyboard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aux: Option<bool>,
    /// An aux layer played by the MPC's keys instead (Keys → Aux for this layer).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aux_keys: Option<bool>,
    /// Sends to the reverb and the delay, 0..=1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb_send: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_send: Option<f32>,
    /// Split crossfade, keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sustain: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bend: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modwheel: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aftertouch: Option<bool>,
    /// The scenes it plays on: "both", "i" or "ii" (`Layer::mute`, `Layer::mute_ii`). A step
    /// without a scene II gets one first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Follows the expression pedal, with this level at the heel, dB (-60..-1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression_heel_db: Option<f32>,
    /// Stops following the expression pedal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_expression: Option<bool>,
    /// Undo only, never read from a request: the step's units (reverb, delay) that a send
    /// turned up switched on, to switch off again and leave the other as it is now
    /// (`Brain::remote_set_sound`).
    #[serde(skip)]
    pub step_fx_off: Option<(bool, bool)>,
}

impl SoundEdit {
    pub fn is_empty(&self) -> bool {
        *self == SoundEdit::default()
    }
}

/// The current step's reverb and delay (`sounds::StepFx`); the ones left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FxEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb_on: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_on: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb_db: Option<f32>,
    /// 0 (room) ..= 1 (hall).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb_decay: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_db: Option<f32>,
    /// "1/4", "1/8.", "1/8", "1/2" of the song's tempo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_note: Option<String>,
    /// 0..=0.9.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_feedback: Option<f32>,
}

/// The current step's structure (`Ask::SetStep`); the ones left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepEdit {
    /// true: the step gets a scene II (a copy of scene I) when it has none; false: its scene II
    /// is taken away.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_ii: Option<bool>,
    /// The scene that plays now, 1 or 2 (as the scene pedal does; not saved).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_scene: Option<u8>,
    /// true: the step gets its own copy of the sounds it plays; false: it plays the nearest
    /// earlier step's again (its own removed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<bool>,
    /// The step plays the sounds of this step of the song (index in its steps), its own removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_as: Option<usize>,
    /// The step's tempo: "song", "follow" (the drummer, all the step long) or "catch" (until it
    /// locks, then held), saved with the song (`sounds::StepTempo`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tempo: Option<String>,
}

/// The current song's settings (`sounds::SongSounds`); the ones left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongEdit {
    /// Semitones, -12..=12.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transpose: Option<i8>,
    /// "free" (arps start on the keys) or "grid" (they follow the bar).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    /// Percent, 50 (straight) ..= 75.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swing: Option<f32>,
    /// Gapless (`sounds::SongSounds::gapless`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gapless: Option<bool>,
}

/// A change to the current song's sequencer parts (docs/sequencer.md). One of: `import` (file
/// `import` of `Ask::PartFiles`, replacing the parts), `clear`, or part `part`'s `target` (the
/// step's sound it plays into, by place) and/or `launch`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PartsEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clear: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<usize>,
    /// "now", "beat", "bar" or "two_bars" (`parts::Launch`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<String>,
}

/// Sample pads of the current song (`song` true) or of the step playing now. `sample` (a library
/// id or name) goes on pads from `pad` (0..64, A1 is 0): as its slices, one per pad, or `as`
/// "one" (the whole sample) or "loop"; `clear` takes pads off first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PadsEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample: Option<String>,
    pub pad: u8,
    #[serde(rename = "as", skip_serializing_if = "Option::is_none")]
    pub as_: Option<String>,
    pub song: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<u8>,
}

/// Global settings (`sounds::Global`); the ones left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsEdit {
    /// Master EQ, dB: low, mid, high.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eq_low_db: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eq_mid_db: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eq_high_db: Option<f32>,
    /// Master high-pass filter, Hz (0, 40, 60, 80, 100, 120).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hpf_hz: Option<u16>,
    /// Master mono mode: "off", "sum", "left".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mono: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter: Option<bool>,
    /// The output boost before the EQ and limiter, dB: 0, 6 or 12 (others go to the step under).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boost_db: Option<f32>,
    /// The line in, in the mix, dB -40..=12.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_db: Option<f32>,
    /// MIDI clock to MIDI OUT.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_out: Option<bool>,
    /// Scenes (I and II per step) in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenes: Option<bool>,
    /// Chord and key detection from the notes played.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chord_detect: Option<bool>,
    /// Where a followed tempo is heard: "line", "line_left", "line_right", "midi_clock".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tempo_source: Option<String>,
}

/// MIDI settings (`Ask::SetMidi`); the ones left out stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiEdit {
    /// Follow PC: program changes coming in move the set (the program-change table).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_pc: Option<bool>,
    /// The MPC's keys play the aux sounds (`proto::Cmd::KeybedAux`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keybed_aux: Option<bool>,
    /// A device's role (`midi::Role::name`) on or off. Aux is one device at a time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<RoleEdit>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RoleEdit {
    pub device: String,
    pub role: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Ask {
    // Reading.
    /// Where the set is, what plays, the engine's health.
    Status,
    /// Every song with its steps and which have sounds of their own.
    Set,
    /// A step's sounds in full (the current step when left out).
    Step {
        #[serde(default)]
        song: Option<usize>,
        #[serde(default)]
        step: Option<usize>,
    },
    /// A target's parameters, optionally only those whose name contains `filter`.
    Params {
        target: Target,
        #[serde(default)]
        filter: Option<String>,
    },
    Presets { target: Target },
    Plugins,
    /// The FX unit types a chain's unit can be (`fxunits::TYPES`).
    FxTypes,
    /// The arp patterns to start from (`arp_lib::PATTERNS`).
    ArpPatterns,
    /// MIDI devices and their roles, Follow PC and its program-change table.
    Midi,
    /// What a device sound (`layer`) can play: its categories, or the pianos or samples
    /// of `category`.
    DeviceSounds {
        layer: usize,
        #[serde(default)]
        category: Option<String>,
    },
    /// Each sound's peak, the output's and the limiter's deepest reduction since the last
    /// reset (`reset` clears them after answering). Ours (2026-12-12).
    Meters {
        #[serde(default)]
        reset: bool,
    },
    /// Level match (docs/set-levelling.md): every song of the set with what was measured of it,
    /// the set's middle and each song's level (as `proto::LevelsView`).
    Levels,
    /// Level match: `match` proposes levels toward the set's middle (they play at once), `save`
    /// keeps the proposals, `revert` drops them, `nudge` moves `song_id`'s level by `db`,
    /// `forget` drops what was measured of `song_id`.
    LevelMatch {
        action: String,
        #[serde(default)]
        song_id: Option<String>,
        #[serde(default)]
        db: Option<f32>,
    },
    // Editing.
    /// on: the current step lends itself empty as a scratch step for building sounds: nothing
    /// on it is ever written to the song. off: the step comes back as it was. Ours (2026-12-12).
    Scratch { on: bool },
    Goto { song: usize, step: usize },
    SetParams { target: Target, params: Vec<ParamValue> },
    SetPreset { target: Target, index: i32 },
    SetSound {
        layer: usize,
        #[serde(flatten)]
        edit: SoundEdit,
    },
    AddSound { plugin: String },
    RemoveSound { layer: usize },
    SetPlugin { layer: usize, plugin: String },
    /// The sound gets its own effect chain (`on`), or loses it.
    Insert { layer: usize, on: bool },
    /// Unit `unit` (0..8) of a rack or a sound's own chain becomes `kind`: an `FxTypes` index or name.
    SetFxUnit { target: Target, unit: usize, kind: ParamRef },
    SetFx(FxEdit),
    /// Plays notes on the current step's sounds for `ms`, as the keybed would.
    Play {
        notes: Vec<u8>,
        #[serde(default = "velocity")]
        velocity: u8,
        #[serde(default = "ms")]
        ms: u32,
        /// The sustain pedal held down from before the notes for this long (ms), then let up.
        #[serde(default)]
        sustain_ms: Option<u32>,
    },
    /// Sound `layer`'s arp: removed (`remove`), or made from a pattern (`pattern`, by name) and/or
    /// `settings` (the fields of `arp::Arp` to change; with `replace`, the whole arp).
    SetArp {
        layer: usize,
        #[serde(default)]
        remove: bool,
        #[serde(default)]
        pattern: Option<String>,
        #[serde(default)]
        settings: Option<Value>,
        #[serde(default)]
        replace: bool,
    },
    /// Sound `layer`'s scale lock (`harmony::ScaleLock`): removed (`remove`), or the fields in
    /// `settings` changed (a sound without one gets one first; with `replace`, the whole lock).
    SetScaleLock {
        layer: usize,
        #[serde(default)]
        remove: bool,
        #[serde(default)]
        settings: Option<Value>,
        #[serde(default)]
        replace: bool,
    },
    /// A morph: `source` ("wheel", "aftertouch", "pedal", "q1".."q4", "cc<port>.<cc>") sweeps
    /// parameter `param` of `target` from `from` (its value now when left out) to `to`.
    SetMorph {
        target: Target,
        source: String,
        param: ParamRef,
        #[serde(default)]
        from: Option<f32>,
        to: f32,
    },
    RemoveMorph { target: Target, source: String, param: ParamRef },
    /// The morphs of a sound (its plugin and its own chain), or of the step's racks, put back
    /// (how `Undo` takes back a morph edit). Never read from the socket, like the other
    /// inverses: their contents are the brain's own and are not checked again.
    #[serde(skip_deserializing)]
    RestoreMorphs { target: Target, morphs: Vec<crate::sounds::Morph> },
    SetStep(StepEdit),
    SetSong(SongEdit),
    /// Perform Q-Link `knob` (1-4) turns parameter `param` of sound `layer` (none: freed), shown
    /// as `name`; `keep` carries its value over to the song's next step.
    SetPerformKnob {
        knob: u8,
        #[serde(default)]
        layer: Option<usize>,
        #[serde(default)]
        param: Option<ParamRef>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        keep: Option<bool>,
    },
    /// Perform Q-Link `knob` put back as it was (how `Undo` takes back `SetPerformKnob`).
    #[serde(skip_deserializing)]
    RestorePerformKnob { knob: u8, value: Option<crate::sounds::PerformKnob> },
    /// A MIDI out layer on the current step: its notes go to an instrument on a MIDI device.
    AddMidiOut,
    /// A MIDI out layer's settings (`midi::MidiOut` fields to change; with `replace`, all).
    SetMidiOut {
        layer: usize,
        settings: Value,
        #[serde(default)]
        replace: bool,
    },
    SetMidi(MidiEdit),
    /// A row of the program-change table: program `program` (1-128, as instruments show it),
    /// with a bank when set, from a device and channel (empty / 0: any), moves the set to song
    /// `song` step `step`. A row for that step already there is changed.
    SetPatch {
        song: usize,
        step: usize,
        program: u8,
        #[serde(default)]
        msb: Option<u8>,
        #[serde(default)]
        lsb: Option<u8>,
        #[serde(default)]
        channel: u8,
        #[serde(default)]
        device: String,
    },
    RemovePatch { row: usize },
    /// The row that is `patch`, wherever it is now, taken out of the table (how `Undo` takes back
    /// a new row: rows before it may have gone since). Never read from the socket.
    #[serde(skip_deserializing)]
    RemovePatchRow { patch: crate::midi::Patch },
    /// A device sound (`layer`) plays piano or sample `item` (its id from
    /// `DeviceSounds`; not `id`, which is the request's).
    PickDeviceSound { layer: usize, item: String },
    SetSettings(SettingsEdit),
    /// Writes the current song's sounds now (they are also written two seconds after an edit).
    Save,
    /// Takes back the last edit made through this socket.
    Undo,
    /// A target's whole sound put back (how `Undo` takes back a preset or parameter edit).
    #[serde(skip_deserializing)]
    RestoreState { target: Target, state: PluginState },
    // The preset library (`library`).
    /// The presets, of one kind ("sound", "step") or both, optionally only those whose name,
    /// tags or notes contain `filter`.
    Library {
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        filter: Option<String>,
    },
    /// One preset in full (plugin states summed up).
    Preset { kind: String, name: String },
    /// The current step's sound `layer` ("sound"), or all its sounds ("step"), saved as a preset.
    SavePreset {
        kind: String,
        name: String,
        #[serde(default)]
        layer: Option<usize>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        tags: Option<Vec<String>>,
        #[serde(default)]
        replace: bool,
        /// A step preset of only these sounds (places on the step), not the whole step.
        #[serde(default)]
        layers: Option<Vec<usize>>,
    },
    /// The preset the current step's sound `layer` ("sound") or the step ("step") came from,
    /// written over with how it is now (its name, notes and tags kept).
    UpdatePreset {
        kind: String,
        #[serde(default)]
        layer: Option<usize>,
    },
    /// A preset's name, notes, tags, or the settings of its sound `layer` (0 when left out).
    EditPreset {
        kind: String,
        name: String,
        #[serde(default)]
        new_name: Option<String>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        tags: Option<Vec<String>>,
        #[serde(default)]
        layer: Option<usize>,
        #[serde(default)]
        settings: Option<SoundEdit>,
    },
    /// A sound preset added to the current step, or a step preset in place of its sounds.
    LoadPreset { kind: String, name: String },
    /// Moved to the library's trash.
    DeletePreset { kind: String, name: String },
    /// A new song right after the song playing, kept across syncs as the screen's NEW and JAM
    /// keep theirs: named `title`, or a Jam without one. The set stays where it is.
    AddSong {
        #[serde(default)]
        title: Option<String>,
    },
    /// The MIDI files that can become the song's parts (USB stick, SD card, the midi folder).
    PartFiles,
    /// The current song's parts changed (`PartsEdit`).
    SetParts(PartsEdit),
    /// The current song's parts put back (how `Undo` takes back `SetParts`).
    #[serde(skip_deserializing)]
    RestoreParts { parts: crate::parts::Parts },
    /// The samples in the library.
    SampleList,
    /// Sample pads put on or taken off (`PadsEdit`).
    SetPads(PadsEdit),
    /// Pads put back (how `Undo` takes back `SetPads`): the song's, or the step's own.
    #[serde(skip_deserializing)]
    RestorePads { song: bool, pads: Vec<crate::samples::PadAssign> },
    /// The current step's sounds put back as they were (how `Undo` takes back a step preset or a
    /// removed sound): its own `layers`, or none of its own (`own` false: it plays another step's).
    #[serde(skip_deserializing)]
    RestoreStep {
        own: bool,
        layers: Vec<crate::sounds::Layer>,
        #[serde(default)]
        scene_ii: bool,
        #[serde(default)]
        fx: crate::sounds::StepFx,
    },
}

fn velocity() -> u8 {
    100
}

fn ms() -> u32 {
    800
}

impl Ask {
    /// It changes something (refused by a read-only client).
    pub fn writes(&self) -> bool {
        !matches!(self, Ask::Status | Ask::Set | Ask::Step { .. } | Ask::Params { .. } | Ask::Presets { .. } | Ask::Plugins | Ask::FxTypes | Ask::Library { .. } | Ask::Preset { .. } | Ask::ArpPatterns | Ask::Midi | Ask::DeviceSounds { .. } | Ask::Meters { .. } | Ask::PartFiles | Ask::SampleList | Ask::Levels)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub ask: Ask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Reply {
    pub fn of(id: u64, r: Result<Value, String>) -> Reply {
        match r {
            Ok(result) => Reply { id, ok: true, result, error: None },
            Err(e) => Reply { id, ok: false, result: Value::Null, error: Some(e) },
        }
    }
}

/// `patch` laid over `base` as a JSON merge patch (RFC 7386): objects merge field by field, a
/// null takes a field back to its default, anything else replaces. Checked by reading it back.
pub fn patched<T: Serialize + serde::de::DeserializeOwned>(base: &T, patch: &Value) -> Result<T, String> {
    fn merge(a: &mut Value, p: &Value) {
        match (a, p) {
            (Value::Object(a), Value::Object(p)) => {
                for (k, v) in p {
                    if v.is_null() {
                        a.remove(k);
                    } else {
                        merge(a.entry(k.clone()).or_insert(Value::Null), v);
                    }
                }
            }
            (a, p) => *a = p.clone(),
        }
    }
    if !patch.is_object() {
        return Err("Settings are an object of the fields to change".into());
    }
    let mut v = serde_json::to_value(base).map_err(|e| e.to_string())?;
    merge(&mut v, patch);
    serde_json::from_value(v).map_err(|e| format!("Settings not understood: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_read_as_flat_json() {
        let r: Request = serde_json::from_str(r#"{"id":3,"ask":"set_params","target":{"kind":"sound","layer":1},"params":[{"param":"Cutoff","value":0.4},{"param":7,"value":1}]}"#).unwrap();
        assert_eq!(r.id, 3);
        assert_eq!(
            r.ask,
            Ask::SetParams { target: Target::Sound { layer: 1 }, params: vec![ParamValue { param: ParamRef::Name("Cutoff".into()), value: 0.4 }, ParamValue { param: ParamRef::Index(7), value: 1.0 }] }
        );
        let r: Request = serde_json::from_str(r#"{"id":4,"ask":"set_sound","layer":0,"level_db":-3}"#).unwrap();
        assert_eq!(r.ask, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-3.0), ..Default::default() } });
        let r: Request = serde_json::from_str(r#"{"id":5,"ask":"set_fx","delay_note":"1/8."}"#).unwrap();
        assert_eq!(r.ask, Ask::SetFx(FxEdit { delay_note: Some("1/8.".into()), ..Default::default() }));
        let r: Request = serde_json::from_str(r#"{"id":6,"ask":"play","notes":[60,64,67]}"#).unwrap();
        assert_eq!(r.ask, Ask::Play { notes: vec![60, 64, 67], velocity: 100, ms: 800, sustain_ms: None });
        assert!(!Ask::Status.writes() && Ask::Undo.writes());
    }

    #[test]
    fn a_merge_patch_changes_only_the_fields_it_names() {
        let base = SoundEdit { name: Some("Pad".into()), level_db: Some(-3.0), ..Default::default() };
        let p: SoundEdit = patched(&base, &serde_json::json!({ "level_db": -6, "mute": true })).unwrap();
        assert_eq!(p, SoundEdit { name: Some("Pad".into()), level_db: Some(-6.0), mute: Some(true), ..Default::default() });
        let p: SoundEdit = patched(&base, &serde_json::json!({ "name": null })).unwrap();
        assert_eq!(p.name, None, "null goes back to the default");
        assert!(patched(&base, &serde_json::json!(3)).is_err());
        assert!(patched(&base, &serde_json::json!({ "level_db": "loud" })).is_err());
    }

    #[test]
    fn replies_carry_a_result_or_an_error() {
        assert_eq!(serde_json::to_string(&Reply::of(1, Ok(serde_json::json!({"a":1})))).unwrap(), r#"{"id":1,"ok":true,"result":{"a":1}}"#);
        assert_eq!(serde_json::to_string(&Reply::of(2, Err("no".into()))).unwrap(), r#"{"id":2,"ok":false,"error":"no"}"#);
    }

    #[test]
    fn the_undo_inverses_are_not_questions_a_client_can_send() {
        // Their contents are trusted (the brain made them): from a client, a Q-Link aimed at
        // sound 99 was saved with the step.
        for line in [
            r#"{"id":1,"ask":"restore_perform_knob","knob":1,"value":{"layer":99,"param":0,"name":"X"}}"#,
            r#"{"id":2,"ask":"restore_morphs","target":{"kind":"sound","layer":0},"morphs":[{"source":"wheel","param":9999,"from":0,"to":1}]}"#,
            r#"{"id":3,"ask":"restore_state","target":{"kind":"sound","layer":0},"state":{"program":0}}"#,
            r#"{"id":4,"ask":"restore_step","own":true,"layers":[]}"#,
            r#"{"id":5,"ask":"remove_patch_row","patch":{"song_id":"s","step_id":""}}"#,
        ] {
            assert!(serde_json::from_str::<Request>(line).is_err(), "{line}");
        }
    }
}
