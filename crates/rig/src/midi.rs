// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI layers: a sound that plays another instrument over MIDI (a MIDI out layer), and where a
//! layer takes its notes from (the MPC's keys, the aux keyboard, or a MIDI device and channel).
//!
//! Ours (2026-12-09): imported programs' aux keyboard layers, an external synth and an external
//! keyboard are all handled the same, generic way. Devices are kept by name, not by port number,
//! so a USB keyboard that comes back on another port still plays its layers.

use serde::{Deserialize, Serialize};

/// The DIN port pair (MIDI IN and MIDI OUT on the back), as devices name it.
pub const DIN: &str = "MIDI";
/// The aux keyboard's channel unless set (a common aux keyboard channel). Ours.
pub const AUX_CHANNEL: u8 = 1;

/// What a MIDI device is for in the rig (the Rig page, `docs/midi.md`). Ours, 2026-12-09: one
/// device can have several; the aux keyboard is `Global::aux_device`, shown as a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Plays what the MPC's keys play (an 88-key keyboard as the main keys).
    Keys,
    /// The aux keyboard: plays the sounds marked AUX.
    Aux,
    /// A pedal or footswitch box: its messages are pedal actions, never notes for sounds.
    Pedals,
    /// Knobs and faders: its controllers move morphs and are learned.
    Controller,
    /// An instrument that MIDI out layers play.
    Sound,
    /// Gets the MIDI clock and start/stop.
    Clock,
}

/// Every role, in screen order.
pub const ROLES: [Role; 6] = [Role::Keys, Role::Aux, Role::Pedals, Role::Controller, Role::Sound, Role::Clock];

impl Role {
    /// As the screen and the control socket name it.
    pub fn name(self) -> &'static str {
        match self {
            Role::Keys => "keys",
            Role::Aux => "aux",
            Role::Pedals => "pedals",
            Role::Controller => "controller",
            Role::Sound => "sound",
            Role::Clock => "clock",
        }
    }

    pub fn from_name(n: &str) -> Option<Role> {
        ROLES.into_iter().find(|r| r.name() == n)
    }

    /// Needs the device's input (else its output).
    pub fn is_input(self) -> bool {
        matches!(self, Role::Keys | Role::Aux | Role::Pedals | Role::Controller)
    }
}

/// A device's roles as the player set them, kept by its name (`Global::midi_roles`), with its
/// profile: how its notes and pedals come in, whether it gets start/stop, and its controls.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeviceRoles {
    pub name: String,
    #[serde(deserialize_with = "known_roles")]
    pub roles: Vec<Role>,
    #[serde(default, skip_serializing_if = "Shape::is_default")]
    pub shape: Shape,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "known")]
    pub maps: Vec<ControlMap>,
}

/// A device's roles as read from global.json, without the ones this version does not know (a
/// role a later version added): those are left out, logged, so the rest of the rig still loads.
/// Saving again drops them. Ours, 2026-12-10.
fn known_roles<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Role>, D::Error> {
    Ok(Vec::<String>::deserialize(d)?
        .into_iter()
        .filter_map(|n| {
            let r = Role::from_name(&n);
            if r.is_none() {
                eprintln!("MIDI device role {n:?} is not known to this version, left out");
            }
            r
        })
        .collect())
}

/// A keyboard's touch, for every sound it plays (the layers keep their own curve on top).
/// Ours, 2026-12-10: Fixed plays every note at `FIXED_VELOCITY`, for organ-style playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Touch {
    Soft,
    #[default]
    Normal,
    Hard,
    Fixed,
}

pub const FIXED_VELOCITY: u8 = 100;
pub const TOUCHES: [Touch; 4] = [Touch::Soft, Touch::Normal, Touch::Hard, Touch::Fixed];

impl Touch {
    pub fn map(self, v: u8) -> u8 {
        match self {
            Touch::Soft => crate::sounds::Curve::Soft.map(v),
            Touch::Normal => v,
            Touch::Hard => crate::sounds::Curve::Hard.map(v),
            Touch::Fixed => FIXED_VELOCITY,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Touch::Soft => "soft",
            Touch::Normal => "normal",
            Touch::Hard => "hard",
            Touch::Fixed => "fixed",
        }
    }

    pub fn from_name(n: &str) -> Option<Touch> {
        TOUCHES.into_iter().find(|t| t.name() == n)
    }
}

