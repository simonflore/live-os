// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A song's sounds, keyed by setlist step id (spec 2026-12-07, "The model"): a step that
//! repeats (Verse, Verse) shares one setup, and reordering steps in the setlist source cannot attach a
//! sound to the wrong step. Ours: a step without its own sounds plays the sounds of the nearest
//! earlier step in the song that has some (verse and chorus on one piano need one setup), else
//! of the first step that has some.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vst2::PluginState;

/// Version of a song file. Adding an optional field does not need a bump.
pub const FORMAT: u32 = 1;
/// The step id a song without setlist steps keeps its sounds under.
pub const WHOLE_SONG: &str = "song";
/// Where the files live on the unit.
pub const DEVICE_DIR: &str = "/storage/mpc-live-os/sounds";

/// Effect plugins one sound plays through, at most.
pub const MAX_FX_PLUGINS: usize = 3;

/// The shared sends after the reverb and the delay (sends 3 and 4) that every player has: each
/// can hold effect plugins, and the FX rack plugin's units where that is installed.
pub const BUSES: usize = 2;

/// One effect plugin in a sound's chain (`Layer::fx_plugins`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FxPlugin {
    /// Its folder name under `/storage/VST2 Plugins`.
    pub plugin: String,
    /// Its settings, as the plugin saves them.
    #[serde(default)]
    pub state: PluginState,
    /// Bypassed: loaded, but the sound goes around it (its footswitch).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

/// One playable sound in a step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// What the player calls it; the plugin's short name until renamed.
    pub name: String,
    /// The plugin's folder name under `/storage/VST2 Plugins`.
    pub plugin: String,
    /// The sound itself, as the plugin saves it.
    #[serde(default)]
    pub state: PluginState,
    /// Lowest and highest key it plays, as MIDI notes from the keybed (before transpose).
    #[serde(default = "lo")]
    pub lo: u8,
    #[serde(default = "hi")]
    pub hi: u8,
    /// Semitones added to every note it gets.
    #[serde(default)]
    pub transpose: i8,
    /// Level in the mix, dB (0 = as the plugin plays).
    #[serde(default)]
    pub level_db: f32,
    #[serde(default)]
    pub mute: bool,
    /// Muted while its step is on scene II (`StepSounds::scene_ii`). Ours, after stage keyboards'
    /// Layer Scene: scene II is the same sounds with other ones on, flipped by one button.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute_ii: bool,
    /// Velocities it answers to (as played): a layer above 100 only is a velocity switch.
    #[serde(default = "vel_lo")]
    pub vel_lo: u8,
    #[serde(default = "hi")]
    pub vel_hi: u8,
    /// How playing strength becomes velocity for this sound.
    #[serde(default)]
    pub curve: Curve,
    /// The device it plays on (`Global::devices`), when its plugin is one: the step recalls its
    /// sound on that always-running instance instead of starting one of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<u8>,
    /// How much of it goes to the FX units, 0..=1: reverb, delay.
    #[serde(default)]
    pub sends: [f32; 2],
    /// How much of it goes to each FX rack (`Global::racks`), 0..=1; missing ones are 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rack_sends: Vec<f32>,
    /// Its own effect chain, a `RACK` it plays through (its units as saved), when it has one.
    /// The sends then take the chain's output. Ours: option A (2026-12-08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insert: Option<PluginState>,
    /// Its own chain's bypassed units: per unit the type it has when switched on again
    /// (`fxunits::TYPES` index), 0 for a unit that is not bypassed. A bypassed unit is Off in the
    /// chain itself. Ours (2026-12-08): the FX pedalboard's footswitches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub insert_kept: Vec<u16>,
    /// Effect plugins it plays through, in order, after its own chain (`insert`) and before its
    /// sends: any effect in *VST2 Plugins*, each running in a host of its own. Ours (2026-12-13:
    /// "effect plugins as pedals", so a player without an FX rack plugin has FX).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fx_plugins: Vec<FxPlugin>,
    /// Its sound goes only to its racks (`rack_sends`), not straight to the mix: the rack plays
    /// the whole of it. Ours (2026-12-08): how an effect a stage keyboard's program shares between layers
    /// (a Global reverb, one rotary) runs once for them all.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub racks_only: bool,
    /// It follows the expression pedal (`Global::expression_cc`): its level at the heel, dB,
    /// rising to its own level at the toe. None: the pedal leaves it alone. Ours, after stage keyboards'
    /// per-layer swell (2026-12-08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<f32>,
    /// It takes the sustain pedal. Off, a bass split stays dry while the piano sustains.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub sustain: bool,
    /// It takes pitch bend (0xE0). Off, bending a lead split leaves a held piano or pad in tune.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub bend: bool,
    /// It takes the mod wheel (CC 1). Off, raw CC 1 does not reach its plugin (a Wheel morph on
    /// this layer also suppresses raw CC 1 automatically).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub modwheel: bool,
    /// It takes channel and poly aftertouch (0xD0, 0xA0). Off, raw aftertouch does not reach its
    /// plugin (an Aftertouch morph on this layer also suppresses raw aftertouch automatically).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub aftertouch: bool,
    /// Keys past each edge of its zone it still plays, softer the further out, so splits blend
    /// like a stage keyboard's split crossfade. 0: a hard split. Ours: the fade is in velocity, the one
    /// thing a plugin takes per note.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade: u8,
    /// The MIDI channel it listens on, 1-16, from any input, the MPC's MIDI IN too (an external
    /// keyboard, as a stage keyboard's second keyboard would); 0 (the default): any channel of the MPC's own keys
    /// and USB inputs, and nothing from MIDI IN. Ours (2026-12-08).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub channel: u8,
    /// The device it listens to with its `channel`, by name (`midi::DIN` for MIDI IN); empty
    /// (the default): any input. Ours (2026-12-09).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input: String,
    /// It is played by the aux keyboard (`Global::aux_device`, `Global::aux_channel`) instead
    /// of `channel` and `input`. Ours (2026-12-09): a stage keyboard's layers played from a second keyboard.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aux: bool,
    /// An aux layer played by the MPC's keys instead (Keys → Aux, per layer: building a preset
    /// at home without the aux keyboard). Ours, 2026-12-09: set per layer, not per step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aux_keys: bool,
    /// For a sound that takes audio (a vocoder): where it comes from. None follows the global
    /// default (`Global::voice_in`). Ours (2026-12-09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_in: Option<VoiceIn>,
    /// A MIDI out layer: it plays an instrument on a MIDI device and has no plugin (`plugin`
    /// is empty). Ours (2026-12-09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<crate::midi::MidiOut>,
    /// Its quick page: the four parameters the Sound page shows first when it is picked, one per
    /// Q-Link (None: that Q-Link has none). Ours (2026-12-08): the few knobs a sound
    /// is shaped with, like a stage keyboard's panel, without paging through hundreds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick: Vec<Option<i32>>,
    /// Its morphs: parameters of its plugin or its own chain that a controller sweeps, each
    /// between its own start and end (`Morph`). Ours, after stage keyboards' morphs (2026-12-09).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub morphs: Vec<Morph>,
    /// The sound preset it started from, as a name only: the song keeps its own copy of the
    /// sound, so a preset changed later never changes a song. Ours (2026-12-09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<PresetRef>,
    /// Its arpeggiator (`crate::arp`); None plays straight. Ours (2026-12-10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arp: Option<crate::arp::Arp>,
    /// Its scale lock (`crate::harmony`); None plays every key as it is. Ours (2026-12-11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<crate::harmony::ScaleLock>,
}

/// Which library preset a sound or a step started from, and whether it was changed since it
/// was loaded or last saved to (or as) that preset. Ours (2026-12-09): the Sound page
/// shows it and offers to update the preset or save the sound as a new one.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PresetRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
}

impl PresetRef {
    pub fn new(name: &str) -> PresetRef {
        PresetRef { name: name.to_string(), changed: false }
    }
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

/// The heel level a sound gets when it starts to follow the expression pedal, dB. Ours.
pub const EXPRESSION_HEEL_DB: f32 = -30.0;
/// The widest split fade, keys. Ours.
pub const MAX_FADE: u8 = 12;

/// Velocity curve. Ours: a power curve, out = 127 * (in / 127) ^ g, with g 0.6 / 1 / 1.6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    /// Louder sooner: light playing comes out stronger.
    Soft,
    #[default]
    Normal,
    /// More room at the top: it takes a hard touch to sound loud.
    Hard,
}

impl Curve {
    pub fn map(self, v: u8) -> u8 {
        let g = match self {
            Curve::Soft => 0.6f32,
            Curve::Normal => return v,
            Curve::Hard => 1.6,
        };
        let v = v.min(127);
        if v == 0 {
            return 0;
        }
        ((v as f32 / 127.0).powf(g) * 127.0).round().clamp(1.0, 127.0) as u8
    }

    pub fn next(self) -> Curve {
        match self {
            Curve::Soft => Curve::Normal,
            Curve::Normal => Curve::Hard,
            Curve::Hard => Curve::Soft,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Curve::Soft => "Soft",
            Curve::Normal => "Normal",
            Curve::Hard => "Hard",
        }
    }
}

fn vel_lo() -> u8 {
    1
}

fn lo() -> u8 {
    0
}
fn hi() -> u8 {
    127
}

impl Layer {
    /// Its numbers brought into the ranges the screen keeps (level -40..+12 dB, sends 0..1,
    /// morphs `morphs_in_range`), for a sound that came from outside the screen.
    pub fn bring_in_range(&mut self) {
        self.level_db = in_range(self.level_db, -40.0, 12.0, 0.0);
        for v in self.sends.iter_mut().chain(self.rack_sends.iter_mut()) {
            *v = in_range(*v, 0.0, 1.0, 0.0);
        }
        morphs_in_range(&mut self.morphs);
    }

