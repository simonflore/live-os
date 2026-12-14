// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the MPC app tells the surface at start-up and every few seconds, replayed so the surface
//! talks to us. The bytes are the model's (`SurfaceMap::startup`, `SurfaceMap::heartbeat`); the
//! Key 37 G2's, Seen 2026-12-06, are in `common/src/device/models/key37_g2.rs`.
use common::device::SurfaceMap;
use std::time::Duration;

/// How often `map.heartbeat` goes out after start-up.
pub fn heartbeat_every(map: &SurfaceMap) -> Duration {
    Duration::from_millis(map.heartbeat_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::device::models::key37_g2::{HEARTBEAT, STARTUP};

    /// Splits a write into SysEx messages; panics on bytes outside F0 .. F7.
    fn messages(w: &[u8]) -> Vec<&[u8]> {
        let mut out = vec![];
        let mut i = 0;
        while i < w.len() {
            assert_eq!(w[i], 0xF0, "write does not start a SysEx at byte {i}: {w:02X?}");
            let end = i + w[i..].iter().position(|&b| b == 0xF7).expect("unterminated SysEx");
            assert!(w[i + 1..end].iter().all(|&b| b < 0x80), "status byte inside a SysEx");
            out.push(&w[i..=end]);
            i = end + 1;
        }
        out
    }

    #[test]
    fn every_write_is_whole_sysex_and_akai_lengths_match() {
        let mut akai = 0;
        for w in STARTUP.iter().chain([&HEARTBEAT]) {
            for m in messages(w) {
                if m[1] == 0x47 {
                    let len = ((m[5] as usize) << 7) | m[6] as usize;
                    assert_eq!(len, m.len() - 8, "length field of {m:02X?}");
                    akai += 1;
                }
            }
        }
        // 62, 41, 5B (3), 5A ×2, 65 ×34 (17 LEDs twice), 66-69 (4), 6A ×3, the 52 at start, and
        // the heartbeat itself: 48.
        assert_eq!(akai, 48);
        assert_eq!(heartbeat_every(&common::device::models::key37_g2::SURFACE), Duration::from_secs(4));
    }
}