/// A touch a later version added reads as Normal (logged), so the rest of global.json loads.
impl<'de> Deserialize<'de> for Touch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Touch, D::Error> {
        let n = String::deserialize(d)?;
        Ok(Touch::from_name(&n).unwrap_or_else(|| {
            eprintln!("touch {n:?} is not known to this version, Normal instead");
            Touch::Normal
        }))
    }
}

/// The entries of a list in global.json that this version can read: an entry naming something
/// a later version added (a control target, a pedal action) is left out and logged, so the rest
/// loads. Saving again drops it. Ours, 2026-12-11.
pub(crate) fn known<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?
        .into_iter()
        .filter_map(|v| match serde_json::from_value::<T>(v.clone()) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("left out of global.json, not known to this version ({e}): {v}");
                None
            }
        })
        .collect())
}

/// How a device's MIDI comes in and what it is sent (the device sheet on the Rig page).
/// Ours, 2026-12-10: a big keyboard's octave and touch, a sustain pedal's polarity and whether
/// it is a switch or half-damper, and whether a clock device follows start/stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    /// Semitones added to every note it plays, -36..=36.
    pub transpose: i8,
    pub touch: Touch,
    /// The sustain pedal reads the wrong way round (down = off), as some pedals do on some keyboards.
    pub sustain_invert: bool,
    /// The sustain pedal's values go through as they are (a continuous pedal); off: down or up only.
    pub half_damper: bool,
    /// Gets start, stop and continue with the clock; off: the clock alone, so a drum machine
    /// or delay follows the tempo without being started.
    pub transport: bool,
    /// How many keys it has (`KEY_SIZES`), 0 not set: the screen's keyboards draw its range
    /// for the sounds it plays (`Shape::key_range`). Ours, 2026-12-11.
    pub keys: u8,
}

/// The key counts the device sheet offers (0: not set).
pub const KEY_SIZES: [u8; 8] = [0, 25, 37, 49, 61, 73, 76, 88];

impl Default for Shape {
    fn default() -> Shape {
        Shape { transpose: 0, touch: Touch::Normal, sustain_invert: false, half_damper: true, transport: true, keys: 0 }
    }
}

impl Shape {
    /// The notes its keys play, lowest and highest, after its transpose; None when its size is
    /// not set. Reported: the usual layouts at their default octave (73 and 76 keys from E, as
    /// on a typical 73-key stage piano; 88 from A0); a keyboard's own octave buttons are not seen.
    pub fn key_range(&self) -> Option<(u8, u8)> {
        let (lo, hi): (i16, i16) = match self.keys {
            25 => (48, 72),
            37 => (48, 84),
            49 => (36, 84),
            61 => (36, 96),
            73 => (28, 100),
            76 => (28, 103),
            88 => (21, 108),
            _ => return None,
        };
        let t = self.transpose as i16;
        Some(((lo + t).clamp(0, 127) as u8, (hi + t).clamp(0, 127) as u8))
    }

    pub fn is_default(&self) -> bool {
        *self == Shape::default()
    }

    /// Message `m` as the sounds should hear it; None when a note moves off the keyboard.
    pub fn apply(&self, m: [u8; 3]) -> Option<[u8; 3]> {
        let mut m = m;
        match m[0] & 0xF0 {
            0x80 | 0x90 | 0xA0 => {
                let n = m[1] as i16 + self.transpose as i16;
                if !(0..=127).contains(&n) {
                    return None;
                }
                m[1] = n as u8;
                if m[0] & 0xF0 == 0x90 && m[2] > 0 {
                    m[2] = self.touch.map(m[2]).max(1);
                }
            }
            0xB0 if m[1] == 64 => {
                if self.sustain_invert {
                    m[2] = 127 - m[2].min(127);
                }
                if !self.half_damper {
                    m[2] = if m[2] >= 64 { 127 } else { 0 };
                }
            }
            _ => {}
        }
        Some(m)
    }
}

/// What a learned control does (`ControlMap`). Ours, 2026-12-10: the set's moves, the panel's
/// switches, and the levels a player rides on stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Action(crate::pedals::Action),
    /// All notes off everywhere, as the top bar's PANIC.
    Panic,
    /// A Perform Q-Link, 1-4: what is pinned on it, or its morphs.
    Perform(u8),
    /// A sound of the step's level, 1-8 (the mixer's fader).
    Level(u8),
}

