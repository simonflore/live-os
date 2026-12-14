// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Memory: which songs stay loaded, what is let go when it runs short, hosts grown by browsing.

use super::*;

impl Brain {
    /// Warm: the song before (its tails ring out, going back is instant), this one and the next.
    pub(super) fn warm_songs(&self, p: Position) -> Vec<String> {
        [p.song.checked_sub(1), Some(p.song), Some(p.song + 1)].iter().flatten().filter_map(|&i| self.set.song(i)).map(|s| s.song_id.clone()).collect()
    }

    /// Loads the songs around this one again once memory is back: the guard (`tick`) let them go
    /// when it ran short, and nothing else loads them before the set moves. Waits `REWARM_AFTER`
    /// after it ran short and wants `WARM_NEEDS_MB` free, so it cannot bounce. Ours, 2026-12-13
    /// (a bench on Angels left the songs around it gone with 1.6 GB free).
    pub fn rewarm(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        // On the song where it ran short, each time again waits twice as long; a move starts over.
        let times = if self.short_pos == Some(self.pos.song) { self.short_count.max(1) } else { 1 };
        let wait = (REWARM_AFTER * (1u32 << (times - 1).min(5))).min(REWARM_MAX);
        if self.short_at.is_some_and(|t| now.saturating_duration_since(t) < wait) {
            return;
        }
        if self.rewarm_checked.is_some_and(|t| now.saturating_duration_since(t) < REWARM_EVERY) {
            return;
        }
        self.rewarm_checked = Some(now);
        if self.scratch.is_some() || h.mem_free_mb().is_none_or(|mb| mb < WARM_NEEDS_MB) {
            return;
        }
        let p = self.pos;
        let next = self.set.song(p.song + 1).map(|s| s.song_id.clone());
        let before = p.song.checked_sub(1).and_then(|i| self.set.song(i)).map(|s| s.song_id.clone());
        if [next, before].iter().flatten().all(|g| self.loaded.contains_key(g)) {
            return;
        }
        let keep = self.warm_songs(p);
        self.hold_around(p, &keep, h, o);
        self.quiet_idle(o, now); // loaded ahead: not heard until its step plays
        self.changed = true;
    }

