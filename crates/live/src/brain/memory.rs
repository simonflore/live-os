// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Memory: which songs stay loaded, what is let go when it runs short, hosts grown by browsing.

use super::*;

impl Brain {
    /// Lets go of the songs not in `keep` (after writing their edits), then loads the song at
    /// `p` and its warm neighbours that are not held yet.
    pub(super) fn hold_around(&mut self, p: Position, keep: &[String], h: &mut dyn Hosts, o: &mut dyn Out) {
        let gone: Vec<String> = self.loaded.keys().filter(|g| !keep.contains(g)).cloned().collect();
        for g in gone {
            self.let_go(&g, h, Some(&mut *o));
        }
        // This song first, so it gets slots and memory before the others when they run short.
        for i in [Some(p.song), Some(p.song + 1), p.song.checked_sub(1)].into_iter().flatten() {
            if let Some(song) = self.set.song(i).cloned() {
                let prev = Some(i) == p.song.checked_sub(1);
                if prev && h.mem_free_mb().is_some_and(|mb| mb < WARM_NEEDS_MB) {
                    continue;
                }
                if !self.loaded.contains_key(&song.song_id) {
                    self.load_song(&song, h);
                }
            }
        }
    }

    /// Writes the song's edits (saving by hand: keeps them; Locked: drops them) and stops its
    /// sounds.
    pub(super) fn let_go(&mut self, g: &str, h: &mut dyn Hosts, mut o: Option<&mut dyn Out>) {
        self.persist(g, h);
        if let Some(l) = self.loaded.remove(g) {
            // Still edited with autosave: the write failed or waits after a fault. Kept too, so
            // the edits are there when the song comes back and Save can write them.
            if l.edited && self.save_mode != SaveMode::Locked {
                self.unsaved.insert(g.to_string(), l.sounds.clone());
            }
            let mut slots: Vec<usize> = l.slots.values().flatten().copied().collect();
            slots.sort_unstable();
            slots.dedup();
            for s in slots {
                if self.drop_slot(s, h) {
                    if let Some(o) = o.as_deref_mut() {
                        o.render(ToRender::Silence { slot: s as u8 });
                    }
                }
            }
        }
    }

    /// How many layers of the held songs play on slot `s`.
    pub(super) fn refs(&self, s: usize) -> usize {
        self.loaded.values().flat_map(|l| l.slots.values().flatten()).filter(|&&x| x == s).count()
    }

    /// Stops slot `s` unless a layer still plays on it; true when stopped (silence it then).
    pub(super) fn drop_slot(&mut self, s: usize, h: &mut dyn Hosts) -> bool {
        if s == NO_SLOT || self.refs(s) > 0 || self.is_device(s) || self.is_rack(s) || self.is_insert(s) {
            return false;
        }
        if let Some((r, _)) = self.inserts.remove(&s) {
            h.release(r);
            self.used[r] = false;
            self.insert_given.remove(&r);
            self.insert_names.remove(&r);
        }
        h.release(s);
        self.names.remove(&s);
        self.shapes.remove(&s);
        self.used[s] = false;
        true
    }

    /// Lets go of warm songs (the one before, then the next) until `need` MB are free or none is
    /// left. True when there is enough memory afterwards (or memory is unknown).
    /// What a new instance of `plugin` will take, MB: what the biggest running one holds.
    pub(super) fn need_mb(&self, plugin: &str, h: &dyn Hosts) -> u64 {
        let running = self.shapes.iter().filter(|(_, (p, _))| p == plugin).map(|(&s, _)| s);
        let devices = self.devices.iter().zip(&self.device_slot).filter(|(p, _)| *p == plugin).map(|(_, &s)| s);
        running.chain(devices).filter_map(|s| h.rss_mb(s)).max().unwrap_or(NEW_SOUND_MB)
    }

    pub(super) fn free_memory(&mut self, need: u64, h: &mut dyn Hosts) -> bool {
        let warm: Vec<String> = [self.pos.song.checked_sub(1), Some(self.pos.song + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| self.set.song(i))
            .map(|s| s.song_id.clone())
            .filter(|g| self.loaded.contains_key(g))
            .collect();
        for g in warm {
            if h.mem_free_mb().is_none_or(|mb| mb >= need) {
                return true;
            }
            self.let_go(&g, h, None);
        }
        h.mem_free_mb().is_none_or(|mb| mb >= need)
    }

    /// The first slot nothing uses, past `NO_SLOT`'s reach.
    pub(super) fn free_slot(&self) -> Option<usize> {
        (0..NO_SLOT).find(|&s| !self.used[s])
    }

    /// Gives back the memory preset browsing piled up: a host grown well past its lean size is
    /// restarted with its sound, once it has stopped playing the current step.
    pub(super) fn tidy(&mut self, h: &mut dyn Hosts, now: Instant) {
        for s in 0..SLOTS {
            if self.current_mask & (1 << s) != 0 {
                self.heard_at.insert(s, now);
            }
            if !self.used[s] || self.is_device(s) || self.is_rack(s) || self.is_insert(s) || h.status(s) != SlotStatus::Ok {
                self.rss_base.remove(&s); // measured again once it runs; a device is never restarted
                continue;
            }
            let Some(rss) = h.rss_mb(s) else { continue };
            let base = *self.rss_base.entry(s).or_insert(rss);
            let quiet = self.current_mask & (1 << s) == 0 && self.heard_at.get(&s).is_none_or(|t| now.duration_since(*t) >= TIDY_QUIET);
            if rss < base + TIDY_GROWTH_MB || !quiet {
                continue;
            }
            if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                h.remember(s, &state);
                eprintln!("lived: slot {s} grew from {base} to {rss} MB, restarted lean");
                h.restart(s);
                self.rss_base.remove(&s);
            }
        }
    }
}
