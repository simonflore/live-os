// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A device profile: everything Live OS needs to know about one MPC model, as data.
//!
//! The engine, the brain and the screen never ask "is this a Key 37?". They ask the profile:
//! which bytes a button sends (`SurfaceMap`), whether there are keys (`keys`), which cores the
//! audio runs on (`CpuPlan`), where the main mix goes (`Audio`), how the touch panel sits
//! (`Screen`). Adding a model is adding a file in `models/` and one line in `models::ALL`
//! (docs/DEVICES.md). `Profile::problems` is what the tests hold every profile to.

use super::controls::{Button, Port};

/// Q-Links the brain and the screen can use today. A model with more (the XL's 16) maps its first
/// 4 until the brain learns more banks; raising this is core work, not a profile's.
pub const MAX_QLINKS: u8 = 4;
/// Pads the brain plays and lights today (PAD 1-16).
pub const MAX_PADS: usize = 16;
/// Colour indices `engine::leds` keeps.
pub const MAX_PAD_LEDS: u8 = 64;

/// How far a profile is known.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Run on a real unit of this model; the date it was last checked there (YYYY-MM-DD).
    Seen(&'static str),
    /// Written from manuals and guesses; nobody has run Live OS on this model yet.
    Untested,
}

/// What the surface sends and takes, and what each control means.
///
/// Incoming: buttons are notes on `buttons_channel`, pads notes on `pads_channel`, Q-Links
/// relative CCs from `qlink_cc`, the data wheel a relative CC. The keybed (if any) is on
/// `keybed_channel`. MAIN VOLUME is read apart (`engine::midi`).
/// Outgoing: a button's light is a CC with its note's number on `buttons_channel`; a pad colour
/// is `pad_led_prefix`, the index, r, g, b, F7.
#[derive(Debug)]
pub struct SurfaceMap {
    pub buttons_channel: u8,
    /// Each button and the note it sends (its light's CC number too).
    pub buttons: &'static [(Button, u8)],
    pub pads_channel: u8,
    /// PAD 1, PAD 2, ... in the panel's order: the note each sends.
    pub pad_notes: &'static [u8],
    /// The keybed's channel (bend, mod, pedals and aftertouch too). None: no keybed.
    pub keybed_channel: Option<u8>,
    /// Q-Link 1's CC; Q-Link n is `qlink_cc + n - 1`.
    pub qlink_cc: u8,
    /// At most `MAX_QLINKS`: the brain and the screen have 4 today.
    pub qlinks: u8,
    /// Q-Link 1's touch note on `buttons_channel`; None when the knobs do not tell touch.
    pub qlink_touch: Option<u8>,
    pub wheel_cc: u8,
    /// Written to the Public port once, in order, so the surface starts talking.
    pub startup: &'static [&'static [u8]],
    /// Written to the Public port every `heartbeat_ms`, or the surface goes quiet.
    pub heartbeat: &'static [u8],
    pub heartbeat_ms: u64,
    /// A pad colour message up to the colour's index.
    pub pad_led_prefix: &'static [u8],
    /// How many colour indices there are (the pads first, then lit buttons with a colour).
    pub pad_leds: u8,
    /// Lights one pad has, all shown in the pad's colour: 1, or 4 on a Live III (pad n is then
    /// colours 4(n-1) to 4n-1).
    pub lights_per_pad: u8,
    /// The surface puts a pad's light out by itself (when the pad is let go): the pads' colours
    /// are then written again a few times a second.
    pub repaint_pads: bool,
    /// Further notes of buttons that `buttons` already lists.
    pub also_buttons: &'static [(Button, u8)],
    /// The button lamps the MPC app leaves lit at rest (CC, value), where it does. Empty: a lamp
    /// shows 0, 1 or 3 as the brain says.
    pub backlight: &'static [(u8, u8)],
    /// CCs that are not a button's lamp although a button has that note: first and last (the
    /// Live III's touch strip column).
    pub not_lamps: Option<(u8, u8)>,
    pub button_led_port: Port,
    pub pad_led_port: Port,
}

impl SurfaceMap {
    /// The note `button` sends on this model, None if it has no such button.
    pub fn note(&self, button: Button) -> Option<u8> {
        self.buttons.iter().find(|(b, _)| *b == button).map(|&(_, n)| n)
    }

    /// The button that sends `note`.
    pub fn button(&self, note: u8) -> Option<Button> {
        self.buttons.iter().chain(self.also_buttons).find(|&&(_, n)| n == note).map(|&(b, _)| b)
    }

    /// PAD n (1-based) for `note`.
    pub fn pad(&self, note: u8) -> Option<u8> {
        self.pad_notes.iter().position(|&n| n == note).map(|i| i as u8 + 1)
    }
}

