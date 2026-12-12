// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The hang watchdog. `superd` restarts a child that exits; this catches one that is still there
//! but no longer plays: a render loop stuck in the codec, a deadlock.
//!
//! The engine writes a counter into the heartbeat file about twice a second while its render loop
//! moves (`lived`: `LIVE_HEARTBEAT`). `superd` reads the file and kills the child once the content
//! has not changed for the limit; the kill counts as a crash, so the usual policy restarts it.
//!
//! Ours: the watchdog is armed by the first beat. A child that never beats (safe mode's engined,
//! an older lived) is never killed for it, and neither is one still starting. Time is counted on
//! the monotonic clock from when `superd` saw the content change, never from the file's own
//! time: the unit's clock jumps when Wi-Fi sets it.

use std::time::{Duration, Instant};

/// The variable that tells the engine where to beat.
pub const HEARTBEAT_ENV: &str = "LIVE_HEARTBEAT";

/// How long normal mode has to produce its first heartbeat before it is treated as hung at
/// startup (above lived's 30 s port wait `START_WAIT`).
pub const STARTUP_LIMIT: Duration = Duration::from_secs(45);

pub struct Watchdog {
    limit: Duration,
    /// When set, the child must produce its first beat within this long of `started`.
    startup: Option<(Instant, Duration)>,
    /// The last content seen, and when it was first seen.
    last: Option<(String, Instant)>,
}

impl Watchdog {
    pub fn new(limit: Duration) -> Watchdog {
        Watchdog { limit, startup: None, last: None }
    }

    /// A watchdog that also catches a child that hangs during startup without ever beating.
    pub fn with_startup(limit: Duration, startup: Duration, started: Instant) -> Watchdog {
        Watchdog { limit, startup: Some((started, startup.max(limit))), last: None }
    }

    /// True once at least one heartbeat has been observed.
    pub fn has_beaten(&self) -> bool {
        self.last.is_some()
    }

    /// `beat` is the heartbeat file's content now, None while there is no file. True when the
    /// child has stopped beating for longer than the limit (or never beat within its startup limit).
    pub fn hung(&mut self, beat: Option<String>, now: Instant) -> bool {
        let Some(beat) = beat else {
            return match (&self.last, self.startup) {
                (None, Some((started, limit))) => now.saturating_duration_since(started) > limit,
                _ => false,
            };
        };
        match &mut self.last {
            Some((old, at)) if *old == beat => now.saturating_duration_since(*at) > self.limit,
            _ => {
                self.last = Some((beat, now));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    #[test]
    fn a_child_that_never_beats_is_left_alone() {
        let (mut w, t) = (Watchdog::new(LIMIT), Instant::now());
        assert!(!w.has_beaten());
        assert!(!w.hung(None, t));
        assert!(!w.hung(None, t + Duration::from_secs(600)));
    }

    #[test]
    fn a_child_with_a_startup_timeout_that_never_beats_is_caught() {
        let t = Instant::now();
        let mut w = Watchdog::with_startup(LIMIT, STARTUP_LIMIT, t);
        assert!(!w.has_beaten());
        assert!(!w.hung(None, t + STARTUP_LIMIT), "at the startup limit is not over it");
        assert!(w.hung(None, t + STARTUP_LIMIT + Duration::from_millis(100)));
        assert!(!w.has_beaten());
    }

    #[test]
    fn a_first_beat_within_startup_switches_to_the_normal_limit() {
        let t = Instant::now();
        let mut w = Watchdog::with_startup(LIMIT, STARTUP_LIMIT, t);
        assert!(!w.hung(None, t + Duration::from_secs(20)));
        assert!(!w.has_beaten());
        assert!(!w.hung(Some("1".into()), t + Duration::from_secs(25)));
        assert!(w.has_beaten());
        assert!(!w.hung(Some("1".into()), t + Duration::from_secs(30)));
        assert!(w.hung(Some("1".into()), t + Duration::from_millis(30_100)));
    }

    #[test]
    fn a_beating_child_is_left_alone_and_a_stopped_one_is_caught_after_the_limit() {
        let (mut w, t) = (Watchdog::new(LIMIT), Instant::now());
        for i in 0..20u64 {
            assert!(!w.hung(Some(i.to_string()), t + Duration::from_secs(i)));
        }
        assert!(w.has_beaten());
        let stuck = t + Duration::from_secs(19);
        assert!(!w.hung(Some("19".into()), stuck + Duration::from_secs(5)), "at the limit is not over it");
        assert!(w.hung(Some("19".into()), stuck + Duration::from_millis(5100)));
    }

    #[test]
    fn a_beat_after_a_long_pause_starts_the_count_again() {
        let (mut w, t) = (Watchdog::new(LIMIT), Instant::now());
        assert!(!w.hung(Some("1".into()), t));
        assert!(!w.hung(Some("2".into()), t + Duration::from_secs(4)));
        assert!(!w.hung(Some("2".into()), t + Duration::from_secs(8)));
        assert!(w.hung(Some("2".into()), t + Duration::from_secs(10)));
    }
}