impl Target {
    /// Every target, in screen order.
    pub fn all() -> Vec<Target> {
        use crate::pedals::Action::*;
        let mut v: Vec<Target> = [NextStep, PrevStep, NextSong, PrevSong, Scene, Rotary].into_iter().map(Target::Action).collect();
        v.push(Target::Panic);
        v.extend((1..=4).map(Target::Perform));
        v.extend((1..=8).map(Target::Level));
        v
    }

    /// As saved and as the screen sends it: "next_step", "panic", "perform1", "level3".
    pub fn name(self) -> String {
        match self {
            Target::Action(a) => a.name().into(),
            Target::Panic => "panic".into(),
            Target::Perform(k) => format!("perform{k}"),
            Target::Level(l) => format!("level{l}"),
        }
    }

    pub fn parse(s: &str) -> Option<Target> {
        if s == "panic" {
            return Some(Target::Panic);
        }
        if let Some(k) = s.strip_prefix("perform").and_then(|k| k.parse().ok()).filter(|k| (1..=4).contains(k)) {
            return Some(Target::Perform(k));
        }
        if let Some(l) = s.strip_prefix("level").and_then(|l| l.parse().ok()).filter(|l| (1..=8).contains(l)) {
            return Some(Target::Level(l));
        }
        crate::pedals::Action::parse(s).map(Target::Action)
    }

    pub fn label(self) -> String {
        match self {
            Target::Action(a) => a.label().into(),
            Target::Panic => "Panic".into(),
            Target::Perform(k) => format!("Perform Q{k}"),
            Target::Level(l) => format!("Sound {l} level"),
        }
    }

    /// Fires once per press (a button), rather than following the control's value.
    pub fn is_press(self) -> bool {
        matches!(self, Target::Action(_) | Target::Panic)
    }
}

impl Serialize for Target {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Target, D::Error> {
        let s = String::deserialize(d)?;
        Target::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown control target {s}")))
    }
}

/// A control of a device learned to a target: a controller or a note (a pad, a button) on a
/// channel (1-16). Ours, 2026-12-10.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlMap {
    pub channel: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note: bool,
    pub num: u8,
    pub target: Target,
}

impl ControlMap {
    /// The control that `m` moved, as a map without a target yet: controllers (not bank select
    /// or the channel-mode messages) and notes.
    pub fn control_of(m: [u8; 3]) -> Option<(u8, bool, u8)> {
        let ch = (m[0] & 0x0F) + 1;
        match m[0] & 0xF0 {
            0xB0 if m[1] != 0 && m[1] != 32 && m[1] < 120 => Some((ch, false, m[1])),
            0x80 | 0x90 => Some((ch, true, m[1])),
            _ => None,
        }
    }

    /// The value `m` gives this control (0-127; a note's velocity, 0 when it ends), or None
    /// when `m` is another control.
    pub fn value(&self, m: [u8; 3]) -> Option<u8> {
        let (ch, note, num) = Self::control_of(m)?;
        if (ch, note, num) != (self.channel, self.note, self.num) {
            return None;
        }
        Some(if m[0] & 0xF0 == 0x80 { 0 } else { m[2] })
    }

    /// "CC 21 · ch 1", "Note 36 · ch 10".
    pub fn control_label(&self) -> String {
        format!("{} {} · ch {}", if self.note { "Note" } else { "CC" }, self.num, self.channel)
    }
}

/// A fader's level in dB for a control's value: 100 is 0 dB, the GM volume curve
/// (40 log10(v/100)), 0 and up to -40 dB is -40 dB, the top +4 dB. Ours.
pub fn fader_db(v: u8) -> f32 {
    if v == 0 {
        return -40.0;
    }
    (40.0 * (v.min(127) as f32 / 100.0).log10()).clamp(-40.0, 12.0)
}

/// A device's roles before the player sets any: DIN is an instrument with the clock, a USB
/// device with an input a controller, one with only an output an instrument.
/// Aux is never a default here (it comes from `Global::aux_device`).
pub fn default_roles(name: &str, input: bool, output: bool) -> Vec<Role> {
    default_roles_for(name, input, output, false)
}