    /// Starts a slot stopped for crash-looping again once there is the memory for it (what its
    /// plugin takes plus `GAPLESS_MARGIN_MB`), at most every `REVIVE_EVERY`. Seen 13 Dec: the OOM
    /// killer took a device piano three times, the slot was stopped and Fix You's piano stayed
    /// silent until Live OS restarted.
    pub fn revive(&mut self, h: &mut dyn Hosts, now: Instant) {
        for s in 0..SLOTS {
            if !self.used[s] || h.status(s) != SlotStatus::Stopped {
                self.revived_at.remove(&s);
                continue;
            }
            if self.revived_at.get(&s).is_some_and(|t| now.saturating_duration_since(*t) < REVIVE_EVERY) {
                continue;
            }
            let plugin = self.devices.iter().zip(&self.device_slot).find(|(_, &d)| d == s).map(|(p, _)| p.clone()).or_else(|| self.shapes.get(&s).map(|(p, _)| p.clone()));
            let need = plugin.map_or(NEW_SOUND_MB, |p| self.need_mb(&p, h));
            self.revived_at.insert(s, now);
            if h.mem_free_mb().is_some_and(|mb| mb < need + GAPLESS_MARGIN_MB) {
                continue;
            }
            eprintln!("lived: slot {s} was stopped: starting it again ({} MB free)", h.mem_free_mb().unwrap_or(0));
            h.restart(s);
            self.changed = true;
        }
    }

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
        for s in self.prune(h) {
            o.render(ToRender::Silence { slot: s as u8 });
        }
    }

    /// Gives back the hosts no held song plays any more, which letting a song go leaves running:
    /// a device started for a step that wanted one more of its kind (the show's own devices stay),
    /// and a sound's own chain whose sounds in the held songs have none (a device's chain stays
    /// with the device otherwise, the device never being let go).
    /// Seen 12 Dec 2026: a tour of the set left 16 hosts and about 430 MB free where the show
    /// started with 9 and 1.8 GB, and the next big song had the kernel kill a Piano host.
    /// A device the song being loaded has taken already (`claimed`) stays. The slots stopped, to
    /// be silenced.
    pub(super) fn prune(&mut self, h: &mut dyn Hosts) -> Vec<usize> {
        let mut stopped = Vec::new();
        let wanted: HashSet<usize> = self.loaded.values().flat_map(|l| l.sounds.steps.values()).flat_map(|st| &st.layers).filter_map(|l| l.device.map(usize::from)).chain(self.claimed.iter().copied()).collect();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for d in 0..self.devices.len() {
            let plugin = self.devices[d].clone();
            if plugin.is_empty() {
                continue;
            }
            let n = seen.entry(plugin.clone()).or_insert(0);
            *n += 1;
            let own = self.devices_cfg.iter().filter(|p| **p == plugin).count();
            if *n <= own || wanted.contains(&d) {
                continue;
            }
            let s = self.device_slot[d];
            self.devices[d].clear();
            self.device_slot[d] = NO_SLOT;
            self.device_owner.remove(&s);
            self.device_pending.remove(&s);
            self.device_dirty.remove(&s);
            self.release_slot(s, h, &mut stopped);
        }
        let chains: HashSet<usize> = self
            .loaded
            .values()
            .flat_map(|l| l.sounds.steps.iter().filter_map(move |(step, st)| l.slots.get(step).map(|v| (st, v))))
            .flat_map(|(st, v)| st.layers.iter().zip(v).filter(|(l, _)| l.insert.is_some()).map(|(_, &s)| s))
            .collect();
        let with_fx: HashSet<usize> = self
            .loaded
            .values()
            .flat_map(|l| l.sounds.steps.iter().filter_map(move |(step, st)| l.slots.get(step).map(|v| (st, v))))
            .flat_map(|(st, v)| st.layers.iter().zip(v).filter(|(l, _)| !l.fx_plugins.is_empty()).map(|(_, &s)| s))
            .collect();
        let no_fx: Vec<usize> = self.fx_hosts.keys().copied().filter(|s| !with_fx.contains(s)).collect();
        for s in no_fx {
            stopped.extend(self.drop_fx_hosts(s, h));
        }
        let gone: Vec<usize> = self.inserts.keys().copied().filter(|s| !chains.contains(s)).collect();
        for s in gone {
            if let Some((r, _)) = self.inserts.remove(&s) {
                self.insert_given.remove(&r);
                self.insert_names.remove(&r);
            self.unit_kinds.remove(&r);
                self.release_slot(r, h, &mut stopped);
            }
        }
        stopped
    }

    /// Stops the host on slot `s` and forgets what was kept of it.
    fn release_slot(&mut self, s: usize, h: &mut dyn Hosts, stopped: &mut Vec<usize>) {
        if s == NO_SLOT {
            return;
        }
        if let Some((r, _)) = self.inserts.remove(&s) {
            self.insert_given.remove(&r);
            self.insert_names.remove(&r);
            self.unit_kinds.remove(&r);
            self.release_slot(r, h, stopped);
        }
        stopped.extend(self.drop_fx_hosts(s, h));
        h.release(s);
        self.unit_kinds.remove(&s);
        self.used[s] = false;
        self.names.remove(&s);
        self.shapes.remove(&s);
        self.rss_base.remove(&s);
        self.rotary_param.remove(&s);
        self.tempo_told.remove(&s);
        stopped.push(s);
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
        if s == NO_SLOT || self.refs(s) > 0 || self.is_device(s) || self.is_rack(s) || self.is_insert(s) || self.is_fx_host(s) {
            return false;
        }
        self.drop_fx_hosts(s, h);
        if let Some((r, _)) = self.inserts.remove(&s) {
            h.release(r);
            self.used[r] = false;
            self.insert_given.remove(&r);
            self.insert_names.remove(&r);
            self.unit_kinds.remove(&r);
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
        // Send tails ringing out go first: a few seconds of reverb are worth less than a song.
        if h.mem_free_mb().is_some_and(|mb| mb < need) {
            for (x, _) in std::mem::take(&mut self.bus_tails) {
                self.stop_fx_host(x.slot, h, None);
            }
        }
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
            self.prune(h);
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
            if !self.used[s] || self.is_device(s) || self.is_rack(s) || self.is_insert(s) || self.is_fx_host(s) || h.status(s) != SlotStatus::Ok {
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