    pub fn new(plugin: &str) -> Layer {
        Layer {
            name: short_name(plugin),
            plugin: plugin.to_string(),
            state: PluginState::default(),
            lo: 0,
            hi: 127,
            vel_lo: 1,
            vel_hi: 127,
            curve: Curve::Normal,
            transpose: 0,
            level_db: 0.0,
            mute: false,
            mute_ii: false,
            device: None,
            sends: [0.0; 2],
            rack_sends: Vec::new(),
            insert: None,
            insert_kept: Vec::new(),
            fx_plugins: Vec::new(),
            racks_only: false,
            expression: None,
            sustain: true,
            bend: true,
            modwheel: true,
            aftertouch: true,
            fade: 0,
            channel: 0,
            input: String::new(),
            aux: false,
            aux_keys: false,
            audio_in: None,
            out: None,
            quick: Vec::new(),
            morphs: Vec::new(),
            preset: None,
            arp: None,
            scale: None,
        }
    }

    /// A MIDI out layer to `out`, named after its device.
    pub fn midi_out(out: crate::midi::MidiOut) -> Layer {
        Layer { name: format!("{} out", out.device), out: Some(out), ..Layer::new("") }
    }

    pub fn is_midi_out(&self) -> bool {
        self.out.is_some()
    }

    /// Whether any morph on this layer (sound or own chain) is driven by `src`.
    pub fn has_morph_source(&self, src: MorphSource) -> bool {
        self.morphs.iter().any(|m| m.source == src)
    }

    /// Who plays it, as the screen says it: "MPC keys", "Aux", "MIDI ch 2", "MPK mini ch 1".
    pub fn played_by(&self) -> String {
        if self.aux && self.aux_keys {
            "Keys → Aux".into()
        } else if self.aux {
            "Aux".into()
        } else if self.channel == 0 {
            "MPC keys".into()
        } else if self.input.is_empty() {
            format!("MIDI ch {}", self.channel)
        } else {
            format!("{} ch {}", self.input, self.channel)
        }
    }

    /// Its quick page's parameter on Q-Link `k` (0-based).
    pub fn quick_param(&self, k: usize) -> Option<i32> {
        self.quick.get(k).copied().flatten()
    }

    /// It has a quick page: at least one of its four is set.
    pub fn has_quick(&self) -> bool {
        self.quick.iter().any(Option::is_some)
    }

    /// Puts `param` on its quick page's Q-Link `k` (0-based), or takes it off when it is there
    /// already. True when it is on afterwards.
    pub fn toggle_quick(&mut self, k: usize, param: i32) -> bool {
        if k >= PERFORM_KNOBS {
            return false;
        }
        if self.quick.len() < PERFORM_KNOBS {
            self.quick.resize(PERFORM_KNOBS, None);
        }
        let on = self.quick[k] != Some(param);
        self.quick[k] = on.then_some(param);
        if !self.has_quick() {
            self.quick.clear();
        }
        on
    }

    /// Its gain from the expression pedal at `x` (0 heel .. 1 toe): 1 when it does not follow.
    /// The heel level in dB, eased to 0 dB at the toe; at -60 dB or below the heel is silence.
    pub fn expression_gain(&self, x: f32) -> f32 {
        match self.expression {
            None => 1.0,
            Some(heel) => {
                let x = x.clamp(0.0, 1.0);
                if x == 0.0 && heel <= -60.0 {
                    0.0
                } else {
                    10f32.powf(heel * (1.0 - x) / 20.0)
                }
            }
        }
    }

    /// Muted on the scene shown: `mute` on scene I, `mute_ii` on scene II.
    pub fn muted(&self, scene_ii: bool) -> bool {
        if scene_ii {
            self.mute_ii
        } else {
            self.mute
        }
    }

    /// The same sound as it plays on that scene: its mute is that scene's.
    pub fn on_scene(&self, scene_ii: bool) -> Layer {
        Layer { mute: self.muted(scene_ii), ..self.clone() }
    }

    /// The mix gain: level as a factor, 0 when muted.
    pub fn gain(&self) -> f32 {
        if self.mute {
            0.0
        } else {
            10f32.powf(self.level_db / 20.0)
        }
    }

    /// The note this layer plays for keybed note `n`, or None outside its zone or past MIDI.
    pub fn map_note(&self, n: u8) -> Option<u8> {
        if n < self.lo || n > self.hi {
            return None;
        }
        let t = n as i16 + self.transpose as i16;
        (0..=127).contains(&t).then_some(t as u8)
    }
}

/// "sd88me - VST - JN-106" -> "JN-106": the part after the last " - ".
pub fn short_name(plugin_folder: &str) -> String {
    plugin_folder.rsplit(" - ").next().unwrap_or(plugin_folder).trim().to_string()
}

/// One Q-Link on the Perform page: a parameter of one of the step's layers, pinned from the
/// Sound page. Ours (after Gig Performer's widgets): on stage the Q-Links reach only what was
/// chosen for them, never whatever parameter page the Sound page was left on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerformKnob {
    /// Index into the step's layers.
    pub layer: usize,
    pub param: i32,
    pub name: String,
    /// More parameters the same Q-Link moves (a macro): each by the same amount.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Target>,
    /// Keep value: on a step change within the song this Q-Link starts where the step before
    /// left the same Q-Link, so a swell or a filter sweep carries over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
    /// A morph: this Q-Link also follows the mod wheel, aftertouch or the expression pedal,
    /// which sweeps every target from its start to its end value (`ranges`, one per target in
    /// `targets()` order). Ours, after stage keyboards' morphs and the Gig Performer lesson: one
    /// control, many targets, each with its own range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MorphSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<[f32; 2]>,
}

/// What a morph follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MorphSource {
    Wheel,
    Aftertouch,
    /// The expression pedal (`Global::expression_cc`).
    Expression,
    /// A Perform Q-Link (1-4) with no parameter pinned: it turns its morphs from start to end.
    Knob(u8),
    /// A controller on an external MIDI port (`rig::midi` port ids, 2 and up for USB devices):
    /// control change `cc`, or channel aftertouch as 128. Any channel.
    Cc { port: u8, cc: u8 },
}

/// Every morph source has a place in `MorphSource::index`'s order: 0..SOURCES.
pub const SOURCES: usize = 3 + PERFORM_KNOBS;

impl MorphSource {
    pub const ALL: [MorphSource; SOURCES] =
        [MorphSource::Wheel, MorphSource::Aftertouch, MorphSource::Expression, MorphSource::Knob(1), MorphSource::Knob(2), MorphSource::Knob(3), MorphSource::Knob(4)];

    /// "wheel", "aftertouch", "pedal", "q1".."q4", "cc2.11" (port 2, controller 11).
    pub fn label(self) -> String {
        match self {
            MorphSource::Wheel => "wheel".into(),
            MorphSource::Aftertouch => "aftertouch".into(),
            MorphSource::Expression => "pedal".into(),
            MorphSource::Knob(k) => format!("q{}", k.clamp(1, PERFORM_KNOBS as u8)),
            MorphSource::Cc { port, cc } => format!("cc{port}.{cc}"),
        }
    }

    /// The source a label names (`label`), None for anything else.
    pub fn from_label(s: &str) -> Option<MorphSource> {
        if let Some((port, cc)) = s.strip_prefix("cc").and_then(|r| r.split_once('.')) {
            let (port, cc) = (port.parse().ok()?, cc.parse::<u8>().ok()?);
            return (cc <= 128).then_some(MorphSource::Cc { port, cc });
        }
        MorphSource::ALL.into_iter().find(|m| m.label() == s)
    }

    /// The next one in turn for a Perform Q-Link's own morph (wheel, aftertouch, pedal), None
    /// after the last.
    pub fn next(s: Option<MorphSource>) -> Option<MorphSource> {
        match s {
            None => Some(MorphSource::Wheel),
            Some(MorphSource::Wheel) => Some(MorphSource::Aftertouch),
            Some(MorphSource::Aftertouch) => Some(MorphSource::Expression),
            Some(_) => None,
        }
    }

    /// Its place among the fixed sources (`ALL`); SOURCES for a MIDI controller.
    pub fn index(self) -> usize {
        match self {
            MorphSource::Wheel => 0,
            MorphSource::Aftertouch => 1,
            MorphSource::Expression => 2,
            MorphSource::Knob(k) => 2 + (k as usize).clamp(1, PERFORM_KNOBS),
            MorphSource::Cc { .. } => SOURCES,
        }
    }
}

/// Which plugin a morph moves: the sound's own, its own chain, or one of the step's racks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MorphOn {
    #[default]
    Sound,
    Chain,
    Rack(u8),
}

fn is_sound(o: &MorphOn) -> bool {
    *o == MorphOn::Sound
}

/// A morph: `source` sweeps parameter `param` of a plugin from `from` (source at rest) to `to`
/// (source at full), plugin values 0..=1. Ours, after stage keyboards' morphs (2026-12-09): any number
/// per sound, any parameter, each source independent; a sound's morphs travel with it (sound
/// presets, copies), a rack's with the step's FX.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Morph {
    pub source: MorphSource,
    #[serde(default, skip_serializing_if = "is_sound")]
    pub on: MorphOn,
    pub param: i32,
    pub from: f32,
    pub to: f32,
}

impl Morph {
    /// Its parameter's value with its source at `x` (0..=1).
    pub fn at(&self, x: f32) -> f32 {
        (self.from + (self.to - self.from) * x.clamp(0.0, 1.0)).clamp(0.0, 1.0)
    }

    /// The same parameter of the same plugin.
    pub fn same_target(&self, on: MorphOn, param: i32) -> bool {
        self.on == on && self.param == param
    }
}

/// Sets the morph of `source` on (`on`, `param`) in `list`: a new one starts at `from`; an
/// existing one keeps its start. Its end becomes `to`.
pub fn set_morph(list: &mut Vec<Morph>, source: MorphSource, on: MorphOn, param: i32, from: f32, to: f32) {
    match list.iter_mut().find(|m| m.source == source && m.same_target(on, param)) {
        Some(m) => m.to = to,
        None => list.push(Morph { source, on, param, from, to }),
    }
}

/// Drops the morphs in `list` whose start and end are the same: they move nothing.
pub fn prune_morphs(list: &mut Vec<Morph>) {
    list.retain(|m| (m.to - m.from).abs() > 1e-4);
}

/// Keeps the morphs in `list` that a plugin can take: a parameter number of 0 or more, a start and
/// an end that are numbers, both brought into 0..=1 (a client or a damaged file may give others).
pub fn morphs_in_range(list: &mut Vec<Morph>) {
    list.retain(|m| m.param >= 0 && m.from.is_finite() && m.to.is_finite());
    for m in list.iter_mut() {
        (m.from, m.to) = (m.from.clamp(0.0, 1.0), m.to.clamp(0.0, 1.0));
    }
}