/// As `default_roles`, on an MPC with keys or without (`keyless`: an MPC One, Live or XL). Without
/// keys a USB device with an input is also KEYS, so a keyboard plugged in plays the sounds at once.
/// Ours, 2026-12-13.
pub fn default_roles_for(name: &str, input: bool, output: bool, keyless: bool) -> Vec<Role> {
    if name == DIN {
        return vec![Role::Sound, Role::Clock];
    }
    let mut v = Vec::new();
    if input && keyless {
        v.push(Role::Keys);
    }
    if input {
        v.push(Role::Controller);
    }
    if output && !input {
        v.push(Role::Sound);
    }
    v
}

/// A row of the program-change table (Follow PC): a program, with its bank when set, from one
/// device and channel (empty / 0: any), moves the set to a song's step. Kept by the setlist's
/// song and step ids, so it works in any set that has the song. Ours, 2026-12-10.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Patch {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub channel: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msb: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsb: Option<u8>,
    /// 0-127 on the wire; None until learned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<u8>,
    pub song_id: String,
    /// Empty: the song's first step.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub step_id: String,
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

impl Patch {
    /// It answers `program` with the bank `msb`/`lsb` last sent, from `device` on `channel` (1-16).
    /// A bank byte not heard since lived started (None) matches any: a controller sends its bank
    /// only when it changes, so after a restart its programs come alone. Ours, 2026-12-10.
    pub fn matches(&self, device: &str, channel: u8, msb: Option<u8>, lsb: Option<u8>, program: u8) -> bool {
        self.program == Some(program)
            && (self.device.is_empty() || self.device == device)
            && (self.channel == 0 || self.channel == channel)
            && (self.msb.is_none() || msb.is_none() || self.msb == msb)
            && (self.lsb.is_none() || lsb.is_none() || self.lsb == lsb)
    }

    /// "PC 12 · bank 0/3 · MIDI ch 2", "PC –" before it is learned.
    pub fn label(&self) -> String {
        let mut s = match self.program {
            Some(p) => format!("PC {}", p as u16 + 1),
            None => "PC –".into(),
        };
        match (self.msb, self.lsb) {
            (None, None) => {}
            (m, l) => s += &format!(" · bank {}/{}", m.map_or("–".into(), |v| v.to_string()), l.map_or("–".into(), |v| v.to_string())),
        }
        if !self.device.is_empty() {
            s += &format!(" · {}", self.device);
        }
        if self.channel > 0 {
            s += &format!(" ch {}", self.channel);
        }
        s
    }
}

/// A message as a person reads it on the Rig page: "Note 60 on 100", "CC 64 = 127", with its
/// channel ("· ch 1").
pub fn describe(m: [u8; 3]) -> String {
    let ch = (m[0] & 0x0F) + 1;
    let what = match m[0] & 0xF0 {
        0x90 if m[2] > 0 => format!("Note {} on {}", m[1], m[2]),
        0x80 | 0x90 => format!("Note {} off", m[1]),
        0xA0 => format!("Pressure {} = {}", m[1], m[2]),
        0xB0 => format!("CC {} = {}", m[1], m[2]),
        0xC0 => format!("Program {}", m[1] as u16 + 1),
        0xD0 => format!("Aftertouch {}", m[1]),
        0xE0 => format!("Bend {}", ((m[2] as i32) << 7 | m[1] as i32) - 8192),
        _ => return format!("{:02X}", m[0]),
    };
    format!("{what} · ch {ch}")
}

/// What a MIDI out layer lets through, besides its notes' keys and velocities. All on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pass {
    pub notes: bool,
    /// Controller 64.
    pub sustain: bool,
    pub bend: bool,
    /// Controller 1.
    pub modwheel: bool,
    /// Channel and poly aftertouch.
    pub aftertouch: bool,
    /// Controller 11.
    pub expression: bool,
    /// Every other controller.
    pub other_cc: bool,
}

impl Default for Pass {
    fn default() -> Pass {
        Pass { notes: true, sustain: true, bend: true, modwheel: true, aftertouch: true, expression: true, other_cc: true }
    }
}

/// The switches as the screen and the control socket name them, in screen order.
pub const PASS_NAMES: [&str; 7] = ["notes", "sustain", "bend", "modwheel", "aftertouch", "expression", "other_cc"];

impl Pass {
    pub fn is_all(&self) -> bool {
        *self == Pass::default()
    }

    /// The switches as bits, in `PASS_NAMES` order (bit 0 notes).
    pub fn bits(&self) -> u8 {
        [self.notes, self.sustain, self.bend, self.modwheel, self.aftertouch, self.expression, self.other_cc]
            .iter()
            .enumerate()
            .fold(0, |b, (i, &on)| b | (on as u8) << i)
    }

