// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What one sound takes from the keybed: its keys, its velocities, transposed and curved.
//! Runs on the render thread: no allocation.

use rig::harmony::Snap;
use rig::sounds::{Curve, Layer};

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Zone {
    pub lo: u8,
    pub hi: u8,
    pub transpose: i8,
    pub vel_lo: u8,
    pub vel_hi: u8,
    pub curve: Curve,
    /// It takes the sustain pedal (controller 64).
    pub sustain: bool,
    /// It takes pitch bend (0xE0).
    pub bend: bool,
    /// It takes the mod wheel (controller 1).
    pub modwheel: bool,
    /// It takes channel and poly aftertouch (0xD0, 0xA0).
    pub aftertouch: bool,
    /// Keys past each edge it still plays, softer the further out (`Layer::fade`).
    pub fade: u8,
    /// The channel it takes, 1-16; 0 any channel.
    pub channel: u8,
    /// The input it takes (`PORT_KEYS` the MPC's own keys and pads' port, `PORT_DIN` MIDI IN,
    /// more for USB devices, `PORT_NONE` none); None: any input.
    pub port: Option<u8>,
    /// Its scale lock as it stands now (`rig::harmony::Snap`; off when `allowed` is 0): a key
    /// it takes plays the note the lock picks, before the transpose. Ours (2026-12-11).
    pub snap: Snap,
}

/// The MPC's own keys (the surface ports).
pub const PORT_KEYS: u8 = 0;
/// MIDI IN and MIDI OUT on the back.
pub const PORT_DIN: u8 = 1;
/// No input: a sound that nothing plays now (Keys → Aux on and the sound on the MPC's keys).
pub const PORT_NONE: u8 = 255;
/// The MPC's own keys while they play the aux sounds and the aux keyboard is not plugged in (or
/// is any input): an input of their own, so the main sounds don't hear them.
pub const PORT_KEYBED_AUX: u8 = 254;

/// A message from the MPC's keybed as the sounds get it: from `PORT_KEYS` as played, or, while
/// the keys stand in for the aux keyboard (`as_aux`: its input and channel 1-16), from that input
/// on that channel. System messages keep their bytes.
pub fn keybed_from(m: [u8; 3], as_aux: Option<(u8, u8)>) -> (u8, [u8; 3]) {
    match as_aux {
        Some((port, ch)) if m[0] < 0xF0 => (port, [(m[0] & 0xF0) | (ch.clamp(1, 16) - 1), m[1], m[2]]),
        Some((port, _)) => (port, m),
        None => (PORT_KEYS, m),
    }
}

impl Default for Zone {
    fn default() -> Zone {
        Zone { lo: 0, hi: 127, transpose: 0, vel_lo: 1, vel_hi: 127, curve: Curve::Normal, sustain: true, bend: true, modwheel: true, aftertouch: true, fade: 0, channel: 0, port: Some(PORT_KEYS), snap: Snap::default() }
    }
}

impl Zone {
    pub fn of(l: &Layer) -> Zone {
        Zone::of_in(l, 0)
    }

    /// `l`'s zone in a song moved by `song_transpose` semitones, played from the MPC's keys
    /// (no channel) or from any input on its channel. Its `input` and `aux` are the brain's to
    /// resolve into `port` and `channel`, since they need the devices plugged in.
    pub fn of_in(l: &Layer, song_transpose: i8) -> Zone {
        let transpose = (l.transpose as i16 + song_transpose as i16).clamp(-48, 48) as i8;
        let port = (l.channel == 0).then_some(PORT_KEYS);
        // A range written backwards (a hand-edited file; the screen and Claude keep them in
        // order) plays as the range it names, not as nothing.
        let (lo, hi) = (l.lo.min(l.hi), l.lo.max(l.hi));
        let (vel_lo, vel_hi) = (l.vel_lo.min(l.vel_hi), l.vel_lo.max(l.vel_hi));
        Zone { lo, hi, transpose, vel_lo, vel_hi, curve: l.curve, sustain: l.sustain, bend: l.bend, modwheel: l.modwheel, aftertouch: l.aftertouch, fade: l.fade, channel: l.channel, port, snap: Snap::default() }
    }

    /// Whether it takes a message on channel `ch` (0-15) from input `port`.
    pub fn takes(&self, port: u8, ch: u8) -> bool {
        self.port.map_or(true, |p| p == port) && (self.channel == 0 || ch + 1 == self.channel)
    }

    /// How far `key` is outside the zone, 0 inside. An edge at the end of the keyboard has no
    /// fade past it.
    fn outside(&self, key: u8) -> u8 {
        if key < self.lo {
            self.lo - key
        } else if key > self.hi {
            key - self.hi
        } else {
            0
        }
    }

    /// The message as this sound gets it, or None when it is not for it. A note-off is never
    /// held back for its velocity: it always matches its note-on's key.
    pub fn apply(&self, d: [u8; 3]) -> Option<[u8; 3]> {
        self.apply_after(d, None)
    }

