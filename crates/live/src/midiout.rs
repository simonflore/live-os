// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI out layers on the render thread: after its zone (`crate::zone`), a message for a MIDI
//! out layer is filtered by what the layer lets through and moved to the layer's channel, for
//! its device's port. The routers see these layers as slots `SLOTS..SLOTS + MAX_OUT`, so held
//! notes, the pedal and a step change work for them as for any sound. No allocation.

use rig::midi::Pass;

/// MIDI out layers a step can play at once. Ours.
pub const MAX_OUT: usize = 8;
/// Ports lived keeps rings for: 0 the MPC's keys (never an output), 1 DIN, then USB devices.
pub const MAX_PORTS: usize = 8;

/// Where a MIDI out layer's messages go.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OutTarget {
    pub port: u8,
    /// 1-16.
    pub channel: u8,
    /// `Pass::bits`.
    pub pass: u8,
}

/// Every out layer's target, and per layer the ports and channels it has sent to since it was
/// last silenced, so a panic reaches them even after the layer moved on.
pub struct Outs {
    targets: [Option<OutTarget>; MAX_OUT],
    /// Per layer: bit `ch` of `touched[k][port]` set when it sent on that channel.
    touched: [[u16; MAX_PORTS]; MAX_OUT],
    /// Per layer: the notes it has sounding (a bit per note number) and whether it holds the
    /// pedal down, so their end gets through when the layer no longer lets notes or the pedal
    /// through (the next step's layer on the same device and channel, or an edit).
    held: [u128; MAX_OUT],
    pedal: [bool; MAX_OUT],
    /// Per layer: the controllers it moved away from rest (`AWAY_*` bits), so they go back to
    /// rest when the layer no longer lets them through or leaves its device and channel.
    away: [u8; MAX_OUT],
}

const AWAY_BEND: u8 = 1;
const AWAY_MOD: u8 = 2;
const AWAY_PRESSURE: u8 = 4;

/// The rest message for each `AWAY_*` bit on channel `ch` (0-15), with what lets it through.
fn rests(ch: u8) -> [(u8, [u8; 3], u8); 3] {
    [(AWAY_BEND, [0xE0 | ch, 0, 64], 3), (AWAY_MOD, [0xB0 | ch, 1, 0], 3), (AWAY_PRESSURE, [0xD0 | ch, 0, 0], 2)]
}

impl Default for Outs {
    fn default() -> Outs {
        Outs { targets: [None; MAX_OUT], touched: [[0; MAX_PORTS]; MAX_OUT], held: [0; MAX_OUT], pedal: [false; MAX_OUT], away: [0; MAX_OUT] }
    }
}

impl Outs {
    /// Gives layer `k` a target. When it had another one, `off` gets sustain off and all notes
    /// off for the old one first (the brain keeps one target per layer for as long as it can,
    /// so this happens only when a layer is handed to another device or channel).
    pub fn set(&mut self, k: usize, t: Option<OutTarget>, off: &mut impl FnMut(u8, [u8; 3], u8)) -> bool {
        let old = self.targets[k];
        let moved = matches!((old, t), (Some(a), Some(b)) if (a.port, a.channel) != (b.port, b.channel)) || (old.is_some() && t.is_none());
        if moved {
            self.silence(k, off);
        } else if let (Some(a), Some(b)) = (old, t) {
            // The same device and channel, letting less through: what it no longer lets
            // through goes back to rest, else a bend or mod wheel stays where it was left.
            let pass = Pass::from_bits(b.pass);
            if (a.port as usize) < MAX_PORTS {
                let ch = a.channel.clamp(1, 16) - 1;
                for (bit, m, n) in rests(ch) {
                    if self.away[k] & bit != 0 && !pass.lets(m[0], m[1]) {
                        off(a.port, m, n);
                        self.away[k] &= !bit;
                    }
                }
            }
        }
        self.targets[k] = t;
        moved
    }

    pub fn target(&self, k: usize) -> Option<OutTarget> {
        self.targets[k]
    }

    /// The message as layer `k` sends it, with its port and length, or None when it does not
    /// let it through.
    pub fn map(&mut self, k: usize, d: [u8; 3]) -> Option<(u8, [u8; 3], u8)> {
        let t = self.targets[k]?;
        if (t.port as usize) >= MAX_PORTS {
            return None;
        }
        // The end of a note this layer has sounding, and the pedal it holds down coming up,
        // always go: without them the instrument keeps the note or the pedal for good.
        let kind = d[0] & 0xF0;
        let bit = 1u128 << (d[1] & 0x7F);
        let note_off = kind == 0x80 || (kind == 0x90 && d[2] == 0);
        let pedal_up = kind == 0xB0 && d[1] == 64 && d[2] < 64;
        let ends = (note_off && self.held[k] & bit != 0) || (pedal_up && self.pedal[k]);
        if !ends && !Pass::from_bits(t.pass).lets(d[0], d[1]) {
            return None;
        }
        match kind {
            0x90 if d[2] > 0 => self.held[k] |= bit,
            0x80 | 0x90 => self.held[k] &= !bit,
            0xB0 if d[1] == 64 => self.pedal[k] = d[2] >= 64,
            0xB0 if d[1] == 1 => self.mark(k, AWAY_MOD, d[2] != 0),
            0xE0 => self.mark(k, AWAY_BEND, (d[1], d[2]) != (0, 64)),
            0xD0 => self.mark(k, AWAY_PRESSURE, d[1] != 0),
            _ => {}
        }
        let ch = t.channel.clamp(1, 16) - 1;
        self.touched[k][t.port as usize] |= 1 << ch;
        let status = (d[0] & 0xF0) | ch;
        Some((t.port, [status, d[1], d[2]], rig::midi::msg_len(status)))
    }

