// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Devices: the always-running instruments that take a preset per step.

use super::*;

/// How much more than at its start a device holds before it is started afresh (`swollen`), MB.
const DEVICE_GROWTH_MB: u64 = 150;

impl Brain {
    /// Starts the devices the show begins with (`Global::devices`) whose plugin is installed.
    /// Each starts with the sound it plays first on the step the show starts at (the k-th
    /// device of a plugin plays the step's k-th sound of it, as `free_device` hands them out):
    /// started empty, a device plugin loaded its program 0 (a whole XL piano) and then the step's
    /// (9 Dec), twice the load and the memory.
    pub(super) fn start_devices(&mut self, h: &mut dyn Hosts) {
        let first: Vec<Layer> = self
            .song()
            .and_then(|song| {
                let ss = sounds::load(&self.paths.sounds, &song.song_id, &song.title).ok()?;
                let src = ss.source_step(&Self::sequence(song), self.pos.step)?.to_string();
                Some(ss.steps.get(&src)?.layers.clone())
            })
            .unwrap_or_default();
        let mut started: HashMap<String, usize> = HashMap::new();
        for plugin in self.devices_cfg.clone() {
            if self.devtab.kind(&plugin).is_some() && self.plugins.contains(&plugin) {
                let k = started.entry(plugin.clone()).or_insert(0);
                let state = first.iter().filter(|l| l.plugin == plugin).nth(*k).map(|l| l.state.clone()).unwrap_or_default();
                *k += 1;
                if let Err(e) = self.new_device_with(&plugin, &state, h) {
                    self.message = e;
                }
            }
        }
    }

    /// The folder and extra environment a plugin's host starts with (`DeviceTable::host`).
    pub(super) fn host_of(&self, plugin: &str) -> (PathBuf, Vec<(String, String)>) {
        self.devtab.host(&self.paths.plugins, plugin)
    }

    /// `plugin` is an effect, not an instrument: the FX rack plugin or an installed effect.
    pub(super) fn is_light(&self, plugin: &str) -> bool {
        self.devtab.rack_name() == Some(plugin) || self.effects.iter().any(|e| e == plugin)
    }

    pub(super) fn assign(&mut self, h: &mut dyn Hosts, s: usize, plugin: &str, state: &PluginState) {
        self.tempo_told.remove(&s);
        self.rotary_param.remove(&s);
        self.queue.retain(|q| q.slot != s); // started now, not from the queue
        self.slot_plugin.insert(s, plugin.to_string());
        self.assigned_state.insert(s, state.clone());
        self.device_base.remove(&s); // a new host: measured again
        self.input_unset.set(self.input_unset.get() | 1u64 << s); // until routed (`quiet_idle`)
        let (path, env) = self.host_of(plugin);
        h.assign_as(s, &path, state, &env, self.is_light(plugin));
    }

    /// Starts one more device of `plugin` on a free slot; its index.
    /// Starting with `state`, the sound it is wanted for (not an empty one, which a device plugin
    /// would load in full first).
    pub(super) fn new_device_with(&mut self, plugin: &str, state: &PluginState, h: &mut dyn Hosts) -> Result<u8, String> {
        let Some(s) = self.free_slot() else {
            return Err(format!("No free slot for another {}", sounds::short_name(plugin)));
        };
        if !self.devices.is_empty() && !self.free_memory(self.need_mb(plugin, h) + FLOOR_MB, h) {
            return Err(format!("Not enough memory for another {}: {} MB free", sounds::short_name(plugin), h.mem_free_mb().unwrap_or(0)));
        }
        self.used[s] = true;
        self.assign(h, s, plugin, state);
        // A place a device let go of left (`prune`), else a new one: layers name devices by place.
        let d = match self.devices.iter().position(String::is_empty) {
            Some(d) => {
                self.devices[d] = plugin.to_string();
                self.device_slot[d] = s;
                d
            }
            None => {
                self.devices.push(plugin.to_string());
                self.device_slot.push(s);
                self.devices.len() - 1
            }
        };
        Ok(d as u8)
    }

    /// Slot `s` is a running device.
    pub(super) fn is_device(&self, s: usize) -> bool {
        s != NO_SLOT && self.used[s] && self.device_slot.contains(&s)
    }

