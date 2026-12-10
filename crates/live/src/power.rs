// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The power button: a press asks "Power off?" on the screen, a second press (or a tap) says yes.
//!
//! Seen 2026-12-06: the button is `KEY_POWER` on two input devices, the RK805/806 PMIC's power key
//! and a `gpio-keys` "GPIO Key POWER". Under the stock app the app reads them; under Live OS nobody
//! did, so a press did nothing. Ours (2026-12-09): lived reads both devices (never grabbed, so
//! Akai's `az01-pwrbtn` emergency path still sees them) and the brain runs this prompt.
//!
//! Ours, for the stage: a press never stops the sound. It only opens the prompt, which closes by
//! itself after [`OPEN_FOR`] or on Cancel. Presses within [`SETTLE`] of the one that opened it are
//! ignored, because one press can arrive from both devices and a button can bounce. Confirming
//! saves (or, without autosave, saves or drops the unsaved songs as chosen) and then lived exits
//! with [`EXIT_POWER_OFF`]; superd then powers the unit off with `systemctl poweroff`.

use std::time::{Duration, Instant};

/// lived's exit code that asks superd to power the unit off (superd's `policy::EXIT_POWER_OFF`).
pub const EXIT_POWER_OFF: u8 = 12;
/// How long the prompt stays without an answer.
pub const OPEN_FOR: Duration = Duration::from_secs(10);
/// A second press this soon after the first is the same press (both devices, or a bounce).
pub const SETTLE: Duration = Duration::from_millis(1000);
/// `KEY_POWER` in linux/input-event-codes.h.
pub const KEY_POWER: u16 = 116;
const EV_KEY: u16 = 1;

/// An answer on the screen.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Power off, saving every unsaved song first (also what a second press does).
    Save,
    /// Power off, dropping unsaved edits (only offered without autosave).
    Discard,
    Cancel,
}

impl Choice {
    pub fn parse(s: &str) -> Option<Choice> {
        match s {
            "save" | "off" => Some(Choice::Save),
            "discard" => Some(Choice::Discard),
            "cancel" => Some(Choice::Cancel),
            _ => None,
        }
    }
}

/// What the brain does after an event.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    Opened,
    Closed,
    /// Power off now; `save`: write the unsaved songs first.
    PowerOff { save: bool },
}

#[derive(Default, Debug)]
pub struct Prompt {
    opened: Option<Instant>,
    off: bool,
}

impl Prompt {
    pub fn new() -> Prompt {
        Prompt::default()
    }

    pub fn is_open(&self) -> bool {
        self.opened.is_some()
    }

    /// Confirmed: lived is on its way out.
    pub fn powering_off(&self) -> bool {
        self.off
    }

    /// Whole seconds until the prompt closes by itself (for the screen).
    pub fn left_s(&self, now: Instant) -> u8 {
        self.opened.map_or(0, |t| OPEN_FOR.saturating_sub(now.saturating_duration_since(t)).as_secs_f32().ceil() as u8)
    }

    /// The power button went down.
    pub fn key(&mut self, now: Instant) -> Step {
        if self.off {
            return Step::Nothing;
        }
        match self.opened {
            None => {
                self.opened = Some(now);
                Step::Opened
            }
            Some(t) if now.saturating_duration_since(t) < SETTLE => Step::Nothing,
            Some(_) => self.confirm(true),
        }
    }

    /// An answer from the screen. Only counts while the prompt is open.
    pub fn choose(&mut self, c: Choice) -> Step {
        if self.off || self.opened.is_none() {
            return Step::Nothing;
        }
        match c {
            Choice::Save => self.confirm(true),
            Choice::Discard => self.confirm(false),
            Choice::Cancel => self.close(),
        }
    }

    /// Any other control touched: the player is busy with something else, so the prompt goes.
    pub fn other_control(&mut self) -> Step {
        if self.off || self.opened.is_none() {
            return Step::Nothing;
        }
        self.close()
    }

    /// Closes an unanswered prompt after `OPEN_FOR`.
    pub fn tick(&mut self, now: Instant) -> Step {
        match self.opened {
            Some(t) if !self.off && now.saturating_duration_since(t) >= OPEN_FOR => self.close(),
            _ => Step::Nothing,
        }
    }

    fn close(&mut self) -> Step {
        self.opened = None;
        Step::Closed
    }

    fn confirm(&mut self, save: bool) -> Step {
        self.off = true;
        Step::PowerOff { save }
    }
}

/// Whether an input device's key capability bitmap (sysfs `capabilities/key`: hex words, most
/// significant first, each `word_bits` wide) has `code`.
pub fn has_key(caps: &str, code: u16, word_bits: u32) -> bool {
    let words: Vec<&str> = caps.split_whitespace().collect();
    let (w, b) = ((code as u32 / word_bits) as usize, code as u32 % word_bits);
    let Some(word) = words.len().checked_sub(1 + w).and_then(|i| words.get(i)) else { return false };
    u64::from_str_radix(word, 16).is_ok_and(|v| v >> b & 1 == 1)
}

/// A power button press in one `struct input_event` (64-bit layout: 16 bytes of time, then type,
/// code and value, little-endian). Only the press, not its release or auto-repeat.
pub fn is_press(ev: &[u8; 24]) -> bool {
    let ty = u16::from_le_bytes([ev[16], ev[17]]);
    let code = u16::from_le_bytes([ev[18], ev[19]]);
    let value = i32::from_le_bytes([ev[20], ev[21], ev[22], ev[23]]);
    ty == EV_KEY && code == KEY_POWER && value == 1
}

