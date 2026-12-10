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
}

impl Default for Outs {
    fn default() -> Outs {
        Outs { targets: [None; MAX_OUT], touched: [[0; MAX_PORTS]; MAX_OUT] }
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
        if (t.port as usize) >= MAX_PORTS || !Pass::from_bits(t.pass).lets(d[0], d[1]) {
            return None;
        }
        let ch = t.channel.clamp(1, 16) - 1;
        self.touched[k][t.port as usize] |= 1 << ch;
        let status = (d[0] & 0xF0) | ch;
        Some((t.port, [status, d[1], d[2]], rig::midi::msg_len(status)))
    }

    /// Sustain off, all notes off and all sound off on every port and channel layer `k` sent
    /// to, then it forgets them.
    pub fn silence(&mut self, k: usize, out: &mut impl FnMut(u8, [u8; 3], u8)) {
        for port in 0..MAX_PORTS {
            let mut chs = std::mem::take(&mut self.touched[k][port]);
            while chs != 0 {
                let ch = chs.trailing_zeros() as u8;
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
