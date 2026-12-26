// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control socket's questions answered (`rig::control`): reading the set and the sounds, and
//! edits made through the same paths as the screen's, so they are heard at once and written two
//! seconds later as a screen edit is. Ours (2026-12-08): Claude helps shape sounds.
//!
//! Edits reach the step playing now only (on a step that plays another's sounds, that other
//! step, as on the screen). Aiming at a sound selects it on the Sound page as a
//! touch would, so the screen shows what is being edited. Each edit that can be taken back leaves
//! its inverse with `Remote`, for `Ask::Undo`.

use super::*;
use rig::control::{Ask, FxEdit, ParamRef, ParamValue, SoundEdit, Target};
use rig::library::{self, Kind, Preset};
use serde_json::{json, Value};

mod perform;
mod songs;

/// Undo entries kept.
const UNDO_DEPTH: usize = 100;
/// The longest note `Ask::Play` holds.
const MAX_PLAY_MS: u32 = 10_000;
/// Parameters listed at most in one answer without a filter.
const MAX_PARAMS: usize = 300;
/// The longest sound name, as the screen's rename sheet keeps it (`Brain::rename_layer`).
const MAX_SOUND_NAME: usize = 24;
/// What a client may write into a preset (review 10 Dec): a name, notes and tags of these sizes at
/// most, in characters, so the library and its lists stay readable.
const MAX_PRESET_NAME: usize = 64;
const MAX_PRESET_NOTES: usize = 4000;
const MAX_PRESET_TAGS: usize = 32;
const MAX_PRESET_TAG: usize = 32;

/// Refuses a preset name, notes or tags over the sizes above.
fn preset_text(name: Option<&str>, notes: Option<&str>, tags: Option<&[String]>) -> Result<(), String> {
    if let Some(n) = name.filter(|n| n.chars().count() > MAX_PRESET_NAME) {
        return Err(format!("A preset's name is at most {MAX_PRESET_NAME} characters; '{n}' has {}", n.chars().count()));
    }
    if let Some(n) = notes.filter(|n| n.chars().count() > MAX_PRESET_NOTES) {
        return Err(format!("A preset's notes are at most {MAX_PRESET_NOTES} characters; these have {}", n.chars().count()));
    }
    if let Some(t) = tags {
        if t.len() > MAX_PRESET_TAGS {
            return Err(format!("A preset has at most {MAX_PRESET_TAGS} tags; {} were given", t.len()));
        }
        if let Some(t) = t.iter().find(|t| t.trim().is_empty() || t.chars().count() > MAX_PRESET_TAG) {
            return Err(format!("A tag is 1 to {MAX_PRESET_TAG} characters: '{t}'"));
        }
    }
    Ok(())
}

/// What the control socket keeps between questions: the edits to take back and the notes to let go.
#[derive(Default)]
pub struct Remote {
    /// Per edit: where it was made, the step's sounds right after it, its inverse, and what it
    /// did. Inverses aim at sounds by their place on the step, so an undo is refused once the
    /// sounds there changed (an add or remove on the screen) and the place points elsewhere.
    undo: Vec<(Position, Vec<String>, Ask, String)>,
    /// What `Ask::Play` holds (its notes and the sustain pedal), and the message that lets
    /// each go, with when.
    playing: Vec<(Instant, [u8; 3])>,
    /// `Brain::scratch_epoch` when the undo list was last good: edits made on or before the
    /// scratch step aim at sounds that are gone once it begins or ends, however it ends.
    epoch: u64,
}

impl Remote {
    pub fn new() -> Remote {
        Remote::default()
    }

    pub fn answer(&mut self, b: &mut Brain, ask: Ask, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<Value, String> {
        self.keep_undo_to(b.scratch_epoch());
        let r = self.answer_one(b, ask, h, o);
        self.keep_undo_to(b.scratch_epoch());
        r
    }

    fn keep_undo_to(&mut self, epoch: u64) {
        if epoch != self.epoch {
            self.undo.clear();
            self.epoch = epoch;
        }
    }

    fn answer_one(&mut self, b: &mut Brain, ask: Ask, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<Value, String> {
        match ask {
            Ask::Undo => {
                let Some((at, sounds, inverse, what)) = self.undo.pop() else { return Err("Nothing to undo".into()) };
                if at != b.pos {
                    let r = Err(format!("The last edit ({what}) was made on song {} step {}: go there first", at.song, at.step));
                    self.undo.push((at, sounds, inverse, what));
                    return r;
                }
                if b.step_sounds() != sounds {
                    return Err(format!("The sounds on this step changed since the last edit ({what}): it can't be undone safely, so it was dropped"));
                }
                // One that fails is dropped, not put back: kept on top it would block every
                // older undo behind it.
                if let Err(e) = b.remote(inverse, h, o) {
                    return Err(format!("The last edit ({what}) could not be undone ({e}), so it was dropped; {} older edit(s) can still be undone", self.undo.len()));
                }
                b.message = format!("Undone: {what}");
                b.changed = true;
                Ok(json!({ "undone": what, "left": self.undo.len() }))
            }
            Ask::Play { notes, velocity, ms, sustain_ms } => {
                // A note over 127 is no note: refused whole, so the answer never names a note
                // that was not played.
                if let Some(n) = notes.iter().find(|&&n| n > 127) {
                    return Err(format!("Notes are 0..127 (60 is C4), not {n}: nothing was played"));
                }
                let now = Instant::now();
                let until = now + Duration::from_millis(ms.min(MAX_PLAY_MS) as u64);
                // The pedal goes down first, as a player's foot does, and the keybed's CC 64
                // reaches the sounds that follow the sustain pedal.
                let sustain_ms = sustain_ms.map(|s| s.min(MAX_PLAY_MS));
                if let Some(s) = sustain_ms {
                    o.render(ToRender::Keys([0xB0, 64, 127]));
                    self.playing.push((now + Duration::from_millis(s as u64), [0xB0, 64, 0]));
                }
                for &n in notes.iter().filter(|&&n| n < 128) {
                    o.render(ToRender::Keys([0x90, n, velocity.clamp(1, 127)]));
                    self.playing.push((until, [0x80, n, 0]));
                }
                Ok(json!({ "playing": notes.iter().map(|&n| note_name(n)).collect::<Vec<_>>(), "ms": ms.min(MAX_PLAY_MS), "sustain_ms": sustain_ms }))
            }
            Ask::Scratch { .. } => Ok(b.remote(ask, h, o)?.0), // the undo list goes (`epoch`)
            ask => {
                let at = b.pos;
                let what = describe(&ask);
                let (result, inverse) = b.remote(ask, h, o)?;
                if let Some(inv) = inverse {
                    self.undo.push((at, b.step_sounds(), inv, what));
                    if self.undo.len() > UNDO_DEPTH {
                        self.undo.remove(0);
                    }
                }
                Ok(result)
            }
        }
    }

    /// Lets go of the notes and the pedal `Ask::Play` held long enough.
    pub fn tick(&mut self, o: &mut dyn Out, now: Instant) {
        self.playing.retain(|&(until, m)| {
            if now >= until {
                o.render(ToRender::Keys(m));
                false
            } else {
                true
            }
        });
    }
}

fn describe(a: &Ask) -> String {
    let t = |t: &Target| match t {
        Target::Sound { layer } => format!("sound {layer}"),
        Target::Insert { layer } => format!("sound {layer}'s own FX"),
        Target::Rack { rack } => format!("rack {rack}"),
    };
    match a {
        Ask::SetParams { target, params } => format!("{} parameter(s) of {}", params.len(), t(target)),
        Ask::SetPreset { target, index } => format!("preset {index} on {}", t(target)),
        Ask::SetSound { layer, .. } => format!("settings of sound {layer}"),
        Ask::AddSound { plugin } => format!("added {plugin}"),
        Ask::Insert { layer, on } => format!("own FX {} on sound {layer}", if *on { "added" } else { "removed" }),
        Ask::SetFxUnit { target, unit, .. } => format!("unit {unit} of {}", t(target)),
        Ask::SetFx(_) => "the step's reverb and delay".into(),
        Ask::LoadPreset { kind, name } => format!("{kind} preset '{name}' loaded"),
        Ask::RemoveSound { layer } => format!("sound {layer} removed"),
        Ask::SetArp { layer, .. } => format!("arp of sound {layer}"),
        Ask::SetScaleLock { layer, .. } => format!("scale lock of sound {layer}"),
        Ask::SetMorph { target, source, .. } => format!("{source} morph on {}", t(target)),
        Ask::RemoveMorph { target, source, .. } => format!("{source} morph removed from {}", t(target)),
        Ask::SetSong(_) => "the song's settings".into(),
        Ask::SetPerformKnob { knob, .. } => format!("Perform Q{knob}"),
        Ask::AddMidiOut => "added a MIDI out layer".into(),
        Ask::SetMidiOut { layer, .. } => format!("MIDI out layer {layer}"),
        Ask::SetMidi(_) => "MIDI settings".into(),
        Ask::SetPatch { song, step, .. } => format!("program-change row for song {song} step {step}"),
        Ask::PickDeviceSound { layer, item } => format!("'{item}' on sound {layer}"),
        Ask::SetSettings(_) => "global settings".into(),
        Ask::SetParts(_) => "the song's parts".into(),
        Ask::SetPads(e) => format!("the {} pads", if e.song { "song's" } else { "step's" }),
        other => format!("{other:?}"),
    }
}

/// The one name `want` picks: equal (case ignored), else the only one containing it.
fn pick<'a>(names: impl Iterator<Item = (usize, &'a str)> + Clone, want: &str, what: &str) -> Result<usize, String> {
    let w = want.to_lowercase();
    if let Some((i, _)) = names.clone().find(|(_, n)| n.to_lowercase() == w) {
        return Ok(i);
    }
    let hits: Vec<(usize, &str)> = names.filter(|(_, n)| n.to_lowercase().contains(&w)).collect();
    match hits.len() {
        1 => Ok(hits[0].0),
        0 => Err(format!("No {what} called '{want}'")),
        _ => Err(format!("'{want}' could be {}", hits.iter().take(12).map(|(_, n)| format!("'{n}'")).collect::<Vec<_>>().join(", "))),
    }
}

