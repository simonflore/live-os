// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Raw MIDI bytes from a surface port to channel messages and the volume knob's SysEx.
//!
//! Seen 2026-11-27: on the surface's Private port, buttons are notes on channel 1,
//! Q-Links CC 16-19 and the data wheel CC 100 are relative, Q-Link touch is notes 84-87 on
//! channel 1, the mod wheel is CC 1 and pitch bend arrives on channel 16. Seen 2026-12-07: the
//! keybed is notes on channel 16 and the pads notes on channel 10, both on Private.
//! What each message means is `controls::decode`.

/// A complete channel message: status byte and up to two data bytes (unused ones are 0).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Msg(pub [u8; 3]);

/// What the parser yields: a channel message, or the MAIN VOLUME knob's SysEx.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Channel(Msg),
    /// Seen 2026-12-07: `F0 47 7F 01 5B 00 01 vv F7`, absolute 0..=127. Reported 2026-12-21: a Live
    /// III says 58 where the Key 37 says 01 (its SysEx device).
    Volume(u8),
}

const VOLUME_PREFIX: [u8; 7] = [0xF0, 0x47, 0x7F, 0x01, 0x5B, 0x00, 0x01];
/// Longest SysEx kept; anything longer is dropped whole.
const SYSEX_MAX: usize = 16;

/// Running status, real-time bytes and SysEx handled; one byte in, at most one message out.
#[derive(Default)]
pub struct Parser {
    status: u8,
    data: [u8; 2],
    have: usize,
    in_sysex: bool,
    sysex: [u8; SYSEX_MAX],
    sysex_len: usize,
}

fn data_len(status: u8) -> usize {
    match status & 0xF0 {
        0xC0 | 0xD0 => 1,
        _ => 2,
    }
}

impl Parser {
    pub fn push(&mut self, b: u8) -> Option<Parsed> {
        if b >= 0xF8 {
            return None; // real-time: may arrive anywhere, carries no channel data
        }
        if b == 0xF0 {
            self.in_sysex = true;
            self.status = 0;
            self.sysex[0] = b;
            self.sysex_len = 1;
            return None;
        }
        if b >= 0xF0 {
            // F7 ends SysEx; other system common messages cancel running status.
            let ended = self.in_sysex && b == 0xF7;
            self.in_sysex = false;
            self.status = 0;
            self.have = 0;
            if ended && self.sysex_len <= SYSEX_MAX {
                let s = &self.sysex[..self.sysex_len];
                if s.len() == VOLUME_PREFIX.len() + 1 && s[..3] == VOLUME_PREFIX[..3] && matches!(s[3], 0x01 | 0x58) && s[4..VOLUME_PREFIX.len()] == VOLUME_PREFIX[4..] {
                    return Some(Parsed::Volume(s[VOLUME_PREFIX.len()]));
                }
            }
            return None;
        }
        if b & 0x80 != 0 {
            self.in_sysex = false;
            self.status = b;
            self.have = 0;
            return None;
        }
        if self.in_sysex {
            if self.sysex_len < SYSEX_MAX {
                self.sysex[self.sysex_len] = b;
            }
            self.sysex_len = self.sysex_len.saturating_add(1);
            return None;
        }
        if self.status == 0 {
            return None;
        }
        self.data[self.have] = b;
        self.have += 1;
        if self.have < data_len(self.status) {
            return None;
        }
        self.have = 0;
        let d2 = if data_len(self.status) == 2 { self.data[1] } else { 0 };
        Some(Parsed::Channel(Msg([self.status, self.data[0], d2])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(bytes: &[u8]) -> Vec<Msg> {
        feed_all(bytes)
            .into_iter()
            .filter_map(|p| match p {
                Parsed::Channel(m) => Some(m),
                Parsed::Volume(_) => None,
            })
            .collect()
    }

    fn feed_all(bytes: &[u8]) -> Vec<Parsed> {
        let mut p = Parser::default();
        bytes.iter().filter_map(|&b| p.push(b)).collect()
    }

    #[test]
    fn volume_sysex_is_parsed() {
        assert_eq!(feed_all(&[0xF0, 0x47, 0x7F, 0x01, 0x5B, 0x00, 0x01, 0x40, 0xF7]), vec![Parsed::Volume(64)]);
        let heartbeat = [0xF0, 0x47, 0x7F, 0x01, 0x53, 0x00, 0x05, 0x23, 0x43, 0x2C, 0x60, 0x01, 0xF7];
        assert_eq!(feed_all(&heartbeat), vec![]);
        let mut long = vec![0xF0, 0x47, 0x7F, 0x01, 0x5B, 0x00, 0x01];
        long.resize(39, 0x10);
        long.push(0xF7);
        long.extend([0x9F, 0x3C, 0x64]);
        assert_eq!(feed_all(&long), vec![Parsed::Channel(Msg([0x9F, 0x3C, 0x64]))]);
    }

    #[test]
    fn parses_note_on_and_running_status() {
        assert_eq!(feed(&[0x90, 60, 100, 62, 90]), vec![Msg([0x90, 60, 100]), Msg([0x90, 62, 90])]);
    }

    #[test]
    fn one_data_byte_messages() {
        assert_eq!(feed(&[0xD0, 40, 50]), vec![Msg([0xD0, 40, 0]), Msg([0xD0, 50, 0])]);
    }

    #[test]
    fn realtime_bytes_inside_a_message_are_ignored() {
        assert_eq!(feed(&[0x90, 0xF8, 60, 0xFE, 100]), vec![Msg([0x90, 60, 100])]);
    }

    #[test]
    fn sysex_is_skipped_and_cancels_running_status() {
        assert_eq!(feed(&[0x90, 60, 100, 0xF0, 0x7E, 1, 2, 0xF7, 61, 100, 0x80, 60, 0]), vec![
            Msg([0x90, 60, 100]),
            Msg([0x80, 60, 0])
        ]);
    }

    #[test]
    fn data_before_any_status_is_dropped() {
        assert_eq!(feed(&[60, 100, 0xB0, 1, 64]), vec![Msg([0xB0, 1, 64])]);
    }

}