/// `v` within `lo..=hi`; `or` when it is not a number.
fn in_range(v: f32, lo: f32, hi: f32, or: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { or }
}

/// One more parameter of a macro Q-Link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub layer: usize,
    pub param: i32,
}

impl PerformKnob {
    pub fn new(layer: usize, param: i32, name: &str) -> PerformKnob {
        PerformKnob { layer, param, name: name.into(), more: Vec::new(), keep: false, source: None, ranges: Vec::new() }
    }

    /// Every parameter it moves, the first one first.
    pub fn targets(&self) -> Vec<Target> {
        let mut v = vec![Target { layer: self.layer, param: self.param }];
        v.extend(self.more.iter().copied());
        v
    }
}

/// The Perform page's Q-Links.
pub const PERFORM_KNOBS: usize = 4;

/// The keyboard setup of one setlist step.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StepSounds {
    pub layers: Vec<Layer>,
    /// Q-Links 1-4 on the Perform page (None: that one does nothing).
    #[serde(default)]
    pub perform: Vec<Option<PerformKnob>>,
    /// The step has a scene II: each sound's `mute_ii` holds whether it plays there. Ours, from
    /// Ours (2026-12-08): a stage keyboard's Scene I/II as a switch on the step, not as extra steps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scene_ii: bool,
    /// The step's shared FX, which its sounds send to. Ours (2026-12-08): FX belong to
    /// the step, and a step starts clean, with everything off.
    #[serde(default, skip_serializing_if = "StepFx::is_clean")]
    pub fx: StepFx,
    /// Pads this step sets, over the song's (`SongSounds::pads`). Ours (`docs/samples.md`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pads: Vec<crate::samples::PadAssign>,
    /// The step preset its sounds came from (`PresetRef`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<PresetRef>,
}

/// A step's shared FX: the built-in reverb and delay (on or off, and how they are set) and each
/// rack's units. Every sound of the step sends to them by its own amounts (`Layer::sends`,
/// `Layer::rack_sends`). The default is clean: reverb and delay off, every rack empty.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StepFx {
    pub reverb: bool,
    pub delay: bool,
    /// Their settings, kept while they are off.
    pub units: Fx,
    /// Each rack's units as saved (missing or empty: all off), and its bypassed units
    /// (`Layer::insert_kept`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub racks: Vec<PluginState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rack_kept: Vec<Vec<u16>>,
    /// Each shared send's effect plugins (send 3 is 0), played in order after its rack's units
    /// when there is a rack, else straight from the send. Ours (2026-12-13: "one board
    /// everywhere", so a player without the FX rack plugin has shared FX too).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bus_plugins: Vec<Vec<FxPlugin>>,
    /// Each shared send's return level, dB (missing: 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bus_db: Vec<f32>,
    /// The racks' morphs (`MorphOn::Rack`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub morphs: Vec<Morph>,
}

impl StepFx {
    /// Its return levels within -60..+6 dB and its morphs `morphs_in_range`, for FX that came
    /// from outside the screen.
    pub fn bring_in_range(&mut self) {
        for d in &mut self.bus_db {
            *d = in_range(*d, -60.0, 6.0, 0.0);
        }
        morphs_in_range(&mut self.morphs);
    }

    pub fn is_clean(&self) -> bool {
        *self == StepFx::default()
    }
}

impl StepSounds {
    /// Perform Q-Link `k` (0-based).
    pub fn perform_knob(&self, k: usize) -> Option<&PerformKnob> {
        self.perform.get(k).and_then(|p| p.as_ref())
    }

    /// Pins `knob` to Perform Q-Link `k` (0-based). A Q-Link that already holds another
    /// parameter moves both (a macro); pinning a parameter it already holds takes that one off
    /// (and frees the Q-Link with the last one). True when the parameter is pinned afterwards.
    pub fn pin(&mut self, k: usize, knob: PerformKnob) -> bool {
        if k >= PERFORM_KNOBS {
            return false;
        }
        if self.perform.len() < PERFORM_KNOBS {
            self.perform.resize(PERFORM_KNOBS, None);
        }
        let t = Target { layer: knob.layer, param: knob.param };
        let Some(p) = self.perform[k].as_mut() else {
            self.perform[k] = Some(knob);
            return true;
        };
        if p.layer == t.layer && p.param == t.param {
            if p.more.is_empty() {
                self.perform[k] = None;
            } else {
                let next = p.more.remove(0);
                p.layer = next.layer;
                p.param = next.param;
            }
            false
        } else if let Some(i) = p.more.iter().position(|&m| m == t) {
            p.more.remove(i);
            false
        } else {
            p.more.push(t);
            true
        }
    }

    /// Turns Keep value on or off for Perform Q-Link `k`; its new state (false when free).
    pub fn perform_knob_mut(&mut self, k: usize) -> Option<&mut PerformKnob> {
        self.perform.get_mut(k).and_then(|p| p.as_mut())
    }

    /// Moves the morphs of Perform Q-Links from before (2026-12-09: `PerformKnob::source` and
    /// `ranges`) to the sounds they move, so one model plays them all. True when any moved.
    pub fn migrate_morphs(&mut self) -> bool {
        let mut moved = false;
        for k in self.perform.iter_mut().flatten() {
            let (Some(src), ranges) = (k.source.take(), std::mem::take(&mut k.ranges)) else {
                k.ranges.clear();
                continue;
            };
            for (t, r) in k.targets().iter().zip(&ranges) {
                if let Some(l) = self.layers.get_mut(t.layer) {
                    set_morph(&mut l.morphs, src, MorphOn::Sound, t.param, r[0], r[1]);
                    moved = true;
                }
            }
        }
        moved
    }

    /// Whether any of its morphs follows `source`.
    pub fn has_morphs(&self, source: MorphSource) -> bool {
        self.layers.iter().flat_map(|l| &l.morphs).chain(&self.fx.morphs).any(|m| m.source == source)
    }

    pub fn toggle_keep(&mut self, k: usize) -> bool {
        match self.perform.get_mut(k).and_then(|p| p.as_mut()) {
            Some(p) => {
                p.keep = !p.keep;
                p.keep
            }
            None => false,
        }
    }

    /// Removes layer `i`, and the Perform Q-Links on it; those on later layers follow along.
    pub fn remove_layer(&mut self, i: usize) {
        if i < self.layers.len() {
            self.layers.remove(i);
        }
        for p in self.perform.iter_mut() {
            let Some(k) = p else { continue };
            let mut ts: Vec<Target> = k.targets().into_iter().filter(|t| t.layer != i).collect();
            for t in ts.iter_mut() {
                if t.layer > i {
                    t.layer -= 1;
                }
            }
            if ts.is_empty() {
                *p = None;
            } else {
                k.layer = ts[0].layer;
                k.param = ts[0].param;
                k.more = ts[1..].to_vec();
            }
        }
    }

    /// Sound `from` moves to place `to` (both clamped to the sounds there), the others closing
    /// up: the order the step's sounds show and their pads pick them in. Perform Q-Links follow
    /// their sounds. Ours (2026-12-10): free slots, dragged on the Sound page or the Mixer.
    pub fn move_layer(&mut self, from: usize, to: usize) {
        let n = self.layers.len();
        if from >= n {
            return;
        }
        let to = to.min(n - 1);
        if from == to {
            return;
        }
        let l = self.layers.remove(from);
        self.layers.insert(to, l);
        let moved = |i: usize| -> usize {
            if i == from {
                to
            } else if from < to && i > from && i <= to {
                i - 1
            } else if to < from && i >= to && i < from {
                i + 1
            } else {
                i
            }
        };
        for k in self.perform.iter_mut().flatten() {
            k.layer = moved(k.layer);
            for t in k.more.iter_mut() {
                t.layer = moved(t.layer);
            }
        }
    }

    /// Gives the step a scene II that starts as scene I (every sound's mute copied), so the
    /// player then mutes or unmutes on II what should differ. Nothing when it has one already.
    pub fn add_scene_ii(&mut self) {
        if !self.scene_ii {
            self.scene_ii = true;
            for l in &mut self.layers {
                l.mute_ii = l.mute;
            }
        }
    }
}

/// The keyboard part of one setlist song.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SongSounds {
    pub format: u32,
    /// The setlist source's id for the song.
    pub song_id: String,
    /// For people reading the file; the setlist source stays the source.
    #[serde(default)]
    pub title: String,
    /// Steps with their own sounds, by setlist step id.
    #[serde(default)]
    pub steps: BTreeMap<String, StepSounds>,
    /// Semitones every sound of the song is moved by, on top of its own transpose. Ours, after
    /// the Camelot and Gig Performer lessons: a song played in another key is one change.
    #[serde(default, skip_serializing_if = "is_zero_i8")]
    pub transpose: i8,
    /// Steps that play the sounds of another step of the song (step id to step id), instead of
    /// the nearest earlier one's. The same sounds, so an edit on either changes both. Ours
    /// (2026-12-08: the second chorus as the first).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub same: BTreeMap<String, String>,
    /// Pads for the whole song; a step's own pads replace single ones (`docs/samples.md`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pads: Vec<crate::samples::PadAssign>,
    /// Grid (the band plays to the MPC's click: arps and parts lock to the bar grid) or Free
    /// (the drummer leads: they start at the press). Ours (2026-12-09), shared with the sequencer.
    #[serde(default, skip_serializing_if = "Timing::is_free")]
    pub timing: Timing,
    /// The song's swing, percent (50 straight); arps and parts swing on top of it.
    #[serde(default = "straight", skip_serializing_if = "is_straight")]
    pub swing: f32,
    /// The song's sequencer parts (`crate::parts`, docs/sequencer.md).
    #[serde(default, skip_serializing_if = "crate::parts::Parts::is_empty")]
    pub parts: crate::parts::Parts,
    /// How each step keeps its tempo, by setlist step id (`StepTempo`). A step not in it keeps
    /// the one of the step before it in the sequence; the first, the song's. Ours (2026-12-11).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tempo: BTreeMap<String, StepTempo>,
    /// Gapless (the default): on a song change the notes held ring on with this song's sounds,
    /// even a device's (a device sound plays on another instance than the songs beside it).
    /// Off: the song shares the devices with its neighbours, and a change to or from it ends
    /// the notes held first, a short clean silence. For a heavy song, to save the memory and CPU
    /// of a second instance. Ours (2026-12-13, Maniac to Fix You).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub gapless: bool,
}