/// Refuses a value that is no number (infinite or NaN: a JSON number too big for an f32 reads as
/// infinite), naming it, so nothing changes and the asker hears why.
pub(super) fn finite(fields: &[(&str, Option<f32>)]) -> Result<(), String> {
    match fields.iter().find(|(_, v)| v.is_some_and(|v| !v.is_finite())) {
        Some((name, _)) => Err(format!("{name} must be a finite number: nothing was changed")),
        None => Ok(()),
    }
}

/// A 0..1 value or a setting, to two places, as JSON shows it (without f32 noise).
fn r2(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

impl Brain {
    /// The plugins on the current step, in order: what an undo entry checks it still aims at.
    pub(super) fn step_sounds(&self) -> Vec<String> {
        self.cur_layers().map(|(l, _)| l.iter().map(|l| l.plugin.clone()).collect()).unwrap_or_default()
    }

    /// One question: its answer, and for an edit that can be taken back, its inverse.
    fn remote(&mut self, ask: Ask, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        self.changed = true;
        if self.save_mode == SaveMode::Locked && matches!(ask, Ask::Save | Ask::SavePreset { .. } | Ask::UpdatePreset { .. } | Ask::EditPreset { .. } | Ask::DeletePreset { .. }) {
            return Err(super::LOCKED.into());
        }
        Ok(match ask {
            Ask::Status => (self.remote_status(h), None),
            Ask::Set => (self.remote_set(), None),
            Ask::Step { song, step } => {
                let (song, step) = (song.unwrap_or(self.pos.song), step.unwrap_or(if song.is_none() { self.pos.step } else { 0 }));
                (self.remote_step(song, step, h)?, None)
            }
            Ask::Params { target, filter } => (self.remote_params(target, filter.as_deref(), h)?, None),
            Ask::Presets { target } => {
                let s = self.slot_of(target)?;
                let Some(Resp::Programs { names }) = h.call(s, Req::Programs) else { return Err("The plugin does not answer".into()) };
                let program = match h.call(s, Req::Info) {
                    Some(Resp::Info { program, .. }) => program,
                    _ => -1,
                };
                (json!({ "current": program, "presets": names.iter().enumerate().map(|(i, n)| json!([i, n])).collect::<Vec<_>>() }), None)
            }
            Ask::Plugins => {
                let list: Vec<Value> = self
                    .plugins
                    .iter()
                    .map(|p| json!({ "plugin": p, "name": sounds::short_name(p), "device": self.devtab.kind(p), "line_in": self.line_in_plugins.contains(p) }))
                    .collect();
                (json!({ "plugins": list, "dir": self.paths.plugins }), None)
            }
            Ask::Meters { reset } => (self.remote_meters(reset), None),
            Ask::Levels => (serde_json::to_value(self.levels_all()).map_err(|e| e.to_string())?, None),
            Ask::LevelMatch { action, song_id, db } => (self.remote_level_match(&action, song_id.as_deref(), db, o)?, None),
            Ask::FxTypes => {
                let list: Vec<Value> = fxunits::TYPES.iter().enumerate().map(|(i, t)| json!({ "index": i, "name": t.label, "family": fxunits::FAMILIES[t.family as usize].name })).collect();
                (json!({ "types": list, "units_per_chain": fxunits::UNITS }), None)
            }
            Ask::Scratch { on } => {
                if on {
                    self.scratch_begin(h, o)?;
                } else {
                    if self.scratch.is_none() {
                        return Err("Not on the scratch step".into());
                    }
                    self.scratch_end(h, o);
                }
                (json!({ "scratch": self.scratch.is_some(), "step": self.remote_step(self.pos.song, self.pos.step, h)? }), None)
            }
            Ask::Goto { song, step } => {
                let p = self.set.step_position(song, step).ok_or_else(|| format!("No step {step} in song {song}"))?;
                self.go(p, h, o);
                (self.remote_step(song, step, h)?, None)
            }
            Ask::Save if self.scratch.is_some() => return Err("The scratch step is never saved: save_preset keeps what is on it, scratch off gives the step back".into()),
            Ask::Save => {
                let g = self.song().map(|s| s.song_id.clone()).ok_or("No song")?;
                if self.save_mode == SaveMode::Auto {
                    self.save_song(&g, h);
                } else {
                    self.save_now(h);
                }
                (json!({ "saved": true }), None)
            }
            Ask::SetParams { target, params } => self.remote_set_params(target, &params, h, o)?,
            Ask::RestoreState { target, state } => {
                let s = self.aim(target, h, o)?;
                h.call(s, Req::SetState { state });
                self.sections_for = None;
                self.after_edit(s, h);
                self.refresh(h);
                (json!({ "restored": true }), None)
            }
            Ask::SetPreset { target, index } => {
                let s = self.aim(target, h, o)?;
                let Some(Resp::Info { num_programs, .. }) = h.call(s, Req::Info) else { return Err("The plugin does not answer".into()) };
                if index < 0 || index >= num_programs {
                    return Err(format!("Preset {index} out of 0..{num_programs}"));
                }
                let before = self.state_of(s, h)?;
                self.set_program(index, h, o);
                (json!({ "preset": self.preset, "index": index }), Some(Ask::RestoreState { target, state: before }))
            }
            Ask::SetSound { layer, edit } => self.remote_set_sound(layer, edit, h, o)?,
            Ask::AddSound { plugin } => {
                let plugin = self.plugin_named(&plugin)?;
                let before = self.layer_count();
                self.add_layer(&plugin, h, o);
                if self.layer_count() <= before {
                    return Err(if self.message.is_empty() { format!("{plugin} was not added") } else { self.message.clone() });
                }
                let layer = self.layer_count() - 1;
                (json!({ "added": plugin, "layer": layer, "step": self.remote_step(self.pos.song, self.pos.step, h)? }), Some(Ask::RemoveSound { layer }))
            }
            Ask::RemoveSound { layer } => {
                self.check_layer(layer)?;
                if !self.step_is_own() {
                    return Err(format!("This step plays the sounds of {}: removing one there changes that step too. Load or save it as its own first", self.shared_name().unwrap_or_default()));
                }
                let before = self.step_snapshot(h);
                self.select(layer, h, o);
                self.remove_layer(h, o);
                (json!({ "removed": layer }), Some(before))
            }
            Ask::SetPlugin { layer, plugin } => {
                self.check_layer(layer)?;
                let plugin = self.plugin_named(&plugin)?;
                self.select(layer, h, o);
                self.set_plugin(&plugin, h, o);
                (json!({ "plugin": plugin, "undo": "not possible", "step": self.remote_step(self.pos.song, self.pos.step, h)? }), None)
            }
            Ask::Insert { layer, on } => {
                self.check_layer(layer)?;
                // A MIDI out layer makes no sound: a chain on it would be saved with the step
                // and never run.
                if on && self.cur_layers().and_then(|(l, _)| l.get(layer)).is_some_and(|l| l.is_midi_out()) {
                    return Err("A MIDI out layer makes no sound here, so it has no FX of its own".into());
                }
                let had = self.cur_layers().and_then(|(l, _)| l.get(layer)).is_some_and(|l| l.insert.is_some());
                self.select(layer, h, o);
                self.message.clear();
                self.command(if on { Cmd::Insert } else { Cmd::RemoveInsert }, h, o);
                // Answered from what the step holds now: a chain that was not added (a MIDI out
                // layer, no slot or memory left) is an error, not "own_fx": true.
                let has = self.cur_layers().and_then(|(l, _)| l.get(layer)).is_some_and(|l| l.insert.is_some());
                if on && !has {
                    return Err(if self.message.is_empty() { format!("Sound {layer} got no FX of its own") } else { self.message.clone() });
                }
                let inverse = (on && !had).then_some(Ask::Insert { layer, on: false });
                (json!({ "layer": layer, "own_fx": has }), inverse)
            }
            Ask::SetFxUnit { target, unit, kind } => {
                if matches!(target, Target::Sound { .. }) {
                    return Err("FX units are on a rack or a sound's own FX (insert), not on the sound".into());
                }
                if unit >= fxunits::UNITS {
                    return Err(format!("A chain has units 0..{}", fxunits::UNITS));
                }
                let kind = match kind {
                    ParamRef::Index(i) if (i as usize) < fxunits::TYPES.len() && i >= 0 => i as usize,
                    ParamRef::Index(i) => return Err(format!("No FX type {i}")),
                    ParamRef::Name(n) => pick(fxunits::TYPES.iter().map(|t| t.label).enumerate(), &n, "FX type")?,
                };
                let s = self.aim(target, h, o)?;
                let before = self.state_of(s, h)?;
                self.fx_type(unit, kind, h, o);
                (json!({ "unit": unit, "type": fxunits::TYPES[kind].label }), Some(Ask::RestoreState { target, state: before }))
            }
            Ask::SetFx(e) => self.remote_set_fx(e, o)?,
            Ask::Library { kind, filter } => (self.remote_library(kind.as_deref(), filter.as_deref())?, None),
            Ask::Preset { kind, name } => {
                let p = library::load(&self.library_dir(), kind_of(&kind)?, &name)?;
                (preset_json(&p, true), None)
            }
            Ask::SavePreset { kind, name, layer, notes, tags, replace, layers } => (self.save_preset_checked(&kind, name, layer, layers.as_deref(), notes.unwrap_or_default(), tags.unwrap_or_default(), replace, h)?, None),
            Ask::UpdatePreset { kind, layer } => (self.update_preset(&kind, layer, h)?, None),
            Ask::EditPreset { kind, name, new_name, notes, tags, layer, settings } => {
                preset_text(new_name.as_deref(), notes.as_deref(), tags.as_deref())?;
                let dir = self.library_dir();
                let kind = kind_of(&kind)?;
                let mut p = library::load(&dir, kind, &name)?;
                if let Some(n) = notes {
                    p.notes = n;
                }
                if let Some(t) = tags {
                    p.tags = t;
                }
                if let Some(e) = settings {
                    let i = layer.unwrap_or(0);
                    let n = p.layers.len();
                    let l = p.layers.get_mut(i).ok_or_else(|| format!("The preset has {n} sound(s)"))?;
                    edit_fields(l, &e)?;
                }
                match new_name {
                    Some(n) if library::slug(&n) != library::slug(&name) => {
                        p.name = n;
                        library::save(&dir, &p, false)?;
                        library::remove(&dir, kind, &name)?;
                    }
                    Some(n) => {
                        p.name = n;
                        library::save(&dir, &p, true)?;
                    }
                    None => {
                        library::save(&dir, &p, true)?;
                    }
                }
                self.read_library();
                (preset_json(&p, false), None)
            }
            Ask::DeletePreset { kind, name } => {
                library::remove(&self.library_dir(), kind_of(&kind)?, &name)?;
                self.read_library();
                (json!({ "deleted": name, "kept_in": "library/trash" }), None)
            }
            Ask::LoadPreset { kind, name } => self.load_preset(&kind, &name, h, o)?,
            Ask::RestoreStep { own, layers, scene_ii, fx } => {
                self.restore_step(own, &layers, scene_ii, &fx, h, o)?;
                (json!({ "restored": true }), None)
            }
            a @ (Ask::ArpPatterns
            | Ask::SetArp { .. }
            | Ask::SetScaleLock { .. }
            | Ask::SetMorph { .. }
            | Ask::RemoveMorph { .. }
            | Ask::RestoreMorphs { .. }
            | Ask::SetStep(_)
            | Ask::SetSong(_)
            | Ask::SetPerformKnob { .. }
            | Ask::RestorePerformKnob { .. }
            | Ask::AddMidiOut
            | Ask::SetMidiOut { .. }
            | Ask::Midi
            | Ask::SetMidi(_)
            | Ask::SetPatch { .. }
            | Ask::RemovePatch { .. }
            | Ask::RemovePatchRow { .. }
            | Ask::DeviceSounds { .. }
            | Ask::PickDeviceSound { .. }
            | Ask::SetSettings(_)) => self.remote_perform(a, h, o)?,
            a @ (Ask::AddSong { .. } | Ask::PartFiles | Ask::SetParts(_) | Ask::RestoreParts { .. } | Ask::SampleList | Ask::SetPads(_) | Ask::RestorePads { .. }) => self.remote_songs(a, h, o)?,
            Ask::Undo | Ask::Play { .. } => return Err("answered by Remote".into()),
        })
    }

    pub(super) fn layer_count(&self) -> usize {
        self.cur_layers().map_or(0, |(l, _)| l.len())
    }

    fn check_layer(&self, layer: usize) -> Result<(), String> {
        let n = self.layer_count();
        if layer < n {
            Ok(())
        } else {
            Err(format!("The step has {n} sound(s): 0..{n}"))
        }
    }

    fn plugin_named(&self, want: &str) -> Result<String, String> {
        let short: Vec<String> = self.plugins.iter().map(|p| sounds::short_name(p)).collect();
        let i = pick(self.plugins.iter().map(|p| p.as_str()).enumerate(), want, "plugin").or_else(|_| pick(short.iter().map(|p| p.as_str()).enumerate(), want, "plugin"))?;
        Ok(self.plugins[i].clone())
    }

    /// The slot a target runs on, to read it.
    fn slot_of(&self, t: Target) -> Result<usize, String> {
        if let Target::Sound { layer } | Target::Insert { layer } = t {
            if self.cur_layers().and_then(|(l, _)| l.get(layer)).is_some_and(|l| l.is_midi_out()) {
                return Err(format!("Sound {layer} is a MIDI out layer: it runs no plugin, so it has no plugin parameters, presets or FX of its own (set_midi_out shapes it)"));
            }
        }
        match t {
            Target::Sound { layer } => {
                self.check_layer(layer)?;
                Ok(self.cur_layers().unwrap().1[layer])
            }
            Target::Insert { layer } => {
                self.check_layer(layer)?;
                let s = self.cur_layers().unwrap().1[layer];
                self.inserts.get(&s).map(|&(r, _)| r).ok_or_else(|| format!("Sound {layer} has no FX of its own (insert it first)"))
            }
            Target::Rack { rack } => self.rack_slot.get(rack).copied().ok_or_else(|| format!("There are {} rack(s)", self.rack_slot.len())),
        }
    }

    /// The slot a target runs on, to edit it: selected on the Sound page as a touch would.
    fn aim(&mut self, t: Target, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<usize, String> {
        self.slot_of(t)?;
        match t {
            Target::Sound { layer } => {
                if self.selected != layer || self.editing_rack.is_some() || self.editing_insert {
                    self.select(layer, h, o);
                }
            }
            Target::Insert { layer } => {
                if self.selected != layer || !self.editing_insert {
                    self.select(layer, h, o);
                    self.editing_insert = true;
                    self.editing_fx = None;
                    self.fx_bus = None;
                    self.sections_for = None;
                    self.refresh(h);
                }
            }
            Target::Rack { rack } => {
                if self.editing_rack != Some(rack) {
                    self.editing_insert = false;
                    self.editing_fx = None;
                    self.fx_bus = Some(rack);
                    self.editing_rack = Some(rack);
                    self.sections_for = None;
                    self.presets.clear();
                    self.refresh(h);
                }
            }
        }
        let s = self.edit_slot(h, o).ok_or("That sound is not running")?;
        if h.status(s) != SlotStatus::Ok {
            return Err("That sound is still loading".into());
        }
        Ok(s)
    }

    fn state_of(&self, s: usize, h: &mut dyn Hosts) -> Result<PluginState, String> {
        match h.call(s, Req::GetState) {
            Some(Resp::State { state }) => Ok(state),
            _ => Err("The plugin does not answer".into()),
        }
    }

    fn remote_status(&self, h: &mut dyn Hosts) -> Value {
        let song = self.song();
        let step_name = song.and_then(|s| Self::sequence(s).get(self.pos.step).cloned()).and_then(|id| song.and_then(|s| s.step(&id)).and_then(|st| st.name.clone()));
        let sounds: Vec<Value> = match self.cur_layers() {
            Some((layers, slots)) => layers
                .iter()
                .zip(slots)
                .enumerate()
                .map(|(i, (l, &s))| {
                    let preset = match h.call(s, Req::Info) {
                        Some(Resp::Info { program_name, .. }) => program_name,
                        _ => String::new(),
                    };
                    json!({ "layer": i, "name": l.name, "plugin": l.plugin, "preset": preset, "level_db": l.level_db, "mute": l.mute, "keys": format!("{}-{}", note_name(l.lo), note_name(l.hi)) })
                })
                .collect(),
            None => Vec::new(),
        };
        json!({
            "scratch": self.scratch.is_some(),
            "song": { "index": self.pos.song, "title": song.map(|s| s.title.clone()), "key": song.and_then(|s| s.key.clone()), "tempo": song.and_then(|s| s.tempo) },
            "step": { "index": self.pos.step, "name": step_name, "plays_sounds_of": self.shared_name() },
            "sounds": sounds,
            "selected": self.selected,
            "screen": self.screen,
            "message": self.message,
            "autosave": self.save_mode == SaveMode::Auto,
            "save_mode": self.save_mode.as_str(),
            "simple": self.simple,
            "sequencer": self.sequencer,
            "vocoder_voice": self.voice_in.as_str(),
            "usb_audio_in": self.usb_audio,
            "unsaved_songs": self.unsaved_titles(),
            "load_pct": self.load_pct,
            "dropouts": self.dropouts,
            "mem_free_mb": self.mem_free,
            "racks": self.rack_names,
            "fx": self.fx_json(),
            "settings": self.settings_json(),
        })
    }

    /// The step whose sounds the current step plays, by name, when not its own.
    fn shared_name(&self) -> Option<String> {
        let (song, src, own) = (self.song()?, self.source()?, self.step_id()?);
        (src != own).then(|| song.step(&src).and_then(|s| s.name.clone()).unwrap_or(src))
    }

    /// The current step's reverb and delay.
    fn fx_json(&self) -> Value {
        let sf = self.step_fx();
        let f = &sf.units;
        json!({ "reverb_on": sf.reverb, "reverb_db": r2(f.reverb_db), "reverb_decay": r2(f.reverb_decay), "delay_on": sf.delay, "delay_db": r2(f.delay_db), "delay_note": f.delay_note.label(), "delay_feedback": r2(f.delay_feedback) })
    }

    /// A song's sounds: as held when it is loaded, else from its file.
    fn song_sounds(&self, song: &Song) -> Option<SongSounds> {
        match self.loaded.get(&song.song_id) {
            Some(l) => Some(l.sounds.clone()),
            None => sounds::load(&self.paths.sounds, &song.song_id, &song.title).ok(),
        }
    }

    fn remote_set(&self) -> Value {
        let songs: Vec<Value> = self
            .set
            .songs()
            .enumerate()
            .map(|(i, song)| {
                let ss = self.song_sounds(song);
                let seq = Self::sequence(song);
                let steps: Vec<Value> = seq
                    .iter()
                    .enumerate()
                    .map(|(k, id)| {
                        let own = ss.as_ref().and_then(|s| s.steps.get(id)).map_or(0, |st| st.layers.len());
                        let src = ss.as_ref().and_then(|s| s.source_step(&seq, k)).map(|s| s.to_string());
                        let from = src.filter(|s| s != id).map(|s| song.step(&s).and_then(|x| x.name.clone()).unwrap_or(s));
                        json!({ "index": k, "name": song.step(id).and_then(|s| s.name.clone()).unwrap_or_else(|| id.clone()), "own_sounds": own, "plays_sounds_of": from })
                    })
                    .collect();
                // Added on the MPC (Jam, NEW, play next), the sequencer's parts and the song's
                // sample pads: read-only, so Claude knows what the player built on the unit.
                let parts: Vec<&str> = ss.as_ref().map(|s| s.parts.list.iter().map(|p| p.name.as_str()).collect()).unwrap_or_default();
                json!({
                    "index": i, "title": song.title, "key": song.key, "tempo": song.tempo, "transpose": ss.as_ref().map_or(0, |s| s.transpose), "steps": steps,
                    "added_on_mpc": song.is_extra(), "jam": song.is_jam(), "parts": parts, "pads": ss.as_ref().map_or(0, |s| s.pads.len()),
                })
            })
            .collect();
        json!({ "name": self.set.name, "current": { "song": self.pos.song, "step": self.pos.step }, "songs": songs })
    }

    fn remote_step(&self, song_i: usize, step_i: usize, h: &mut dyn Hosts) -> Result<Value, String> {
        let song = self.set.song(song_i).ok_or_else(|| format!("No song {song_i}"))?;
        let seq = Self::sequence(song);
        let id = seq.get(step_i).ok_or_else(|| format!("Song {song_i} has steps 0..{}", seq.len()))?;
        let ss = self.song_sounds(song).unwrap_or_else(|| SongSounds::new(&song.song_id, &song.title));
        let src = ss.source_step(&seq, step_i).map(|s| s.to_string());
        let current = song_i == self.pos.song && step_i == self.pos.step;
        let slots: Option<Vec<usize>> = if current { self.cur_layers().map(|(_, s)| s.clone()) } else { None };
        let step = src.as_ref().and_then(|s| ss.steps.get(s));
        let step_scene_ii = step.is_some_and(|s| s.scene_ii);
        let layers: Vec<Value> = step
            .map(|st| {
                st.layers
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let slot = slots.as_ref().and_then(|s| s.get(i)).copied();
                        let preset = slot.and_then(|s| match h.call(s, Req::Info) {
                            Some(Resp::Info { program_name, .. }) => Some(program_name),
                            _ => None,
                        });
                        let insert = slot.and_then(|s| self.inserts.get(&s)).and_then(|(r, _)| self.insert_names.get(r)).cloned();
                        let suppressed: Vec<&str> = [
                            l.has_morph_source(sounds::MorphSource::Wheel).then_some("modwheel"),
                            l.has_morph_source(sounds::MorphSource::Aftertouch).then_some("aftertouch"),
                        ]
                        .into_iter()
                        .flatten()
                        .collect();
                        json!({
                            "layer": i,
                            "name": l.name,
                            "plugin": l.plugin,
                            "preset": preset,
                            "program": l.state.program,
                            "keys": { "lo": l.lo, "hi": l.hi, "names": format!("{}-{}", note_name(l.lo), note_name(l.hi)) },
                            "transpose": l.transpose,
                            "level_db": l.level_db,
                            "mute": l.mute,
                            "mute_on_scene_ii": l.mute_ii,
                            "velocity": [l.vel_lo, l.vel_hi],
                            "curve": l.curve.label().to_lowercase(),
                            "channel": l.channel,
                            "played_by": l.played_by(),
                            "midi_out": l.out,
                            "reverb_send": r2(l.sends[0]),
                            "delay_send": r2(l.sends[1]),
                            "rack_sends": l.rack_sends,
                            "own_fx": l.insert.is_some().then(|| insert.unwrap_or_default()),
                            "expression_heel_db": l.expression,
                            "sustain": l.sustain,
                            "bend": l.bend,
                            "modwheel": l.modwheel,
                            "aftertouch": l.aftertouch,
                            "suppressed": suppressed,
                            "fade": l.fade,
                            "device": l.device,
                            "status": slot.map(|s| format!("{:?}", h.status(s)).to_lowercase()),
                            "scene": step_scene_ii.then(|| perform::scene_label(l)),
                            "input": l.input,
                            "aux": l.aux,
                            "aux_keys": l.aux_keys,
                            "audio_in": l.audio_in.map(|v| v.as_str()),
                            "arp": l.arp,
                            "scale_lock": l.scale, "lock_plays": self.lock_label(l),
                            "morphs": if current { Value::from(self.morphs_json(Target::Sound { layer: i }, &l.morphs, h)) } else { serde_json::to_value(&l.morphs).unwrap_or_default() },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let name = |id: &str| song.step(id).and_then(|s| s.name.clone()).unwrap_or_else(|| id.to_string());
        Ok(json!({
            "song": { "index": song_i, "title": song.title, "key": song.key, "tempo": song.tempo, "transpose": ss.transpose, "timing": if ss.timing == sounds::Timing::Grid { "grid" } else { "free" }, "swing": ss.swing, "gapless": ss.gapless },
            "step": { "index": step_i, "name": name(id), "current": current, "tempo": ss.tempo_at(&seq, step_i).as_str() },
            "plays_sounds_of": src.as_ref().filter(|s| *s != id).map(|s| name(s)),
            "scene_ii": step.is_some_and(|s| s.scene_ii),
            "fx": step.map(|s| json!({ "reverb_on": s.fx.reverb, "reverb_db": r2(s.fx.units.reverb_db), "reverb_decay": r2(s.fx.units.reverb_decay), "delay_on": s.fx.delay, "delay_db": r2(s.fx.units.delay_db), "delay_note": s.fx.units.delay_note.label(), "delay_feedback": r2(s.fx.units.delay_feedback), "racks_in_use": s.fx.racks.iter().filter(|r| !r.params.is_empty() || r.chunk.is_some()).count() })),
            "perform_knobs": step.map(|s| s.perform.iter().map(|p| p.as_ref().map(|p| json!({ "name": p.name, "layer": p.layer, "param": p.param, "keep": p.keep, "more": p.more.len(), "morph_source": p.source.map(|m| m.label()) }))).collect::<Vec<_>>()),
            "rack_morphs": step.map(|s| if current { Value::from(self.morphs_json(Target::Rack { rack: 0 }, &s.fx.morphs, h)) } else { serde_json::to_value(&s.fx.morphs).unwrap_or_default() }),
            "sounds": layers,
            "editable": current,
        }))
    }

    fn remote_params(&self, target: Target, filter: Option<&str>, h: &mut dyn Hosts) -> Result<Value, String> {
        let s = self.slot_of(target)?;
        let Some(Resp::Info { name, num_params, program_name, .. }) = h.call(s, Req::Info) else { return Err("The plugin does not answer".into()) };
        let Some(Resp::Params { params }) = h.call(s, Req::Params { first: 0, count: num_params.max(0) }) else { return Err("The plugin does not answer".into()) };
        let f = filter.map(|f| f.to_lowercase());
        let hits: Vec<Value> = params
            .iter()
            .filter(|p| f.as_ref().is_none_or(|f| p.name.to_lowercase().contains(f.as_str())))
            .map(|p| json!([p.index, p.name, r2(p.value), show(&p.display, &p.label)]))
            .collect();
        let total = hits.len();
        let mut hits = hits;
        hits.truncate(MAX_PARAMS);
        Ok(json!({
            "plugin": name,
            "preset": program_name,
            "count": num_params,
            "matching": total,
            "columns": ["index", "name", "value 0..1", "display"],
            "params": hits,
            "note": (total > MAX_PARAMS).then_some("More than shown: ask again with a filter"),
        }))
    }

    fn remote_set_params(&mut self, target: Target, params: &[ParamValue], h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        if params.is_empty() {
            return Err("No parameters given".into());
        }
        let probe = self.slot_of(target)?;
        let Some(Resp::Info { num_params, .. }) = h.call(probe, Req::Info) else { return Err("The plugin does not answer".into()) };
        let Some(Resp::Params { params: all }) = h.call(probe, Req::Params { first: 0, count: num_params.max(0) }) else { return Err("The plugin does not answer".into()) };
        // Every name resolved before anything changes.
        let mut todo = Vec::new();
        for p in params {
            let index = match &p.param {
                ParamRef::Index(i) if *i >= 0 && *i < num_params => *i,
                ParamRef::Index(i) => return Err(format!("No parameter {i} (0..{num_params})")),
                ParamRef::Name(n) => all[pick(all.iter().map(|p| p.name.as_str()).enumerate(), n, "parameter")?].index,
            };
            if !p.value.is_finite() {
                return Err("Values are 0..1".into());
            }
            todo.push((index, p.value.clamp(0.0, 1.0)));
        }
        let s = self.aim(target, h, o)?;
        let before = self.state_of(s, h)?;
        let mut done = Vec::new();
        for (index, value) in todo {
            if let Some(Resp::Param { param }) = h.call(s, Req::SetParam { index, value }) {
                done.push(json!([param.index, param.name, r2(param.value), show(&param.display, &param.label)]));
            } else {
                done.push(json!([index, "", value, ""]));
            }
        }
        if self.panel.is_some() {
            self.read_panel(s, h);
        }
        self.after_edit(s, h);
        self.refresh(h);
        self.message = format!("Claude set {} parameter(s)", done.len());
        Ok((json!({ "set": done }), Some(Ask::RestoreState { target, state: before })))
    }

    fn remote_set_sound(&mut self, layer: usize, e: SoundEdit, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        self.check_layer(layer)?;
        if e.is_empty() {
            return Err("Nothing to change".into());
        }
        let mut probe = self.cur_layers().unwrap().0[layer].clone();
        edit_fields(&mut probe, &e)?;
        let scene = e.scene.as_deref().map(str::to_lowercase);
        if scene.as_deref().is_some_and(|s| s != "both") {
            if !self.scenes {
                return Err("Scenes are off: turn them on first (set_settings scenes)".into());
            }
            if !self.ensure_scene_ii() {
                return Err(self.message.clone());
            }
        }
        let old = self.cur_layers().unwrap().0[layer].clone();
        let mut inv = SoundEdit::default();
        macro_rules! back {
            ($f:ident, $v:expr) => {
                if e.$f.is_some() {
                    inv.$f = Some($v);
                }
            };
        }
        back!(name, old.name.clone());
        back!(level_db, old.level_db);
        back!(lo, old.lo);
        back!(hi, old.hi);
        back!(transpose, old.transpose);
        back!(mute, old.mute);
        back!(vel_lo, old.vel_lo);
        back!(vel_hi, old.vel_hi);
        back!(curve, old.curve.label().to_lowercase());
        back!(channel, old.channel);
        back!(input, old.input.clone());
        back!(aux, old.aux);
        back!(aux_keys, old.aux_keys);
        back!(reverb_send, old.sends[0]);
        back!(delay_send, old.sends[1]);
        back!(fade, old.fade);
        back!(sustain, old.sustain);
        back!(bend, old.bend);
        back!(modwheel, old.modwheel);
        back!(aftertouch, old.aftertouch);
        back!(scene, perform::scene_label(&old).to_string());
        if e.expression_heel_db.is_some() || e.no_expression.is_some() {
            match old.expression {
                Some(v) => inv.expression_heel_db = Some(v),
                None => inv.no_expression = Some(true),
            }
        }
        let fx_off = e.step_fx_off;
        self.edit_layer_at(layer, o, move |l| {
            let _ = edit_fields(l, &e);
        });
        if let Some((reverb, delay)) = fx_off {
            // An undo: off again, the units the send switched on, and only those (one switched
            // on since on the screen stays on).
            self.edit_step_fx(|f| {
                f.reverb &= !reverb;
                f.delay &= !delay;
            });
            self.render_fx(o);
        }
        self.message = format!("Claude changed {}", old.name);
        if scene.is_some() {
            self.apply(h, o);
            self.button_lights(o);
        }
        // As on the screen: a send turned up to a unit the step has off switches it on.
        let now = self.cur_layers().unwrap().0[layer].sends;
        let fx = self.step_fx();
        let on = [now[0] > old.sends[0] && !fx.reverb, now[1] > old.sends[1] && !fx.delay];
        let mut switched = Vec::new();
        if on.iter().any(|&x| x) {
            // Said in the answer, and the undo puts them back as they were.
            inv.step_fx_off = Some((on[0], on[1]));
            self.edit_step_fx(|f| {
                f.reverb |= on[0];
                f.delay |= on[1];
            });
            self.render_fx(o);
            switched = [("reverb", on[0]), ("delay", on[1])].iter().filter(|(_, x)| *x).map(|(n, _)| *n).collect();
        }
        let now = &self.cur_layers().unwrap().0[layer];
        let mut v = json!({ "layer": layer, "name": now.name, "level_db": now.level_db, "keys": format!("{}-{}", note_name(now.lo), note_name(now.hi)), "transpose": now.transpose, "mute": now.mute, "velocity": [now.vel_lo, now.vel_hi], "curve": now.curve.label().to_lowercase(), "channel": now.channel, "reverb_send": r2(now.sends[0]), "delay_send": r2(now.sends[1]), "fade": now.fade, "sustain": now.sustain, "bend": now.bend, "modwheel": now.modwheel, "aftertouch": now.aftertouch, "scene": perform::scene_label(now), "expression_heel_db": now.expression });
        if !switched.is_empty() {
            v["step_fx_switched_on"] = json!(switched);
        }
        Ok((v, Some(Ask::SetSound { layer, edit: inv })))
    }

    /// `Ask::Meters`: dBFS, null for silence (below -120 dB).
    fn remote_meters(&mut self, reset: bool) -> Value {
        let db = |v: f32| if v > 1e-6 { json!((20.0 * v.log10() * 10.0).round() / 10.0) } else { Value::Null };
        let ii = self.on_ii();
        let held = self.held.slots.clone();
        let mut sounds = Vec::new();
        if let Some((ls, slots)) = self.cur_layers() {
            for (i, (l, &s)) in ls.iter().zip(slots).enumerate() {
                sounds.push(json!({ "layer": i, "name": l.name, "peak_db": db(self.layer_peak(l, s, ii, &held)) }));
            }
        }
        let v = json!({
            "sounds": sounds,
            "out_peak_db": db(self.held.out),
            "limiter_db": if self.held.limit_db > 0.0 { json!(-((self.held.limit_db * 10.0).round() / 10.0)) } else { json!(0.0) },
            "reset": reset,
        });
        if reset {
            self.held = super::HeldMeters::default();
        }
        v
    }

    fn remote_set_fx(&mut self, e: FxEdit, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        finite(&[("reverb_db", e.reverb_db), ("reverb_decay", e.reverb_decay), ("delay_db", e.delay_db), ("delay_feedback", e.delay_feedback)])?;
        let note = match e.delay_note.as_deref() {
            None => None,
            Some(n) => Some(sounds::DelayNote::ALL.into_iter().find(|d| d.label() == n.trim()).ok_or_else(|| format!("Delay note is 1/4, 1/8., 1/8 or 1/2, not '{n}'"))?),
        };
        if self.song().is_none() {
            return Err("No song".into());
        }
        let old = self.step_fx();
        let inv = FxEdit {
            reverb_on: e.reverb_on.map(|_| old.reverb),
            delay_on: e.delay_on.map(|_| old.delay),
            reverb_db: e.reverb_db.map(|_| old.units.reverb_db),
            reverb_decay: e.reverb_decay.map(|_| old.units.reverb_decay),
            delay_db: e.delay_db.map(|_| old.units.delay_db),
            delay_note: e.delay_note.as_ref().map(|_| old.units.delay_note.label().to_string()),
            delay_feedback: e.delay_feedback.map(|_| old.units.delay_feedback),
        };
        self.edit_step_fx(|sf| {
            if let Some(v) = e.reverb_on {
                sf.reverb = v;
            }
            if let Some(v) = e.delay_on {
                sf.delay = v;
            }
            let f = &mut sf.units;
            if let Some(v) = e.reverb_db {
                f.reverb_db = v.clamp(-40.0, 6.0);
            }
            if let Some(v) = e.reverb_decay {
                f.reverb_decay = v.clamp(0.0, 1.0);
            }
            if let Some(v) = e.delay_db {
                f.delay_db = v.clamp(-40.0, 6.0);
            }
            if let Some(v) = note {
                f.delay_note = v;
            }
            if let Some(v) = e.delay_feedback {
                f.delay_feedback = v.clamp(0.0, 0.9);
            }
        });
        self.render_fx(o);
        Ok((self.fx_json(), Some(Ask::SetFx(inv))))
    }

    /// `save_preset` for a client: its name, notes and tags checked first (`preset_text`).
    #[allow(clippy::too_many_arguments)]
    fn save_preset_checked(&mut self, kind: &str, name: String, layer: Option<usize>, pick: Option<&[usize]>, notes: String, tags: Vec<String>, replace: bool, h: &mut dyn Hosts) -> Result<Value, String> {
        preset_text(Some(&name), Some(&notes), Some(&tags))?;
        self.save_preset(kind, name, layer, pick, notes, tags, replace, h)
    }

    /// The current step's sound `layer` (a sound preset) or all its sounds (a step preset) saved
    /// in the library, with the plugins' sounds as they are now.
    /// The sound (or step) then comes from that preset (`sounds::PresetRef`), unchanged.
    /// `pick`: a step preset of only these sounds; the step then keeps no link to it, since it
    /// is not that preset. Ours (2026-12-12).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_preset(&mut self, kind: &str, name: String, layer: Option<usize>, pick: Option<&[usize]>, notes: String, tags: Vec<String>, replace: bool, h: &mut dyn Hosts) -> Result<Value, String> {
        let kind = kind_of(kind)?;
        let mut p = self.build_preset(kind, name, layer, notes, tags, h)?;
        if let Some(pick) = pick {
            if kind != Kind::Step {
                return Err("layers picks sounds for a step preset; a sound preset takes layer".into());
            }
            let n = p.layers.len();
            let mut want = pick.to_vec();
            want.sort_unstable();
            want.dedup();
            if want.is_empty() || want.len() != pick.len() || want.iter().any(|&i| i >= n) {
                return Err(format!("layers must name different sounds of this step, 0..{}", n.saturating_sub(1)));
            }
            let all = std::mem::take(&mut p.layers);
            p.layers = all.into_iter().enumerate().filter(|(i, _)| want.contains(i)).map(|(_, l)| l).collect();
        }
        let f = library::save(&self.library_dir(), &p, replace)?;
        if pick.is_none() {
            self.link_preset(kind, layer, &p.name);
        }
        self.message = format!("Saved preset {}", p.name);
        self.read_library();
        Ok(json!({ "saved": p.name, "kind": kind, "file": f, "sounds": p.layers.len() }))
    }

    /// The preset the current step's sound `layer` (kind "sound") or the step itself ("step")
    /// came from, written over with how it is now (`library::update`: its name, notes and tags
    /// kept, its first version in `originals/`). Ours (2026-12-09).
    pub(super) fn update_preset(&mut self, kind: &str, layer: Option<usize>, h: &mut dyn Hosts) -> Result<Value, String> {
        let kind = kind_of(kind)?;
        let (st, _) = self.cur_step().ok_or("No sounds here")?;
        let link = match kind {
            Kind::Sound => {
                let i = layer.ok_or("Say which sound (layer) to update")?;
                st.layers.get(i).ok_or_else(|| format!("No sound {}", i + 1))?.preset.clone().ok_or("This sound did not start from a preset: save it as a new one")?
            }
            Kind::Step => st.preset.clone().ok_or("This step did not start from a preset: save it as a new one")?,
        };
        let p = self.build_preset(kind, link.name.clone(), layer, String::new(), Vec::new(), h)?;
        let (f, p) = library::update(&self.library_dir(), p).map_err(|e| if library::load(&self.library_dir(), kind, &link.name).is_err() { format!("{} is no longer in the library: save it as a new one", link.name) } else { e })?;
        self.link_preset(kind, layer, &p.name);
        self.message = format!("Updated preset {}", p.name);
        self.read_library();
        Ok(json!({ "updated": p.name, "kind": kind, "file": f, "first_version_in": "library/originals" }))
    }

    /// The current step's sound `layer` (or the step) comes from preset `name` now, unchanged;
    /// the song keeps that (its own copy of the sound, and the name).
    pub(super) fn link_preset(&mut self, kind: Kind, layer: Option<usize>, name: &str) {
        self.mark = super::Mark::Nothing;
        self.edited();
        let Some(st) = self.cur_step_mut() else { return };
        match kind {
            Kind::Sound => {
                if let Some(l) = layer.and_then(|i| st.layers.get_mut(i)) {
                    l.preset = Some(sounds::PresetRef::new(name));
                }
            }
            Kind::Step => st.preset = Some(sounds::PresetRef::new(name)),
        }
    }

    /// A preset of the current step's sound `layer`, or of all its sounds, as they are now.
    fn build_preset(&mut self, kind: Kind, name: String, layer: Option<usize>, notes: String, tags: Vec<String>, h: &mut dyn Hosts) -> Result<Preset, String> {
        let (layers, scene_ii, fx) = self.fresh_step(h)?;
        let layers = match kind {
            Kind::Sound => {
                let i = layer.ok_or("Say which sound (layer) to save")?;
                self.check_layer(i)?;
                let mut l = layers[i].clone();
                // A sound preset is the sound, heard: not whether it was muted here, nor on
                // which scene (a layer heard only in scene II would load always muted).
                l.mute_ii = false;
                l.mute = false;
                vec![l]
            }
            Kind::Step if layers.is_empty() => return Err("This step has no sounds to save".into()),
            Kind::Step => layers,
        };
        let from = self.place_name();
        let p = Preset {
            format: library::FORMAT,
            kind,
            name,
            notes,
            tags,
            from,
            layers: layers
                .into_iter()
                .map(|mut l| {
                    l.device = None;
                    if kind == Kind::Sound {
                        l.preset = None; // the preset is that sound itself
                    } else if let Some(r) = l.preset.as_mut() {
                        r.changed = false; // a step preset's sounds are as it has them
                    }
                    l
                })
                .collect(),
            scene_ii: scene_ii && kind == Kind::Step,
            fx: if kind == Kind::Step { fx } else { Default::default() },
        };
        Ok(p)
    }

    /// A sound preset added to the current step, or a step preset in place of its sounds; with
    /// how to take it back.
    pub(super) fn load_preset(&mut self, kind: &str, name: &str, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        let kind = kind_of(kind)?;
        let p = library::load(&self.library_dir(), kind, name)?;
        // A MIDI out layer has no plugin to be installed.
        if let Some(missing) = p.layers.iter().find(|l| !l.is_midi_out() && !self.plugins.contains(&l.plugin)) {
            return Err(format!("{} is not installed", missing.plugin));
        }
        Ok(match kind {
            Kind::Sound => {
                let l = p.layers.first().ok_or("The preset is empty")?;
                let i = self.add_from(l, h, o)?;
                self.link_preset(Kind::Sound, Some(i), &p.name);
                self.message = format!("Preset {} added", p.name);
                self.apply(h, o);
                (json!({ "loaded": p.name, "layer": i, "step": self.remote_step(self.pos.song, self.pos.step, h)? }), Some(Ask::RemoveSound { layer: i }))
            }
            Kind::Step => {
                let before = self.step_snapshot(h);
                self.restore_step(true, &p.layers, p.scene_ii, &p.fx, h, o)?;
                self.link_preset(Kind::Step, None, &p.name);
                self.message = format!("Preset {} on this step", p.name);
                (json!({ "loaded": p.name, "step": self.remote_step(self.pos.song, self.pos.step, h)? }), Some(before))
            }
        })
    }

    /// The library as the screen lists it, read again from its folder.
    pub(super) fn read_library(&mut self) {
        let dir = self.library_dir();
        self.library = [Kind::Step, Kind::Sound]
            .into_iter()
            .flat_map(|k| library::list(&dir, k))
            .map(|p| rig::proto::PresetView {
                kind: if p.kind == Kind::Step { "step".into() } else { "sound".into() },
                name: p.name,
                from: p.from,
                sounds: p.layers.iter().map(|l| sounds::short_name(&l.plugin)).collect(),
                tags: p.tags,
            })
            .collect();
        self.library_send = true;
        self.changed = true;
    }

    /// How the screen shows the preset `r` of `kind` a sound or the step came from.
    pub(super) fn preset_link(&self, kind: Kind, r: &sounds::PresetRef) -> rig::proto::PresetLink {
        rig::proto::PresetLink {
            name: r.name.clone(),
            changed: r.changed,
            gone: !library::path(&self.library_dir(), kind, &r.name).exists(),
        }
    }

    /// What a new preset of the selected sound or the step is called when not named: where it
    /// is ("Piano · Song", "Song · Verse").
    pub(super) fn preset_name_base(&self, kind: &str) -> String {
        match kind {
            "sound" => self.sel_layer().map(|l| format!("{} · {}", l.name, self.song().map(|s| s.title.clone()).unwrap_or_default())).unwrap_or_default(),
            _ => self.place_name(),
        }
    }

    /// The name the save sheet offers for a new preset: the one it came from with a number
    /// ("Grand Bright 2"), else where it is; free in the library.
    pub(super) fn new_preset_name(&self, kind: &str) -> String {
        let from = match kind {
            "sound" => self.cur_step().and_then(|(st, _)| st.layers.get(self.selected)).and_then(|l| l.preset.clone()),
            _ => self.cur_step().and_then(|(st, _)| st.preset.clone()),
        };
        match from {
            Some(r) => self.free_preset_name(kind, &format!("{} 2", r.name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end())),
            None => self.free_preset_name(kind, &self.preset_name_base(kind)),
        }
    }

    /// A free name for a preset saved from the screen: "<what> 2", "<what> 3"... when taken.
    pub(super) fn free_preset_name(&self, kind: &str, base: &str) -> String {
        let Some(k) = Kind::parse(kind) else { return base.to_string() };
        let dir = self.library_dir();
        let mut name = base.to_string();
        let mut n = 2;
        while library::path(&dir, k, &name).exists() {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    fn library_dir(&self) -> PathBuf {
        library::dir_for(&self.paths.sounds)
    }

    /// "Song title · Step name" of where the set is.
    pub(super) fn place_name(&self) -> String {
        let Some(song) = self.song() else { return String::new() };
        let step = self.step_id().and_then(|id| song.step(&id).and_then(|s| s.name.clone()));
        match step {
            Some(n) => format!("{} · {n}", song.title),
            None => song.title.clone(),
        }
    }

    /// The current step has sounds of its own (not another step's).
    fn step_is_own(&self) -> bool {
        self.step_id().is_some() && self.step_id() == self.source()
    }

    /// The current step's sounds with the plugins' and own chains' states as they are now, and
    /// whether it has a scene II.
    fn fresh_step(&self, h: &mut dyn Hosts) -> Result<(Vec<Layer>, bool, sounds::StepFx), String> {
        let (st, slots) = self.cur_step().ok_or("No sounds here")?;
        let mut out = Vec::new();
        for (l, &s) in st.layers.iter().zip(slots) {
            let mut l = l.clone();
            let known = self.shapes.get(&s).is_some_and(|(p, st)| *p == l.plugin && *st == l.state);
            if !known && h.status(s) == SlotStatus::Ok {
                // One not edited since it was given its sound is not asked (`capture`).
                if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                    l.state = state;
                }
            }
            if let (Some(_), Some(&(r, _))) = (&l.insert, self.inserts.get(&s)) {
                if let Some(Resp::State { state }) = h.call(r, Req::GetState) {
                    l.insert = Some(state);
                }
            }
            out.push(l);
        }
        Ok((out, st.scene_ii, st.fx.clone()))
    }

    /// How to put the current step's sounds back as they are now.
    pub(super) fn step_snapshot(&self, h: &mut dyn Hosts) -> Ask {
        let own = self.step_is_own();
        let (layers, scene_ii, fx) = if own { self.fresh_step(h).unwrap_or_default() } else { Default::default() };
        Ask::RestoreStep { own, layers, scene_ii, fx }
    }

    /// A new sound on the current step as `p` has it (its plugin, state, keys, level, own FX).
    pub(super) fn add_from(&mut self, p: &Layer, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<usize, String> {
        let before = self.layer_count();
        self.message.clear();
        self.add_layer_as(p.clone(), true, h, o);
        if self.layer_count() <= before {
            return Err(if self.message.is_empty() { format!("{} was not added", p.plugin) } else { self.message.clone() });
        }
        Ok(before)
    }

    /// The current step's sounds become `layers` (`own`), or it plays another step's again.
    /// When a sound does not fit (no slot, not enough memory), the step goes back to what it
    /// was, so a failed load never leaves it half replaced (and autosave never writes that).
    pub(super) fn restore_step(&mut self, own: bool, layers: &[Layer], scene_ii: bool, fx: &sounds::StepFx, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(), String> {
        // A MIDI out layer has no plugin (its name is empty), so it is never "not installed".
        if let Some(missing) = layers.iter().find(|l| !l.is_midi_out() && !self.plugins.contains(&l.plugin)) {
            return Err(format!("{} is not installed", missing.plugin));
        }
        // Any socket client can send this (it is the undo of step edits): its numbers are brought
        // into the screen's ranges before they are played or saved.
        let mut layers = layers.to_vec();
        layers.iter_mut().for_each(Layer::bring_in_range);
        let mut fx = fx.clone();
        fx.bring_in_range();
        let before = self.step_snapshot(h);
        let r = self.replace_step(own, &layers, scene_ii, &fx, h, o);
        if let (Err(e), Ask::RestoreStep { own, layers, scene_ii, fx }) = (&r, before) {
            let _ = self.replace_step(own, &layers, scene_ii, &fx, h, o);
            self.message = e.clone();
        }
        r
    }

    fn replace_step(&mut self, own: bool, layers: &[Layer], scene_ii: bool, fx: &sounds::StepFx, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(), String> {
        self.editing_rack = None;
        self.editing_insert = false;
        self.editing_fx = None;
        self.fx_bus = None;
        if own && !self.step_is_own() && self.source().is_some() {
            self.own_sounds(h, o);
        }
        if self.step_is_own() {
            while self.layer_count() > 0 {
                self.selected = 0;
                self.remove_layer(h, o);
            }
        }
        if own {
            for l in layers {
                self.add_from(l, h, o)?;
            }
            if let Some(st) = self.cur_step_mut() {
                st.scene_ii = scene_ii && layers.iter().any(|l| l.mute_ii != l.mute);
                st.fx = fx.clone();
            }
        } else if let (true, Some(g), Some(here)) = (self.step_is_own(), self.song().map(|s| s.song_id.clone()), self.step_id()) {
            // Back to playing another step's sounds (or none): its own entry goes, empty or not.
            let l = self.loaded.get_mut(&g).expect("current song is loaded");
            l.sounds.steps.remove(&here);
            for s in l.slots.remove(&here).unwrap_or_default() {
                if self.drop_slot(s, h) {
                    o.render(ToRender::Silence { slot: s as u8 });
                }
            }
        }
        self.scene_ii = false;
        self.selected = 0;
        self.edited();
        self.apply(h, o);
        self.render_fx(o);
        Ok(())
    }

    fn remote_library(&self, kind: Option<&str>, filter: Option<&str>) -> Result<Value, String> {
        let kinds = match kind {
            None => vec![Kind::Sound, Kind::Step],
            Some(k) => vec![kind_of(k)?],
        };
        let f = filter.map(str::to_lowercase);
        let dir = self.library_dir();
        let list: Vec<Value> = kinds
            .into_iter()
            .flat_map(|k| library::list(&dir, k))
            .filter(|p| f.as_ref().is_none_or(|f| p.name.to_lowercase().contains(f) || p.notes.to_lowercase().contains(f) || p.tags.iter().any(|t| t.to_lowercase().contains(f))))
            .map(|p| preset_json(&p, false))
            .collect();
        Ok(json!({ "presets": list, "dir": dir }))
    }
}

fn kind_of(k: &str) -> Result<Kind, String> {
    Kind::parse(k).ok_or_else(|| format!("A preset is a 'sound' or a 'step', not '{k}'"))
}

/// A preset for reading: its sounds' settings, with plugin states summed up (`full`) or left out.
fn preset_json(p: &Preset, full: bool) -> Value {
    let layers: Vec<Value> = p
        .layers
        .iter()
        .map(|l| {
            let mut v = json!({
                "name": l.name,
                "plugin": l.plugin,
                "keys": format!("{}-{}", note_name(l.lo), note_name(l.hi)),
            });
            if full {
                v["lo"] = l.lo.into();
                v["hi"] = l.hi.into();
                v["transpose"] = l.transpose.into();
                v["level_db"] = json!(l.level_db);
                v["mute"] = l.mute.into();
                v["mute_on_scene_ii"] = l.mute_ii.into();
                v["velocity"] = json!([l.vel_lo, l.vel_hi]);
                v["curve"] = l.curve.label().to_lowercase().into();
                v["channel"] = l.channel.into();
                v["reverb_send"] = json!(l.sends[0]);
                v["delay_send"] = json!(l.sends[1]);
                v["fade"] = l.fade.into();
                v["sustain"] = l.sustain.into();
                v["bend"] = l.bend.into();
                v["modwheel"] = l.modwheel.into();
                v["aftertouch"] = l.aftertouch.into();
                v["own_fx"] = l.insert.is_some().into();
                v["state"] = json!({ "program": l.state.program, "params": l.state.params.len(), "chunk_bytes": l.state.chunk.as_ref().map(|c| c.len()) });
            }
            v
        })
        .collect();
    json!({ "kind": p.kind, "name": p.name, "notes": p.notes, "tags": p.tags, "from": p.from, "scene_ii": p.scene_ii, "fx": (!p.fx.is_clean()).then(|| json!({ "reverb_on": p.fx.reverb, "delay_on": p.fx.delay, "racks": p.fx.racks.len() })), "sounds": layers })
}

/// `e`'s settings on `l`, checked first: nothing changes when one is wrong.
fn edit_fields(l: &mut Layer, e: &SoundEdit) -> Result<(), String> {
    finite(&[("level_db", e.level_db), ("reverb_send", e.reverb_send), ("delay_send", e.delay_send), ("expression_heel_db", e.expression_heel_db)])?;
    let curve = match e.curve.as_deref().map(str::to_lowercase).as_deref() {
        None => None,
        Some("soft") => Some(sounds::Curve::Soft),
        Some("normal") => Some(sounds::Curve::Normal),
        Some("hard") => Some(sounds::Curve::Hard),
        Some(c) => return Err(format!("Curve is soft, normal or hard, not '{c}'")),
    };
    let scene = match e.scene.as_deref().map(str::to_lowercase).as_deref() {
        None => None,
        Some("both") => Some((false, false)),
        Some("i") | Some("1") => Some((false, true)),
        Some("ii") | Some("2") => Some((true, false)),
        Some(c) => return Err(format!("Scene is both, i or ii, not '{c}'")),
    };
    let name = match e.name.as_deref().map(str::trim) {
        None => None,
        Some("") => return Err("A sound's name can't be empty".into()),
        Some(n) if n.chars().count() > MAX_SOUND_NAME => return Err(format!("A sound's name is at most {MAX_SOUND_NAME} characters, as on the screen; '{n}' has {}", n.chars().count())),
        Some(n) => Some(n.to_string()),
    };
    if let Some(v) = name {
        l.name = v;
    }
    if let Some(v) = e.level_db {
        l.level_db = v.clamp(-40.0, 12.0);
    }
    if let Some(v) = e.lo {
        l.lo = v.min(127);
    }
    if let Some(v) = e.hi {
        l.hi = v.min(127);
    }
    if l.lo > l.hi {
        std::mem::swap(&mut l.lo, &mut l.hi);
    }
    if let Some(v) = e.transpose {
        l.transpose = v.clamp(-48, 48);
    }
    if let Some(v) = e.mute {
        l.mute = v;
    }
    if let Some(v) = e.vel_lo {
        l.vel_lo = v.clamp(1, 127);
    }
    if let Some(v) = e.vel_hi {
        l.vel_hi = v.clamp(1, 127);
    }
    if l.vel_lo > l.vel_hi {
        std::mem::swap(&mut l.vel_lo, &mut l.vel_hi);
    }
    if let Some(v) = curve {
        l.curve = v;
    }
    if let Some(v) = e.channel {
        l.channel = v.min(16);
    }
    if let Some(v) = &e.input {
        l.input = v.clone();
    }
    if let Some(v) = e.aux {
        l.aux = v;
    }
    if let Some(v) = e.aux_keys {
        l.aux_keys = v;
    }
    if let Some(v) = e.reverb_send {
        l.sends[0] = v.clamp(0.0, 1.0);
    }
    if let Some(v) = e.delay_send {
        l.sends[1] = v.clamp(0.0, 1.0);
    }
    if let Some(v) = e.fade {
        l.fade = v.min(sounds::MAX_FADE);
    }
    if let Some(v) = e.sustain {
        l.sustain = v;
    }
    if let Some(v) = e.bend {
        l.bend = v;
    }
    if let Some(v) = e.modwheel {
        l.modwheel = v;
    }
    if let Some(v) = e.aftertouch {
        l.aftertouch = v;
    }
    if let Some(v) = scene {
        (l.mute, l.mute_ii) = v;
    }
    if e.no_expression == Some(true) {
        l.expression = None;
    }
    if let Some(v) = e.expression_heel_db {
        l.expression = Some(v.round().clamp(-60.0, -1.0));
    }
    Ok(())
}