    /// A device for a new layer of `plugin` of song `song` on a step whose layers are `taken`:
    /// the first one of that kind the step does not use yet, or a new one. Ok(None): the
    /// plugin is no device. A new device starts with `state`, the sound it is wanted for.
    /// A gapless song keeps off the devices its gapless neighbours play (`gapless`): a second
    /// instance when there is the memory for one without letting a song go, else it shares.
    pub(super) fn free_device(&mut self, plugin: &str, state: &PluginState, taken: &[Layer], song: &str, h: &mut dyn Hosts) -> Result<Option<u8>, String> {
        let avoid = self.neighbour_devices(song);
        self.free_device_avoiding(plugin, state, taken, &avoid, song, h)
    }

    /// As `free_device`, keeping off `base_avoid` (neighbour songs and/or adjacent steps within a
    /// multi-step song) as well as any device currently held or sounding for another song.
    pub(super) fn free_device_avoiding(
        &mut self,
        plugin: &str,
        state: &PluginState,
        taken: &[Layer],
        base_avoid: &HashSet<u8>,
        song: &str,
        h: &mut dyn Hosts,
    ) -> Result<Option<u8>, String> {
        if self.devtab.kind(plugin).is_none() || !self.plugins.iter().any(|p| p == plugin) {
            return Ok(None);
        }
        let mut avoid = base_avoid.clone();
        // A gapless song also avoids any device whose keys still hold a song that was already let
        // go (a jump past the next song). For a rapid A -> B -> C while A is still loaded,
        // `dodge_held_devices` re-places C on demand only if A is STILL held when C is entered,
        // so normal A -> B transitions don't spawn a 3rd instance.
        if self.gapless_of(song) {
            let held = self.keys_held;
            avoid.extend(
                (0..self.devices.len())
                    .filter(|&d| {
                        let s = self.device_slot[d];
                        s < SLOTS && held & 1 << s != 0 && self.device_owner.get(&s).is_some_and(|(g, _)| g != song && !self.loaded.contains_key(g))
                    })
                    .map(|d| d as u8),
            );
        }
        let of_kind: Vec<usize> = (0..self.devices.len()).filter(|&d| self.devices[d] == plugin && !taken.iter().any(|l| l.device == Some(d as u8))).collect();
        if let Some(&d) = of_kind.iter().find(|&&d| !avoid.contains(&(d as u8))) {
            return Ok(Some(d as u8));
        }
        match of_kind.first() {
            Some(&shared) => {
                if self.room_for(plugin, h) {
                    if let Ok(d) = self.new_device_with(plugin, state, h) {
                        return Ok(Some(d));
                    }
                }
                eprintln!("lived: gapless: no room for another {}, {song} shares it with the song beside it", sounds::short_name(plugin));
                self.gapless_shared.insert(song.to_string());
                Ok(Some(shared as u8))
            }
            None => self.new_device_with(plugin, state, h).map(Some),
        }
    }