/// Which cores do what. Ours: the plan Seen to work on the Key 37 G2's RK3588S (4 little
/// Cortex-A55 at 0-3, 4 big Cortex-A76 at 4-7); see `live/src/main.rs` for why each one.
#[derive(Debug)]
pub struct CpuPlan {
    /// Cores the kernel shows.
    pub cores: usize,
    /// The audio engine's (render loop) core.
    pub engine: usize,
    /// MIDI input and the USB keyboards' threads.
    pub midi: usize,
    /// The instrument hosts' cores (big cores), in the order slots are put on them.
    pub hosts: &'static [usize],
    /// The audio DMA's interrupt; nothing real-time beside it.
    pub audio_irq: usize,
    /// A little core an effect host moves to when the engine's core gets busy.
    pub light_spare: usize,
}

/// Where the sound goes.
#[derive(Debug)]
pub struct Audio {
    /// Channels the main codec (`hw:0,0`) is expected to play. The engine opens what the codec
    /// offers (2 if it takes 2); this is what a contributor saw, and bounds `main_out`.
    pub out_channels: u16,
    /// The first of the two channels the main mix plays on (0: outputs 1-2).
    pub main_out: u16,
    /// Channels of the line inputs.
    pub in_channels: u16,
}

/// The screen and its touch.
#[derive(Debug)]
pub struct Screen {
    /// The panel's own size, as the display driver reports it (portrait on the Key 37).
    pub width: u32,
    pub height: u32,
    /// The touch orientation when the player set none: "" (as the panel sits) or the words of
    /// `ui::touch::Orient` (swap, flipx, flipy, landscape), comma separated.
    pub touch: &'static str,
}

/// One MPC model.
#[derive(Debug)]
pub struct Profile {
    /// Short stable name: "key37-g2". Used in logs and reports.
    pub id: &'static str,
    /// As shown to the player: "MPC Key 37 G2".
    pub name: &'static str,
    /// Text in `/proc/device-tree/model` that means this model (any one of them).
    pub matches: &'static [&'static str],
    pub status: Status,
    /// Keys on the keybed; None for a unit without keys (MIDI keyboards play the sounds then).
    pub keys: Option<u8>,
    /// Memory the unit has. Live OS budgets by what is free (`MemAvailable`), not by this; it is
    /// for reports and for a model that needs other margins.
    pub ram_mb: u32,
    pub surface: &'static SurfaceMap,
    pub cpus: &'static CpuPlan,
    pub audio: Audio,
    pub screen: Screen,
    /// What is not known about this model yet, for a contributor to settle on a unit.
    pub todo: &'static [&'static str],
}

impl Profile {
    pub fn tested(&self) -> bool {
        matches!(self.status, Status::Seen(_))
    }

    /// Whether this profile is the one for a device tree model text.
    pub fn matches(&self, model: &str) -> bool {
        self.matches.iter().any(|m| model.contains(m))
    }

