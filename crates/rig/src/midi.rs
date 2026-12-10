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

/// A device's roles as the player set them, kept by its name (`Global::midi_roles`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeviceRoles {
    pub name: String,
    pub roles: Vec<Role>,
}

/// A device's roles before the player sets any: DIN is an instrument with the clock, a USB
/// device with an input a controller, one with only an output an instrument.
/// Aux is never a default here (it comes from `Global::aux_device`).
pub fn default_roles(name: &str, input: bool, output: bool) -> Vec<Role> {
    if name == DIN {
        return vec![Role::Sound, Role::Clock];
    }
    let mut v = Vec::new();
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
    pub fn matches(&self, device: &str, channel: u8, msb: Option<u8>, lsb: Option<u8>, program: u8) -> bool {
        self.program == Some(program)
            && (self.device.is_empty() || self.device == device)
            && (self.channel == 0 || self.channel == channel)
            && (self.msb.is_none() || self.msb == msb)
            && (self.lsb.is_none() || self.lsb == lsb)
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub send: Vec<[u8; 3]>,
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
    use super::*;

    #[test]
    fn roles_have_names_and_defaults() {
        for r in ROLES {
            assert_eq!(Role::from_name(r.name()), Some(r));
        }
        assert_eq!(default_roles(DIN, true, true), vec![Role::Sound, Role::Clock]);
        assert_eq!(default_roles("Launchkey", true, true), vec![Role::Controller]);
        assert_eq!(default_roles("Prophet", false, true), vec![Role::Sound]);
        let d: DeviceRoles = serde_json::from_str(r#"{"name":"FCB","roles":["pedals"]}"#).unwrap();
        assert_eq!(d.roles, vec![Role::Pedals]);
        assert_eq!(describe([0xB0, 64, 127]), "CC 64 = 127 · ch 1");
        let p = Patch { device: "MIDI".into(), channel: 2, msb: None, lsb: Some(3), program: Some(11), song_id: "s".into(), step_id: String::new() };
        assert!(p.matches("MIDI", 2, Some(9), Some(3), 11), "an unset bank byte matches any");
        assert!(!p.matches("MIDI", 1, None, Some(3), 11) && !p.matches("KB", 2, None, Some(3), 11) && !p.matches("MIDI", 2, None, Some(4), 11));
        assert_eq!(p.label(), "PC 12 · bank –/3 · MIDI ch 2");
        assert_eq!(describe([0xC1, 11, 0]), "Program 12 · ch 2");
        assert_eq!(describe([0xE0, 0, 64]), "Bend 0 · ch 1");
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