    fn mark(&mut self, k: usize, bit: u8, away: bool) {
        if away {
            self.away[k] |= bit;
        } else {
            self.away[k] &= !bit;
        }
    }

    /// Sustain off, all notes off and all sound off on every port and channel layer `k` sent
    /// to, with the bend, mod wheel and aftertouch it left away from rest put back, then it
    /// forgets them.
    pub fn silence(&mut self, k: usize, out: &mut impl FnMut(u8, [u8; 3], u8)) {
        (self.held[k], self.pedal[k]) = (0, false);
        let away = std::mem::take(&mut self.away[k]);
        for port in 0..MAX_PORTS {
            let mut chs = std::mem::take(&mut self.touched[k][port]);
            while chs != 0 {
                let ch = chs.trailing_zeros() as u8;
                for (bit, m, n) in rests(ch) {
                    if away & bit != 0 {
                        out(port as u8, m, n);
                    }
                }
                for cc in [64, 123, 120] {
                    out(port as u8, [0xB0 | ch, cc, 0], 3);
                }
                chs &= chs - 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(port: u8, channel: u8) -> Option<OutTarget> {
        Some(OutTarget { port, channel, pass: Pass::default().bits() })
    }

    #[test]
    fn a_message_moves_to_the_layers_channel_and_port() {
        let mut o = Outs::default();
        o.set(0, t(1, 2), &mut |_, _, _| panic!("nothing held"));
        assert_eq!(o.map(0, [0x90, 60, 100]), Some((1, [0x91, 60, 100], 3)));
        assert_eq!(o.map(0, [0xD5, 40, 0]), Some((1, [0xD1, 40, 0], 2)));
        assert_eq!(o.map(1, [0x90, 60, 100]), None, "a layer without a target");
    }

    #[test]
    fn what_a_layer_keeps_out_does_not_go() {
        let mut o = Outs::default();
        let pass = Pass { sustain: false, bend: false, ..Pass::default() };
        o.set(0, Some(OutTarget { port: 2, channel: 1, pass: pass.bits() }), &mut |_, _, _| {});
        assert_eq!(o.map(0, [0xB0, 64, 127]), None);
        assert_eq!(o.map(0, [0xE0, 0, 64]), None);
        assert!(o.map(0, [0xB0, 1, 64]).is_some());
        assert_eq!(o.map(0, [0xB0, 7, 64]).map(|m| m.1), Some([0xB0, 7, 64]), "volume from a keyboard is another controller");
    }

    #[test]
    fn a_held_note_and_the_pedal_end_after_the_layer_stopped_letting_them_through() {
        let mut o = Outs::default();
        o.set(0, t(1, 2), &mut |_, _, _| {});
        assert!(o.map(0, [0x90, 60, 100]).is_some());
        assert!(o.map(0, [0xB0, 64, 127]).is_some());
        // The next step's layer plays the same device and channel, without notes or the pedal.
        let narrow = Pass { notes: false, sustain: false, ..Pass::default() };
        assert!(!o.set(0, Some(OutTarget { port: 1, channel: 2, pass: narrow.bits() }), &mut |_, _, _| panic!("the same device and channel")));
        assert_eq!(o.map(0, [0x90, 62, 100]), None, "a new note stays out");
        assert_eq!(o.map(0, [0x80, 62, 0]), None, "and so does its end");
        assert_eq!(o.map(0, [0x80, 60, 0]), Some((1, [0x81, 60, 0], 3)), "the note held over the change ends");
        assert_eq!(o.map(0, [0xB0, 64, 0]), Some((1, [0xB1, 64, 0], 3)), "the pedal held over the change comes up");
        assert_eq!(o.map(0, [0x80, 60, 0]), None, "once");
        assert_eq!(o.map(0, [0xB0, 64, 0]), None, "once");
        assert_eq!(o.map(0, [0xB0, 64, 127]), None, "the pedal stays out after that");
    }

    #[test]
    fn moving_a_layer_silences_where_it_played_and_a_panic_reaches_every_channel_it_used() {
        let mut o = Outs::default();
        o.set(0, t(1, 2), &mut |_, _, _| {});
        o.map(0, [0x90, 60, 100]);
        let mut got = Vec::new();
        assert!(o.set(0, t(3, 5), &mut |p, m, _| got.push((p, m))));
        assert_eq!(got, vec![(1, [0xB1, 64, 0]), (1, [0xB1, 123, 0]), (1, [0xB1, 120, 0])]);
        got.clear();
        assert!(!o.set(0, t(3, 5), &mut |p, m, _| got.push((p, m))), "the same target");
        o.map(0, [0x90, 60, 100]);
        o.silence(0, &mut |p, m, _| got.push((p, m)));
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|(p, m)| *p == 3 && m[0] == 0xB4));
        got.clear();
        o.silence(0, &mut |p, m, _| got.push((p, m)));
        assert!(got.is_empty(), "forgotten after a silence");
    }
}
