// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Trying presets: auditioning the library's step (or sound) presets live on the current step,
//! with a card tap, the wheel, + and −, or a footswitch, without touching the song.
//!
//! Ours (2026-12-10, updated 2026-12-21): the step playing now hosts the preset being tried
//! (solo preview for sound presets; full step for step presets). Nothing is written while trying
//! (`save_song` leaves the song alone); `TryEnd` (Cancel) puts the step back as it was, while
//! `TryKeep` keeps a step preset or restores the step's original layers and appends a sound
//! preset. Moving the set elsewhere ends trying first.

use super::rest::Rested;
use super::*;
use rig::control::Ask;
use rig::library::{self, Kind, Source};

pub(super) struct Trying {
    kind: Kind,
    source: Source,
    /// The song whose step hosts the presets: never saved while trying.
    pub(super) song_id: String,
    /// The step as it was, put back on Cancel (and before appending a kept Sound preset).
    before: Ask,
    /// Whether the song had edits waiting before (else Cancel leaves it with none).
    was_edited: bool,
    was_dirty: Option<Instant>,
    /// The presets of `kind` matching `source`, by name, in the library's order (the sheet's).
    names: Vec<String>,
    at: usize,
    /// The tried preset's "from" and sounds, for the screen.
    from: String,
    sounds: Vec<String>,
}

fn letter_of(name: &str) -> char {
    setlist::filing_letter(name)
}

impl Brain {
    /// `Cmd::TryPresets`.
    pub(super) fn try_presets(
        &mut self,
        kind: &str,
        from: Option<String>,
        letter: Option<String>,
        source: Option<String>,
        h: &mut dyn Hosts,
        o: &mut dyn Out,
    ) {
        let Some(kind) = Kind::parse(kind) else { return };
        if self.scratch.is_some() {
            // It would snapshot the scratch step as the song's (`scratch`).
            self.message = "Not on the scratch step: give the step back first".into();
            self.changed = true;
            return;
        }
        let source = source.as_deref().map(Source::parse).unwrap_or(Source::All);
        let names: Vec<String> = library::list(&library::dir_for(&self.paths.sounds), kind)
            .into_iter()
            .filter(|p| source.matches(&p.tags, &p.from))
            .map(|p| p.name)
            .collect();
        if names.is_empty() {
            self.message = "No presets to go through".into();
            return;
        }
        let at = from
            .and_then(|f| names.iter().position(|n| n.eq_ignore_ascii_case(&f)))
            .or_else(|| letter.and_then(|l| l.chars().next()).and_then(|l| names.iter().position(|n| letter_of(n) == l.to_ascii_uppercase())))
            .unwrap_or(0);
        match self.trying.as_mut() {
            Some(t) => {
                t.kind = kind;
                t.source = source;
                t.names = names;
                t.at = at;
            }
            None => {
                let Some(song_id) = self.song().map(|s| s.song_id.clone()) else { return };
                let was_edited = self.loaded.get(&song_id).is_some_and(|l| l.edited);
                let before = self.step_snapshot(h);
                self.trying = Some(Trying {
                    kind,
                    source,
                    song_id,
                    before,
                    was_edited,
                    was_dirty: self.dirty_since,
                    names,
                    at,
                    from: String::new(),
                    sounds: Vec::new(),
                });
            }
        }
        self.pick(Rested::Try, h, o);
    }

    /// `Cmd::TryMove`: the next or previous preset, round the list.
    pub(super) fn try_move(&mut self, delta: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(t) = self.trying.as_mut() else { return };
        let n = t.names.len() as i32;
        t.at = (t.at as i32 + delta).rem_euclid(n) as usize;
        self.pick(Rested::Try, h, o);
    }

