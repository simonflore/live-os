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
        let mut out = HashSet::new();
        if !self.gapless_of(g) {
            return out;
        }
        let Some(i) = self.index_near(g) else { return out };
        for j in [i.checked_sub(1), Some(i + 1)].into_iter().flatten() {
            let Some(n) = self.set.song(j) else { continue };
            let Some(l) = self.loaded.get(&n.song_id).filter(|l| n.song_id != g && l.sounds.gapless) else { continue };
            out.extend(l.sounds.steps.values().flat_map(|st| &st.layers).filter_map(|l| l.device));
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

    /// The next song's first step's device sounds, loaded on their instances now when those are
    /// neither playing, held (keys or pedal) nor sounding, so the change loads nothing. Called after each move and
    /// on the tick (an instance still ringing gets its sound once it is quiet).
    pub(super) fn ready_ahead(&mut self, h: &mut dyn Hosts, now: Instant) {
        // Only what is loaded is read: this runs on every pass of the brain's loop.
        let Some(here) = self.song().and_then(|s| self.loaded.get(&s.song_id)) else { return };
        let Some(song) = self.set.song(self.pos.song + 1) else { return };
        let Some(l) = self.loaded.get(&song.song_id) else { return };
        if !here.sounds.gapless || !l.sounds.gapless {
            return;
        }
        // A device this song plays on another step stays with it (it shares only for lack of
        // memory): moving it on would load it twice.
        let ours: HashSet<usize> = here.slots.values().flatten().copied().collect();
        let seq = Self::sequence(song);
        let Some(src) = l.sounds.source_step(&seq, 0) else { return };
        let (Some(st), Some(slots)) = (l.sounds.steps.get(src), l.slots.get(src)) else { return };
        let owner = (song.song_id.clone(), src.to_string());
        let playing = self.playing_mask();
        let due: Vec<(usize, usize)> = slots
            .iter()
            .enumerate()
            .filter(|&(_, &s)| self.is_device(s) && (playing | self.keys_held) & 1 << s == 0 && !ours.contains(&s) && !self.sounding(s, now) && self.device_owner.get(&s) != Some(&owner))
            .map(|(i, &s)| (i, s))
            .collect();
        if due.is_empty() {
            return;
        }
        let states: Vec<(usize, PluginState)> = due.iter().map(|&(i, s)| (s, st.layers[i].state.clone())).collect();
        self.readying = true; // a device that grew may be started afresh (`give_device`)
        for (s, state) in states {
            self.hand_device(s, owner.clone(), &state, h);
        }
        self.readying = false;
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
        let Some(l) = self.loaded.get(g) else { return };
        let steps: Vec<(String, Vec<Layer>)> = l.sounds.steps.iter().map(|(k, st)| (k.clone(), st.layers.clone())).collect();
        for (step, mut layers) in steps {
            for i in 0..layers.len() {
                if layers[i].device.is_none() {
                    continue;
                }
                layers[i].device = None;
                let taken: Vec<Layer> = layers[..i].to_vec();
                let (plugin, state) = (layers[i].plugin.clone(), layers[i].state.clone());
                match self.free_device(&plugin, &state, &taken, g, h) {
                    Ok(d) => {
                        self.claimed.extend(d.map(usize::from));
                        layers[i].device = d;
                    }
                    Err(e) => self.message = e,
                }
            }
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