    /// `apply`, with `last` the note this sound played before (a scale lock's tie goes its way).
    pub fn apply_after(&self, mut d: [u8; 3], last: Option<u8>) -> Option<[u8; 3]> {
        let kind = d[0] & 0xF0;
        if kind == 0xB0 && d[1] == 64 && !self.sustain {
            return None;
        }
        if kind == 0xE0 && !self.bend {
            return None;
        }
        if kind == 0xB0 && d[1] == 1 && !self.modwheel {
            return None;
        }
        if matches!(kind, 0xD0 | 0xA0) && !self.aftertouch {
            return None;
        }
        if !matches!(kind, 0x80 | 0x90 | 0xA0) {
            return Some(d);
        }
        let out = self.outside(d[1]);
        if out > self.fade {
            return None;
        }
        let played = if kind == 0x90 && d[2] > 0 { self.snap.note(d[1], last)? } else { d[1] };
        let n = played as i16 + self.transpose as i16;
        if !(0..=127).contains(&n) {
            return None;
        }
        d[1] = n as u8;
        if kind == 0x90 && d[2] > 0 {
            if d[2] < self.vel_lo || d[2] > self.vel_hi {
                return None;
            }
            d[2] = self.curve.map(d[2]);
            if out > 0 {
                // Linear down to one step above nothing at the fade's far end.
                let f = self.fade as u16 + 1;
                d[2] = ((d[2] as u16 * (f - out as u16)) / f).max(1) as u8;
            }
        }
        Some(d)
    }
}

/// The keybed moved by octaves (the OCTAVE buttons), before any zone. A key held keeps the note
/// it went down as, so its aftertouch and note-off reach it after a move. Ours (2026-12-08).
pub struct KeybedShift {
    octave: i8,
    /// Per key: the note it was sent as plus one, 0 when not held (or dropped past 0..127).
    held: [u8; 128],
}

impl Default for KeybedShift {
    fn default() -> KeybedShift {
        KeybedShift { octave: 0, held: [0; 128] }
    }
}

impl KeybedShift {
    pub fn set(&mut self, octave: i8) {
        self.octave = octave;
    }

    pub fn apply(&mut self, mut m: [u8; 3]) -> Option<[u8; 3]> {
        let kind = m[0] & 0xF0;
        if !matches!(kind, 0x80 | 0x90 | 0xA0) {
            return Some(m);
        }
        let key = m[1] as usize & 0x7F;
        if kind == 0x90 && m[2] > 0 {
            let n = key as i16 + self.octave as i16 * 12;
            if !(0..=127).contains(&n) {
                self.held[key] = 0;
                return None;
            }
            self.held[key] = n as u8 + 1;
            m[1] = n as u8;
            return Some(m);
        }
        let held = self.held[key];
        if held == 0 {
            return None;
        }
        if kind != 0xA0 {
            self.held[key] = 0;
        }
        m[1] = held - 1;
        Some(m)
    }
}

/// Every slot's zone, and for each key held on a slot the note it was sent as, so its
/// note-off and aftertouch reach that same note even when the zone changed under it (a device
/// that the next step gives another split or transpose). Ours: held notes keep their sound
/// across a step change, as a stage piano keeps them across a program change. Allocated once.
pub struct Zones {
    zones: Vec<Zone>,
    /// Per slot, channel and key: the note sent plus one, 0 when not held.
    sent: Vec<[[u8; 128]; 16]>,
    /// Per slot: the last note it played plus one (0 none), for a scale lock's ties.
    last: Vec<u8>,
    /// Per slot: channels (bit `ch`) where CC 64 > 0 was sent and has not yet been released.
    sustain: Vec<u16>,
    /// Per slot: channels (bit `ch`) where pitch bend was left away from centre (0, 64).
    bent: Vec<u16>,
    /// Per slot: channels (bit `ch`) where CC 1 (mod wheel) was left above 0.
    mod_on: Vec<u16>,
    /// Per slot: channels (bit `ch`) where channel aftertouch (0xD0) was left above 0.
    at_on: Vec<u16>,
}

impl Zones {
    pub fn new(slots: usize) -> Zones {
        Zones {
            zones: vec![Zone::default(); slots],
            sent: vec![[[0; 128]; 16]; slots],
            last: vec![0; slots],
            sustain: vec![0; slots],
            bent: vec![0; slots],
            mod_on: vec![0; slots],
            at_on: vec![0; slots],
        }
    }

    pub fn set(&mut self, slot: usize, zone: Zone) {
        self.zones[slot] = zone;
    }

    /// Sets `slot`'s zone and emits return-to-rest messages on any channel where sustain, pitch
    /// bend, mod wheel or channel aftertouch was held away from rest and the new zone would no
    /// longer pass its release (controller disabled, or port/channel changed).
    pub fn set_releasing(&mut self, slot: usize, zone: Zone, out: &mut impl FnMut([u8; 3])) {
        let old = self.zones[slot];
        self.zones[slot] = zone;
        let port_changed = zone.port != old.port;
        for ch in 0..16u8 {
            let bit = 1u16 << ch;
            let moved = port_changed || (zone.channel != 0 && ch + 1 != zone.channel);
            if self.sustain[slot] & bit != 0 && (!zone.sustain || moved) {
                self.sustain[slot] &= !bit;
                out([0xB0 | ch, 64, 0]);
            }
            if self.bent[slot] & bit != 0 && (!zone.bend || moved) {
                self.bent[slot] &= !bit;
                out([0xE0 | ch, 0, 64]);
            }
            if self.mod_on[slot] & bit != 0 && (!zone.modwheel || moved) {
                self.mod_on[slot] &= !bit;
                out([0xB0 | ch, 1, 0]);
            }
            if self.at_on[slot] & bit != 0 && (!zone.aftertouch || moved) {
                self.at_on[slot] &= !bit;
                out([0xD0 | ch, 0, 0]);
            }
        }
    }