    /// `Cmd::TryLetter`: the first preset of the next or previous letter, round the list.
    pub(super) fn try_letter(&mut self, delta: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(t) = self.trying.as_mut() else { return };
        let mut letters: Vec<char> = t.names.iter().map(|n| letter_of(n)).collect();
        letters.dedup();
        let here = letter_of(&t.names[t.at]);
        let i = letters.iter().position(|&l| l == here).unwrap_or(0) as i32;
        let want = letters[(i + delta.signum()).rem_euclid(letters.len() as i32) as usize];
        t.at = t.names.iter().position(|n| letter_of(n) == want).unwrap_or(0);
        self.pick(Rested::Try, h, o);
    }

    /// The preset at the cursor on the step, in place of what is there.
    pub(super) fn try_load(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(t) = self.trying.as_ref() else { return };
        let (kind, name) = (t.kind, t.names[t.at].clone());
        let p = match library::load(&library::dir_for(&self.paths.sounds), kind, &name) {
            Ok(p) => p,
            Err(e) => {
                self.message = e;
                self.changed = true;
                return;
            }
        };
        if let Some(t) = self.trying.as_mut() {
            t.from = p.from.clone();
            t.sounds = p.layers.iter().map(|l| sounds::short_name(&l.plugin)).collect();
        }
        let r = match kind {
            Kind::Step => self.restore_step(true, &p.layers, p.scene_ii, &p.fx, h, o),
            Kind::Sound => self.restore_step(true, &p.layers[..p.layers.len().min(1)], false, &Default::default(), h, o),
        };
        match r {
            Ok(()) => {
                self.link_preset(kind, (kind == Kind::Sound).then_some(0), &p.name);
                self.message = String::new();
            }
            Err(e) => self.message = format!("{name}: {e}"),
        }
        self.changed = true;
    }

    /// `Cmd::TryKeep`: for a step preset, the preset playing stays; for a sound preset, the step's
    /// original layers and FX are restored first and the tried sound is appended so nothing on the
    /// step is lost.
    pub(super) fn try_keep(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let is_step = self.trying.as_ref().is_some_and(|t| t.kind == Kind::Step);
        if is_step {
            self.load_picked(h, o); // the one shown, not the one before it
        } else if self.rest.is_some_and(|(r, _)| r == Rested::Try) {
            self.rest = None;
        }
        let Some(t) = self.trying.take() else { return };
        let name = t.names[t.at].clone();
        match t.kind {
            Kind::Step => {
                self.message = format!("{name} kept on this step");
                self.dirty_since = Some(Instant::now());
            }
            Kind::Sound => {
                if let Ask::RestoreStep { own, layers, scene_ii, fx } = t.before {
                    if let Err(e) = self.restore_step(own, &layers, scene_ii, &fx, h, o) {
                        self.message = e;
                        self.changed = true;
                        return;
                    }
                }
                match self.load_preset("sound", &name, h, o) {
                    Ok(_) => {
                        self.dirty_since = Some(Instant::now());
                    }
                    Err(e) => self.message = e,
                }
            }
        }
        self.changed = true;
    }

    /// `Cmd::TryEnd` (and moving elsewhere): the step as it was before trying.
    pub(super) fn try_end(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(t) = self.trying.take() else { return };
        if let Ask::RestoreStep { own, layers, scene_ii, fx } = t.before {
            if let Err(e) = self.restore_step(own, &layers, scene_ii, &fx, h, o) {
                self.message = e;
            }
        }
        if !t.was_edited {
            if let Some(l) = self.loaded.get_mut(&t.song_id) {
                l.edited = false;
            }
            self.dirty_since = t.was_dirty;
        }
        self.changed = true;
    }

    pub(super) fn trying_view(&self) -> Option<rig::proto::TryingView> {
        let t = self.trying.as_ref()?;
        let name = t.names.get(t.at)?;
        Some(rig::proto::TryingView {
            kind: if t.kind == Kind::Step { "step".into() } else { "sound".into() },
            name: name.clone(),
            from: t.from.clone(),
            sounds: t.sounds.clone(),
            index: t.at + 1,
            total: t.names.len(),
            letter: letter_of(name).to_string(),
            source: t.source.word().into(),
        })
    }
}
