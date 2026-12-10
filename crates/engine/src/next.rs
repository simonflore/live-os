// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Next lockout. Spec: "Footswitch lockout of 300 ms after a press, so a bounce can't skip
//! two steps." One gate covers every Next source together (the footswitch on DIN, `+`).

/// 300 ms at 44.1 kHz.
pub const LOCKOUT_FRAMES: u64 = 13230;

/// Accepts a Next press unless another was accepted less than `LOCKOUT_FRAMES` before it.
/// Releases never reach it: Next fires on the press.
pub struct NextGate {
    last: Option<u64>,
}

impl NextGate {
    pub fn new() -> NextGate {
        NextGate { last: None }
    }

    /// Whether a press at `frame` takes a step. Only accepted presses start a lockout.
    pub fn press(&mut self, frame: u64) -> bool {
        if self.last.is_some_and(|l| frame.saturating_sub(l) < LOCKOUT_FRAMES) {
            return false;
        }
        self.last = Some(frame);
        true
    }
}

impl Default for NextGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_gate_locks_out_300_ms() {
        let mut g = NextGate::new();
        assert!(g.press(0));
        assert!(!g.press(4410), "100 ms");
        assert!(!g.press(13229));
        assert!(g.press(13230));
        assert!(!g.press(13231));

        let mut g = NextGate::new();
        assert!(g.press(0));
        assert!(!g.press(10000));
        assert!(g.press(13230), "a refused press does not extend the lockout");
    }

    #[test]
    fn the_first_press_is_accepted_at_any_frame() {
        assert!(NextGate::new().press(5));
    }
}
