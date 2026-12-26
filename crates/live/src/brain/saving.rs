// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Saving: autosave, saving by hand, Locked, revert, and what the files hold.

use super::*;

impl Brain {
    pub(super) fn save_global(&mut self) {
        if let Some(e) = &self.global_unreadable {
            self.message = format!("Global settings not saved: {e} could not be read. Fix or remove it, then restart.");
            return;
        }
        let g = rig::sounds::Global { line_db: self.line_db, limiter: self.limiter, boost_db: self.boost_db, pedals: self.pedals.bindings.clone(), eq: self.eq, devices: Some(self.devices_cfg.clone()), fx: self.fx, racks: self.racks_cfg.clone(), rack_kept: self.rack_kept.clone(), expression_cc: self.expression_cc, light: self.light, text_size: self.text_size, scenes: self.scenes, clock_out: self.clock_out, autosave: self.save_mode == SaveMode::Auto, save_mode: Some(self.save_mode), aux_device: self.midi.aux_device.clone(), aux_channel: self.midi.aux_channel, voice_in: self.voice_in, midi_roles: self.midi.roles.clone(), follow_pc: self.midi.follow_pc, patches: self.midi.patches.clone(), simple: self.simple, notes_songs: self.notes_songs.clone(), sequencer: self.sequencer, hide_help: self.hide_help, keybed_aux: self.midi.keybed_aux, pads_on: self.pads_on, pads: self.pads, footswitch_reversed: self.footswitch_reversed, chord_detect: self.chord_detect, tempo_source: self.tempo_source, hpf_hz: self.hpf_hz, mono: self.mono };
        if let Err(e) = g.save(&self.paths.sounds) {
            self.message = format!("Not saved: {e}");
        }
    }

    /// Locked: a held song with edits, now becoming the current one again, is let go so it is
    /// loaded again from its file (its edits were dropped when the set left it). Left alone
    /// until then, so the song just left rings out with the sound it had.
    pub(super) fn drop_locked_edits(&mut self, p: Position, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.save_mode != SaveMode::Locked {
            return;
        }
        let Some(g) = self.set.song(p.song).map(|s| s.song_id.clone()) else { return };
        if self.loaded.get(&g).is_some_and(|l| l.edited) {
            self.let_go(&g, h, Some(o));
        }
    }

    /// Sets parameter `param` of the slot the Sound page edits, keeping its morphs in step.
    pub(super) fn set_edited(&mut self, s: usize, param: i32, value: f32, h: &mut dyn Hosts) {
        let old = if self.morph_watch(param) { param_value(h, s, param) } else { None };
        let value = value.clamp(0.0, 1.0);
        h.call(s, Req::SetParam { index: param, value });
        if let Some(old) = old {
            self.morph_edit(param, old, value);
        }
    }

    /// Writes every held song's edits (at shutdown), and with autosave those kept of songs let
    /// go whose write failed; saving by hand or Locked, they are not.
    pub fn save_all(&mut self, h: &mut dyn Hosts) {
        self.levels_keep();
        let songs: Vec<String> = self.loaded.keys().cloned().collect();
        for g in songs {
            self.persist(&g, h);
        }
        if self.save_mode == SaveMode::Auto && !self.faulted {
            self.write_kept();
        }
    }

    /// With autosave, writes the song's edits; saving by hand, only takes the plugins' sounds
    /// into its layers (so they survive the song being let go); Locked, nothing.
    pub(super) fn persist(&mut self, g: &str, h: &mut dyn Hosts) {
        match self.save_mode {
            SaveMode::Auto if !self.faulted => {
                self.save_song(g, h);
            }
            SaveMode::Auto | SaveMode::Manual => {
                self.capture(g, h);
            }
            SaveMode::Locked => {}
        }
    }

    /// Saving by hand: Save writes every song with edits (the current one and those kept).
    /// Locked: nothing.
    pub(super) fn save_now(&mut self, h: &mut dyn Hosts) {
        if self.save_mode == SaveMode::Locked {
            self.message = LOCKED.into();
            return;
        }
        let held: Vec<String> = self.loaded.iter().filter(|(_, l)| l.edited).map(|(g, _)| g.clone()).collect();
        for g in held {
            self.save_song(&g, h);
        }
        self.write_kept();
        if self.rack_dirty {
            self.save_racks(h);
        }
    }

    /// Writes the edits kept of songs let go before they were written (`unsaved`: saving by
    /// hand, or an autosave that failed). False when one could not be written: it stays kept.
    pub(super) fn write_kept(&mut self) -> bool {
        let mut ok = true;
        for (g, s) in std::mem::take(&mut self.unsaved) {
            if self.unreadable.contains(&g) {
                // Never written over (it may still be rescued); the edits stay kept and listed.
                self.message = format!("Not saved: the sounds file of {} could not be read, and is kept as it is", s.title);
                self.unsaved.insert(g, s);
                continue;
            }
            if let Err(e) = sounds::save(&self.paths.sounds, &s) {
                self.message = format!("Not saved: {e}");
                self.unsaved.insert(g, s); // not written: it waits for the next try
                ok = false;
            }
        }
        ok
    }

