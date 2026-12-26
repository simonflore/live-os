// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Gapless song changes for devices (`SongSounds::gapless`). A device (a Piano, Organ
//! or Synth) is one instance that takes each step's sound; two songs side by side on one
//! instance made the notes held over the change take the new song's sound, and its load cut
//! them briefly (13 Dec 2026, Maniac to Fix You). A gapless song plays its devices' sounds on
//! other instances than its gapless neighbours (`free_device`), and the next song's sound is
//! loaded on its instance ahead (`ready_ahead`): the old instance rings on with the held notes,
//! the new one plays at once. A song with Gapless off shares the instances, and a change to or
//! from it ends the held notes first (`cut_held`).

use super::*;

/// A slot's peak above this (-60 dBFS) is heard: a device that sounded this recently keeps
/// its sound.
pub(super) const HEARD_LEVEL: f32 = 0.001;
/// How long after its last heard block a device still counts as sounding.
const STILL_SOUNDING: Duration = Duration::from_millis(500);

/// How long after `quiet_idle` mutes an idle device before `ready_ahead` calls `SetState` on it
/// (twice the engine's 50 ms ramp-down so `SetState` never stalls an unmuted slot or leaks a pop
/// into an old reverb tail).
const DEVICE_MUTE_SETTLE: Duration = Duration::from_millis(100);

impl Brain {
    /// Song `g`'s Gapless setting: as loaded, kept unsaved, or in its file (on by default).
    pub(super) fn gapless_of(&self, g: &str) -> bool {
        if let Some(l) = self.loaded.get(g) {
            return l.sounds.gapless;
        }
        if let Some(ss) = self.unsaved.get(g) {
            return ss.gapless;
        }
        let Some(song) = self.set.songs().find(|s| s.song_id == g) else { return true };
        sounds::load(&self.paths.sounds, g, &song.title).map_or(true, |ss| ss.gapless)
    }

    /// Both songs (set indexes) are gapless: a change between them keeps the held notes.
    pub(super) fn gapless_between(&self, a: usize, b: usize) -> bool {
        let on = |i: usize| self.set.song(i).is_none_or(|s| self.gapless_of(&s.song_id));
        on(a) && on(b)
    }

    /// The devices the gapless songs beside song `g` play (none when `g` is not gapless): a
    /// device for `g` keeps off them.
    pub(super) fn neighbour_devices(&self, g: &str) -> HashSet<u8> {
        let mut out = self.neighbour_song_devices(g, -1);
        out.extend(self.neighbour_song_devices(g, 1));
        out
    }

    /// Devices played by the gapless neighbour song at offset `delta` (-1 previous, +1 next)
    /// beside song `g`: its last step for `delta < 0` (what `Next` leaves) and its first step for
    /// `delta > 0` (what `Next` enters).
    pub(super) fn neighbour_song_devices(&self, g: &str, delta: isize) -> HashSet<u8> {
        let mut out = HashSet::new();
        if !self.gapless_of(g) {
            return out;
        }
        let Some(i) = self.index_near(g) else { return out };
        let Some(j) = i.checked_add_signed(delta) else { return out };
        let Some(n) = self.set.song(j) else { return out };
        let Some(l) = self.loaded.get(&n.song_id).filter(|l| n.song_id != g && l.sounds.gapless) else { return out };
        let seq = Self::sequence(n);
        let at = if delta < 0 { seq.len().saturating_sub(1) } else { 0 };
        if let Some(src) = l.sounds.source_step(&seq, at) {
            if let Some(st) = l.sounds.steps.get(src) {
                out.extend(st.layers.iter().filter_map(|l| l.device));
                return out;
            }
        }
        out.extend(l.sounds.steps.values().flat_map(|st| &st.layers).filter_map(|l| l.device));
        out
    }