    pub fn from_bits(b: u8) -> Pass {
        let on = |i: u8| b & (1 << i) != 0;
        Pass { notes: on(0), sustain: on(1), bend: on(2), modwheel: on(3), aftertouch: on(4), expression: on(5), other_cc: on(6) }
    }

    /// Switch `name` (one of `PASS_NAMES`), or None when there is no such switch.
    pub fn get(&self, name: &str) -> Option<bool> {
        let i = PASS_NAMES.iter().position(|&n| n == name)?;
        Some(self.bits() & (1 << i) != 0)
    }

    /// Sets switch `name`; false when there is no such switch.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        let Some(i) = PASS_NAMES.iter().position(|&n| n == name) else { return false };
        let b = if on { self.bits() | 1 << i } else { self.bits() & !(1 << i) };
        *self = Pass::from_bits(b);
        true
    }

    /// Whether a message of this kind gets through (status with any channel, first data byte).
    /// System messages and program changes never do: a layer's own program is the step's.
    pub fn lets(&self, status: u8, d1: u8) -> bool {
        match status & 0xF0 {
            0x80 | 0x90 => self.notes,
            0xA0 | 0xD0 => self.aftertouch,
            0xE0 => self.bend,
            0xB0 => match d1 {
                64 => self.sustain,
                1 => self.modwheel,
                11 => self.expression,
                // Volume is the layer's fader when it sends one; bank select is the step's.
                0 | 32 => false,
                _ => self.other_cc,
            },
            _ => false,
        }
    }
}

/// A MIDI out layer: its notes go to an instrument on a MIDI device instead of a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiOut {
    /// The device, by name (`DIN` for MIDI OUT).
    pub device: String,
    /// 1-16.
    pub channel: u8,
    /// The program it calls up on its step, 0-127 (shown 1-128), with its bank select when the
    /// instrument wants one. Sent only when it changes for that device and channel, so an
    /// instrument is not made to reload what it plays already. None: left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msb: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsb: Option<u8>,
    /// The layer's level goes out as its volume (controller 7). Off: the instrument's own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub volume: bool,
    #[serde(default, skip_serializing_if = "Pass::is_all")]
    pub pass: Pass,
    /// More messages it sends on its step, after its program: settings for the instrument
    /// (controllers as status, number, value). Ours, after Camelot's per-scene device bundles.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "channel_messages")]
    pub send: Vec<[u8; 3]>,
}

/// Whether `m` is a whole channel message: a channel status and data bytes under 128 (the
/// bytes it has; a program change's third is not sent).
pub fn is_channel_message(m: [u8; 3]) -> bool {
    (0x80..0xF0).contains(&m[0]) && m[1..msg_len(m[0]) as usize].iter().all(|&b| b < 0x80)
}

/// `MidiOut::send` as read from a file, without the messages that are not whole channel
/// messages (a hand edit, or a file from another tool): a data byte of 128 or more would be
/// read by the instrument as a status. Each one dropped is logged.
fn channel_messages<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<[u8; 3]>, D::Error> {
    let raw = Vec::<[i64; 3]>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|r| {
            let m = r.map(|b| u8::try_from(b).unwrap_or(0xFF));
            let ok = r.iter().all(|&b| (0..=0xFF).contains(&b)) && is_channel_message(m);
            if !ok {
                eprintln!("MIDI out layer: setting {r:?} is not a channel message, left out");
            }
            ok.then_some(m)
        })
        .collect())
}

impl Default for MidiOut {
    fn default() -> MidiOut {
        MidiOut { device: DIN.into(), channel: 1, program: None, msb: None, lsb: None, volume: false, pass: Pass::default(), send: Vec::new() }
    }
}

impl MidiOut {
    /// The bank select and program change it sends on its step, in order (empty without one).
    pub fn program_bytes(&self) -> Vec<[u8; 3]> {
        let ch = self.channel.clamp(1, 16) - 1;
        let mut v = Vec::new();
        if let Some(pc) = self.program {
            if let Some(m) = self.msb {
                v.push([0xB0 | ch, 0, m & 0x7F]);
            }
            if let Some(l) = self.lsb {
                v.push([0xB0 | ch, 32, l & 0x7F]);
            }
            v.push([0xC0 | ch, pc & 0x7F, 0]);
        }
        v
    }

