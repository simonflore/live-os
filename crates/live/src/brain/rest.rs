// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Browse, then load on rest: a preset picked while flicking through them is shown at once and
//! loaded once browsing rests.
//!
//! Ours (2026-12-12, the owner: "browse, then load on rest"): each step of the wheel, ▲▼ or a tap
//! loaded its preset, so a fast turn loaded every preset passed on the way. Now the newest pick
//! takes the place of one waiting, and only it is loaded, `REST` after the last move. The sound
//! playing stays until then. Anything else done meanwhile loads the pick first, so it lands on
//! the preset shown.

use super::*;

/// How long browsing has to rest before the preset picked is loaded.
pub const REST: Duration = Duration::from_millis(250);

/// What waits for browsing to rest.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rested {
    /// The selected sound's plugin preset (`Cmd::Program`, `Cmd::SetProgram`).
    Program(i32),
    /// The library preset at the trying cursor (`Cmd::TryPresets`, `TryMove`, `TryLetter`).
    Try,
}

impl Brain {
    /// A pick while browsing: it waits for browsing to rest, in place of one already waiting.
    pub(super) fn pick(&mut self, r: Rested, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.rest.is_some_and(|(w, _)| std::mem::discriminant(&w) != std::mem::discriminant(&r)) {
            self.load_picked(h, o); // another kind of pick: that one is not passed over
        }
        self.rest = Some((r, Instant::now()));
        self.changed = true;
    }

    /// Picks the selected sound's preset `index`: its name shows now, it loads on rest.
    pub(super) fn pick_program(&mut self, index: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(s) = self.sel_slot() else { return };
        if self.presets.len() <= index.max(0) as usize {
            if let Some(Resp::Programs { names }) = h.call(s, Req::Programs) {
                self.presets = names;
            }
        }
        self.program = index;
        self.preset = self.presets.get(index.max(0) as usize).cloned().unwrap_or_else(|| format!("Preset {}", index + 1));
        self.pick(Rested::Program(index), h, o);
    }

    /// The preset index picked and not loaded yet, if any.
    pub(super) fn picked_program(&self) -> Option<i32> {
        match self.rest {
            Some((Rested::Program(i), _)) => Some(i),
            _ => None,
        }
    }

    /// Loads what was picked once browsing has rested `REST`.
    pub fn rest_tick(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        if self.rest.is_some_and(|(_, at)| now.saturating_duration_since(at) >= REST) {
            self.load_picked(h, o);
        }
    }

    /// Loads what was picked now, if anything waits.
    pub(super) fn load_picked(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        match self.rest.take().map(|(r, _)| r) {
            Some(Rested::Program(i)) => self.set_program(i, h, o),
            Some(Rested::Try) => self.try_load(h, o),
            None => {}
        }
    }
}