    /// Before entering the current step of a gapless song: if any device assigned to this step is
    /// still held or sounding for a different song/step (e.g. rapid A -> B -> C while A's chord is
    /// still held), move this layer onto another free or newly-spawned device when room allows so
    /// the held chord is never cut.
    pub(super) fn dodge_held_devices(&mut self, h: &mut dyn Hosts) {
        let (Some(song), Some(src)) = (self.song().map(|s| s.song_id.clone()), self.source()) else { return };
        if !self.gapless_of(&song) {
            return;
        }
        let owner = (song.clone(), src.clone());
        let (held, now) = (self.keys_held, Instant::now());
        let Some((layers, slots)) = self.loaded.get(&song).and_then(|l| Some((l.sounds.steps.get(&src)?.layers.clone(), l.slots.get(&src)?.clone()))) else {
            return;
        };
        let mut collided: Vec<usize> = Vec::new();
        for (i, &s) in slots.iter().enumerate() {
            if self.is_device(s)
                && (held & 1 << s != 0 || self.sounding(s, now))
                && self.device_owner.get(&s) != Some(&owner)
            {
                collided.push(i);
            }
        }
        if collided.is_empty() {
            return;
        }
        let mut avoid = self.neighbour_devices(&song);
        for d in 0..self.devices.len() {
            let s = self.device_slot[d];
            if s < SLOTS && (held & 1 << s != 0 || self.sounding(s, now)) && self.device_owner.get(&s) != Some(&owner) {
                avoid.insert(d as u8);
            }
        }
        let mut updated = layers;
        let mut updated_slots = slots;
        for i in collided {
            let plugin = updated[i].plugin.clone();
            let state = updated[i].state.clone();
            let taken: Vec<Layer> = updated.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, l)| l.clone()).collect();
            if let Ok(Some(d)) = self.free_device_avoiding(&plugin, &state, &taken, &avoid, &song, h) {
                if !avoid.contains(&d) {
                    updated[i].device = Some(d);
                    updated_slots[i] = self.device_slot[d as usize];
                }
            }
        }
        if let Some(l) = self.loaded.get_mut(&song) {
            if let (Some(st), Some(sl)) = (l.sounds.steps.get_mut(&src), l.slots.get_mut(&src)) {
                st.layers = updated;
                *sl = updated_slots;
            }
        }
    }

    /// Its name on the screen: a device's with its number when there are more of its kind.
    pub(super) fn device_name(&self, l: &Layer, s: usize) -> String {
        match l.device.map(|d| d as usize) {
            Some(d) if self.is_device(s) && d < self.devices.len() && self.devices.iter().filter(|p| **p == self.devices[d]).count() > 1 => {
                format!("{} {}", l.name, self.devices[..=d].iter().filter(|p| **p == self.devices[d]).count())
            }
            _ => l.name.clone(),
        }
    }

    /// Device `s` takes the sound of `owner`'s layer. What it held is read back first into its
    /// own owner's layer when that was edited, so no tweak is lost.
    pub(super) fn hand_device(&mut self, s: usize, owner: (String, String), state: &PluginState, h: &mut dyn Hosts) {
        if self.device_owner.get(&s) == Some(&owner) {
            return;
        }
        self.read_back(s, h);
        self.give_device(s, state, h);
        self.names.remove(&s);
        if self.sections_for == Some(s) {
            self.sections_for = None; // its layer may be another now
        }
        self.device_owner.insert(s, owner);
    }

    /// Device `s` takes `state` now, or once its host is in. Seen 2026-12-09: at power-on the
    /// devices' hosts were still loading when the first step's sounds were sent, so a device plugin
    /// Synth kept the empty sound it started with (slot A:11) and nothing sent it again.
    /// Device `s` holds `DEVICE_GROWTH_MB` more than when it was first measured, and half as
    /// much again.
    fn swollen(&self, s: usize, h: &dyn Hosts) -> bool {
        let (Some(&base), SlotStatus::Ok) = (self.device_base.get(&s), h.status(s)) else { return false };
        h.anon_mb(s).or_else(|| h.rss_mb(s)).is_some_and(|mb| mb >= base + DEVICE_GROWTH_MB && mb >= base + base / 2)
    }

    pub(super) fn give_device(&mut self, s: usize, state: &PluginState, h: &mut dyn Hosts) {
        h.remember(s, state); // first: a host restarted mid-call comes back with this sound
        let started_with = self.assigned_state.remove(&s);
        if !h.adopting() && started_with.as_ref() == Some(state) {
            // Freshly spawned host was already given this exact state in its startup spec
            // (`assign`), so skip the redundant `SetState` that would reload 80–170 MB a second
            // time as soon as the host enters `HostState::Running`.
            self.pending_state.remove(&s);
            return;
        }
        if self.readying && self.swollen(s, h) && self.playing_mask() & 1 << s == 0 && !self.sounding(s, Instant::now()) {
            // Only when readied ahead (`ready_ahead`): a device handed its sound by a move is
            // about to play, and the move's playing mask is not set yet. Out of play and grown well past what it held at the start: some plugins keep
            // memory from every sound they had (seen 14 Dec 2026: a piano device went from 243 to
            // 533 MB unshared over a set tour, and the kernel killed it). A fresh host with the
            // new sound costs a load it was having anyway, and gives all that back.
            let base = self.device_base.remove(&s).unwrap_or(0);
            eprintln!("lived: device slot {s} grew from {base} to {} MB, started afresh with its next sound", h.anon_mb(s).or_else(|| h.rss_mb(s)).unwrap_or(0));
            h.restart(s);
            self.pending_state.remove(&s);
            return;
        }
        let given = h.status(s) == SlotStatus::Ok && matches!(h.call(s, Req::SetState { state: state.clone() }), Some(Resp::Ok));
        if given {
            self.pending_state.remove(&s);
        } else {
            self.pending_state.insert(s, state.clone());
        }
    }
}
