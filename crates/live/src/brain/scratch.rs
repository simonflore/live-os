// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The scratch step: the step playing now, lent empty for building sounds (live-mcp's `scratch`).
//!
//! Seen 2026-12-12: a trial preset built beside a song's own sounds, with saving on Auto, rewrote
//! that song's file, and saving the step took the song's sounds along. Ours (2026-12-12): as
//! trying presets (`trying`), the step is borrowed: it starts empty, nothing on it is ever written
//! (`save_song` leaves the song alone), presets are saved from it to the library, and leaving it
//! (or moving the set) puts the step back as it was, with the song's edits as they were.
//!
//! Reported 2026-12-12 (review of #96): the whole song is kept and put back, not only the step's
//! sounds, so the step's Perform Q-Link pins and preset link and song-wide edits made meanwhile
//! (transpose, timing) do not leak into it. Everything that writes or reloads the song ends the
//! scratch first (Save on the screen, Revert, a new save mode, shutdown), and trying presets is
//! refused on it, so no path saves or snapshots the scratch step as the song's.

use super::*;
use rig::control::Ask;

/// What the screen shows while the scratch step is lent (`take_view`).
pub(super) const SCRATCH_MSG: &str = "Scratch step: nothing here is saved to the song";

pub(super) struct Scratch {
    /// The song whose step is lent: never saved while it is.
    pub(super) song_id: String,
    /// The step as it was (its plugins' sounds read fresh), put back on leaving.
    before: Ask,
    /// The step's id in the song (`source`), and the whole song as it was.
    src: Option<String>,
    song: Option<sounds::SongSounds>,
    was_edited: bool,
    was_dirty: Option<Instant>,
}

impl Brain {
    /// Gives the step back before lived stops (`save_all` then writes the song's own edits).
    pub fn leave_scratch(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.scratch_end(h, o);
    }

    /// Counts the scratch step's beginnings and ends: the control socket drops its undo list
    /// when it moves (`Remote::answer`), however the scratch ended.
    pub fn scratch_epoch(&self) -> u64 {
        self.scratch_epoch
    }

    pub fn on_scratch(&self) -> bool {
        self.scratch.is_some()
    }

    /// The current step lent empty. Refused while presets are being tried (that borrows the
    /// step too) or with no song.
    pub(super) fn scratch_begin(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(), String> {
        if self.scratch.is_some() {
            return Err("Already on the scratch step".into());
        }
        if self.trying.is_some() {
            return Err("Presets are being tried on this step: finish that first".into());
        }
        let song_id = self.song().map(|s| s.song_id.clone()).ok_or("No song")?;
        let was_edited = self.loaded.get(&song_id).is_some_and(|l| l.edited);
        let was_dirty = self.dirty_since;
        let before = self.step_snapshot(h);
        let src = self.source();
        let song = self.loaded.get(&song_id).map(|l| l.sounds.clone());
        self.scratch = Some(Scratch { song_id, before, src, song, was_edited, was_dirty });
        self.scratch_epoch += 1;
        if let Err(e) = self.restore_step(true, &[], false, &Default::default(), h, o) {
            self.scratch_end(h, o);
            return Err(e);
        }
        self.message = SCRATCH_MSG.into();
        self.changed = true;
        Ok(())
    }

    /// The step as it was before the scratch step (also when the set moves on).
    pub(super) fn scratch_end(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(t) = self.scratch.take() else { return };
        self.scratch_epoch += 1;
        if let Ask::RestoreStep { own, layers, scene_ii, fx } = t.before {
            if let Err(e) = self.restore_step(own, &layers, scene_ii, &fx, h, o) {
                self.message = e;
            }
        }
        // The song as it was, with the step's sounds as just restored (their plugins' sounds
        // read fresh at the start, newer than the song's copy).
        if let (Some(mut song), Some(l)) = (t.song, self.loaded.get_mut(&t.song_id)) {
            if let Some(src) = &t.src {
                if let (Some(now), Some(was)) = (l.sounds.steps.get(src), song.steps.get_mut(src)) {
                    was.layers = now.layers.clone();
                }
            }
            l.sounds = song;
            self.apply(h, o);
        }
        if !t.was_edited {
            if let Some(l) = self.loaded.get_mut(&t.song_id) {
                l.edited = false;
            }
            self.dirty_since = t.was_dirty;
        }
        if self.message.starts_with(SCRATCH_MSG) {
            self.message.clear();
        }
        self.changed = true;
    }
}