    /// "MIDI · ch 2 · P 12".
    pub fn label(&self) -> String {
        let mut s = format!("{} · ch {}", self.device, self.channel);
        if let Some(p) = self.program {
            s += &format!(" · P {}", p as u16 + 1);
        }
        s
    }
}

/// Controller 7's value for a level in dB (the GM volume curve, 40 log10(v/127)): 0 dB is 127,
/// -60 dB and below 0.
pub fn volume_cc(db: f32) -> u8 {
    if db <= -60.0 {
        return 0;
    }
    (127.0 * 10f32.powf(db.min(0.0) / 40.0)).round().clamp(0.0, 127.0) as u8
}

/// The number of bytes a channel message has.
pub fn msg_len(status: u8) -> u8 {
    if matches!(status & 0xF0, 0xC0 | 0xD0) {
        2
    } else {
        3
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_keyboards_size_gives_its_range_moved_by_its_transpose() {
        assert_eq!(Shape::default().key_range(), None, "not set");
        let stage73 = Shape { keys: 73, ..Shape::default() };
        assert_eq!(stage73.key_range(), Some((28, 100)), "E1 to E7");
        assert_eq!(Shape { keys: 88, ..Shape::default() }.key_range(), Some((21, 108)));
        assert_eq!(Shape { transpose: 12, ..stage73 }.key_range(), Some((40, 112)));
        assert_eq!(Shape { transpose: -36, keys: 88, ..Shape::default() }.key_range(), Some((0, 72)), "clamped to MIDI");
        let old: Shape = serde_json::from_str(r#"{"transpose":-12}"#).unwrap();
        assert_eq!(old.keys, 0, "a profile saved before sizes reads as not set");
    }

    use super::*;

    #[test]
    fn roles_have_names_and_defaults() {
        for r in ROLES {
            assert_eq!(Role::from_name(r.name()), Some(r));
        }
        assert_eq!(default_roles(DIN, true, true), vec![Role::Sound, Role::Clock]);
        assert_eq!(default_roles("Launchkey", true, true), vec![Role::Controller]);
        assert_eq!(default_roles("Prophet", false, true), vec![Role::Sound]);
        assert_eq!(default_roles_for("Launchkey", true, true, true), vec![Role::Keys, Role::Controller], "keyless MPC: a keyboard plays");
        assert_eq!(default_roles_for(DIN, true, true, true), vec![Role::Sound, Role::Clock]);
        assert_eq!(default_roles_for("Prophet", false, true, true), vec![Role::Sound]);
        let d: DeviceRoles = serde_json::from_str(r#"{"name":"FCB","roles":["pedals"]}"#).unwrap();
        assert_eq!(d.roles, vec![Role::Pedals]);
        assert_eq!(describe([0xB0, 64, 127]), "CC 64 = 127 · ch 1");
        let p = Patch { device: "MIDI".into(), channel: 2, msb: None, lsb: Some(3), program: Some(11), song_id: "s".into(), step_id: String::new() };
        assert!(p.matches("MIDI", 2, Some(9), Some(3), 11), "an unset bank byte matches any");
        assert!(p.matches("MIDI", 2, None, None, 11), "so does a bank not heard yet");
        assert!(!p.matches("MIDI", 1, None, Some(3), 11) && !p.matches("KB", 2, None, Some(3), 11) && !p.matches("MIDI", 2, None, Some(4), 11));
        assert_eq!(p.label(), "PC 12 · bank –/3 · MIDI ch 2");
        assert_eq!(describe([0xC1, 11, 0]), "Program 12 · ch 2");
        assert_eq!(describe([0xE0, 0, 64]), "Bend 0 · ch 1");
    }

    #[test]
    fn a_profile_moves_notes_bends_touch_and_turns_the_sustain_pedal() {
        let sh = Shape { transpose: -12, touch: Touch::Fixed, ..Shape::default() };
        assert_eq!(sh.apply([0x90, 60, 30]), Some([0x90, 48, FIXED_VELOCITY]));
        assert_eq!(sh.apply([0x80, 60, 0]), Some([0x80, 48, 0]));
        assert_eq!(sh.apply([0x90, 60, 0]), Some([0x90, 48, 0]), "a note-off by velocity 0 stays one");
        assert_eq!(sh.apply([0x90, 5, 90]), None, "off the bottom");
        let soft = Shape { touch: Touch::Soft, ..Shape::default() };
        assert!(soft.apply([0x90, 60, 40]).unwrap()[2] > 40);
        let ped = Shape { sustain_invert: true, half_damper: false, ..Shape::default() };
        assert_eq!(ped.apply([0xB0, 64, 0]), Some([0xB0, 64, 127]));
        assert_eq!(ped.apply([0xB0, 64, 100]), Some([0xB0, 64, 0]));
        let half = Shape { sustain_invert: true, ..Shape::default() };
        assert_eq!(half.apply([0xB0, 64, 27]), Some([0xB0, 64, 100]));
        assert_eq!(Shape::default().apply([0xB0, 1, 9]), Some([0xB0, 1, 9]));
        let d: DeviceRoles = serde_json::from_str(r#"{"name":"KB88","roles":["keys"]}"#).unwrap();
        assert!(d.shape.is_default() && d.maps.is_empty(), "profiles saved before 2026-12-10 read as plain");
    }

    #[test]
    fn controls_map_to_targets_by_name_and_read_their_values() {
        for t in Target::all() {
            assert_eq!(Target::parse(&t.name()), Some(t), "{t:?}");
        }
        assert_eq!(Target::parse("perform5"), None);
        assert_eq!(Target::parse("level0"), None);
        let m = ControlMap { channel: 1, note: false, num: 21, target: Target::Perform(1) };
        assert_eq!(m.value([0xB0, 21, 77]), Some(77));
        assert_eq!(m.value([0xB1, 21, 77]), None);
        let pad = ControlMap { channel: 10, note: true, num: 36, target: Target::Action(crate::pedals::Action::NextStep) };
        assert_eq!(pad.value([0x99, 36, 90]), Some(90));
        assert_eq!(pad.value([0x89, 36, 64]), Some(0));
        assert_eq!(ControlMap::control_of([0xB0, 0, 3]), None, "bank select is Follow PC's");
        let j = serde_json::to_string(&m).unwrap();
        assert_eq!(j, r#"{"channel":1,"num":21,"target":"perform1"}"#);
        assert_eq!(serde_json::from_str::<ControlMap>(&j).unwrap(), m);
        assert_eq!(fader_db(100), 0.0);
        assert_eq!(fader_db(0), -40.0);
        assert!(fader_db(127) > 4.0 && fader_db(127) < 4.3);
    }

    #[test]
    fn pass_bits_round_trip_and_name_switches() {
        let mut p = Pass::default();
        assert_eq!(p.bits(), 0x7F);
        assert!(p.set("sustain", false));
        assert!(!p.set("nope", false));
        assert_eq!(p.get("sustain"), Some(false));
        assert_eq!(Pass::from_bits(p.bits()), p);
        assert!(!p.lets(0xB3, 64));
        assert!(p.lets(0xB3, 74));
        assert!(!p.lets(0xB0, 0), "bank select is the step's");
        assert!(!p.lets(0xC0, 5), "programs never pass");
        assert!(p.lets(0x90, 60));
    }

    #[test]
    fn program_bytes_bank_first_on_its_channel() {
        let o = MidiOut { channel: 2, program: Some(11), msb: Some(1), lsb: None, ..MidiOut::default() };
        assert_eq!(o.program_bytes(), vec![[0xB1, 0, 1], [0xC1, 11, 0]]);
        assert!(MidiOut::default().program_bytes().is_empty());
        assert_eq!(o.label(), "MIDI · ch 2 · P 12");
    }

    #[test]
    fn volume_follows_the_gm_curve() {
        assert_eq!(volume_cc(0.0), 127);
        assert_eq!(volume_cc(6.0), 127);
        assert_eq!(volume_cc(-12.0), 64);
        assert_eq!(volume_cc(-70.0), 0);
    }

    #[test]
    fn a_saved_out_layer_keeps_only_what_differs() {
        let o = MidiOut { pass: Pass { aftertouch: false, ..Pass::default() }, ..MidiOut::default() };
        let j = serde_json::to_string(&o).unwrap();
        assert_eq!(j, r#"{"device":"MIDI","channel":1,"pass":{"notes":true,"sustain":true,"bend":true,"modwheel":true,"aftertouch":false,"expression":true,"other_cc":true}}"#);
        assert_eq!(serde_json::from_str::<MidiOut>(r#"{"device":"MIDI","channel":3}"#).unwrap().pass, Pass::default());
    }
}