    /// Forgets what `slot` holds (it was silenced or given another plugin).
    pub fn forget(&mut self, slot: usize) {
        self.sent[slot] = [[0; 128]; 16];
        self.last[slot] = 0;
        self.sustain[slot] = 0;
        self.bent[slot] = 0;
        self.mod_on[slot] = 0;
        self.at_on[slot] = 0;
    }

    /// Silences `slot` whatever channel its notes came in on: forgets what it holds and calls
    /// `out` with sustain off, all notes off and all sound off on each of the 16 channels, plus
    /// return-to-rest for any channel left bent, modded or with aftertouch. Not filtered by the
    /// zone's channel, so a sound played from an external keyboard on its own channel is silenced
    /// too. No allocation.
    pub fn silence(&mut self, slot: usize, out: &mut impl FnMut([u8; 3])) {
        let (bent, mod_on, at_on) = (self.bent[slot], self.mod_on[slot], self.at_on[slot]);
        self.forget(slot);
        for ch in 0..16u8 {
            let bit = 1u16 << ch;
            if bent & bit != 0 {
                out([0xE0 | ch, 0, 64]);
            }
            if mod_on & bit != 0 {
                out([0xB0 | ch, 1, 0]);
            }
            if at_on & bit != 0 {
                out([0xD0 | ch, 0, 0]);
            }
            for cc in [64, 123, 120] {
                out([0xB0 | ch, cc, 0]);
            }
        }
    }

    /// The message from the MPC's keys as slot `slot` gets it, or None when it is not for it.
    pub fn apply(&mut self, slot: usize, d: [u8; 3]) -> Option<[u8; 3]> {
        self.apply_from(slot, d, PORT_KEYS)
    }

    /// The zone slot `slot` has now.
    pub fn get(&self, slot: usize) -> &Zone {
        &self.zones[slot]
    }

