// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Memory: which songs stay loaded, what is let go when it runs short, hosts grown by browsing.

use super::*;

/// Kill order for the kernel (`oom_score_adj`, `rank_hosts`): the song playing, its effects and
/// what sounds now; the next song; everything else. The engine starts every host at 900.
/// What the screen says while songs around the one playing are let go for memory.
pub(super) const LOW_MESSAGE: &str = "Memory low: songs around this one let go";
const OOM_PLAYING: i32 = 300;
const OOM_NEXT: i32 = 600;
const OOM_OUT_OF_PLAY: i32 = 1000;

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
        if self.scratch.is_some() || self.avail_mb(h).is_none_or(|mb| mb < WARM_NEEDS_MB) {
            return;
        }
        let p = self.pos;
        let next = self.set.song(p.song + 1).map(|s| s.song_id.clone());
        let before = p.song.checked_sub(1).and_then(|i| self.set.song(i)).map(|s| s.song_id.clone());
        if [next, before].iter().flatten().all(|g| self.loaded.contains_key(g)) {
            if self.message == LOW_MESSAGE {
                self.message.clear(); // the songs around are back: no longer so
                self.changed = true;
            }
            return;
        }
        let keep = self.warm_songs(p);
        self.went_short = false;
        self.hold_around(p, &keep, h, o);
        if std::mem::take(&mut self.went_short) {
            // Loading one warm song let the other go: wait longer before the next try, or the two
            // would take turns every `REWARM_EVERY`.
            self.note_short(now);
        }
        self.quiet_idle(o, now); // loaded ahead: not heard until its step plays
        let back = [p.song + 1].into_iter().chain(p.song.checked_sub(1)).filter_map(|i| self.set.song(i)).all(|x| self.loaded.contains_key(&x.song_id));
        if back && self.message == LOW_MESSAGE {
            self.message.clear();
        }
        self.changed = true;
    }

    /// Memory ran short at `now` and warm songs were let go: `rewarm` waits, longer each time on
    /// the same song.
    pub(super) fn note_short(&mut self, now: Instant) {
        self.short_at = Some(now);
        self.short_count = if self.short_pos == Some(self.pos.song) { self.short_count.saturating_add(1) } else { 1 };
        self.short_pos = Some(self.pos.song);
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
            if self.avail_mb(h).is_some_and(|mb| mb < need + GAPLESS_MARGIN_MB) {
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
                if prev && self.avail_mb(h).is_some_and(|mb| mb < WARM_NEEDS_MB) {
                    continue;
                }
                if self.loaded.contains_key(&song.song_id) {
                    if i == p.song {
                        self.complete_song(&song.song_id, h); // loaded ahead with its first step only
                    }
                    continue;
                }
                if !prev {
                    // The next song needs only its first step at the change; the rest loads once
                    // it plays. This song is wanted whole.
                    self.load_song(&song, h, i != p.song);
                    continue;
                }
                // The song before matters least: it may not push the next song out, and it is
                // held whole or not at all (a sound missing would be silent on going back).
                (self.protect_next, self.refused) = (true, false);
                self.load_song(&song, h, false);
                self.protect_next = false;
                if std::mem::take(&mut self.refused) {
                    self.let_go(&song.song_id, h, Some(&mut *o));
                    self.went_short = true;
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
            // Kept while its keys hold it (a jump past the next song), pruned at a later move.
            let held = self.device_slot[d] < SLOTS && self.keys_held & 1 << self.device_slot[d] != 0;
            if held && !(*n <= own || wanted.contains(&d)) {
                self.prune_on_release = true;
            }
            if *n <= own || wanted.contains(&d) || held {
                continue;
            }
            let s = self.device_slot[d];
            self.devices[d].clear();
            self.device_slot[d] = NO_SLOT;
            self.device_owner.remove(&s);
            self.assigned_state.remove(&s);
            self.pending_state.remove(&s);
            self.device_dirty.remove(&s);
            self.release_slot(s, h, &mut stopped);
        }
        let chains: HashSet<usize> = self
            .loaded
            .values()
            .flat_map(|l| l.sounds.steps.iter().filter_map(move |(step, st)| l.slots.get(step).map(|v| (st, v))))
            .flat_map(|(st, v)| st.layers.iter().zip(v).filter(|(l, _)| l.insert.is_some()).map(|(_, &s)| s))
            .chain(self.lingering.iter().copied())
            .collect();
        let with_fx: HashSet<usize> = self
            .loaded
            .values()
            .flat_map(|l| l.sounds.steps.iter().filter_map(move |(step, st)| l.slots.get(step).map(|v| (st, v))))
            .flat_map(|(st, v)| st.layers.iter().zip(v).filter(|(l, _)| !l.fx_plugins.is_empty()).map(|(_, &s)| s))
            .chain(self.lingering.iter().copied())
            .collect();
        let no_fx: Vec<usize> = self.fx_hosts.keys().copied().filter(|s| !with_fx.contains(s)).collect();
        for s in no_fx {
            stopped.extend(self.drop_fx_hosts(s, h));
        }
        let gone: Vec<usize> = self.inserts.keys().copied().filter(|s| !chains.contains(s)).collect();
        for s in gone {
            if let Some((r, _)) = self.inserts.remove(&s) {
                self.insert_given.remove(&r);
                self.insert_at.remove(&r);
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
            self.insert_at.remove(&r);
            self.insert_names.remove(&r);
            self.unit_kinds.remove(&r);
            self.release_slot(r, h, stopped);
        }
        stopped.extend(self.drop_fx_hosts(s, h));
        self.release_host(s, h);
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
        // Found again when it loads: kept, its CUT mark stayed on for good (14 Dec 2026, a tour
        // of the set marked one song after another).
        self.gapless_shared.remove(g);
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
                if self.keys_held & 1 << s != 0 && self.refs(s) == 0 && !self.is_device(s) && s != NO_SLOT {
                    // Still held (a jump past the next song): it rings on until let go.
                    if !self.lingering.contains(&s) {
                        self.lingering.push(s);
                    }
                    continue;
                }
                if self.drop_slot(s, h) {
                    if let Some(o) = o.as_deref_mut() {
                        o.render(ToRender::Silence { slot: s as u8 });
                    }
                }
            }
        }
    }

    /// Stops the sounds kept past their song (`lingering`) once their keys let go and their tail
    /// has rung out (`TIDY_QUIET`), or at once when memory runs short.
    pub(super) fn end_lingering(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        if self.prune_on_release && self.keys_held == 0 {
            self.prune_on_release = false;
            for s in self.prune(h) {
                o.render(ToRender::Silence { slot: s as u8 });
            }
        }
        if self.lingering.is_empty() {
            return;
        }
        let short = h.mem_free_mb().is_some_and(|mb| mb < LOW_MB);
        let done: Vec<usize> = self
            .lingering
            .iter()
            .copied()
            .filter(|&s| short || (self.keys_held & 1 << s == 0 && self.heard_at.get(&s).is_none_or(|t| now.saturating_duration_since(*t) >= TIDY_QUIET)))
            .collect();
        self.lingering.retain(|s| !done.contains(s));
        for s in done {
            if self.drop_slot(s, h) {
                o.render(ToRender::Silence { slot: s as u8 });
            }
        }
    }

    /// Stops every sound kept past its song now (memory or slots ran short): a held transition
    /// is worth less than the songs around. As `let_go` without an `Out`: the host stops.
    pub(super) fn drop_lingering(&mut self, h: &mut dyn Hosts) {
        for s in std::mem::take(&mut self.lingering) {
            self.drop_slot(s, h);
        }
    }

    /// How many layers of the held songs play on slot `s`.
    pub(super) fn refs(&self, s: usize) -> usize {
        self.loaded.values().flat_map(|l| l.slots.values().flatten()).filter(|&&x| x == s).count()
    }

    /// Stops slot `s` unless a layer still plays on it; true when stopped (silence it then).
    pub(super) fn drop_slot(&mut self, s: usize, h: &mut dyn Hosts) -> bool {
        if s == NO_SLOT || self.refs(s) > 0 || self.lingering.contains(&s) || self.is_device(s) || self.is_rack(s) || self.is_insert(s) || self.is_fx_host(s) {
            return false;
        }
        self.drop_fx_hosts(s, h);
        if let Some((r, _)) = self.inserts.remove(&s) {
            self.release_host(r, h);
            self.used[r] = false;
            self.insert_given.remove(&r);
            self.insert_at.remove(&r);
            self.insert_names.remove(&r);
            self.unit_kinds.remove(&r);
        }
        self.release_host(s, h);
        self.names.remove(&s);
        self.shapes.remove(&s);
        self.rotary_param.remove(&s);
        self.used[s] = false;
        true
    }

    /// What a new instance of `plugin` will take, MB. With one running: the most anonymous
    /// memory a running one holds (`Hosts::anon_mb`), as a new one shares their code and
    /// read-only file pages; RSS counts those again. Seen 13 Dec 2026: second copies of three
    /// large plugins took about 500 MB of free memory where their RSS added up to about 935.
    /// With none running: what the last one held (`learned_mb`), else `NEW_SOUND_MB`.
    pub(super) fn need_mb(&self, plugin: &str, h: &dyn Hosts) -> u64 {
        let running = (0..SLOTS).filter(|&s| self.runs(s, plugin, h));
        running.filter_map(|s| h.anon_mb(s).or_else(|| h.rss_mb(s))).max().or_else(|| self.learned_mb.get(plugin).copied()).unwrap_or(NEW_SOUND_MB)
    }

    /// Slot `s` runs `plugin`, loaded.
    fn runs(&self, s: usize, plugin: &str, h: &dyn Hosts) -> bool {
        s != NO_SLOT && self.used[s] && h.status(s) == SlotStatus::Ok && self.slot_plugin.get(&s).is_some_and(|p| p == plugin)
    }

    /// Notes what each running plugin's biggest instance holds now (RSS), so the next first
    /// instance of it, once none runs, is priced as it really is rather than `NEW_SOUND_MB`.
    pub(super) fn learn_costs(&mut self, h: &dyn Hosts) {
        let mut now: HashMap<String, u64> = HashMap::new();
        for s in 0..SLOTS {
            let Some(p) = self.slot_plugin.get(&s) else { continue };
            if !self.runs(s, p, h) {
                continue;
            }
            if let Some(mb) = h.rss_mb(s) {
                let e = now.entry(p.clone()).or_insert(0);
                *e = (*e).max(mb);
            }
        }
        self.learned_mb.extend(now);
    }

    /// What the hosts still loading will take yet, MB: what each will hold (`need_mb`) less what
    /// it holds already. Free memory does not show it until they have loaded, so two sounds
    /// started together would otherwise both count on the same free memory (12 Dec 2026: a fast
    /// tour of the set had the kernel kill a host; 14 Dec: Domino's load did).
    pub(super) fn loading_mb(&self, h: &dyn Hosts) -> u64 {
        (0..SLOTS)
            .filter(|&s| s != NO_SLOT && self.used[s] && (h.status(s) == SlotStatus::Loading || self.queued(s)))
            .map(|s| {
                let need = self.slot_plugin.get(&s).map_or(NEW_SOUND_MB, |p| self.need_mb(p, h));
                // What it holds unshared, as `need` is for a copy: its RSS counts the code and
                // sample pages it maps from the copy already running.
                need.saturating_sub(h.anon_mb(s).or_else(|| h.rss_mb(s)).unwrap_or(0))
            })
            .sum()
    }

    /// Free memory less what the hosts still loading will take yet (`loading_mb`), MB. None:
    /// memory unknown, no limits.
    pub(super) fn avail_mb(&self, h: &dyn Hosts) -> Option<u64> {
        h.mem_free_mb().map(|mb| mb.saturating_sub(self.loading_mb(h)))
    }

    /// Lets go of warm songs (the one before, then the next) until `need` MB are available
    /// (`avail_mb`) or none is left. True when there is enough afterwards (or memory is unknown).
    pub(super) fn free_memory(&mut self, need: u64, h: &mut dyn Hosts) -> bool {
        // Send tails ringing out go first: a few seconds of reverb are worth less than a song.
        if self.avail_mb(h).is_some_and(|mb| mb < need) {
            for (x, _) in std::mem::take(&mut self.bus_tails) {
                self.stop_fx_host(x.slot, h, None);
            }
            self.drop_rack_spares(h);
            self.drop_lingering(h);
        }
        let warm: Vec<String> = [self.pos.song.checked_sub(1), Some(self.pos.song + 1)]
            .into_iter()
            .flatten()
            .filter(|&i| !(self.protect_next && i == self.pos.song + 1))
            .filter_map(|i| self.set.song(i))
            .map(|s| s.song_id.clone())
            .filter(|g| self.loaded.contains_key(g))
            .collect();
        for g in warm {
            if self.avail_mb(h).is_none_or(|mb| mb >= need) {
                return true;
            }
            self.let_go(&g, h, None);
            self.prune(h);
            self.went_short = true;
        }
        self.avail_mb(h).is_none_or(|mb| mb >= need)
    }

    /// A slot for a sound or its effects: a free one, else one a rack's spare gives up.
    pub(super) fn slot_for_sound(&mut self, h: &mut dyn Hosts) -> Option<usize> {
        if self.free_slot().is_none() {
            self.drop_rack_spares(h);
        }
        if self.free_slot().is_none() {
            self.drop_lingering(h);
        }
        self.free_slot()
    }

    /// The first slot nothing uses, past `NO_SLOT`'s reach.
    pub(super) fn free_slot(&self) -> Option<usize> {
        (0..NO_SLOT).find(|&s| !self.used[s])
    }

    /// Gives back the memory preset browsing piled up: a host grown well past its lean size is
    /// restarted with its sound, once it has stopped playing the current step.
    /// Tells the kernel which hosts to stop first when memory runs out: songs out of play, then
    /// the next song, the song playing last. With one score for all (until 14 Dec 2026) it took
    /// the biggest, the piano being played, three times in one evening.
    pub(super) fn rank_hosts(&mut self, h: &mut dyn Hosts) {
        let slots_of = |song: Option<&Song>| -> HashSet<usize> {
            song.and_then(|x| self.loaded.get(&x.song_id)).map(|l| l.slots.values().flatten().copied().filter(|&s| s != NO_SLOT).collect()).unwrap_or_default()
        };
        let here = slots_of(self.song());
        let next = slots_of(self.set.song(self.pos.song + 1));
        let playing = self.playing_mask();
        let now = Instant::now(); // a tail still ringing from the song before is heard
        for s in (0..SLOTS).filter(|&s| self.used[s] || self.is_device(s)) {
            let spare = self.rack_spare.iter().flatten().any(|(x, _)| *x == s);
            let score = if !spare && (here.contains(&s) || playing & 1 << s != 0 || self.sounding(s, now) || self.is_rack(s) || self.is_insert(s) || self.is_fx_host(s)) {
                OOM_PLAYING
            } else if next.contains(&s) || spare {
                OOM_NEXT
            } else {
                OOM_OUT_OF_PLAY
            };
            h.kill_order(s, score);
        }
    }

    pub(super) fn tidy(&mut self, h: &mut dyn Hosts, now: Instant) {
        self.rank_hosts(h);
        self.tell_together(h); // the next song may have come in since
        for s in 0..SLOTS {
            if self.current_mask & (1 << s) != 0 {
                self.heard_at.insert(s, now);
            }
            if self.is_device(s) {
                self.rss_base.remove(&s);
                match (h.status(s), h.anon_mb(s).or_else(|| h.rss_mb(s))) {
                    (SlotStatus::Ok, Some(mb)) => {
                        self.device_base.entry(s).or_insert(mb);
                    }
                    (SlotStatus::Ok, None) => {}
                    _ => {
                        self.device_base.remove(&s); // measured again once it runs
                    }
                }
                continue;
            }
            if !self.used[s] || self.is_rack(s) || self.is_insert(s) || self.is_fx_host(s) || h.status(s) != SlotStatus::Ok {
                self.rss_base.remove(&s); // measured again once it runs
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

    /// Starts slot `s`'s host with `plugin` and `state` once there is room in the load queue
    /// (`pump`): at most `MAX_LOADS` load at once, the song playing first. The slot is taken now
    /// and counts against memory from now (`loading_mb`).
    pub(super) fn enqueue(&mut self, s: usize, plugin: &str, state: &PluginState, h: &mut dyn Hosts) {
        let song = self.loading_song.clone().or_else(|| self.song().map(|x| x.song_id.clone())).unwrap_or_default();
        self.queue.retain(|q| q.slot != s);
        self.slot_plugin.insert(s, plugin.to_string());
        self.queue.push(Queued { slot: s, plugin: plugin.to_string(), state: state.clone(), song });
        self.pump(h);
    }

    /// Slot `s` waits in the load queue.
    pub(super) fn queued(&self, s: usize) -> bool {
        self.queue.iter().any(|q| q.slot == s)
    }

    /// Stops slot `s`'s host, or takes it out of the load queue if it has not started yet.
    pub(super) fn release_host(&mut self, s: usize, h: &mut dyn Hosts) {
        self.assigned_state.remove(&s);
        let before = self.queue.len();
        self.queue.retain(|q| q.slot != s);
        if self.queue.len() == before {
            h.release(s);
        }
    }

    /// Starts queued hosts while fewer than `MAX_LOADS` are loading: the song playing first,
    /// then the next song, the song before, any other; in the order asked within each. Seen
    /// 12-13 Dec 2026: a move started every host of the next song at once, and the hosts playing
    /// were late for a while (bursts of late blocks).
    pub(super) fn pump(&mut self, h: &mut dyn Hosts) {
        let mut loading = (0..SLOTS).filter(|&s| s != NO_SLOT && self.used[s] && h.status(s) == SlotStatus::Loading).count();
        let most = if h.adopting() { usize::MAX } else { MAX_LOADS };
        while loading < most && !self.queue.is_empty() {
            let rank = |g: &str| -> usize {
                let at = |i: Option<usize>| i.and_then(|i| self.set.song(i)).is_some_and(|x| x.song_id == g);
                if at(Some(self.pos.song)) {
                    0
                } else if at(Some(self.pos.song + 1)) {
                    1
                } else if at(self.pos.song.checked_sub(1)) {
                    2
                } else {
                    3
                }
            };
            let Some(i) = (0..self.queue.len()).min_by_key(|&i| (rank(&self.queue[i].song), i)) else { break };
            let q = self.queue.remove(i);
            self.assign(h, q.slot, &q.plugin, &q.state);
            if h.status(q.slot) == SlotStatus::Loading {
                loading += 1;
            }
        }
    }
}

/// A host waiting in the load queue (`Brain::pump`).
pub(super) struct Queued {
    pub(super) slot: usize,
    pub(super) plugin: String,
    pub(super) state: PluginState,
    /// The song it is for: the song playing loads first.
    pub(super) song: String,
}
