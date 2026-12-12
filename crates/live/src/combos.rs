// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The held button combinations that leave Live OS.
//!
//! - SHIFT + MENU held 2 s, at any time: back to the stock MPC app (exit 10).
//! - SHIFT + STOP held 2 s, at any time: safe mode (exit 11).
//! - SHIFT alone held 1 s in the first 15 s after the engine starts: back to the stock MPC app
//!   (exit 10). Ours (2026-12-12): the boot skip Open MPC asks an alternative OS to
//!   document. With the Launcher's AUTOSTART on, Live OS starts by itself at power-on; holding
//!   SHIFT while it comes up gives the stock app back without Live OS taking over.
//!
//! The start window counts SHIFT pressed in it, so it works whether or not the surface reports a
//! button that was already held when it opened (not seen yet). Any other combination button down
//! with SHIFT is not the boot skip, so SHIFT + MENU and SHIFT + STOP keep their own meaning.

pub const EXIT_TO_STOCK: u8 = 10;
pub const EXIT_SAFE_MODE: u8 = 11;
/// SHIFT + MENU or SHIFT + STOP is held this long.
pub const COMBO_HOLD_S: f64 = 2.0;
/// The boot skip: SHIFT alone is held this long …
pub const BOOT_SKIP_HOLD_S: f64 = 1.0;
/// … within this long after the engine starts.
pub const BOOT_SKIP_WINDOW_S: f64 = 15.0;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Want {
    Stock,
    Safe,
    BootSkip,
}

pub struct Combos {
    combo_frames: u64,
    skip_frames: u64,
    window_frames: u64,
    held: Option<(u64, Want)>,
}

impl Combos {
    pub fn new(sample_rate: u32) -> Combos {
        let f = |s: f64| (s * sample_rate as f64) as u64;
        Combos { combo_frames: f(COMBO_HOLD_S), skip_frames: f(BOOT_SKIP_HOLD_S), window_frames: f(BOOT_SKIP_WINDOW_S), held: None }
    }

    /// Once a block with the buttons' state; `frame` counts from the engine's start.
    /// Returns the exit code once a combination has been held long enough.
    pub fn poll(&mut self, frame: u64, shift: bool, menu: bool, stop: bool) -> Option<u8> {
        let want = match (shift, menu, stop) {
            (true, true, _) => Some(Want::Stock),
            (true, false, true) => Some(Want::Safe),
            (true, false, false) => Some(Want::BootSkip),
            _ => None,
        };
        let want = match want {
            Some(w) => w,
            None => {
                self.held = None;
                return None;
            }
        };
        let since = match self.held {
            Some((since, w)) if w == want => since,
            _ => {
                // A boot skip only starts inside the window.
                if want == Want::BootSkip && frame >= self.window_frames {
                    self.held = None;
                    return None;
                }
                self.held = Some((frame, want));
                frame
            }
        };
        let (need, code) = match want {
            Want::Stock => (self.combo_frames, EXIT_TO_STOCK),
            Want::Safe => (self.combo_frames, EXIT_SAFE_MODE),
            Want::BootSkip => (self.skip_frames, EXIT_TO_STOCK),
        };
        (frame - since >= need).then_some(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 1000; // one frame a millisecond
    const BLOCK: u64 = 10;

    /// Polls each block from `from` to `to` (ms) with the buttons given; the first exit code.
    fn hold(c: &mut Combos, from: u64, to: u64, shift: bool, menu: bool, stop: bool) -> Option<(u64, u8)> {
        let mut f = from;
        while f <= to {
            if let Some(code) = c.poll(f, shift, menu, stop) {
                return Some((f, code));
            }
            f += BLOCK;
        }
        None
    }

    #[test]
    fn shift_alone_held_one_second_early_goes_to_stock() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 3000, 5000, true, false, false), Some((4000, EXIT_TO_STOCK)));
    }

    #[test]
    fn shift_alone_held_briefly_does_nothing() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 3000, 3800, true, false, false), None);
        assert_eq!(c.poll(3810, false, false, false), None);
        assert_eq!(hold(&mut c, 3820, 4500, true, false, false), None);
    }

    #[test]
    fn shift_alone_after_the_window_does_nothing() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 15_000, 30_000, true, false, false), None);
    }

    #[test]
    fn shift_pressed_just_inside_the_window_still_counts() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 14_990, 17_000, true, false, false), Some((15_990, EXIT_TO_STOCK)));
    }

    #[test]
    fn shift_menu_and_shift_stop_still_need_two_seconds_any_time() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 60_000, 63_000, true, true, false), Some((62_000, EXIT_TO_STOCK)));
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 60_000, 63_000, true, false, true), Some((62_000, EXIT_SAFE_MODE)));
    }

    #[test]
    fn shift_stop_early_is_safe_mode_not_the_boot_skip() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 1000, 1500, true, false, false), None);
        // STOP joins: the hold starts again for safe mode, and SHIFT alone's second is gone.
        assert_eq!(hold(&mut c, 1510, 4000, true, false, true), Some((3510, EXIT_SAFE_MODE)));
    }

    #[test]
    fn menu_or_stop_without_shift_do_nothing() {
        let mut c = Combos::new(SR);
        assert_eq!(hold(&mut c, 0, 5000, false, true, true), None);
    }
}