    /// `apply` for a message from input `port`, which the slot takes when its zone does
    /// (`Zone::takes`). A note-off or aftertouch goes wherever its note-on went. The routers
    /// keep held notes per input, so a note-off from another input never meets this note.
    pub fn apply_from(&mut self, slot: usize, d: [u8; 3], port: u8) -> Option<[u8; 3]> {
        let (kind, ch, key) = (d[0] & 0xF0, (d[0] & 0x0F) as usize, d[1] as usize & 0x7F);
        let off = kind == 0x80 || (kind == 0x90 && d[2] == 0);
        if !off && kind != 0xA0 && d[0] < 0xF0 && !self.zones[slot].takes(port, ch as u8) {
            return None;
        }
        if off || kind == 0xA0 {
            if kind == 0xA0 && !self.zones[slot].aftertouch {
                return None;
            }
            let held = &mut self.sent[slot][ch][key];
            if *held == 0 {
                return None;
            }
            let sent = *held;
            if off {
                *held = 0;
                // Two keys a scale lock sent to one note: the note ends with the last of them.
                if self.sent[slot][ch].contains(&sent) {
                    return None;
                }
            }
            return Some([d[0], sent - 1, d[2]]);
        }
        let bit = 1u16 << ch;
        if kind == 0xB0 && d[1] == 64 && d[2] == 0 && self.sustain[slot] & bit != 0 {
            self.sustain[slot] &= !bit;
            return Some(d);
        }
        if kind == 0xE0 && d[1] == 0 && d[2] == 64 && self.bent[slot] & bit != 0 {
            self.bent[slot] &= !bit;
            return Some(d);
        }
        if kind == 0xB0 && d[1] == 1 && d[2] == 0 && self.mod_on[slot] & bit != 0 {
            self.mod_on[slot] &= !bit;
            return Some(d);
        }
        if kind == 0xD0 && d[1] == 0 && self.at_on[slot] & bit != 0 {
            self.at_on[slot] &= !bit;
            return Some(d);
        }
        let last = self.last[slot].checked_sub(1);
        let out = self.zones[slot].apply_after(d, last)?;
        if kind == 0x90 {
            self.sent[slot][ch][key] = out[1] + 1;
            // The note as the lock picked it, before the transpose: what a tie compares with.
            self.last[slot] = (out[1] as i16 - self.zones[slot].transpose as i16).clamp(0, 127) as u8 + 1;
        } else if kind == 0xB0 && d[1] == 64 {
            if d[2] > 0 {
                self.sustain[slot] |= bit;
            } else {
                self.sustain[slot] &= !bit;
            }
        } else if kind == 0xE0 {
            if d[1] != 0 || d[2] != 64 {
                self.bent[slot] |= bit;
            } else {
                self.bent[slot] &= !bit;
            }
        } else if kind == 0xB0 && d[1] == 1 {
            if d[2] > 0 {
                self.mod_on[slot] |= bit;
            } else {
                self.mod_on[slot] &= !bit;
            }
        } else if kind == 0xD0 {
            if d[1] > 0 {
                self.at_on[slot] |= bit;
            } else {
                self.at_on[slot] &= !bit;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reversed_key_or_velocity_range_from_a_file_plays_as_the_range_it_names() {
        // A hand-edited song: keys 72..48 and velocities 100..20.
        let l = Layer { lo: 72, hi: 48, vel_lo: 100, vel_hi: 20, ..Layer::new("Piano") };
        let z = Zone::of(&l);
        assert_eq!(z.apply([0x90, 60, 64]), Some([0x90, 60, 64]), "C4 is between 48 and 72");
        assert_eq!(z.apply([0x90, 40, 64]), None);
        assert_eq!(z.apply([0x90, 60, 110]), None, "above the velocities named");
    }

    #[test]
    fn silence_reaches_a_sound_on_its_own_channel() {
        let mut z = Zones::new(2);
        z.set(1, Zone { channel: 3, port: None, ..Zone::default() });
        assert_eq!(z.apply_from(1, [0x92, 60, 100], PORT_DIN), Some([0x92, 60, 100]));
        let mut got = Vec::new();
        z.silence(1, &mut |m| got.push(m));
        assert!(got.contains(&[0xB2, 123, 0]), "all notes off on the sound's own channel: {got:?}");
        assert!(got.contains(&[0xB2, 64, 0]) && got.contains(&[0xB2, 120, 0]));
        assert_eq!(got.len(), 48);
        assert_eq!(z.apply_from(1, [0x82, 60, 0], PORT_DIN), None, "the note was forgotten");
    }

    #[test]
    fn a_held_note_is_released_as_it_was_sent_after_the_zone_changes_under_it() {
        let mut z = Zones::new(2);
        z.set(0, Zone { transpose: 12, ..Zone::default() });
        assert_eq!(z.apply(0, [0x90, 60, 100]), Some([0x90, 72, 100]));
        // The next step plays this device an octave lower, and only above C4.
        z.set(0, Zone { lo: 61, transpose: -12, ..Zone::default() });
        assert_eq!(z.apply(0, [0xA0, 60, 50]), Some([0xA0, 72, 50]), "aftertouch follows it too");
        assert_eq!(z.apply(0, [0x80, 60, 0]), Some([0x80, 72, 0]), "released as sent, though 60 is now outside");
        assert_eq!(z.apply(0, [0x80, 60, 0]), None, "only once");
        assert_eq!(z.apply(0, [0x90, 62, 100]), Some([0x90, 50, 100]), "a new note gets the new zone");
        assert_eq!(z.apply(0, [0x90, 62, 0]), Some([0x90, 50, 0]));
    }

    #[test]
    fn a_note_off_whose_note_on_was_kept_out_is_not_sent() {
        let mut z = Zones::new(1);
        z.set(0, Zone { vel_lo: 100, ..Zone::default() });
        assert_eq!(z.apply(0, [0x90, 60, 50]), None);
        assert_eq!(z.apply(0, [0x80, 60, 0]), None);
        assert_eq!(z.apply(0, [0x91, 60, 120]), Some([0x91, 60, 120]));
        assert_eq!(z.apply(0, [0x80, 60, 0]), None, "another channel");
        assert_eq!(z.apply(0, [0x81, 60, 0]), Some([0x81, 60, 0]));
    }

    #[test]
    fn a_sound_with_a_channel_takes_only_that_channel_from_any_input() {
        let mut z = Zones::new(2);
        let mut l = Layer::new("X");
        l.channel = 3;
        z.set(1, Zone::of_in(&l, 0));
        let (ext, keys) = (PORT_DIN, PORT_KEYS);
        // The MPC's keys on channel 1: the sound without a channel, not the one on 3.
        assert_eq!(z.apply_from(0, [0x90, 60, 100], keys), Some([0x90, 60, 100]));
        assert_eq!(z.apply_from(1, [0x90, 60, 100], keys), None);
        // An external keyboard on MIDI IN, channel 3: only the sound on 3, with its pedal.
        assert_eq!(z.apply_from(0, [0x92, 62, 100], ext), None, "MIDI IN never plays a sound without a channel");
        assert_eq!(z.apply_from(1, [0x92, 62, 100], ext), Some([0x92, 62, 100]));
        assert_eq!(z.apply_from(1, [0xB2, 64, 127], ext), Some([0xB2, 64, 127]));
        assert_eq!(z.apply_from(1, [0x91, 62, 100], ext), None, "another channel");
        assert_eq!(z.apply_from(1, [0x82, 62, 0], ext), Some([0x82, 62, 0]));
    }

    #[test]
    fn a_sound_on_one_device_takes_only_that_device() {
        let mut z = Zones::new(2);
        z.set(0, Zone { channel: 1, port: Some(3), ..Zone::default() });
        assert_eq!(z.apply_from(0, [0x90, 60, 100], PORT_DIN), None, "MIDI IN on the same channel");
        assert_eq!(z.apply_from(0, [0x90, 60, 100], PORT_KEYS), None, "nor the MPC's keys");
        assert_eq!(z.apply_from(0, [0x90, 60, 100], 3), Some([0x90, 60, 100]));
        assert_eq!(z.apply_from(0, [0x80, 60, 0], 3), Some([0x80, 60, 0]));
        z.set(1, Zone { port: Some(PORT_NONE), ..Zone::default() });
        assert_eq!(z.apply_from(1, [0x90, 60, 100], PORT_KEYS), None, "a sound nothing plays");
    }

    fn locked_to(key: &str) -> Snap {
        let k = rig::harmony::Key::parse(key).unwrap();
        let (tonic, scale) = rig::harmony::ScaleLock::default().scale_of(k);
        Snap { allowed: scale, scale, tonic, ..Snap::default() }
    }

    #[test]
    fn a_locked_sound_plays_the_scale_note_before_its_transpose() {
        let mut z = Zones::new(1);
        z.set(0, Zone { transpose: 12, snap: locked_to("C"), ..Zone::default() });
        assert_eq!(z.apply(0, [0x90, 60, 100]), Some([0x90, 72, 100]), "C as it is, an octave up");
        assert_eq!(z.apply(0, [0x90, 61, 100]), Some([0x90, 74, 100]), "C# after C goes on up to D");
        assert_eq!(z.apply(0, [0x80, 61, 0]), Some([0x80, 74, 0]));
        assert_eq!(z.apply(0, [0x90, 64, 100]), Some([0x90, 76, 100]));
        assert_eq!(z.apply(0, [0x90, 61, 100]), Some([0x90, 72, 100]), "C# coming down from E goes to C");
        // Two keys on one note: it ends with the last of them.
        assert_eq!(z.apply(0, [0x80, 60, 0]), None, "C# still holds the C");
        assert_eq!(z.apply(0, [0x80, 61, 0]), Some([0x80, 72, 0]));
        assert_eq!(z.apply(0, [0x80, 64, 0]), Some([0x80, 76, 0]));
        // The key changes under a held note: it is released as it was sent.
        assert_eq!(z.apply(0, [0x90, 66, 100]), Some([0x90, 79, 100]), "F# after C (lower) goes up to G");
        z.set(0, Zone { transpose: 12, snap: locked_to("E"), ..Zone::default() });
        assert_eq!(z.apply(0, [0x80, 66, 0]), Some([0x80, 79, 0]));
        assert_eq!(z.apply(0, [0x90, 66, 100]), Some([0x90, 78, 100]), "F# is in E major");
    }

    #[test]
    fn a_locked_sound_takes_its_keys_by_the_key_played() {
        // The split is on the keys pressed: a lock never moves a note into or out of a zone.
        let z = Zone { lo: 60, hi: 72, snap: locked_to("C"), ..Zone::default() };
        assert_eq!(z.apply([0x90, 59, 100]), None);
        assert_eq!(z.apply([0x90, 73, 100]), None);
        assert_eq!(z.apply([0x90, 61, 100]), Some([0x90, 62, 100]));
    }

    #[test]
    fn a_sound_without_sustain_never_gets_the_pedal() {
        let z = Zone { sustain: false, ..Zone::default() };
        assert_eq!(z.apply([0xB0, 64, 127]), None);
        assert_eq!(z.apply([0xB0, 1, 64]), Some([0xB0, 1, 64]), "the wheel still");
        assert_eq!(Zone::default().apply([0xB0, 64, 127]), Some([0xB0, 64, 127]));
    }

    #[test]
    fn a_split_fade_plays_keys_past_the_edge_softer_the_further_out() {
        let left = Zone { hi: 59, fade: 3, ..Zone::default() };
        assert_eq!(left.apply([0x90, 59, 100]), Some([0x90, 59, 100]));
        assert_eq!(left.apply([0x90, 60, 100]), Some([0x90, 60, 75]));
        assert_eq!(left.apply([0x90, 62, 100]), Some([0x90, 62, 25]));
        assert_eq!(left.apply([0x90, 63, 100]), None);
        let right = Zone { lo: 60, fade: 3, ..Zone::default() };
        assert_eq!(right.apply([0x90, 59, 100]), Some([0x90, 59, 75]), "the other side fades in");
    }

    #[test]
    fn a_song_transpose_adds_to_the_sounds_own() {
        let mut l = Layer::new("X");
        l.transpose = 12;
        assert_eq!(Zone::of_in(&l, -2).transpose, 10);
    }

    #[test]
    fn keys_outside_or_transposed_off_the_end_are_dropped() {
        let z = Zone { lo: 48, hi: 60, transpose: 12, ..Zone::default() };
        assert_eq!(z.apply([0x90, 47, 100]), None);
        assert_eq!(z.apply([0x90, 48, 100]), Some([0x90, 60, 100]));
        assert_eq!(z.apply([0xB0, 1, 10]), Some([0xB0, 1, 10]), "controllers pass");
        let top = Zone { transpose: 12, ..Zone::default() };
        assert_eq!(top.apply([0x90, 120, 100]), None);
    }

    #[test]
    fn a_velocity_switch_takes_only_hard_notes_but_every_note_off() {
        let z = Zone { vel_lo: 100, ..Zone::default() };
        assert_eq!(z.apply([0x90, 60, 99]), None);
        assert_eq!(z.apply([0x90, 60, 100]), Some([0x90, 60, 100]));
        assert_eq!(z.apply([0x80, 60, 0]), Some([0x80, 60, 0]));
        assert_eq!(z.apply([0x90, 60, 0]), Some([0x90, 60, 0]), "note-on at 0 is a note-off");
    }

    #[test]
    fn curves_bend_velocity_but_keep_the_ends() {
        assert!(Curve::Soft.map(40) > 40);
        assert!(Curve::Hard.map(40) < 40);
        for c in [Curve::Soft, Curve::Normal, Curve::Hard] {
            assert_eq!(c.map(127), 127);
            assert!(c.map(1) >= 1);
        }
    }
}

#[cfg(test)]
mod keybed_tests {
    use super::{keybed_from, KeybedShift, Zone, PORT_DIN, PORT_KEYBED_AUX};

    #[test]
    fn the_keybed_moves_by_octaves_and_a_held_key_ends_where_it_started() {
        let mut k = KeybedShift::default();
        k.set(1);
        assert_eq!(k.apply([0x90, 60, 100]), Some([0x90, 72, 100]));
        k.set(-2);
        assert_eq!(k.apply([0xA0, 60, 30]), Some([0xA0, 72, 30]), "aftertouch follows its note");
        assert_eq!(k.apply([0x80, 60, 0]), Some([0x80, 72, 0]), "its note-off too");
        assert_eq!(k.apply([0x90, 60, 100]), Some([0x90, 36, 100]));
        assert_eq!(k.apply([0x90, 60, 0]), Some([0x90, 36, 0]));
        assert_eq!(k.apply([0xB0, 1, 64]), Some([0xB0, 1, 64]), "controllers pass");
        k.set(3);
        assert_eq!(k.apply([0x90, 100, 90]), None, "past 127");
        assert_eq!(k.apply([0x80, 100, 0]), None);
    }

    #[test]
    fn keybed_as_aux_plays_the_aux_sounds_only() {
        let main = Zone::default();
        let aux = Zone { channel: 1, port: Some(PORT_KEYBED_AUX), ..Zone::default() };
        let on = [0x9F, 60, 100];
        let (p, m) = keybed_from(on, None);
        assert!(main.takes(p, m[0] & 0x0F) && !aux.takes(p, m[0] & 0x0F), "on main: the main sounds");
        let (p, m) = keybed_from(on, Some((PORT_KEYBED_AUX, 1)));
        assert_eq!(m, [0x90, 60, 100], "on the aux channel");
        assert!(!main.takes(p, m[0] & 0x0F) && aux.takes(p, m[0] & 0x0F), "on aux: the aux sounds");
        // The aux keyboard plugged in on MIDI IN channel 3: the keys come as it.
        let din = Zone { channel: 3, port: Some(PORT_DIN), ..Zone::default() };
        let (p, m) = keybed_from([0xEF, 0, 64], Some((PORT_DIN, 3)));
        assert!(din.takes(p, m[0] & 0x0F) && m == [0xE2, 0, 64], "bend too");
        // An aux keyboard on any input.
        let any = Zone { channel: 3, port: None, ..Zone::default() };
        let (p, m) = keybed_from(on, Some((PORT_KEYBED_AUX, 3)));
        assert!(any.takes(p, m[0] & 0x0F) && !main.takes(p, m[0] & 0x0F));
    }
}

/// The keys held down now, by the note they play (after the keybed's octave move), for the
/// keyboards on screen to light (`rig::proto::View::keys_down`). Counted per note, so the same
/// note held on two keyboards stays lit until both let go. Ours (2026-12-11).
pub struct KeysDown {
    count: [u8; 128],
    bits: [u64; 2],
}

impl Default for KeysDown {
    fn default() -> Self {
        KeysDown { count: [0; 128], bits: [0; 2] }
    }
}

impl KeysDown {
    /// A message a keyboard played; true when the lit keys changed.
    pub fn note(&mut self, m: [u8; 3]) -> bool {
        let n = (m[1] & 0x7F) as usize;
        match m[0] & 0xF0 {
            0x90 if m[2] > 0 => self.count[n] = self.count[n].saturating_add(1),
            0x80 | 0x90 => self.count[n] = self.count[n].saturating_sub(1),
            // All notes off / all sound off: nothing is held any more.
            0xB0 if m[1] == 123 || m[1] == 120 => self.count = [0; 128],
            _ => return false,
        }
        let before = self.bits;
        self.bits = [0; 2];
        for (i, &c) in self.count.iter().enumerate() {
            if c > 0 {
                self.bits[i / 64] |= 1 << (i % 64);
            }
        }
        self.bits != before
    }

    /// Clears all held keys (on Panic, PortRoles, or KeybedAs changes); true if any were lit.
    pub fn clear(&mut self) -> bool {
        if self.bits == [0, 0] {
            return false;
        }
        self.count = [0; 128];
        self.bits = [0; 2];
        true
    }

    /// The held notes as two 64-bit words (notes 0-63, 64-127).
    pub fn bits(&self) -> [u64; 2] {
        self.bits
    }
}

/// The notes set in `bits` (`KeysDown::bits`), lowest first.
pub fn notes_of(bits: [u64; 2]) -> Vec<u8> {
    (0..128u8).filter(|&n| bits[n as usize / 64] >> (n % 64) & 1 == 1).collect()
}

#[cfg(test)]
mod keys_down_tests {
    use super::{notes_of, KeysDown, Zone, Zones, PORT_DIN, PORT_KEYS};

    #[test]
    fn a_key_lights_while_held_and_goes_out_on_note_off_or_zero_velocity() {
        let mut k = KeysDown::default();
        assert!(k.note([0x90, 60, 100]));
        assert!(k.note([0x91, 64, 90]));
        assert_eq!(notes_of(k.bits()), vec![60, 64]);
        assert!(k.note([0x80, 60, 0]));
        assert!(k.note([0x91, 64, 0]));
        assert!(notes_of(k.bits()).is_empty());
    }

    #[test]
    fn the_same_note_on_two_keyboards_stays_lit_until_both_let_go() {
        let mut k = KeysDown::default();
        k.note([0x90, 72, 100]);
        assert!(!k.note([0x92, 72, 100]));
        assert!(!k.note([0x80, 72, 0]));
        assert_eq!(notes_of(k.bits()), vec![72]);
        assert!(k.note([0x82, 72, 0]));
        assert_eq!(k.bits(), [0, 0]);
    }

    #[test]
    fn controllers_change_nothing_and_all_notes_off_clears() {
        let mut k = KeysDown::default();
        assert!(!k.note([0xB0, 1, 64]));
        assert!(!k.note([0x80, 50, 0])); // a stray note-off
        k.note([0x90, 0, 1]);
        k.note([0x90, 127, 1]);
        assert_eq!(notes_of(k.bits()), vec![0, 127]);
        assert!(k.note([0xB0, 123, 0]));
        assert!(notes_of(k.bits()).is_empty());
    }

    #[test]
    fn clear_drops_all_held_keys_and_reports_change() {
        let mut k = KeysDown::default();
        assert!(!k.clear());
        k.note([0x90, 60, 100]);
        k.note([0x91, 60, 100]);
        assert!(k.clear());
        assert_eq!(k.bits(), [0, 0]);
        assert!(!k.clear());
    }

    #[test]
    fn zone_change_releases_held_sustain_when_sustain_turns_off_or_port_or_channel_changes() {
        let mut z = Zones::new(2);
        // Hold sustain on channel 0 from PORT_KEYS.
        assert_eq!(z.apply_from(0, [0xB0, 64, 127], PORT_KEYS), Some([0xB0, 64, 127]));
        // Disabling sustain emits CC 64 = 0 immediately.
        let mut out = Vec::new();
        z.set_releasing(0, Zone { sustain: false, ..Zone::default() }, &mut |m| out.push(m));
        assert_eq!(out, vec![[0xB0, 64, 0]]);
        // Changing zone again does not re-emit CC 64 = 0.
        out.clear();
        z.set_releasing(0, Zone { sustain: true, ..Zone::default() }, &mut |m| out.push(m));
        assert!(out.is_empty());

        // Hold sustain on channel 2 from PORT_DIN, then change channel -> releases channel 2.
        z.set(1, Zone { channel: 3, port: Some(PORT_DIN), ..Zone::default() });
        assert_eq!(z.apply_from(1, [0xB2, 64, 127], PORT_DIN), Some([0xB2, 64, 127]));
        z.set_releasing(1, Zone { channel: 4, port: Some(PORT_DIN), ..Zone::default() }, &mut |m| out.push(m));
        assert_eq!(out, vec![[0xB2, 64, 0]]);

        // Hold sustain on channel 3 from PORT_DIN, then change port -> releases channel 3.
        out.clear();
        assert_eq!(z.apply_from(1, [0xB3, 64, 64], PORT_DIN), Some([0xB3, 64, 64]));
        z.set_releasing(1, Zone { channel: 4, port: Some(PORT_KEYS), ..Zone::default() }, &mut |m| out.push(m));
        assert_eq!(out, vec![[0xB3, 64, 0]]);

        // Changing lo/hi without changing sustain/port/channel keeps sustain held.
        out.clear();
        assert_eq!(z.apply_from(1, [0xB3, 64, 127], PORT_KEYS), Some([0xB3, 64, 127]));
        z.set_releasing(1, Zone { lo: 60, hi: 72, channel: 4, port: Some(PORT_KEYS), ..Zone::default() }, &mut |m| out.push(m));
        assert!(out.is_empty());
        // Normal pedal release still clears it.
        assert_eq!(z.apply_from(1, [0xB3, 64, 0], PORT_KEYS), Some([0xB3, 64, 0]));
        z.set_releasing(1, Zone { sustain: false, channel: 4, port: Some(PORT_KEYS), ..Zone::default() }, &mut |m| out.push(m));
        assert!(out.is_empty());
    }

    #[test]
    fn bend_modwheel_and_aftertouch_filter_per_zone_including_poly_at() {
        let mut z = Zones::new(2);
        // Slot 0: piano split without bend, mod wheel or aftertouch; slot 1: lead with all on.
        z.set(0, Zone { hi: 59, bend: false, modwheel: false, aftertouch: false, ..Zone::default() });
        z.set(1, Zone { lo: 60, ..Zone::default() });
        assert_eq!(z.apply(0, [0x90, 48, 100]), Some([0x90, 48, 100]));
        assert_eq!(z.apply(1, [0x90, 72, 100]), Some([0x90, 72, 100]));
        // Pitch bend reaches only the lead, not the piano.
        assert_eq!(z.apply(0, [0xE0, 0, 96]), None);
        assert_eq!(z.apply(1, [0xE0, 0, 96]), Some([0xE0, 0, 96]));
        // Mod wheel CC 1 reaches only the lead; other CCs (e.g. CC 74) still pass.
        assert_eq!(z.apply(0, [0xB0, 1, 80]), None);
        assert_eq!(z.apply(1, [0xB0, 1, 80]), Some([0xB0, 1, 80]));
        assert_eq!(z.apply(0, [0xB0, 74, 50]), Some([0xB0, 74, 50]));
        // Channel AT (0xD0) and poly AT (0xA0) are both blocked on slot 0 and pass on slot 1.
        assert_eq!(z.apply(0, [0xD0, 70, 0]), None);
        assert_eq!(z.apply(1, [0xD0, 70, 0]), Some([0xD0, 70, 0]));
        assert_eq!(z.apply(0, [0xA0, 48, 60]), None);
        assert_eq!(z.apply(1, [0xA0, 72, 60]), Some([0xA0, 72, 60]));
        // Note-off still ends the piano note cleanly.
        assert_eq!(z.apply(0, [0x80, 48, 0]), Some([0x80, 48, 0]));
    }

    #[test]
    fn zone_change_resets_stuck_bend_mod_and_aftertouch_to_rest() {
        let mut z = Zones::new(1);
        assert_eq!(z.apply(0, [0xE0, 0, 100]), Some([0xE0, 0, 100]));
        assert_eq!(z.apply(0, [0xB0, 1, 90]), Some([0xB0, 1, 90]));
        assert_eq!(z.apply(0, [0xD0, 64, 0]), Some([0xD0, 64, 0]));

        // Step change / morph suppression disables bend, modwheel and aftertouch mid-gesture:
        // all three emit return-to-rest once so the plugin cannot stick bent or vibrating.
        let mut out = Vec::new();
        z.set_releasing(0, Zone { bend: false, modwheel: false, aftertouch: false, ..Zone::default() }, &mut |m| out.push(m));
        assert_eq!(out, vec![[0xE0, 0, 64], [0xB0, 1, 0], [0xD0, 0, 0]]);

        // Re-applying emits nothing more.
        out.clear();
        z.set_releasing(0, Zone::default(), &mut |m| out.push(m));
        assert!(out.is_empty());

        // Returning to rest naturally clears the bit so a later disable emits nothing.
        assert_eq!(z.apply(0, [0xE0, 0, 100]), Some([0xE0, 0, 100]));
        assert_eq!(z.apply(0, [0xE0, 0, 64]), Some([0xE0, 0, 64]));
        assert_eq!(z.apply(0, [0xB0, 1, 90]), Some([0xB0, 1, 90]));
        assert_eq!(z.apply(0, [0xB0, 1, 0]), Some([0xB0, 1, 0]));
        assert_eq!(z.apply(0, [0xD0, 64, 0]), Some([0xD0, 64, 0]));
        assert_eq!(z.apply(0, [0xD0, 0, 0]), Some([0xD0, 0, 0]));
        z.set_releasing(0, Zone { bend: false, modwheel: false, aftertouch: false, ..Zone::default() }, &mut |m| out.push(m));
        assert!(out.is_empty());
    }

    #[test]
    fn silence_resets_any_non_rest_bend_mod_and_aftertouch() {
        let mut z = Zones::new(1);
        assert_eq!(z.apply(0, [0xE0, 0, 120]), Some([0xE0, 0, 120]));
        assert_eq!(z.apply(0, [0xB0, 1, 100]), Some([0xB0, 1, 100]));
        assert_eq!(z.apply(0, [0xD0, 50, 0]), Some([0xD0, 50, 0]));
        let mut got = Vec::new();
        z.silence(0, &mut |m| got.push(m));
        assert!(got.contains(&[0xE0, 0, 64]));
        assert!(got.contains(&[0xB0, 1, 0]));
        assert!(got.contains(&[0xD0, 0, 0]));
        assert_eq!(got.len(), 48 + 3);
    }
}