/// Where a step's tempo comes from (`SongSounds::tempo`). Ours (2026-12-11, design "tempo
/// volgen"): per step, since an intro can be free and the chorus followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepTempo {
    /// The song's tempo (or the one tapped).
    #[default]
    Song,
    /// Follows the drummer (`Global::tempo_source`), all the step long.
    Follow,
    /// Listens until it locks, then keeps that tempo for the rest of the step.
    Catch,
}

impl StepTempo {
    pub const ALL: [StepTempo; 3] = [StepTempo::Song, StepTempo::Follow, StepTempo::Catch];

    pub fn as_str(self) -> &'static str {
        match self {
            StepTempo::Song => "song",
            StepTempo::Follow => "follow",
            StepTempo::Catch => "catch",
        }
    }

    /// As the screen says it.
    pub fn label(self) -> &'static str {
        match self {
            StepTempo::Song => "Song",
            StepTempo::Follow => "Follow",
            StepTempo::Catch => "Catch & hold",
        }
    }

    pub fn parse(s: &str) -> Option<StepTempo> {
        StepTempo::ALL.into_iter().find(|t| t.as_str() == s)
    }
}

/// Where a followed tempo is heard (`Global::tempo_source`). Ours (2026-12-11): the drummer on
/// the line in (the owner), or a MIDI clock when the drummer plays to a click that sends one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TempoSource {
    /// Both channels of the line in.
    #[default]
    Line,
    LineLeft,
    LineRight,
    /// MIDI clock coming in on any input.
    MidiClock,
}

impl TempoSource {
    pub const ALL: [TempoSource; 4] = [TempoSource::Line, TempoSource::LineLeft, TempoSource::LineRight, TempoSource::MidiClock];

    pub fn as_str(self) -> &'static str {
        match self {
            TempoSource::Line => "line",
            TempoSource::LineLeft => "line_left",
            TempoSource::LineRight => "line_right",
            TempoSource::MidiClock => "midi_clock",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TempoSource::Line => "Line in L+R",
            TempoSource::LineLeft => "Line in L",
            TempoSource::LineRight => "Line in R",
            TempoSource::MidiClock => "MIDI clock",
        }
    }

    pub fn parse(s: &str) -> Option<TempoSource> {
        TempoSource::ALL.into_iter().find(|t| t.as_str() == s)
    }
}

/// How a song keeps time (`SongSounds::timing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timing {
    #[default]
    Free,
    Grid,
}

impl Timing {
    pub fn is_free(&self) -> bool {
        *self == Timing::Free
    }
}

fn straight() -> f32 {
    50.0
}

fn is_straight(v: &f32) -> bool {
    *v == 50.0
}

fn is_zero_i8(v: &i8) -> bool {
    *v == 0
}

impl SongSounds {
    pub fn new(song_id: &str, title: &str) -> SongSounds {
        SongSounds { format: FORMAT, song_id: song_id.into(), title: title.into(), steps: BTreeMap::new(), transpose: 0, same: BTreeMap::new(), pads: Vec::new(), timing: Timing::Free, swing: 50.0, parts: Default::default(), tempo: BTreeMap::new(), gapless: true }
    }

    /// The step id whose sounds play at position `index` of `sequence` (step ids in order):
    /// the step itself if it has sounds, else the nearest earlier one that has, else the first
    /// later one that has. None when no step of the song has sounds.
    /// How step `index` of `sequence` keeps its tempo: its own setting, else the step before's.
    pub fn tempo_at(&self, sequence: &[String], index: usize) -> StepTempo {
        (0..=index.min(sequence.len().saturating_sub(1))).rev().find_map(|i| sequence.get(i).and_then(|id| self.tempo.get(id)).copied()).unwrap_or_default()
    }

    pub fn source_step<'a>(&self, sequence: &'a [String], index: usize) -> Option<&'a str> {
        // A step's own sounds, or those of the step it is set to play the same as (`same`).
        let has = |i: usize| {
            let id = sequence.get(i)?;
            if self.steps.contains_key(id.as_str()) {
                return Some(id);
            }
            let to = self.same.get(id.as_str()).filter(|t| self.steps.contains_key(t.as_str()))?;
            sequence.iter().find(|s| *s == to)
        };
        if let Some(id) = has(index) {
            return Some(id);
        }
        (0..index.min(sequence.len())).rev().find_map(has).or_else(|| (index..sequence.len()).find_map(has)).map(|s| s.as_str())
    }
}

/// The file of a song.
pub fn path(dir: &Path, song_id: &str) -> PathBuf {
    let safe: String = song_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    dir.join(format!("{safe}.json"))
}

