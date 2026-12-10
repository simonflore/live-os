// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What one sound takes from the keybed: its keys, its velocities, transposed and curved.
//! Runs on the render thread: no allocation.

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
    /// Keys past each edge it still plays, softer the further out (`Layer::fade`).
    pub fade: u8,
    /// The channel it takes, 1-16; 0 any channel.
    pub channel: u8,
    /// The input it takes (`PORT_KEYS` the MPC's own keys and pads' port, `PORT_DIN` MIDI IN,
    /// more for USB devices, `PORT_NONE` none); None: any input.
    pub port: Option<u8>,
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
        Zone { lo: 0, hi: 127, transpose: 0, vel_lo: 1, vel_hi: 127, curve: Curve::Normal, sustain: true, fade: 0, channel: 0, port: Some(PORT_KEYS) }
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
        Zone { lo, hi, transpose, vel_lo, vel_hi, curve: l.curve, sustain: l.sustain, fade: l.fade, channel: l.channel, port }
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
    pub fn apply(&self, mut d: [u8; 3]) -> Option<[u8; 3]> {
        let kind = d[0] & 0xF0;
        if kind == 0xB0 && d[1] == 64 && !self.sustain {
            return None;
        }
        if !matches!(kind, 0x80 | 0x90 | 0xA0) {
            return Some(d);
        }
        let out = self.outside(d[1]);
        if out > self.fade {
            return None;
        }
        let n = d[1] as i16 + self.transpose as i16;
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
}

impl Zones {
    pub fn new(slots: usize) -> Zones {
        Zones { zones: vec![Zone::default(); slots], sent: vec![[[0; 128]; 16]; slots] }
    }

    pub fn set(&mut self, slot: usize, zone: Zone) {
        self.zones[slot] = zone;
    }

    /// Forgets what `slot` holds (it was silenced or given another plugin).
    pub fn forget(&mut self, slot: usize) {
        self.sent[slot] = [[0; 128]; 16];
    }

    /// Silences `slot` whatever channel its notes came in on: forgets what it holds and calls
    /// `out` with sustain off, all notes off and all sound off on each of the 16 channels. Not
    /// filtered by the zone's channel, so a sound played from an external keyboard on its own
    /// channel is silenced too. No allocation.
    pub fn silence(&mut self, slot: usize, out: &mut impl FnMut([u8; 3])) {
        self.forget(slot);
        for ch in 0..16u8 {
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
            let held = &mut self.sent[slot][ch][key];
            if *held == 0 {
                return None;
            }
            let note = *held - 1;
            if off {
                *held = 0;
            }
            return Some([d[0], note, d[2]]);
        }
        let out = self.zones[slot].apply(d)?;
        if kind == 0x90 {
            self.sent[slot][ch][key] = out[1] + 1;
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