    /// Devices to avoid when placing `step` of song `g` (ordered distinct steps `ordered`): for a
    /// multi-step gapless song, avoids adjacent distinct steps within `g` (and the song before on
    /// the first step, the song after on the last step); for a single-step song, avoids both
    /// neighbour songs.
    pub(super) fn step_avoid_devices(&self, g: &str, step: &str, ordered: &[String]) -> HashSet<u8> {
        if !self.gapless_of(g) {
            return HashSet::new();
        }
        let owned: Vec<&String> = match self.loaded.get(g) {
            Some(l) => ordered.iter().filter(|s| l.sounds.steps.contains_key(*s)).collect(),
            None => Vec::new(),
        };
        if owned.len() <= 1 {
            return self.neighbour_devices(g);
        }
        let Some(idx) = owned.iter().position(|s| s.as_str() == step) else {
            return self.neighbour_devices(g);
        };
        let mut out = HashSet::new();
        if let Some(l) = self.loaded.get(g) {
            for adj in [idx.checked_sub(1), (idx + 1 < owned.len()).then_some(idx + 1)].into_iter().flatten() {
                if let Some(st) = l.sounds.steps.get(owned[adj]) {
                    out.extend(st.layers.iter().filter_map(|x| x.device));
                }
            }
        }
        if idx == 0 {
            out.extend(self.neighbour_song_devices(g, -1));
        }
        if idx + 1 == owned.len() {
            out.extend(self.neighbour_song_devices(g, 1));
        }
        out
    }

    /// The set index of song `g` nearest the song playing (a song can be in the set twice).
    fn index_near(&self, g: &str) -> Option<usize> {
        (0..).map_while(|i| self.set.song(i).map(|s| (i, s))).filter(|(_, s)| s.song_id == g).map(|(i, _)| i).min_by_key(|&i| i.abs_diff(self.pos.song))
    }

    /// The loaded songs (set indexes) whose change is not gapless: Gapless off, or sharing a
    /// device with a neighbour for want of memory (`gapless_shared`).
    pub(super) fn not_gapless(&self) -> Vec<usize> {
        (0..)
            .map_while(|i| self.set.song(i).map(|s| (i, s)))
            .filter(|(_, s)| self.loaded.get(&s.song_id).is_some_and(|l| !l.sounds.gapless) || self.gapless_shared.contains(&s.song_id))
            .map(|(i, _)| i)
            .collect()
    }

    /// There is the memory for another instance of `plugin` without letting a song go: what it
    /// takes (`need_mb`), plus `GAPLESS_MARGIN_MB`, out of what is available once the hosts still
    /// loading are in (`avail_mb`). All measured, so a unit with more memory simply gets more
    /// second copies.
    pub(super) fn room_for(&self, plugin: &str, h: &dyn Hosts) -> bool {
        self.avail_mb(h).is_none_or(|mb| mb >= self.need_mb(plugin, h) + GAPLESS_MARGIN_MB)
    }

    /// Slot `s` was heard in the last `STILL_SOUNDING`.
    pub(super) fn sounding(&self, s: usize, now: Instant) -> bool {
        self.sounded.get(s).copied().flatten().is_some_and(|t| now.saturating_duration_since(t) < STILL_SOUNDING)
    }

    /// Gapless off: the notes held on the step playing end now, before a song change applies.
    pub(super) fn cut_held(&mut self, o: &mut dyn Out) {
        let m = self.playing_mask();
        for s in (0..SLOTS).filter(|&s| m & 1 << s != 0) {
            o.render(ToRender::Silence { slot: s as u8 });
        }
        self.keys_held &= !m; // silenced: the render loop forgets them too
    }

    /// A song change between gapless songs where a device the step leaves, still playing, held
    /// or ringing (a song before that, A to B to C quickly), is the one the new step takes with another sound (shared for want of memory,
    /// `gapless_shared`): its notes end now, before the new sound is given. Seen 16 Dec 2026
    /// (owner: "the sound hangs on but changes"): the held notes took the new song's sound.
    pub(super) fn cut_shared_held(&mut self, o: &mut dyn Out) {
        let (Some(song), Some(src)) = (self.song().map(|s| s.song_id.clone()), self.source()) else { return };
        let Some(slots) = self.loaded.get(&song).and_then(|l| l.slots.get(&src)) else { return };
        let owner = (song, src);
        let (left, now) = (self.playing_mask() | self.keys_held, Instant::now());
        for &s in slots.iter().filter(|&&s| s < SLOTS && (left & 1 << s != 0 || self.sounding(s, now)) && self.is_device(s)) {
            if self.device_owner.get(&s) != Some(&owner) {
                o.render(ToRender::Silence { slot: s as u8 });
            }
        }
    }