/// The song's sounds, or a new empty set when it has no file yet. A file that can't be read
/// (damaged by a power cut, or written by a newer build) falls back to its backup, the last
/// good copy before the latest save; an error only when neither reads.
pub fn load(dir: &Path, song_id: &str, title: &str) -> Result<SongSounds, String> {
    let p = path(dir, song_id);
    match std::fs::read(&p) {
        Ok(b) => read_song(&p, &b).or_else(|e| match std::fs::read(backup(&p)).map_err(|_| ()).and_then(|b| read_song(&p, &b).map_err(|_| ())) {
            Ok(s) => {
                eprintln!("{e}: its backup is used");
                Ok(s)
            }
            Err(()) => Err(e),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SongSounds::new(song_id, title)),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

fn read_song(p: &Path, b: &[u8]) -> Result<SongSounds, String> {
    let mut s: SongSounds = serde_json::from_slice(b).map_err(|e| format!("{}: {e}", p.display()))?;
    for st in s.steps.values_mut() {
        st.migrate_morphs();
    }
    if s.format > FORMAT {
        return Err(format!("{}: format {} is newer than this build ({FORMAT})", p.display(), s.format));
    }
    Ok(s)
}

/// The backup next to a file: `<name>.bak`, the last good copy before the latest save.
pub fn backup(p: &Path) -> PathBuf {
    let mut n = p.as_os_str().to_os_string();
    n.push(".bak");
    PathBuf::from(n)
}

/// Writes `bytes` to `p` whole (temp file, fsync, rename), first keeping the old file as its
/// backup when it still reads (`good`), as the setlist cache does.
fn save_keeping(p: &Path, bytes: &[u8], good: impl Fn(&[u8]) -> bool) -> Result<(), String> {
    if let Ok(old) = std::fs::read(p) {
        if old != bytes && good(&old) {
            setlist::write_atomic(&backup(p), &old).map_err(|e| format!("{}: {e}", backup(p).display()))?;
        }
    }
    setlist::write_atomic(p, bytes).map_err(|e| format!("{}: {e}", p.display()))
}

/// Writes the song's file whole (temp file, fsync, rename), keeping the old one as its backup.
pub fn save(dir: &Path, s: &SongSounds) -> Result<(), String> {
    let p = path(dir, &s.song_id);
    let bytes = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    save_keeping(&p, &bytes, |b| read_song(&p, b).is_ok())
}

/// Removes the temp files of writes that a power cut or a kill interrupted (`<name>.tmp<pid>`).
pub fn sweep_temp(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Some((_, pid)) = name.rsplit_once(".tmp") else { continue };
        if !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()) && pid != std::process::id().to_string() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// What plays the same in every song (the global layer): the line-in level and the master
/// limiter. Kept next to the sounds folder as global.json.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Global {
    #[serde(default)]
    pub line_db: f32,
    #[serde(default = "yes")]
    pub limiter: bool,
    /// The output boost before the master EQ and limiter, dB: 0, 6 or 12. Ours (2026-12-16).
    #[serde(default)]
    pub boost_db: f32,
    /// Pedals and foot controllers learned from DIN, Bluetooth or USB.
    #[serde(default, deserialize_with = "crate::midi::known")]
    pub pedals: Vec<crate::pedals::Binding>,
    /// Master EQ: low shelf, mid bell, high shelf, dB.
    #[serde(default)]
    pub eq: [f32; 3],
    /// The devices the show starts with (`devices::DeviceTable`): plugins that run all the time,
    /// whose sound every step recalls, so memory is known up front. None (not chosen yet): one of
    /// each device in the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<String>>,
    /// Until 2026-12-08 the show's one reverb and delay; read no more, since FX are per step
    /// (`StepFx`). Kept so older files still load.
    #[serde(default)]
    pub fx: Fx,
    /// The FX racks every sound can send to: how many run (their units are per step now,
    /// `StepFx::racks`).
    #[serde(default = "default_racks")]
    pub racks: Vec<PluginState>,
    /// Each rack's bypassed units, as `Layer::insert_kept` has them for an own chain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rack_kept: Vec<Vec<u16>>,
    /// The controller the expression pedal sends (any channel): 11 unless learned.
    #[serde(default = "expression_cc")]
    pub expression_cc: u8,
    /// The screen in its light look (daylight) instead of dark. Ours.
    #[serde(default)]
    pub light: bool,
    /// The screen's text size: 0 as designed, 1 large, 2 larger (Settings). Ours (2026-12-13).
    #[serde(default)]
    pub text_size: u8,
    /// Scene I and II per step are in use: off (the default), no step plays a scene II, and the
    /// mixer's II buttons and the scene button do nothing. Ours (2026-12-08).
    #[serde(default)]
    pub scenes: bool,
    /// MIDI clock (24 per beat, Start/Stop) to MIDI OUT at the song's tempo. Ours (on by default).
    #[serde(default = "yes")]
    pub clock_out: bool,
    /// Song edits are written two seconds after the last one (on, the default), or only on Save
    /// (off): until then they are kept, also when the set moves on, and Revert drops them. Ours
    /// (2026-12-08).
    #[serde(default = "yes")]
    pub autosave: bool,
    /// How song edits are kept (`SaveMode`); absent in files from before 2026-12-09, where
    /// `autosave` says Auto or Manual. Both are written, so an older lived reads Locked as
    /// Manual (nothing saved by itself). Ours (2026-12-09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_mode: Option<SaveMode>,
    /// The aux keyboard: the device (`midi::DIN` for MIDI IN) and channel that play the layers
    /// with `Layer::aux`. Ours (2026-12-09).
    #[serde(default = "aux_device")]
    pub aux_device: String,
    #[serde(default = "aux_channel")]
    pub aux_channel: u8,
    /// Where the sounds that take the line in (a vocoder) get their voice. Ours (2026-12-09).
    #[serde(default)]
    pub voice_in: VoiceIn,
    /// The roles the player gave MIDI devices, by name (`midi::default_roles` for the rest).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub midi_roles: Vec<crate::midi::DeviceRoles>,
    /// Follow PC: program changes coming in move the set (`patches`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_pc: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<crate::midi::Patch>,
    /// Simple mode (docs/simple-mode.md): the screen shows Play, Songs and Settings only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub simple: bool,
    /// The songs (setlist ids) whose Play page shows their chords rather than their sounds:
    /// each song opens on the view it was last left on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes_songs: Vec<String>,
    /// The sequencer (song parts, docs/sequencer.md) is in use: off (the default), no song shows
    /// or plays parts, and the transport buttons do what they did before. Ours (2026-12-10).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sequencer: bool,
    /// The top bar's ? key (in-app help, docs/help.md) hidden. Shown by default (owner,
    /// 2026-12-10: on for testers, a player who knows the app can hide it in Settings).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_help: bool,
    /// The MPC's own keys play the aux sounds (as the aux keyboard would) instead of the main
    /// ones, while no KEYS keyboard is plugged in; the player's last pick (16 LEVELS, the KEYS
    /// key in the top bar). With a KEYS keyboard plugged in the keys go to aux by themselves.
    /// Ours (2026-12-10).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keybed_aux: bool,
    /// The pads play notes, as MPC OS's Pad Perform (SHIFT + 16 LEVELS, the Notes key of the
    /// MPC Key 37); off, they pick steps on stage (`live::pads`). None: never picked, so the
    /// MPC's own default (off with keys, on for an MPC without keys, `Brain::set_pads_keyless`).
    /// Ours (2026-12-13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pads_on: Option<bool>,
    /// What they play then (the PADS window).
    #[serde(default, skip_serializing_if = "PadPerform::is_default")]
    pub pads: PadPerform,
    /// The footswitch on the MPC's jack reads the wrong way round (a normally-closed switch):
    /// up is down. MIDI gives no state at start, so lived can't tell by itself. Ours (2026-12-11,
    /// a setting; it was the launch flag `--footswitch-reversed`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub footswitch_reversed: bool,
    /// Chord and key detection from the notes played (the Perform page shows them; a scale lock
    /// can follow the key heard or the chord held). Off by default. Ours (2026-12-11).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chord_detect: bool,
    /// Where a step that follows the tempo hears it (`TempoSource`). Ours (2026-12-11).
    #[serde(default, skip_serializing_if = "is_line")]
    pub tempo_source: TempoSource,
    /// Master high-pass filter before the 3-band EQ and limiter, Hz (`HPF_STOPS`: 0 = off).
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub hpf_hz: u16,
    /// Master mono output mode (`MonoMode`), applied after EQ and before the limiter.
    #[serde(default, skip_serializing_if = "MonoMode::is_off")]
    pub mono: MonoMode,
}

/// Master high-pass filter stops, Hz (0 = off, bit-for-bit bypass).
pub const HPF_STOPS: [u16; 6] = [0, 40, 60, 80, 100, 120];

/// Nearest supported master HPF stop to `hz`.
pub fn snap_hpf_hz(hz: u16) -> u16 {
    HPF_STOPS.into_iter().min_by_key(|&s| s.abs_diff(hz)).unwrap_or(0)
}

/// Steps the master HPF through `HPF_STOPS` by `delta` places, clamped at the ends.
pub fn step_hpf_hz(hz: u16, delta: i32) -> u16 {
    let cur = HPF_STOPS.iter().position(|&s| s == snap_hpf_hz(hz)).unwrap_or(0) as i32;
    HPF_STOPS[(cur + delta).clamp(0, HPF_STOPS.len() as i32 - 1) as usize]
}

fn is_zero_u16(n: &u16) -> bool {
    *n == 0
}

/// Master mono mode for mono PAs and wedges, before the limiter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonoMode {
    /// Stereo output (default).
    #[default]
    Off,
    /// Equal-level sum `0.5 * (L + R)` to both outputs.
    Sum,
    /// Left channel duplicated to both outputs (avoids comb filtering on spaced-mic stereo pianos).
    Left,
}

impl MonoMode {
    pub fn is_off(&self) -> bool {
        *self == MonoMode::Off
    }

    pub fn next(self) -> MonoMode {
        match self {
            MonoMode::Off => MonoMode::Sum,
            MonoMode::Sum => MonoMode::Left,
            MonoMode::Left => MonoMode::Off,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MonoMode::Off => "off",
            MonoMode::Sum => "sum",
            MonoMode::Left => "left",
        }
    }

    pub fn from_name(s: &str) -> Option<MonoMode> {
        match s {
            "off" | "stereo" => Some(MonoMode::Off),
            "sum" | "mono" => Some(MonoMode::Sum),
            "left" => Some(MonoMode::Left),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MonoMode::Off => "Stereo",
            MonoMode::Sum => "Mono (L+R)",
            MonoMode::Left => "Mono (Left)",
        }
    }
}

fn is_line(t: &TempoSource) -> bool {
    *t == TempoSource::Line
}

fn aux_device() -> String {
    crate::midi::DIN.into()
}

fn aux_channel() -> u8 {
    crate::midi::AUX_CHANNEL
}

/// The two FX units every sound can send to. Ours.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fx {
    /// Reverb return, dB, and its decay 0..=1 (room to hall).
    pub reverb_db: f32,
    pub reverb_decay: f32,
    /// Delay return, dB; its time as a note value of the song's tempo; its feedback 0..=0.9.
    pub delay_db: f32,
    pub delay_note: DelayNote,
    pub delay_feedback: f32,
}

impl Default for Fx {
    fn default() -> Fx {
        Fx { reverb_db: -6.0, reverb_decay: 0.5, delay_db: -6.0, delay_note: DelayNote::Quarter, delay_feedback: 0.35 }
    }
}

/// The delay's time, in beats of the song's tempo (120 BPM when the song has none).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelayNote {
    #[default]
    Quarter,
    DottedEighth,
    Eighth,
    Half,
}

impl DelayNote {
    pub const ALL: [DelayNote; 4] = [DelayNote::Quarter, DelayNote::DottedEighth, DelayNote::Eighth, DelayNote::Half];

    pub fn beats(self) -> f32 {
        match self {
            DelayNote::Quarter => 1.0,
            DelayNote::DottedEighth => 0.75,
            DelayNote::Eighth => 0.5,
            DelayNote::Half => 2.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DelayNote::Quarter => "1/4",
            DelayNote::DottedEighth => "1/8.",
            DelayNote::Eighth => "1/8",
            DelayNote::Half => "1/2",
        }
    }

    /// The next one round, `delta` places on.
    pub fn step(self, delta: i32) -> DelayNote {
        let i = DelayNote::ALL.iter().position(|&n| n == self).unwrap_or(0) as i32;
        DelayNote::ALL[(i + delta).rem_euclid(DelayNote::ALL.len() as i32) as usize]
    }

    /// Milliseconds at `bpm` (120 when unknown), within the delay's 2 s.
    pub fn ms(self, bpm: Option<f64>) -> f32 {
        let bpm = bpm.filter(|b| *b >= 30.0).unwrap_or(120.0) as f32;
        (60_000.0 / bpm * self.beats()).min(2000.0)
    }
}

/// The manifest of the plugin in folder `plugin`: its `plugin.json` (what most Open MPC packages
/// carry), else its `mpc-plugin.json` (what the SDK's own packages carry, e.g. Dragonfly Hall and
/// Plate; Seen 2026-12-13). None when it has neither or they don't parse.
pub fn plugin_manifest(plugins: &Path, plugin: &str) -> Option<serde_json::Value> {
    ["plugin.json", "mpc-plugin.json"].iter().find_map(|f| {
        let text = std::fs::read_to_string(plugins.join(plugin).join(f)).ok()?;
        serde_json::from_str::<serde_json::Value>(&text).ok()
    })
}

/// Whether the plugin in folder `plugin` is an effect: its manifest (`plugin_manifest`) says
/// `"kind": "effect"`. A folder without one is taken as an instrument.
pub fn is_effect(plugins: &Path, plugin: &str) -> bool {
    plugin_manifest(plugins, plugin).is_some_and(|j| j.get("kind").and_then(|k| k.as_str()) == Some("effect"))
}

/// The plugin in folder `plugin` under `plugins` is an instrument that takes audio in, as its
/// manifest says (`"kind": "instrument"` and `"numInputs"` above 0): a vocoder, whose voice
/// is the line in. A step with such a sound gives it the line in instead of the mix. Ours
/// (2026-12-08, for Voxcoder Keys).
pub fn takes_line_in(plugins: &Path, plugin: &str) -> bool {
    let Some(j) = plugin_manifest(plugins, plugin) else { return false };
    j.get("kind").and_then(|k| k.as_str()) == Some("instrument") && j.get("numInputs").and_then(|n| n.as_i64()).unwrap_or(0) > 0
}


/// An FX rack plugin's state holding `units` (a `fxunits::TYPES` index and six knobs, 0..=127,
/// each), every other unit off.
pub fn rack_state(units: &[(usize, [u8; 6])]) -> PluginState {
    let mut st = crate::fxunits::clean_state();
    for (u, (t, k)) in units.iter().take(RACK_UNITS).enumerate() {
        let base = u * RACK_PER_UNIT;
        st.params[base].1 = crate::fxunits::type_value(*t);
        for (i, v) in k.iter().enumerate().take(RACK_PER_UNIT - 1) {
            st.params[base + 1 + i].1 = *v as f32 / 127.0;
        }
    }
    st
}

/// A rack's units, and its parameters per unit (Type and six knobs), as the plugin has them.
pub const RACK_UNITS: usize = 8;
pub const RACK_PER_UNIT: usize = 7;
/// After the units' parameters the rack plugin has one Clock per unit (`fxunits::CLOCKS`).
pub const RACK_CLOCKS: usize = crate::fxunits::CLOCKS;

