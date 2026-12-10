// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Which drawbar pulls reach the engine. The touch screen reports a finger's place many times a
//! second; each report used to set the drawbar again, and every set is a plugin call plus a panel
//! refresh, even when the bar stayed on its notch. Ours: a pull goes out only when it moves the bar
//! to another notch (0..8) than the panel shows, and the same notch is not sent twice in a row
//! while the panel catches up.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a sent notch counts as on its way (the engine answers and the panel redraws well
/// within it); after that only the panel's notch counts, so a Q-Link that moved the bar since
/// does not swallow the next pull.
pub const IN_FLIGHT: Duration = Duration::from_millis(250);

/// The notches sent last, per parameter.
#[derive(Default)]
pub struct Pulls {
    sent: HashMap<i32, (i32, Instant)>,
}

/// A 0..1 drawbar value as its notch, 0..8.
pub fn notch(value: f32) -> i32 {
    (value.clamp(0.0, 1.0) * 8.0).round() as i32
}

impl Pulls {
    /// Whether a pull of `param` to `value` (0..1) goes out, when the panel shows the bar at
    /// notch `shown` (None: the panel does not know it). Remembers what goes out.
    pub fn wanted(&mut self, param: i32, value: f32, shown: Option<i32>, now: Instant) -> bool {
        let want = notch(value);
        if let Some(&(n, at)) = self.sent.get(&param) {
            if n == want && now.saturating_duration_since(at) < IN_FLIGHT {
                return false;
            }
        }
        if shown == Some(want) {
            return false;
        }
        self.sent.insert(param, (want, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_resting_on_a_notch_sends_it_once() {
        let mut p = Pulls::default();
        let t = Instant::now();
        assert!(p.wanted(5, 0.5, Some(2), t), "the first move to notch 4 goes out");
        // Twenty more reports on the same notch while the panel still shows 2.
        for i in 1..=20 {
            assert!(!p.wanted(5, 0.5 + 0.01, Some(2), t + Duration::from_millis(i * 8)), "report {i}");
        }
        // The panel caught up: still nothing to send.
        assert!(!p.wanted(5, 0.5, Some(4), t + Duration::from_millis(400)));
    }

    #[test]
    fn each_new_notch_goes_out_and_bars_are_apart() {
        let mut p = Pulls::default();
        let t = Instant::now();
        assert!(p.wanted(5, 0.5, Some(2), t));
        assert!(p.wanted(5, 0.625, Some(2), t + Duration::from_millis(10)), "notch 5");
        assert!(p.wanted(6, 0.625, Some(2), t + Duration::from_millis(10)), "another bar to the same notch");
        assert!(p.wanted(5, 0.5, Some(5), t + Duration::from_millis(20)), "back to notch 4");
    }

    #[test]
    fn a_bar_moved_elsewhere_since_takes_the_same_pull_again() {
        let mut p = Pulls::default();
        let t = Instant::now();
        assert!(p.wanted(5, 1.0, Some(0), t));
        // A Q-Link took the bar back to 3; a second later the finger pulls it to 8 again.
        assert!(p.wanted(5, 1.0, Some(3), t + Duration::from_secs(1)));
    }

    #[test]
    fn already_there_is_not_sent() {
        let mut p = Pulls::default();
        assert!(!p.wanted(5, 0.75, Some(6), Instant::now()));
    }
}