    /// The sounds that play next, when they are loaded: this song's next step with other sounds
    /// (e.g. Van God Los: Intr -> Drop), else the next song's first. (song, step, in this song)
    fn next_sounds(&self) -> Option<(String, String, bool)> {
        let song = self.song()?;
        let here = self.loaded.get(&song.song_id)?;
        let seq = Self::sequence(song);
        let cur = here.sounds.source_step(&seq, self.pos.step);
        if let Some(src) = (self.pos.step + 1..seq.len()).filter_map(|i| here.sounds.source_step(&seq, i)).find(|&src| cur != Some(src)) {
            return Some((song.song_id.clone(), src.to_string(), true));
        }
        let next = self.set.song(self.pos.song + 1)?;
        let l = self.loaded.get(&next.song_id)?;
        let src = l.sounds.source_step(&Self::sequence(next), 0)?.to_string();
        Some((next.song_id.clone(), src, false))
    }

    /// Tells the hosts which sounds play together, now and next (`Hosts::together`). Of the step
    /// playing, those the keys play: a sound muted on this scene takes no core from the others.
    pub(super) fn tell_together(&self, h: &mut dyn Hosts) {
        let next = self
            .next_sounds()
            .and_then(|(song, src, _)| {
                let l = self.loaded.get(&song)?;
                let (st, slots) = (l.sounds.steps.get(&src)?, l.slots.get(&src)?);
                Some(st.layers.iter().zip(slots).filter(|(l, &s)| s < SLOTS && !l.mute && !l.is_midi_out()).fold(0u64, |m, (_, &s)| m | 1 << s))
            })
            .unwrap_or(0);
        h.together(self.keyed(self.current_mask), next);
    }

    /// The next distinct step's (within this song, or the next song's first step) device sounds
    /// and Own FX inserts, loaded ahead when their slots are neither playing, held (keys or pedal)
    /// nor sounding, so the change loads nothing. Called after each move and on the tick (an
    /// instance still ringing gets its sound once it is quiet).
    pub(super) fn ready_ahead(&mut self, h: &mut dyn Hosts, now: Instant) {
        // Only what is loaded is read: this runs on every pass of the brain's loop.
        let Some(cur_song) = self.song() else { return };
        let Some(here) = self.loaded.get(&cur_song.song_id) else { return };
        if !here.sounds.gapless {
            return;
        }
        let Some((target_song, src, same_song)) = self.next_sounds() else { return };
        let Some(l) = self.loaded.get(&target_song) else { return };
        if !l.sounds.gapless {
            return;
        }
        // For a next song, keep off devices used by other steps of the current song; for a next
        // step within the same song, keep off only the current step's playing/held/sounding slots.
        let ours: HashSet<usize> = if same_song {
            HashSet::new()
        } else {
            here.slots.values().flatten().copied().collect()
        };
        let (Some(st), Some(slots)) = (l.sounds.steps.get(&src), l.slots.get(&src)) else { return };
        let owner = (target_song, src);
        let playing = self.playing_mask();
        let idle = |s: usize| s != NO_SLOT && (playing | self.keys_held) & 1 << s == 0 && !ours.contains(&s) && !self.sounding(s, now);
        let due: Vec<(usize, PluginState)> = slots
            .iter()
            .enumerate()
            .filter(|&(_, &s)| self.is_device(s) && idle(s) && self.device_owner.get(&s) != Some(&owner))
            .map(|(i, &s)| (s, st.layers[i].state.clone()))
            .collect();
        let due_inserts: Vec<(usize, PluginState)> = slots
            .iter()
            .enumerate()
            .filter(|&(i, &s)| idle(s) && !st.layers[i].is_midi_out() && st.layers[i].insert.is_some())
            .filter_map(|(i, &s)| st.layers[i].insert.clone().map(|ins| (s, ins)))
            .collect();
        if !due.is_empty() {
            self.readying = true; // a device that grew may be started afresh (`give_device`)
            for (s, state) in due {
                let bit = 1u64 << s;
                let recently_heard = self.sounded.get(s).copied().flatten().is_some();
                if recently_heard && self.muted & bit == 0 {
                    // Sounded recently and still routed to the mix/reverb tail (within TIDY_QUIET):
                    // mute it cleanly on the next `quiet_idle` and wait for the 50 ms ramp-down
                    // before `SetState` pauses its audio thread.
                    self.pending_mute |= bit;
                    self.device_ready_at.entry(s).or_insert(now + DEVICE_MUTE_SETTLE);
                    continue;
                }
                if self.device_ready_at.get(&s).is_some_and(|&at| now < at) {
                    continue;
                }
                self.device_ready_at.remove(&s);
                self.hand_device(s, owner.clone(), &state, h);
            }
            self.readying = false;
        }
        for (s, ins) in due_inserts {
            if let Some(&(r, _)) = self.inserts.get(&s) {
                let bit = 1u64 << r;
                let recently_heard = self.sounded.get(r).copied().flatten().is_some();
                if recently_heard && self.muted & bit == 0 {
                    self.pending_mute |= bit;
                    self.device_ready_at.entry(r).or_insert(now + DEVICE_MUTE_SETTLE);
                    continue;
                }
                if self.device_ready_at.get(&r).is_some_and(|&at| now < at) {
                    continue;
                }
                self.device_ready_at.remove(&r);
            }
            self.preload_insert(s, &ins, h);
        }
    }