/// `rack_state` with the units whose `clocks` are true following the tempo (an imported delay or
/// MOD 1 synced to the master clock), every other Clock off.
pub fn rack_state_clocked(units: &[(usize, [u8; 6])], clocks: &[bool]) -> PluginState {
    let mut st = rack_state(units);
    for (u, _) in clocks.iter().take(RACK_UNITS).enumerate().filter(|(_, c)| **c) {
        if let Some(p) = st.params.iter_mut().find(|(i, _)| *i == (RACK_CLOCKS + u) as i32) {
            p.1 = 1.0;
        }
    }
    st
}
/// Racks at most: the engine has 16 buses, two for its own reverb and delay. Ours.
pub const MAX_RACKS: usize = 6;

fn default_racks() -> Vec<PluginState> {
    vec![PluginState::default(); 2]
}

/// How song edits are kept. Ours (2026-12-09).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveMode {
    /// Written two seconds after the last edit, and when the song is let go.
    #[default]
    Auto,
    /// Kept (also when the set moves on) until Save writes them or Revert drops them.
    Manual,
    /// For playing live: sounds can be tweaked, but nothing is ever written. A song's edits
    /// last while it is the current song (across its steps); once the set moves to another
    /// song they are dropped, and the stored sounds play when it comes back. Presets can't be
    /// saved, updated or deleted either.
    Locked,
}

impl SaveMode {
    pub fn parse(s: &str) -> Option<SaveMode> {
        match s {
            "auto" => Some(SaveMode::Auto),
            "manual" => Some(SaveMode::Manual),
            "locked" => Some(SaveMode::Locked),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SaveMode::Auto => "auto",
            SaveMode::Manual => "manual",
            SaveMode::Locked => "locked",
        }
    }
}

/// The voice of the sounds that take the line in (a vocoder). Ours (2026-12-09).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceIn {
    /// A USB mic while one is plugged in, else the line in.
    #[default]
    Auto,
    /// Always the line in (a mic through a preamp).
    Line,
    /// Always the USB input (silence while none is plugged in).
    Usb,
}

impl VoiceIn {
    pub fn parse(s: &str) -> Option<VoiceIn> {
        match s {
            "auto" => Some(VoiceIn::Auto),
            "line" => Some(VoiceIn::Line),
            "usb" => Some(VoiceIn::Usb),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            VoiceIn::Auto => "auto",
            VoiceIn::Line => "line",
            VoiceIn::Usb => "usb",
        }
    }

    /// The next choice on the Settings card.
    pub fn next(self) -> VoiceIn {
        match self {
            VoiceIn::Auto => VoiceIn::Line,
            VoiceIn::Line => VoiceIn::Usb,
            VoiceIn::Usb => VoiceIn::Auto,
        }
    }

    /// For the render loop.
    pub fn code(self) -> u8 {
        self as u8
    }
}

fn expression_cc() -> u8 {
    11
}

fn yes() -> bool {
    true
}

impl Default for Global {
    fn default() -> Global {
        Global { line_db: 0.0, limiter: true, boost_db: 0.0, pedals: Vec::new(), eq: [0.0; 3], devices: None, fx: Fx::default(), racks: default_racks(), rack_kept: Vec::new(), expression_cc: 11, light: false, text_size: 0, scenes: false, clock_out: true, autosave: true, save_mode: None, aux_device: aux_device(), aux_channel: aux_channel(), voice_in: VoiceIn::Auto, midi_roles: Vec::new(), follow_pc: false, patches: Vec::new(), simple: false, notes_songs: Vec::new(), sequencer: false, hide_help: false, keybed_aux: false, pads_on: None, pads: PadPerform::default(), footswitch_reversed: false, chord_detect: false, tempo_source: TempoSource::Line, hpf_hz: 0, mono: MonoMode::Off }
    }
}

impl Global {
    pub fn path(sounds_dir: &Path) -> PathBuf {
        sounds_dir.with_file_name("global.json")
    }

    /// The saved global layer, or the defaults (also for an unreadable file: the show goes on).
    pub fn load(sounds_dir: &Path) -> Global {
        Global::load_checked(sounds_dir).unwrap_or_default()
    }