    /// A new way of keeping song edits. Into Locked, what waits is written first (autosave) or
    /// must be saved or reverted first (by hand), so Locked never holds edits meant to stay.
    /// Out of Locked, its edits are dropped, never written: the stored sounds play again.
    pub(super) fn set_save_mode(&mut self, mode: SaveMode, h: &mut dyn Hosts, o: &mut dyn Out) {
        let was = self.save_mode;
        if mode == was {
            return;
        }
        self.scratch_end(h, o); // the song's own sounds are what the new mode keeps or drops
        if mode == SaveMode::Locked {
            match was {
                SaveMode::Manual if !self.unsaved_titles().is_empty() => {
                    let n = self.unsaved_titles().len();
                    self.message = format!("Save or Revert first: {n} song(s) not saved");
                    return;
                }
                SaveMode::Auto => {
                    let edited: Vec<String> = self.loaded.iter().filter(|(_, l)| l.edited).map(|(g, _)| g.clone()).collect();
                    for g in edited {
                        self.save_song(&g, h);
                    }
                    if self.rack_dirty {
                        self.save_racks(h);
                    }
                    self.dirty_since = None;
                }
                _ => {}
            }
        }
        if was == SaveMode::Locked {
            let edited: Vec<String> = self.loaded.iter().filter(|(_, l)| l.edited).map(|(g, _)| g.clone()).collect();
            for g in &edited {
                self.let_go(g, h, Some(&mut *o)); // still Locked here: nothing written
            }
            self.dirty_since = None;
            if !edited.is_empty() {
                let p = self.pos;
                self.go(p, h, o);
            }
        }
        self.save_mode = mode;
        if mode == SaveMode::Auto && was == SaveMode::Manual {
            self.save_now(h);
        }
        self.message = match mode {
            SaveMode::Auto => "Autosave: edits kept as you make them",
            SaveMode::Manual => "Manual save: Save keeps your edits",
            SaveMode::Locked => "Locked: play with the sounds, nothing is saved",
        }
        .into();
        self.save_global();
    }

    /// The titles of the songs with edits not saved yet: saving by hand, every song with edits;
    /// with autosave, those let go whose write failed (kept in memory, tried again).
    pub(super) fn unsaved_titles(&self) -> Vec<String> {
        let held = match self.save_mode {
            SaveMode::Manual => true,
            SaveMode::Auto => false,
            SaveMode::Locked => return Vec::new(),
        };
        let mut v: Vec<String> = self.loaded.values().filter(|l| held && l.edited).map(|l| l.sounds.title.clone()).chain(self.unsaved.values().map(|s| s.title.clone())).collect();
        v.sort();
        v
    }

    /// The current song as last saved: its edits dropped and its sounds loaded again.
    pub(super) fn revert(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.scratch_end(h, o); // the song comes back from its file, not from the scratch's copy
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        self.unsaved.remove(&g);
        if let Some(l) = self.loaded.get_mut(&g) {
            l.edited = false;
        }
        self.let_go(&g, h, Some(&mut *o));
        self.dirty_since = None;
        let p = self.pos;
        self.go(p, h, o);
        self.message = "Back to the saved sounds".into();
    }

    /// Asks every running host whose sound was edited for it and writes the song's file. False only
    /// when the file could not be written: the edits stay, and autosave tries again (`tick`).
    pub(super) fn save_song(&mut self, song_id: &str, h: &mut dyn Hosts) -> bool {
        if self.trying.as_ref().is_some_and(|t| t.song_id == song_id) {
            return true; // a preset being tried is never written (`trying`)
        }
        if self.scratch.as_ref().is_some_and(|t| t.song_id == song_id) {
            return true; // nor the step lent as the scratch step (`scratch`)
        }
        if self.unreadable.contains(song_id) {
            self.message = format!("Not saved: the sounds file of {song_id} could not be read, and is kept as it is");
            if self.song().is_some_and(|s| s.song_id == song_id) {
                self.dirty_since = None;
            }
            return true;
        }
        if !self.capture(song_id, h) {
            return true;
        }
        let Some(l) = self.loaded.get_mut(song_id) else { return true };
        match sounds::save(&self.paths.sounds, &l.sounds) {
            Ok(()) => {
                l.edited = false;
                self.message = "Saved".into();
                if self.song().is_some_and(|s| s.song_id == song_id) {
                    self.dirty_since = None;
                }
                true
            }
            Err(e) => {
                self.message = format!("Not saved: {e}");
                if self.save_mode == SaveMode::Auto {
                    self.dirty_since.get_or_insert_with(Instant::now); // so the tick tries again
                }
                false
            }
        }
    }

    /// Takes every edited running host's sound into the song's layers (one not edited since its
    /// sound was given keeps the layer as it is); false when the song has no edits.
    pub(super) fn capture(&mut self, song_id: &str, h: &mut dyn Hosts) -> bool {
        let Some(l) = self.loaded.get_mut(song_id) else { return false };
        if !l.edited {
            return false;
        }
        for (step, st) in l.sounds.steps.iter_mut() {
            let Some(slots) = l.slots.get(step) else { continue };
            for (layer, &s) in st.layers.iter_mut().zip(slots) {
                let is_device = self.used[s] && self.device_slot.contains(&s);
                if is_device && self.device_owner.get(&s) != Some(&(song_id.to_string(), step.clone())) {
                    continue; // the device holds another step's sound; this one's is in the layer
                }
                if !is_device && self.shapes.get(&s).is_some_and(|(p, st)| *p == layer.plugin && *st == layer.state) {
                    // Not edited since it was given this sound: written as it is, without asking
                    // the plugin, which may still be loading it and answer with another
                    // (seen 2026-12-14: a piano saved as the plugin's default organ).
                    continue;
                }
                if h.status(s) == SlotStatus::Ok {
                    if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                        h.remember(s, &state);
                        if is_device {
                            self.device_dirty.remove(&s); // what it holds is written down now
                        } else {
                            self.shapes.insert(s, (layer.plugin.clone(), state.clone()));
                        }
                        layer.state = state;
                    }
                }
            }
        }
        true
    }
}