    /// The current song's Gapless setting flips: its devices are placed again (their own
    /// instances, or shared with the songs beside it), and what no song wants any more goes.
    pub(super) fn flip_gapless(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        let Some(l) = self.loaded.get_mut(&g) else { return };
        l.sounds.gapless = !l.sounds.gapless;
        self.message = if l.sounds.gapless {
            "Gapless on: held notes ring on over a song change".into()
        } else {
            "Gapless off: a song change ends the held notes".into()
        };
        self.place_devices(&g, h);
        self.apply(h, o);
        for s in self.prune(h) {
            o.render(ToRender::Silence { slot: s as u8 });
        }
        self.ready_ahead(h, Instant::now());
    }

    /// Song `g`'s device layers take their devices again (`free_device`), as on a load.
    fn place_devices(&mut self, g: &str, h: &mut dyn Hosts) {
        let ordered: Vec<String> = self
            .set
            .songs()
            .find(|s| s.song_id == g)
            .map(|song| {
                let mut v = Vec::new();
                for s in Self::sequence(song) {
                    if !v.contains(&s) {
                        v.push(s);
                    }
                }
                v
            })
            .unwrap_or_default();
        let Some(l) = self.loaded.get(g) else { return };
        let mut steps: Vec<(String, Vec<Layer>)> = Vec::new();
        for k in &ordered {
            if let Some(st) = l.sounds.steps.get(k) {
                steps.push((k.clone(), st.layers.clone()));
            }
        }
        for (k, st) in &l.sounds.steps {
            if !steps.iter().any(|(x, _)| x == k) {
                steps.push((k.clone(), st.layers.clone()));
            }
        }
        let multi = steps.len() > 1;
        let mut prev_devices: HashSet<u8> = HashSet::new();
        for (idx, (step, mut layers)) in steps.into_iter().enumerate() {
            let avoid = if multi {
                let mut a = prev_devices.clone();
                if idx == 0 {
                    a.extend(self.neighbour_song_devices(g, -1));
                }
                if idx + 1 == ordered.len() {
                    a.extend(self.neighbour_song_devices(g, 1));
                }
                a
            } else {
                self.neighbour_devices(g)
            };
            for i in 0..layers.len() {
                if layers[i].device.is_none() {
                    continue;
                }
                layers[i].device = None;
                let taken: Vec<Layer> = layers[..i].to_vec();
                let (plugin, state) = (layers[i].plugin.clone(), layers[i].state.clone());
                match self.free_device_avoiding(&plugin, &state, &taken, &avoid, g, h) {
                    Ok(d) => {
                        self.claimed.extend(d.map(usize::from));
                        layers[i].device = d;
                    }
                    Err(e) => self.message = e,
                }
            }
            prev_devices = layers.iter().filter_map(|l| l.device).collect();
            let device_slot = self.device_slot.clone();
            let Some(l) = self.loaded.get_mut(g) else { return };
            if let (Some(st), Some(slots)) = (l.sounds.steps.get_mut(&step), l.slots.get_mut(&step)) {
                for (i, layer) in layers.into_iter().enumerate() {
                    if let (Some(d), Some(slot)) = (layer.device, slots.get_mut(i)) {
                        *slot = device_slot[d as usize];
                    }
                    if let Some(own) = st.layers.get_mut(i) {
                        own.device = layer.device;
                    }
                }
            }
        }
        self.claimed.clear();
    }
}
