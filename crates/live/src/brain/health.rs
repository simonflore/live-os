// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Audio health for the screen: dropouts, load, late plugins, meters, a caught fault.

use super::*;

impl Brain {
    /// Shows that the brain hit an internal error (a caught panic) while the sound plays on.
    /// The edit under way may be half done, so autosave stops writing songs until the player
    /// saves by hand (`Cmd::Save`): a song file keeps one backup, and two autosaves of a broken
    /// state would leave no good copy.
    pub fn fault(&mut self, what: &str) {
        self.faulted = true;
        self.message = if self.save_mode == SaveMode::Auto {
            format!("Internal error, sound kept playing. Autosave waits until you save by hand: {what}")
        } else {
            format!("Internal error, sound kept playing: {what}")
        };
        self.changed = true;
    }

    /// Audio health from the render loop: dropouts so far and the busiest period's load.
    pub fn set_health(&mut self, dropouts: u64, load_pct: u32, now: Instant) {
        if dropouts > self.dropouts {
            self.dropout_at = Some(now);
            self.changed = true;
        }
        let recent = self.dropout_at.is_some_and(|t| now.duration_since(t) < DROPOUT_RECENT);
        if self.dropout_at.is_some() && !recent {
            self.dropout_at = None;
            self.changed = true;
        }
        self.dropouts = dropouts;
        self.load_pct = load_pct;
    }

    /// Blocks each slot's host has missed so far, from the render loop. A plugin that cannot keep
    /// up runs on its own core, so it shows neither in the load nor as a dropout: this is the one
    /// place it shows. The totals ride along with the next view; a view is asked for only when
    /// the warning comes, goes or names another plugin.
    /// `heard`: of those, the ones missed while the slot was sounding. Only those warn: a host
    /// loaded ahead or silent misses blocks no one hears (seen 2026-12-13: thousands of them in a
    /// quarter of an hour, hardly any heard).
    pub fn set_late(&mut self, missed: &[u64; SLOTS], heard: &[u64; SLOTS], now: Instant) {
        let mut grew = false;
        for s in 0..SLOTS {
            let more = heard[s].saturating_sub(self.late_heard[s]);
            if more > 0 {
                self.late_lately[s] += more;
                grew = true;
            }
            self.late[s] = missed[s];
            self.late_heard[s] = heard[s];
        }
        if grew {
            let worst = (0..SLOTS).max_by_key(|&s| self.late_lately[s]).unwrap_or(0);
            let who = self.slot_label(worst);
            if self.late_at.is_none() || who != self.late_who {
                self.changed = true;
            }
            self.late_who = who;
            self.late_at = Some(now);
        } else if self.late_at.is_some_and(|t| now.duration_since(t) >= DROPOUT_RECENT) {
            self.late_at = None;
            self.late_lately = [0; SLOTS];
            self.late_who.clear();
            self.changed = true;
        }
    }

    /// A slot's host in a word or two, for a warning: its plugin, or what it is there for.
    pub(super) fn slot_label(&self, s: usize) -> String {
        if let Some(r) = self.rack_slot.iter().position(|&x| x == s) {
            return format!("FX rack {}", r + 1);
        }
        if let Some(t) = self.rack_tails.iter().find(|t| t.slot == s) {
            return format!("FX rack {} tail", t.rack + 1);
        }
        if let Some(r) = self.rack_spare.iter().position(|x| x.as_ref().is_some_and(|&(slot, _)| slot == s)) {
            return format!("FX rack {} spare", r + 1);
        }
        if self.is_insert(s) {
            return "Own FX".into();
        }
        // A device holds whichever step's sound plays now, so it goes by its plugin, numbered
        // when there are more of that plugin.
        if let Some(d) = self.device_slot.iter().position(|&x| x == s).filter(|&d| d < self.devices.len()) {
            let name = sounds::short_name(&self.devices[d]);
            let same = self.devices.iter().filter(|p| **p == self.devices[d]).count();
            return if same > 1 { format!("{name} {}", self.devices[..=d].iter().filter(|p| **p == self.devices[d]).count()) } else { name };
        }
        match self.shapes.get(&s) {
            Some((plugin, _)) => sounds::short_name(plugin),
            None => format!("Slot {}", s + 1),
        }
    }

    /// The render loop's peaks of this pass (per slot, out) and limiter reduction (dB, 0 or
    /// more), held at their highest until `Ask::Meters` resets them.
    pub fn hold_meters(&mut self, slots: &[f32], out: f32, limit_db: f32) {
        let h = &mut self.held;
        if h.slots.len() < slots.len() {
            h.slots.resize(slots.len(), 0.0);
        }
        for (a, &b) in h.slots.iter_mut().zip(slots) {
            *a = a.max(b);
        }
        let now = Instant::now();
        for (t, &b) in self.sounded.iter_mut().zip(slots) {
            if b > gapless::HEARD_LEVEL {
                *t = Some(now);
            }
        }
        h.out = h.out.max(out);
        h.limit_db = h.limit_db.max(limit_db);
    }

    /// The Mixer page's meters since the last view, from the render loop. They change every
    /// period, so they ride along with the next view rather than asking for one.
    pub fn set_meters(&mut self, m: MixMeters) {
        self.mix = m;
    }

    /// The limiter's deepest reduction since the last view, from the render loop.
    pub fn set_limit_db(&mut self, db: f32) {
        if (db - self.limit_db).abs() >= 0.5 {
            self.changed = true;
        }
        self.limit_db = db;
    }
}