    /// The saved global layer (or its backup when the file can't be read), the defaults when
    /// there is no file yet, and an error when neither file reads: then saving it would write
    /// the defaults over the learned pedals, EQ and devices.
    pub fn load_checked(sounds_dir: &Path) -> Result<Global, String> {
        let p = Global::path(sounds_dir);
        let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display())).and_then(|b| serde_json::from_slice::<Global>(&b).map_err(|e| format!("{}: {e}", p.display())));
        match read(&p) {
            Ok(g) => Ok(g),
            Err(_) if !p.exists() && !backup(&p).exists() => Ok(Global::default()),
            Err(e) => read(&backup(&p)).map_err(|_| e),
        }
    }

    /// How song edits are kept: `save_mode`, or for an older file what `autosave` says.
    pub fn save_mode(&self) -> SaveMode {
        self.save_mode.unwrap_or(if self.autosave { SaveMode::Auto } else { SaveMode::Manual })
    }

    /// Sets `save_mode`, and `autosave` as an older lived should read it.
    pub fn set_save_mode(&mut self, m: SaveMode) {
        self.save_mode = Some(m);
        self.autosave = m == SaveMode::Auto;
    }

    pub fn save(&self, sounds_dir: &Path) -> Result<(), String> {
        let p = Global::path(sounds_dir);
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        save_keeping(&p, &bytes, |b| serde_json::from_slice::<Global>(b).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A global.json from a later version, with a touch, a control target and a pedal action this
    /// version does not know: those are left out (the touch falls back to Normal), and the rest of
    /// the file loads instead of the defaults.
    #[test]
    fn a_global_file_with_values_from_a_later_version_still_loads() {
        let d = dir("global-later");
        let sounds = d.join("sounds");
        std::fs::write(
            Global::path(&sounds),
            r#"{"line_db": -4.0,
                "pedals": [{"msg": [176, 64], "tap": "looper"}, {"msg": [176, 67], "tap": "next_step"}],
                "midi_roles": [{"name": "Keystation", "roles": ["keys"],
                                "shape": {"touch": "feather", "transpose": 12},
                                "maps": [{"channel": 1, "num": 20, "target": "looper"},
                                         {"channel": 1, "num": 21, "target": "panic"}]}]}"#,
        )
        .unwrap();
        let g = Global::load_checked(&sounds).expect("the file loads");
        assert_eq!(g.line_db, -4.0);
        assert_eq!(g.pedals.len(), 1);
        assert_eq!(g.pedals[0].tap, crate::pedals::Action::NextStep);
        let k = &g.midi_roles[0];
        assert_eq!(k.shape.touch, crate::midi::Touch::Normal);
        assert_eq!(k.shape.transpose, 12);
        assert_eq!(k.maps.len(), 1);
        assert_eq!(k.maps[0].target, crate::midi::Target::Panic);
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rig-sounds-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_save_mode_comes_from_autosave_in_older_files_and_reads_back() {
        let d = dir("save-mode");
        let read = |json: &str| {
            std::fs::write(Global::path(&d.join("sounds")), json).unwrap();
            Global::load_checked(&d.join("sounds")).unwrap().save_mode()
        };
        assert_eq!(read("{}"), SaveMode::Auto);
        assert_eq!(read(r#"{"autosave": true}"#), SaveMode::Auto);
        assert_eq!(read(r#"{"autosave": false}"#), SaveMode::Manual);
        assert_eq!(read(r#"{"autosave": true, "save_mode": "locked"}"#), SaveMode::Locked);
        let mut g = Global::default();
        g.set_save_mode(SaveMode::Locked);
        g.save(&d.join("sounds")).unwrap();
        let back = Global::load_checked(&d.join("sounds")).unwrap();
        assert_eq!((back.save_mode(), back.autosave), (SaveMode::Locked, false));
    }

    #[test]
    fn a_damaged_song_file_falls_back_to_its_backup() {
        let d = dir("bak");
        let mut s = SongSounds::new("g1", "Song");
        s.transpose = 2;
        save(&d, &s).unwrap();
        s.transpose = 3;
        save(&d, &s).unwrap(); // the first save is the backup now
        std::fs::write(path(&d, "g1"), b"{ half a fil").unwrap();
        assert_eq!(load(&d, "g1", "Song").unwrap().transpose, 2);
        std::fs::write(backup(&path(&d, "g1")), b"also bad").unwrap();
        assert!(load(&d, "g1", "Song").is_err(), "neither reads: an error, not an empty song");
    }

    #[test]
    fn a_damaged_global_file_is_an_error_not_the_defaults() {
        let d = dir("global").join("sounds");
        assert!(Global::load_checked(&d).is_ok(), "no file yet: the defaults");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(Global::path(&d), b"{ nope").unwrap();
        assert!(Global::load_checked(&d).is_err());
        let g = Global { eq: [1.0, 2.0, 3.0], ..Global::default() };
        g.save(&d).unwrap(); // the damaged file is not kept as the backup
        let g2 = Global { eq: [4.0, 5.0, 6.0], ..Global::default() };
        g2.save(&d).unwrap();
        std::fs::write(Global::path(&d), b"{ nope").unwrap();
        assert_eq!(Global::load_checked(&d).unwrap().eq, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn interrupted_writes_are_swept() {
        let d = dir("sweep");
        std::fs::write(d.join("s1.json.tmp4242"), b"x").unwrap();
        std::fs::write(d.join("s1.json"), b"{}").unwrap();
        sweep_temp(&d);
        assert!(!d.join("s1.json.tmp4242").exists());
        assert!(d.join("s1.json").exists());
    }

    fn seq(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_step_without_sounds_plays_the_nearest_earlier_one() {
        let mut s = SongSounds::new("g", "Song");
        let q = seq(&["intro", "verse", "chorus", "verse", "solo"]);
        assert_eq!(s.source_step(&q, 2), None);
        s.steps.insert("verse".into(), StepSounds::default());
        assert_eq!(s.source_step(&q, 0), Some("verse"), "nothing earlier: the first later one");
        assert_eq!(s.source_step(&q, 2), Some("verse"));
        s.steps.insert("chorus".into(), StepSounds::default());
        assert_eq!(s.source_step(&q, 3), Some("verse"), "a repeated step is itself");
        assert_eq!(s.source_step(&q, 4), Some("verse"), "the nearest earlier: the repeated verse");
        assert_eq!(s.source_step(&q, 2), Some("chorus"));
    }

    #[test]
    fn a_step_can_play_the_same_sounds_as_any_step_of_the_song() {
        // Ours (2026-12-08): some steps play the sounds of a step set up earlier.
        let mut s = SongSounds::new("g", "Song");
        let q = seq(&["verse", "chorus", "bridge", "chorus2", "outro"]);
        s.steps.insert("verse".into(), StepSounds::default());
        s.steps.insert("chorus".into(), StepSounds::default());
        s.steps.insert("bridge".into(), StepSounds::default());
        assert_eq!(s.source_step(&q, 3), Some("bridge"), "nearest earlier");
        s.same.insert("chorus2".into(), "chorus".into());
        assert_eq!(s.source_step(&q, 3), Some("chorus"));
        assert_eq!(s.source_step(&q, 4), Some("chorus"), "a step after it follows what it plays");
        s.same.insert("outro".into(), "gone".into());
        assert_eq!(s.source_step(&q, 4), Some("chorus"), "a link to a step without sounds is ignored");
    }

    #[test]
    fn zone_and_transpose_map_notes() {
        let mut l = Layer::new("sd88me - VST - JN-106");
        assert_eq!(l.name, "JN-106");
        l.lo = 48;
        l.hi = 59;
        l.transpose = 12;
        assert_eq!(l.map_note(47), None);
        assert_eq!(l.map_note(48), Some(60));
        assert_eq!(l.map_note(60), None);
        l.hi = 127;
        l.transpose = 12;
        assert_eq!(l.map_note(120), None, "past 127");
    }

    #[test]
    fn gain_follows_level_and_mute() {
        let mut l = Layer::new("x");
        assert_eq!(l.gain(), 1.0);
        l.level_db = -6.0;
        assert!((l.gain() - 0.501).abs() < 0.001);
        l.mute = true;
        assert_eq!(l.gain(), 0.0);
    }

    #[test]
    fn scene_ii_starts_as_scene_i_and_keeps_its_own_mutes() {
        let mut st = StepSounds::default();
        st.layers.push(Layer::new("a"));
        st.layers.push(Layer { mute: true, ..Layer::new("b") });
        st.add_scene_ii();
        assert!(st.scene_ii);
        assert_eq!(st.layers.iter().map(|l| l.mute_ii).collect::<Vec<_>>(), [false, true]);
        st.layers[0].mute_ii = true;
        st.layers[1].mute_ii = false;
        st.add_scene_ii(); // a second time changes nothing
        assert!(st.layers[0].mute_ii && !st.layers[1].mute_ii);
        assert_eq!(st.layers[0].on_scene(true).gain(), 0.0);
        assert_eq!(st.layers[0].on_scene(false).gain(), 1.0);
    }

    #[test]
    fn a_step_without_scene_ii_plays_scene_i_when_asked_for_ii() {
        let mut st = StepSounds::default();
        st.layers.push(Layer { mute_ii: true, ..Layer::new("a") });
        let json = serde_json::to_string(&StepSounds::default()).unwrap();
        assert!(!json.contains("scene_ii"), "{json}");
    }

    #[test]
    fn files_round_trip_and_a_missing_one_is_empty() {
        let dir = std::env::temp_dir().join(format!("rig-sounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = load(&dir, "abc/1", "Song").unwrap();
        assert!(s.steps.is_empty());
        let mut st = StepSounds::default();
        let mut l = Layer::new("sd88me - VST - JN-106");
        l.state = PluginState { program: 3, chunk: Some(vec![1, 2, 3]), params: vec![(0, 0.5)] };
        st.layers.push(l);
        s.steps.insert("verse".into(), st);
        save(&dir, &s).unwrap();
        assert!(path(&dir, "abc/1").ends_with("abc_1.json"));
        assert_eq!(load(&dir, "abc/1", "Song").unwrap(), s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_file_without_optional_fields_reads() {
        let j = r#"{"format":1,"song_id":"g","steps":{"v":{"layers":[{"name":"P","plugin":"p"}]}}}"#;
        let s: SongSounds = serde_json::from_str(j).unwrap();
        let l = &s.steps["v"].layers[0];
        assert_eq!((l.lo, l.hi, l.transpose, l.mute), (0, 127, 0, false));
    }

    #[test]
    fn a_quick_page_holds_one_parameter_per_qlink_and_empties_away() {
        let mut l = Layer::new("Piano");
        assert!(!l.has_quick());
        assert!(l.toggle_quick(1, 7));
        assert!(l.toggle_quick(2, 3));
        assert_eq!((l.quick_param(0), l.quick_param(1), l.quick_param(2)), (None, Some(7), Some(3)));
        assert!(l.toggle_quick(1, 9), "another parameter replaces it");
        assert_eq!(l.quick_param(1), Some(9));
        assert!(!l.toggle_quick(1, 9));
        assert!(!l.toggle_quick(2, 3));
        assert!(l.quick.is_empty(), "nothing left: no quick page");
        assert!(!l.toggle_quick(4, 1), "four Q-Links only");
        let json = serde_json::to_string(&Layer::new("Piano")).unwrap();
        assert!(!json.contains("quick"), "{json}");
    }

    #[test]
    fn perform_knobs_pin_free_and_follow_removed_layers() {
        let mut st = StepSounds { layers: vec![Layer::new("A"), Layer::new("B")], ..Default::default() };
        let k = |layer, param| PerformKnob::new(layer, param, "x");
        assert!(st.pin(1, k(1, 7)));
        assert!(st.pin(0, k(0, 3)));
        assert_eq!(st.perform_knob(1).map(|p| p.param), Some(7));
        assert!(!st.pin(1, k(1, 7)), "the same parameter again frees it");
        assert!(st.perform_knob(1).is_none());
        st.pin(2, k(1, 9));
        st.remove_layer(0);
        assert!(st.perform_knob(0).is_none(), "its layer is gone");
        assert_eq!(st.perform_knob(2).map(|p| p.layer), Some(0), "layer B moved up");
        let back: StepSounds = serde_json::from_str(r#"{"layers":[]}"#).unwrap();
        assert!(back.perform.is_empty(), "files from before have none");
    }

    #[test]
    fn a_moved_sound_takes_its_perform_qlinks_along() {
        let mut st = StepSounds { layers: vec![Layer::new("A"), Layer::new("B"), Layer::new("C")], ..Default::default() };
        st.pin(0, PerformKnob::new(0, 1, "a"));
        st.pin(1, PerformKnob::new(2, 2, "c"));
        st.pin(1, PerformKnob::new(1, 3, "b"));
        st.move_layer(0, 2);
        let names: Vec<&str> = st.layers.iter().map(|l| l.plugin.as_str()).collect();
        assert_eq!(names, ["B", "C", "A"]);
        assert_eq!(st.perform_knob(0).map(|k| k.layer), Some(2), "A's Q-Link follows A");
        assert_eq!(st.perform_knob(1).unwrap().targets(), vec![Target { layer: 1, param: 2 }, Target { layer: 0, param: 3 }]);
        st.move_layer(2, 0);
        let names: Vec<&str> = st.layers.iter().map(|l| l.plugin.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"], "and back");
        assert_eq!(st.perform_knob(0).map(|k| k.layer), Some(0));
        st.move_layer(1, 9);
        assert_eq!(st.layers[2].plugin, "B", "past the end: last");
        st.move_layer(7, 0);
        assert_eq!(st.layers[0].plugin, "A", "no such sound: nothing moves");
    }

    #[test]
    fn a_second_parameter_makes_a_macro_and_keep_is_per_qlink() {
        let mut st = StepSounds { layers: vec![Layer::new("A"), Layer::new("B")], ..Default::default() };
        let k = |layer, param| PerformKnob::new(layer, param, "x");
        st.pin(0, k(0, 3));
        assert!(st.pin(0, k(1, 5)), "a second parameter joins");
        assert_eq!(st.perform_knob(0).unwrap().targets(), vec![Target { layer: 0, param: 3 }, Target { layer: 1, param: 5 }]);
        assert!(st.toggle_keep(0));
        assert!(!st.toggle_keep(2), "a free Q-Link keeps nothing");
        // Taking the first off leaves the second in charge, keep and all.
        assert!(!st.pin(0, k(0, 3)));
        let p = st.perform_knob(0).unwrap();
        assert_eq!((p.layer, p.param, p.keep, p.more.len()), (1, 5, true, 0));
        // Removing a layer takes its part of a macro along.
        st.pin(0, k(0, 1));
        st.remove_layer(1);
        let p = st.perform_knob(0).unwrap();
        assert_eq!(p.targets(), vec![Target { layer: 0, param: 1 }]);
        // Old files (no more, no keep) still read.
        let old: PerformKnob = serde_json::from_str(r#"{"layer":0,"param":2,"name":"Drive"}"#).unwrap();
        assert_eq!(old, PerformKnob::new(0, 2, "Drive"));
    }

    #[test]
    fn perform_q_link_morphs_from_before_move_to_their_sounds() {
        let json = r#"{"layers":[{"name":"A","plugin":"A"},{"name":"B","plugin":"B"}],
            "perform":[{"layer":0,"param":2,"name":"Cutoff","more":[{"layer":1,"param":5}],"source":"expression","ranges":[[0.1,0.9],[0.5,0.0]]}]}"#;
        let mut st: StepSounds = serde_json::from_str(json).unwrap();
        assert!(st.migrate_morphs());
        assert_eq!(st.layers[0].morphs, vec![Morph { source: MorphSource::Expression, on: MorphOn::Sound, param: 2, from: 0.1, to: 0.9 }]);
        assert_eq!(st.layers[1].morphs[0].param, 5);
        let p = st.perform_knob(0).unwrap();
        assert!(p.source.is_none() && p.ranges.is_empty(), "the Q-Link keeps its parameters only");
        assert!(!st.migrate_morphs(), "once");
        assert!(st.has_morphs(MorphSource::Expression) && !st.has_morphs(MorphSource::Wheel));
    }

    #[test]
    fn morphs_read_and_write_plainly() {
        let m = Morph { source: MorphSource::Knob(2), on: MorphOn::Rack(1), param: 8, from: 0.2, to: 0.6 };
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, r#"{"source":{"knob":2},"on":{"rack":1},"param":8,"from":0.2,"to":0.6}"#);
        let plain: Morph = serde_json::from_str(r#"{"source":"wheel","param":3,"from":0,"to":1}"#).unwrap();
        assert_eq!(plain.on, MorphOn::Sound);
        assert!((plain.at(0.25) - 0.25).abs() < 1e-6);
        assert_eq!(MorphSource::from_label("q4"), Some(MorphSource::Knob(4)));
        let cc = MorphSource::Cc { port: 2, cc: 11 };
        assert_eq!(MorphSource::from_label(&cc.label()), Some(cc));
        assert_eq!(serde_json::to_string(&cc).unwrap(), r#"{"cc":{"port":2,"cc":11}}"#);
        assert_eq!(MorphSource::from_label("cc2.200"), None);
        assert_eq!(MorphSource::ALL.iter().map(|s| s.index()).collect::<Vec<_>>(), (0..SOURCES).collect::<Vec<_>>());
        let mut l = vec![m];
        set_morph(&mut l, MorphSource::Knob(2), MorphOn::Rack(1), 8, 0.9, 0.2);
        assert_eq!(l.len(), 1, "the same morph: its end moves, its start stays");
        prune_morphs(&mut l);
        assert!(l.is_empty(), "start = end moves nothing");
    }

    #[test]
    fn an_sdk_package_with_only_mpc_plugin_json_is_an_effect() {
        // Seen 2026-12-13: Dragonfly Hall/Plate carry mpc-plugin.json and no plugin.json.
        let d = std::env::temp_dir().join(format!("mpc-plugin-json-{}", std::process::id()));
        let put = |name: &str, file: &str, json: &str| {
            std::fs::create_dir_all(d.join(name)).unwrap();
            std::fs::write(d.join(name).join(file), json).unwrap();
        };
        put("Hall", "mpc-plugin.json", r#"{"kind": "effect", "numInputs": 2}"#);
        put("Synth", "mpc-plugin.json", r#"{"kind": "instrument", "numInputs": 0}"#);
        put("Both", "plugin.json", r#"{"kind": "instrument"}"#);
        put("Both", "mpc-plugin.json", r#"{"kind": "effect"}"#);
        assert!(is_effect(&d, "Hall"));
        assert!(!is_effect(&d, "Synth"));
        assert!(!is_effect(&d, "Both"), "plugin.json wins");
        assert!(!takes_line_in(&d, "Hall"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_instrument_with_audio_in_takes_the_line_in() {
        let d = std::env::temp_dir().join(format!("takes-line-in-{}", std::process::id()));
        let put = |name: &str, json: &str| {
            std::fs::create_dir_all(d.join(name)).unwrap();
            std::fs::write(d.join(name).join("plugin.json"), json).unwrap();
        };
        put("Vocoder", r#"{"kind": "instrument", "numInputs": 2}"#);
        put("Synth", r#"{"kind": "instrument", "numInputs": 0}"#);
        put("Effect", r#"{"kind": "effect", "numInputs": 2}"#);
        assert!(takes_line_in(&d, "Vocoder"));
        assert!(!takes_line_in(&d, "Synth"));
        assert!(!takes_line_in(&d, "Effect"));
        assert!(!takes_line_in(&d, "Missing"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn songs_save_the_neutral_song_id() {
        let s = SongSounds::new("g", "t");
        let back = serde_json::to_string(&s).unwrap();
        assert!(back.contains(r#""song_id":"g""#), "{back}");
        let g: Global = serde_json::from_str("{}").unwrap();
        assert!(g.clock_out, "on by default");
    }
}

#[cfg(test)]
mod tempo_tests {
    use super::*;

    #[test]
    fn a_step_keeps_the_tempo_setting_of_the_step_before() {
        let mut s = SongSounds::new("s", "S");
        let seq: Vec<String> = ["intro", "verse", "chorus", "verse", "outro"].iter().map(|x| x.to_string()).collect();
        assert_eq!(s.tempo_at(&seq, 2), StepTempo::Song);
        s.tempo.insert("verse".into(), StepTempo::Follow);
        s.tempo.insert("outro".into(), StepTempo::Song);
        assert_eq!(s.tempo_at(&seq, 0), StepTempo::Song);
        assert_eq!(s.tempo_at(&seq, 1), StepTempo::Follow);
        assert_eq!(s.tempo_at(&seq, 2), StepTempo::Follow, "the chorus follows on");
        assert_eq!(s.tempo_at(&seq, 4), StepTempo::Song);
        assert_eq!(s.tempo_at(&seq, 9), StepTempo::Song, "past the end: the last step's");
    }
}

/// MPC OS's Pad Perform types (Reported, docs/pads.md): what each pad plays while the pads
/// play notes. Ours (2026-12-13), after MPC OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadKind {
    /// A semitone a pad.
    #[default]
    Chromatic,
    /// A scale degree a pad.
    Notes,
    /// A chord of the scale on each degree (`PadChord`).
    Chords,
    /// A chord of any shape on each degree (`ChromaticChord`), in or out of the key.
    ChromaticChords,
}

impl PadKind {
    pub const ALL: [PadKind; 4] = [PadKind::Chromatic, PadKind::Notes, PadKind::Chords, PadKind::ChromaticChords];

    pub fn label(self) -> &'static str {
        match self {
            PadKind::Chromatic => "Chromatic",
            PadKind::Notes => "Notes",
            PadKind::Chords => "Chords",
            PadKind::ChromaticChords => "Chromatic chords",
        }
    }

    pub fn chords(self) -> bool {
        matches!(self, PadKind::Chords | PadKind::ChromaticChords)
    }
}

/// Pad Perform's chord types for Chords: scale degrees from the pad's degree (the 7b is a
/// minor seventh above the root, whatever the scale).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadChord {
    /// 1-3-5 (major/minor).
    #[default]
    Triad,
    /// 1-3-5-7 (major7/minor7).
    Seventh,
    /// 1-4-5 (sus4).
    Sus4,
    /// 1-3-5-7b (dominant).
    Dominant,
    /// 1-2-5 (sus2).
    Sus2,
}

impl PadChord {
    pub const ALL: [PadChord; 5] = [PadChord::Triad, PadChord::Seventh, PadChord::Sus4, PadChord::Dominant, PadChord::Sus2];

    pub fn label(self) -> &'static str {
        match self {
            PadChord::Triad => "1-3-5",
            PadChord::Seventh => "1-3-5-7",
            PadChord::Sus4 => "1-4-5",
            PadChord::Dominant => "1-3-5-7b",
            PadChord::Sus2 => "1-2-5",
        }
    }

    /// Scale degrees above the pad's, and semitones above its root.
    pub fn shape(self) -> (&'static [u8], &'static [u8]) {
        match self {
            PadChord::Triad => (&[0, 2, 4], &[]),
            PadChord::Seventh => (&[0, 2, 4, 6], &[]),
            PadChord::Sus4 => (&[0, 3, 4], &[]),
            PadChord::Dominant => (&[0, 2, 4], &[10]),
            PadChord::Sus2 => (&[0, 1, 4], &[]),
        }
    }
}

/// Pad Perform's chord types for Chromatic Chords: a fixed shape on each pad's root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChromaticChord {
    #[default]
    Major,
    Minor,
    Sus2,
    Sus4,
    Major7,
    Minor7,
    Major9,
    Minor9,
    Augmented,
    Diminished,
}

impl ChromaticChord {
    pub const ALL: [ChromaticChord; 10] = [
        ChromaticChord::Major,
        ChromaticChord::Minor,
        ChromaticChord::Sus2,
        ChromaticChord::Sus4,
        ChromaticChord::Major7,
        ChromaticChord::Minor7,
        ChromaticChord::Major9,
        ChromaticChord::Minor9,
        ChromaticChord::Augmented,
        ChromaticChord::Diminished,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ChromaticChord::Major => "Major",
            ChromaticChord::Minor => "Minor",
            ChromaticChord::Sus2 => "Sus2",
            ChromaticChord::Sus4 => "Sus4",
            ChromaticChord::Major7 => "Major7",
            ChromaticChord::Minor7 => "Minor7",
            ChromaticChord::Major9 => "Major9",
            ChromaticChord::Minor9 => "Minor9",
            ChromaticChord::Augmented => "Augmented",
            ChromaticChord::Diminished => "Diminished",
        }
    }

    /// Semitones above the root (the root itself not listed).
    pub fn semitones(self) -> &'static [u8] {
        match self {
            ChromaticChord::Major => &[4, 7],
            ChromaticChord::Minor => &[3, 7],
            ChromaticChord::Sus2 => &[2, 7],
            ChromaticChord::Sus4 => &[5, 7],
            ChromaticChord::Major7 => &[4, 7, 11],
            ChromaticChord::Minor7 => &[3, 7, 10],
            ChromaticChord::Major9 => &[4, 7, 11, 14],
            ChromaticChord::Minor9 => &[3, 7, 10, 14],
            ChromaticChord::Augmented => &[4, 8],
            ChromaticChord::Diminished => &[3, 6],
        }
    }
}

/// The pads' Pad Perform settings (the PADS window): type, root, scale, octave and chords.
/// Ours (2026-12-13), after MPC OS's Pad Perform window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PadPerform {
    pub kind: PadKind,
    /// The root's pitch class (0 = C); None: the song's key (C without one).
    pub root: Option<u8>,
    /// `Key`: the song key's own (major or natural minor; major with no key).
    pub scale: crate::harmony::Scale,
    /// Octaves from the default (pad 1 of bank A is the root in MIDI 24's octave), -2..=4.
    pub octave: i8,
    pub chord: PadChord,
    pub chromatic_chord: ChromaticChord,
}

impl PadPerform {
    pub fn is_default(&self) -> bool {
        *self == PadPerform::default()
    }
}

/// One step on in `all` from `now`, `delta` places (wrapping).
pub fn cycle<T: Copy + PartialEq>(all: &[T], now: T, delta: i32) -> T {
    let i = all.iter().position(|&x| x == now).unwrap_or(0) as i32;
    all[(i + delta).rem_euclid(all.len() as i32) as usize]
}