/// The input devices that have a power key: `/dev/input/eventN` paths.
pub fn find_buttons() -> Vec<String> {
    let bits = usize::BITS;
    let mut v: Vec<String> = std::fs::read_dir("/sys/class/input")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with("event") {
                return None;
            }
            let caps = std::fs::read_to_string(e.path().join("device/capabilities/key")).ok()?;
            has_key(&caps, KEY_POWER, bits).then(|| format!("/dev/input/{name}"))
        })
        .collect();
    v.sort();
    v
}

/// Reads the power button on `dev` until it fails, calling `pressed` for each press. Blocking:
/// run it on its own thread.
pub fn watch(dev: &str, mut pressed: impl FnMut()) -> std::io::Result<()> {
    use std::io::Read;
    let mut f = std::fs::File::open(dev)?;
    let mut ev = [0u8; 24];
    loop {
        f.read_exact(&mut ev)?;
        if is_press(&ev) {
            pressed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn a_press_only_asks() {
        let (mut p, t0) = (Prompt::new(), Instant::now());
        assert_eq!(p.key(t0), Step::Opened);
        assert!(p.is_open() && !p.powering_off());
        assert_eq!(p.left_s(t0), 10);
    }

    #[test]
    fn the_same_press_from_both_devices_or_a_bounce_does_not_confirm() {
        let (mut p, t0) = (Prompt::new(), Instant::now());
        p.key(t0);
        assert_eq!(p.key(at(t0, 5)), Step::Nothing);
        assert_eq!(p.key(at(t0, 900)), Step::Nothing);
        assert!(!p.powering_off());
    }

    #[test]
    fn a_second_press_powers_off_and_saves() {
        let (mut p, t0) = (Prompt::new(), Instant::now());
        p.key(t0);
        assert_eq!(p.key(at(t0, 1500)), Step::PowerOff { save: true });
        assert!(p.powering_off());
        // Nothing after that changes it.
        assert_eq!(p.key(at(t0, 3000)), Step::Nothing);
        assert_eq!(p.choose(Choice::Cancel), Step::Nothing);
        assert_eq!(p.tick(at(t0, 60_000)), Step::Nothing);
    }

    #[test]
    fn the_prompt_closes_by_itself() {
        let (mut p, t0) = (Prompt::new(), Instant::now());
        p.key(t0);
        assert_eq!(p.tick(at(t0, 9_999)), Step::Nothing);
        assert_eq!(p.left_s(at(t0, 9_001)), 1);
        assert_eq!(p.tick(at(t0, 10_000)), Step::Closed);
        assert!(!p.is_open());
        // A press after that asks again instead of powering off.
        assert_eq!(p.key(at(t0, 11_000)), Step::Opened);
    }

    #[test]
    fn screen_answers_count_only_while_asking() {
        let mut p = Prompt::new();
        assert_eq!(p.choose(Choice::Save), Step::Nothing);
        p.key(Instant::now());
        assert_eq!(p.choose(Choice::Cancel), Step::Closed);
        p.key(Instant::now());
        assert_eq!(p.choose(Choice::Discard), Step::PowerOff { save: false });
    }

    #[test]
    fn another_control_closes_the_prompt() {
        let mut p = Prompt::new();
        assert_eq!(p.other_control(), Step::Nothing);
        p.key(Instant::now());
        assert_eq!(p.other_control(), Step::Closed);
    }

    #[test]
    fn choices_parse() {
        assert_eq!(Choice::parse("save"), Some(Choice::Save));
        assert_eq!(Choice::parse("discard"), Some(Choice::Discard));
        assert_eq!(Choice::parse("cancel"), Some(Choice::Cancel));
        assert_eq!(Choice::parse("reboot"), None);
    }

    #[test]
    fn power_key_in_a_capability_bitmap() {
        // KEY_POWER (116) is bit 52 of the second 64-bit word.
        assert!(has_key("10000000000000 0", KEY_POWER, 64));
        assert!(!has_key("0", KEY_POWER, 64));
        assert!(!has_key("", KEY_POWER, 64));
        assert!(!has_key("20000000000000 0", KEY_POWER, 64));
        // A keyboard-sized map: the power key is still the second word from the end.
        assert!(has_key("3 0 0 10000000000000 0", KEY_POWER, 64));
        // 32-bit words: bit 20 of the fourth word from the end.
        assert!(has_key("100000 0 0 0", KEY_POWER, 32));
    }

    #[test]
    fn only_the_press_of_the_power_key_counts() {
        let ev = |ty: u16, code: u16, value: i32| {
            let mut e = [0u8; 24];
            e[16..18].copy_from_slice(&ty.to_le_bytes());
            e[18..20].copy_from_slice(&code.to_le_bytes());
            e[20..24].copy_from_slice(&value.to_le_bytes());
            e
        };
        assert!(is_press(&ev(1, 116, 1)));
        assert!(!is_press(&ev(1, 116, 0)), "release");
        assert!(!is_press(&ev(1, 116, 2)), "auto-repeat");
        assert!(!is_press(&ev(0, 0, 0)), "sync");
        assert!(!is_press(&ev(1, 114, 1)), "another key");
    }
}
