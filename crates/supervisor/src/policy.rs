// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What `superd` does when its child exits. Pure: the caller passes the time.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// `engined` exit codes (Ours, plan step 5).
pub const EXIT_STOPPED: i32 = 0;
pub const EXIT_TO_STOCK: i32 = 10;
pub const EXIT_SAFE_MODE: i32 = 11;
/// The power button's prompt was confirmed (`live::power`): power the unit off.
pub const EXIT_POWER_OFF: i32 = 12;
/// Start again at once, not counted as a crash: a setup restore waits for lived's next start
/// (`setup::resume`, 2026-12-10).
pub const EXIT_RESTART: i32 = 13;

/// A crash loop is a 3rd crash within this window (DIRECTION.md, Architecture).
pub const LOOP_WINDOW: Duration = Duration::from_secs(30);
pub const LOOP_CRASHES: usize = 3;
/// How long a child has to end after superd's SIGTERM before it is killed. Longer than lived
/// gives its brain to write every song's edits on a stop (`SAVE_MAX`, 25 s), so a clean stop is
/// never cut short; the unit's own stop timeout (live-start.sh) is longer still.
pub const TERM_GRACE: Duration = Duration::from_secs(30);
/// Pause before restarting after a crash, so a child that dies at once doesn't spin.
pub const RESTART_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Safe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Exited with this code.
    Code(i32),
    /// Killed by a signal (a crash, a panic with `panic = "abort"`, an OOM kill).
    Signal(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Restart { mode: Mode, after: Duration },
    /// Start the stock MPC app, then end.
    ToStock,
    /// End without starting anything.
    Stop,
    /// Power the unit off (after the screen has let go), then end.
    PowerOff,
}

pub struct Policy {
    mode: Mode,
    crashes: VecDeque<Instant>,
}

impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}

impl Policy {
    pub fn new() -> Policy {
        Policy { mode: Mode::Normal, crashes: VecDeque::with_capacity(LOOP_CRASHES) }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn on_exit(&mut self, exit: Exit, now: Instant) -> Action {
        match exit {
            Exit::Code(EXIT_STOPPED) => Action::Stop,
            Exit::Code(EXIT_TO_STOCK) => Action::ToStock,
            Exit::Code(EXIT_SAFE_MODE) => self.enter(Mode::Safe),
            Exit::Code(EXIT_POWER_OFF) => Action::PowerOff,
            Exit::Code(EXIT_RESTART) => Action::Restart { mode: self.mode, after: Duration::ZERO },
            _ => self.crash(now),
        }
    }

    fn enter(&mut self, mode: Mode) -> Action {
        self.mode = mode;
        self.crashes.clear();
        Action::Restart { mode, after: Duration::ZERO }
    }

    fn crash(&mut self, now: Instant) -> Action {
        while self.crashes.front().is_some_and(|&t| now.duration_since(t) > LOOP_WINDOW) {
            self.crashes.pop_front();
        }
        self.crashes.push_back(now);
        if self.crashes.len() < LOOP_CRASHES {
            return Action::Restart { mode: self.mode, after: RESTART_DELAY };
        }
        match self.mode {
            Mode::Normal => self.enter(Mode::Safe),
            // No sound at all is worse than the stock app.
            Mode::Safe => Action::ToStock,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CRASH: Exit = Exit::Signal(9);

    fn at(t0: Instant, s: f64) -> Instant {
        t0 + Duration::from_secs_f64(s)
    }

    #[test]
    fn a_crash_restarts_the_same_mode_after_a_pause() {
        let (mut p, t0) = (Policy::new(), Instant::now());
        assert_eq!(p.on_exit(CRASH, t0), Action::Restart { mode: Mode::Normal, after: RESTART_DELAY });
        assert_eq!(p.on_exit(Exit::Code(1), at(t0, 1.0)), Action::Restart { mode: Mode::Normal, after: RESTART_DELAY });
    }

    #[test]
    fn a_restart_asked_for_is_at_once_and_never_counts_as_a_crash() {
        let mut p = Policy::new();
        let t0 = Instant::now();
        for i in 0..5 {
            assert_eq!(p.on_exit(Exit::Code(EXIT_RESTART), at(t0, i as f64)), Action::Restart { mode: Mode::Normal, after: Duration::ZERO });
        }
        p.on_exit(CRASH, at(t0, 6.0));
        assert_eq!(p.on_exit(CRASH, at(t0, 7.0)), Action::Restart { mode: Mode::Normal, after: RESTART_DELAY });
    }

    #[test]
    fn third_restart_within_30_s_enters_safe_mode() {
        let (mut p, t0) = (Policy::new(), Instant::now());
        p.on_exit(CRASH, t0);
        p.on_exit(CRASH, at(t0, 10.0));
        assert_eq!(p.on_exit(CRASH, at(t0, 29.0)), Action::Restart { mode: Mode::Safe, after: Duration::ZERO });
        assert_eq!(p.mode(), Mode::Safe);
    }

    #[test]
    fn three_crashes_spread_over_31_s_stay_normal() {
        let (mut p, t0) = (Policy::new(), Instant::now());
        p.on_exit(CRASH, t0);
        p.on_exit(CRASH, at(t0, 15.0));
        assert_eq!(p.on_exit(CRASH, at(t0, 31.0)), Action::Restart { mode: Mode::Normal, after: RESTART_DELAY });
    }

    #[test]
    fn safe_mode_starts_with_a_clean_count() {
        let (mut p, t0) = (Policy::new(), Instant::now());
        for s in [0.0, 1.0, 2.0] {
            p.on_exit(CRASH, at(t0, s));
        }
        assert_eq!(p.mode(), Mode::Safe);
        assert_eq!(p.on_exit(CRASH, at(t0, 3.0)), Action::Restart { mode: Mode::Safe, after: RESTART_DELAY });
        assert_eq!(p.on_exit(CRASH, at(t0, 4.0)), Action::Restart { mode: Mode::Safe, after: RESTART_DELAY });
    }

    #[test]
    fn crash_loop_in_safe_mode_goes_to_stock() {
        let (mut p, t0) = (Policy::new(), Instant::now());
        assert_eq!(p.on_exit(Exit::Code(EXIT_SAFE_MODE), t0), Action::Restart { mode: Mode::Safe, after: Duration::ZERO });
        p.on_exit(CRASH, at(t0, 1.0));
        p.on_exit(CRASH, at(t0, 2.0));
        assert_eq!(p.on_exit(CRASH, at(t0, 3.0)), Action::ToStock);
    }

    #[test]
    fn exit_codes_ask_for_stock_safe_mode_or_a_stop() {
        let t0 = Instant::now();
        assert_eq!(Policy::new().on_exit(Exit::Code(EXIT_TO_STOCK), t0), Action::ToStock);
        assert_eq!(Policy::new().on_exit(Exit::Code(EXIT_STOPPED), t0), Action::Stop);
        assert_eq!(Policy::new().on_exit(Exit::Code(EXIT_POWER_OFF), t0), Action::PowerOff);
        let mut p = Policy::new();
        p.on_exit(Exit::Code(EXIT_SAFE_MODE), t0);
        // Asking for safe mode again in safe mode restarts it, and stock still works from there.
        assert_eq!(p.on_exit(Exit::Code(EXIT_SAFE_MODE), t0), Action::Restart { mode: Mode::Safe, after: Duration::ZERO });
        assert_eq!(p.on_exit(Exit::Code(EXIT_TO_STOCK), t0), Action::ToStock);
    }
}