    /// What is wrong with this profile: empty for a sound one. Held to by a test for every model.
    pub fn problems(&self) -> Vec<String> {
        let mut bad = Vec::new();
        let mut say = |s: String| bad.push(format!("{}: {s}", self.id));
        let s = self.surface;
        if self.id.is_empty() || self.name.is_empty() || self.matches.is_empty() || self.matches.iter().any(|m| m.is_empty()) {
            say("id, name and every match must be set".into());
        }
        if let Status::Seen(d) = self.status {
            if d.len() != 10 || d.as_bytes()[4] != b'-' || d.as_bytes()[7] != b'-' {
                say(format!("Seen date '{d}' is not YYYY-MM-DD"));
            }
        } else if self.todo.is_empty() {
            say("an untested profile lists what is left to check (todo)".into());
        }
        if self.keys.is_some() != s.keybed_channel.is_some() {
            say("keys and the surface's keybed_channel go together".into());
        }
        for ch in [s.buttons_channel, s.pads_channel].into_iter().chain(s.keybed_channel) {
            if ch > 15 {
                say(format!("channel {ch} is past 15"));
            }
        }
        if s.keybed_channel.is_some_and(|k| k == s.buttons_channel || k == s.pads_channel) || s.pads_channel == s.buttons_channel {
            say("the keybed, the pads and the buttons each need their own channel".into());
        }
        let mut seen = [false; 128];
        for &(b, n) in s.buttons {
            if n > 127 {
                say(format!("{b:?}: note {n} is past 127"));
            } else if std::mem::replace(&mut seen[n as usize], true) {
                say(format!("note {n} is two buttons"));
            }
        }
        for &(b, n) in s.also_buttons {
            if n > 127 || std::mem::replace(&mut seen[n as usize & 127], true) {
                say(format!("{b:?}: second note {n} is another button's too, or past 127"));
            }
            if s.note(b).is_none() {
                say(format!("{b:?} has a second note but no first"));
            }
        }
        if s.lights_per_pad == 0 || s.pad_leds as u16 * s.lights_per_pad as u16 > 128 {
            say("a pad has at least one light, and every colour index is below 128".into());
        }
        if s.backlight.iter().any(|&(cc, v)| cc > 127 || v > 127 || s.not_lamps.is_some_and(|(a, b)| (a..=b).contains(&cc))) {
            say("resting lamps are CCs and values below 128, outside not_lamps".into());
        }
        for b in buttons_mapped_twice(s.buttons) {
            say(format!("{b:?} is mapped twice"));
        }
        if let Some(t) = s.qlink_touch {
            for n in t..t.saturating_add(s.qlinks) {
                if seen.get(n as usize).copied().unwrap_or(true) {
                    say(format!("Q-Link touch note {n} is a button too, or past 127"));
                }
            }
        }
        let mut pads = [false; 128];
        for &n in s.pad_notes {
            if n > 127 || std::mem::replace(&mut pads[n as usize], true) {
                say(format!("pad note {n} is past 127 or used twice"));
            }
        }
        if s.pad_notes.is_empty() || s.pad_notes.len() > MAX_PADS || (s.pad_leds as usize) < s.pad_notes.len() || s.pad_leds > MAX_PAD_LEDS {
            say(format!("1 to {MAX_PADS} pads, a colour index for each, at most {MAX_PAD_LEDS} indices"));
        }
        if s.qlinks == 0 || s.qlinks > MAX_QLINKS {
            say(format!("1 to {MAX_QLINKS} Q-Links (the brain has {MAX_QLINKS} today)"));
        }
        if s.wheel_cc > 127 || s.qlink_cc as u16 + s.qlinks as u16 > 128 || (s.qlink_cc..s.qlink_cc.saturating_add(s.qlinks)).contains(&s.wheel_cc) {
            say("Q-Link and wheel CCs must be below 128 and apart".into());
        }
        if s.heartbeat_ms == 0 || s.heartbeat.is_empty() {
            say("the surface needs a heartbeat".into());
        }
        for w in s.startup.iter().chain([&s.heartbeat]) {
            if !whole_sysex(w) {
                say(format!("a start-up or heartbeat write is not whole SysEx: {w:02X?}"));
            }
        }
        if s.pad_led_prefix.first() != Some(&0xF0) || s.pad_led_prefix.iter().skip(1).any(|&b| b > 0x7F) {
            say("the pad colour prefix starts a SysEx".into());
        }
        let c = self.cpus;
        let mut rt = vec![c.engine, c.midi, c.audio_irq];
        rt.extend_from_slice(c.hosts);
        if c.hosts.is_empty() || rt.iter().chain([&c.light_spare]).any(|&n| n >= c.cores) {
            say("every core in the plan exists, and there is a host core".into());
        }
        for (i, a) in rt.iter().enumerate() {
            if *a == 0 || rt[i + 1..].contains(a) {
                say(format!("core {a} is 0 (the screen's and the system's) or does two real-time jobs"));
            }
        }
        if [c.midi, c.audio_irq, 0].contains(&c.light_spare) || c.hosts.contains(&c.light_spare) {
            say("the spare light core must be free of other real-time jobs".into());
        }
        if self.audio.out_channels < 2 || self.audio.main_out + 2 > self.audio.out_channels {
            say("the main mix's two channels must be among the outputs".into());
        }
        if self.ram_mb < 2048 {
            say("ram_mb looks wrong (Gen 2 units have 4 GB or more)".into());
        }
        if self.screen.width == 0 || self.screen.height == 0 {
            say("the screen has a size".into());
        }
        bad
    }
}

/// Each button that the table maps more than once, once.
fn buttons_mapped_twice(buttons: &[(Button, u8)]) -> Vec<Button> {
    let mut twice: Vec<Button> = Vec::new();
    for (i, (b, _)) in buttons.iter().enumerate() {
        if buttons[..i].iter().any(|(o, _)| o == b) && !twice.contains(b) {
            twice.push(*b);
        }
    }
    twice
}

/// Whole SysEx messages back to back, nothing else.
fn whole_sysex(w: &[u8]) -> bool {
    let mut i = 0;
    while i < w.len() {
        if w[i] != 0xF0 {
            return false;
        }
        let Some(end) = w[i..].iter().position(|&b| b == 0xF7).map(|p| i + p) else { return false };
        if w[i + 1..end].iter().any(|&b| b >= 0x80) {
            return false;
        }
        i = end + 1;
    }
    !w.is_empty()
}
