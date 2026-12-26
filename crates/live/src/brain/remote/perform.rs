// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control socket's questions beyond plugin sounds: arps, morphs, scenes and which step plays
//! whose sounds, the song's transpose and timing, the Perform Q-Links, MIDI out layers, MIDI
//! roles and the program-change table, a device's pianos and samples, and the global
//! settings. Ours (2026-12-10): Claude reaches what the screen reaches,
//! through the screen's own code, with absolute values.

use super::*;
use rig::arp::Arp;
use rig::control::{patched, MidiEdit, SettingsEdit, SongEdit, StepEdit};
use rig::midi::{MidiOut, Role};
use rig::sounds::{Morph, MorphOn, MorphSource, PerformKnob, PERFORM_KNOBS};

/// An arp's values kept in the ranges the screen keeps them in.
fn tidy_arp(a: &mut Arp) {
    a.gate = if a.gate.is_finite() { a.gate.clamp(0.05, 1.0) } else { 0.5 };
    a.octaves = a.octaves.clamp(1, 4);
    a.swing = if a.swing.is_finite() { a.swing.clamp(-25.0, 25.0) } else { 0.0 };
    a.fill = if a.fill.is_finite() { a.fill.clamp(0.0, 1.0) } else { 0.5 };
    a.lane.truncate(rig::arp::MAX_LANE);
    if a.lane.is_empty() {
        a.lane = Arp::default().lane;
    }
    for s in &mut a.lane {
        s.accent = s.accent.clamp(-1, 1);
        s.octave = s.octave.clamp(-2, 2);
        s.ratchet = s.ratchet.clamp(0, 4);
    }
}

/// The scenes a sound plays on, as `SoundEdit::scene` names them.
pub(super) fn scene_label(l: &Layer) -> &'static str {
    match (l.mute, l.mute_ii) {
        (false, false) => "both",
        (false, true) => "i",
        (true, false) => "ii",
        (true, true) => "none",
    }
}

fn morph_on(t: Target) -> MorphOn {
    match t {
        Target::Sound { .. } => MorphOn::Sound,
        Target::Insert { .. } => MorphOn::Chain,
        Target::Rack { rack } => MorphOn::Rack(rack as u8),
    }
}

impl Brain {
    /// The questions this file answers; None for any other.
    pub(super) fn remote_perform(&mut self, ask: Ask, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        Ok(match ask {
            Ask::ArpPatterns => (json!({ "patterns": rig::arp_lib::PATTERNS.iter().map(|p| json!({ "name": p.name, "style": p.style })).collect::<Vec<_>>() }), None),
            Ask::SetArp { layer, remove, pattern, settings, replace } => self.remote_set_arp(layer, remove, pattern, settings, replace, o)?,
            Ask::SetScaleLock { layer, remove, settings, replace } => self.remote_set_scale_lock(layer, remove, settings, replace, o)?,
            Ask::SetMorph { target, source, param, from, to } => self.remote_set_morph(target, &source, &param, from, Some(to), h, o)?,
            Ask::RemoveMorph { target, source, param } => self.remote_set_morph(target, &source, &param, None, None, h, o)?,
            Ask::RestoreMorphs { target, morphs } => {
                self.set_morphs(target, morphs, h, o)?;
                (json!({ "restored": true }), None)
            }
            Ask::SetStep(e) => (self.remote_set_step(e, h, o)?, None),
            Ask::SetSong(e) => self.remote_set_song(e, h, o)?,
            Ask::SetPerformKnob { knob, layer, param, name, keep } => self.remote_perform_knob(knob, layer, param, name, keep, h)?,
            Ask::RestorePerformKnob { knob, value } => {
                self.put_perform_knob(knob, value, h)?;
                (json!({ "restored": true }), None)
            }
            Ask::AddMidiOut => {
                let before = self.layer_count();
                self.add_midi_out(h, o);
                if self.layer_count() <= before {
                    return Err(if self.message.is_empty() { "No MIDI out layer was added".into() } else { self.message.clone() });
                }
                let layer = before;
                (json!({ "added": "MIDI out", "layer": layer, "step": self.remote_step(self.pos.song, self.pos.step, h)? }), Some(Ask::RemoveSound { layer }))
            }
            Ask::SetMidiOut { layer, settings, replace } => self.remote_set_midi_out(layer, &settings, replace, o)?,
            Ask::Midi => (self.remote_midi(), None),
            Ask::SetMidi(e) => self.remote_set_midi(e, o)?,
            Ask::SetPatch { song, step, program, msb, lsb, channel, device } => self.remote_set_patch(song, step, program, msb, lsb, channel, device)?,
            Ask::RemovePatch { row } => {
                if row >= self.midi.patches.len() {
                    return Err(format!("The table has rows 0..{}", self.midi.patches.len()));
                }
                let old = self.midi.patches[row].clone();
                self.patch_remove(row);
                (json!({ "removed": old.label(), "patches": self.remote_midi()["patches"].clone() }), None)
            }
            Ask::RemovePatchRow { patch } => {
                let row = self.midi.patches.iter().position(|p| *p == patch).ok_or("That program-change row is no longer in the table as it was (changed or removed on the screen)")?;
                self.patch_remove(row);
                (json!({ "removed": patch.label(), "patches": self.remote_midi()["patches"].clone() }), None)
            }
            Ask::DeviceSounds { layer, category } => (self.remote_device_sounds(layer, category.as_deref(), h, o)?, None),
            Ask::PickDeviceSound { layer, item: id } => {
                let t = Target::Sound { layer };
                let s = self.aim(t, h, o)?;
                let before = self.state_of(s, h)?;
                let (kind, dev_layer) = self.device_list(h)?;
                let a = Self::ask(h, s, json!({"q": "pick", "kind": kind, "layer": dev_layer, "id": id})).ok_or("The device does not answer")?;
                if !a.contains("\"ok\":true") {
                    return Err(serde_json::from_str::<Value>(&a).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_else(|| format!("Could not pick '{id}'")));
                }
                self.after_edit(s, h);
                self.refresh(h);
                let now = self.remote_device_sounds(layer, None, h, o)?;
                (json!({ "picked": id, "playing": now["playing"], "status": now["status"] }), Some(Ask::RestoreState { target: t, state: before }))
            }
            Ask::SetSettings(e) => self.remote_set_settings(e, o)?,
            other => return Err(format!("Not a question for this part: {other:?}")),
        })
    }

    fn remote_set_arp(&mut self, layer: usize, remove: bool, pattern: Option<String>, settings: Option<Value>, replace: bool, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        self.check_layer(layer)?;
        let old = self.cur_layers().unwrap().0[layer].arp.clone();
        let new = if remove {
            None
        } else {
            let mut a = if replace { Arp::default() } else { old.clone().unwrap_or_default() };
            if let Some(p) = pattern {
                let i = pick(rig::arp_lib::PATTERNS.iter().map(|p| p.name).enumerate(), &p, "arp pattern")?;
                rig::arp_lib::PATTERNS[i].apply(&mut a);
            }
            if let Some(s) = settings {
                a = patched(&a, &s)?;
            }
            tidy_arp(&mut a);
            Some(a)
        };
        let keep = new.clone();
        self.edit_layer_at(layer, o, move |l| l.arp = keep);
        self.button_lights(o);
        let name = self.cur_layers().unwrap().0[layer].name.clone();
        self.message = match &new {
            Some(_) => format!("Claude shaped the arp of {name}"),
            None => format!("Claude took the arp off {name}"),
        };
        let inverse = Ask::SetArp { layer, remove: old.is_none(), pattern: None, settings: old.as_ref().map(|a| serde_json::to_value(a).unwrap_or_default()), replace: true };
        Ok((json!({ "layer": layer, "arp": new }), Some(inverse)))
    }

    fn remote_set_scale_lock(&mut self, layer: usize, remove: bool, settings: Option<Value>, replace: bool, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        self.check_layer(layer)?;
        let old = self.cur_layers().unwrap().0[layer].scale;
        let new = if remove {
            None
        } else {
            let mut k = if replace { rig::harmony::ScaleLock::default() } else { old.unwrap_or_default() };
            if let Some(s) = settings {
                k = patched(&k, &s)?;
            }
            k.tonic %= 12;
            Some(k)
        };
        self.edit_layer_at(layer, o, move |l| l.scale = new);
        self.harmony.sent.clear();
        let l = &self.cur_layers().unwrap().0[layer];
        let (name, lock) = (l.name.clone(), self.lock_label(l));
        self.message = match &new {
            Some(_) => format!("Claude locked {name} to {lock}"),
            None => format!("Claude took the scale lock off {name}"),
        };
        let inverse = Ask::SetScaleLock { layer, remove: old.is_none(), settings: old.as_ref().map(|k| serde_json::to_value(k).unwrap_or_default()), replace: true };
        Ok((json!({ "layer": layer, "scale": new, "plays": lock }), Some(inverse)))
    }

    /// The parameter `p` names on the plugin in slot `s`: its index and name.
    fn param_of(&self, s: usize, p: &ParamRef, h: &mut dyn Hosts) -> Result<(i32, String), String> {
        let Some(Resp::Info { num_params, .. }) = h.call(s, Req::Info) else { return Err("The plugin does not answer".into()) };
        let Some(Resp::Params { params: all }) = h.call(s, Req::Params { first: 0, count: num_params.max(0) }) else { return Err("The plugin does not answer".into()) };
        let i = match p {
            ParamRef::Index(i) => all.iter().position(|x| x.index == *i).ok_or_else(|| format!("No parameter {i} (0..{num_params})"))?,
            ParamRef::Name(n) => pick(all.iter().map(|p| p.name.as_str()).enumerate(), n, "parameter")?,
        };
        Ok((all[i].index, all[i].name.clone()))
    }

    /// The morph list a target's morphs live in: a sound's own (its plugin's and its chain's),
    /// or the step's (its racks').
    fn morph_list(&self, t: Target) -> Result<Vec<Morph>, String> {
        match t {
            Target::Sound { layer } | Target::Insert { layer } => {
                self.check_layer(layer)?;
                Ok(self.cur_layers().unwrap().0[layer].morphs.clone())
            }
            Target::Rack { .. } => Ok(self.step_fx().morphs),
        }
    }

    /// The slot morph `m` of target `t`'s list moves.
    fn morph_slot(&self, t: Target, m: &Morph) -> Option<usize> {
        let layer_slot = match t {
            Target::Sound { layer } | Target::Insert { layer } => self.cur_layers().and_then(|(_, s)| s.get(layer).copied()),
            Target::Rack { .. } => None,
        };
        match m.on {
            MorphOn::Sound => layer_slot,
            MorphOn::Chain => layer_slot.and_then(|s| self.inserts.get(&s)).map(|&(r, _)| r),
            MorphOn::Rack(r) => self.rack_slot.get(r as usize).copied(),
        }
        .filter(|&s| s != NO_SLOT)
    }

    /// Target `t`'s morph list becomes `list`: a parameter whose morph went stays where its
    /// source at rest left it; the rest go where their sources are.
    fn set_morphs(&mut self, t: Target, list: Vec<Morph>, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(), String> {
        let old = self.morph_list(t)?;
        if !self.step_is_own() {
            return Err(format!("This step plays the sounds of {}: give it its own first (set_step own)", self.shared_name().unwrap_or_default()));
        }
        for m in old.iter().filter(|m| !list.contains(m)) {
            if let Some(s) = self.morph_slot(t, m) {
                h.call(s, Req::SetParam { index: m.param, value: m.from });
                self.shapes.remove(&s); // that value is saved with the sound
            }
        }
        match t {
            Target::Sound { layer } | Target::Insert { layer } => {
                if let Some(l) = self.cur_step_mut().and_then(|st| st.layers.get_mut(layer)) {
                    l.morphs = list;
                }
                self.edited();
            }
            Target::Rack { .. } => self.edit_step_fx(|fx| fx.morphs = list),
        }
        self.apply_morphs_of(true, h);
        self.refresh_midi(o);
        self.refresh(h);
        self.refresh_perform(h);
        self.changed = true;
        Ok(())
    }

    /// A morph set (`to`) or taken away (None), with how to take it back.
    fn remote_set_morph(&mut self, t: Target, source: &str, param: &ParamRef, from: Option<f32>, to: Option<f32>, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        super::finite(&[("from", from), ("to", to)])?;
        let src = MorphSource::from_label(&source.to_lowercase()).ok_or_else(|| format!("A morph source is wheel, aftertouch, pedal, q1..q4 or cc<port>.<controller>, not '{source}'"))?;
        if let (Some(_), MorphSource::Knob(k)) = (to, src) {
            if self.cur_step().is_some_and(|(st, _)| st.perform_knob(k as usize - 1).is_some()) {
                return Err(format!("Perform Q{k} holds a parameter: free it first (set_perform_knob) to morph with it"));
            }
        }
        let s = self.slot_of(t)?;
        let (index, name) = self.param_of(s, param, h)?;
        let on = morph_on(t);
        let before = self.morph_list(t)?;
        let mut list = before.clone();
        let at = list.iter().position(|m| m.source == src && m.same_target(on, index));
        match (to, at) {
            (Some(to), Some(i)) => {
                if let Some(f) = from {
                    list[i].from = f.clamp(0.0, 1.0);
                }
                list[i].to = to.clamp(0.0, 1.0);
            }
            (Some(to), None) => {
                let from = match from {
                    Some(f) => f.clamp(0.0, 1.0),
                    None => param_value(h, s, index).ok_or("The plugin does not answer")?,
                };
                list.push(Morph { source: src, on, param: index, from, to: to.clamp(0.0, 1.0) });
            }
            (None, Some(i)) => {
                list.remove(i);
            }
            (None, None) => return Err(format!("{name} has no {} morph here", src.label())),
        }
        self.set_morphs(t, list.clone(), h, o)?;
        self.message = match to {
            Some(_) => format!("Claude set a {} morph on {name}", src.label()),
            None => format!("Claude removed the {} morph on {name}", src.label()),
        };
        Ok((json!({ "param": name, "morphs": self.morphs_json(t, &list, h) }), Some(Ask::RestoreMorphs { target: t, morphs: before })))
    }

    /// Morphs for reading, with their parameters' names when their plugin runs.
    pub(super) fn morphs_json(&self, t: Target, list: &[Morph], h: &mut dyn Hosts) -> Vec<Value> {
        list.iter()
            .map(|m| {
                let name = self.morph_slot(t, m).and_then(|s| match h.call(s, Req::Params { first: m.param, count: 1 }) {
                    Some(Resp::Params { params }) => params.into_iter().next().map(|p| p.name),
                    _ => None,
                });
                let on = match m.on {
                    MorphOn::Sound => "sound".to_string(),
                    MorphOn::Chain => "own_fx".to_string(),
                    MorphOn::Rack(r) => format!("rack {r}"),
                };
                json!({ "source": m.source.label(), "on": on, "param": m.param, "name": name, "from": r2(m.from), "to": r2(m.to) })
            })
            .collect()
    }

    fn remote_set_step(&mut self, e: StepEdit, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<Value, String> {
        if e == StepEdit::default() {
            return Err("Nothing to change".into());
        }
        let song = self.song().cloned().ok_or("No song")?;
        let seq = Self::sequence(&song);
        if let Some(i) = e.same_as {
            let t = seq.get(i).ok_or_else(|| format!("Song {} has steps 0..{}", self.pos.song, seq.len()))?;
            if i == self.pos.step || !self.loaded.get(&song.song_id).is_some_and(|l| l.sounds.steps.contains_key(t)) {
                return Err("same_as takes another step of the song with sounds of its own".into());
            }
        }
        if (e.scene_ii.is_some() || e.play_scene.is_some()) && !self.scenes {
            return Err("Scenes are off: turn them on first (set_settings scenes)".into());
        }
        if let Some(n) = e.play_scene.filter(|n| !matches!(n, 1 | 2)) {
            return Err(format!("A step has scene 1 and 2, not {n}"));
        }
        let tempo = match e.tempo.as_deref() {
            Some(t) => Some(sounds::StepTempo::parse(t).ok_or_else(|| format!("tempo is one of {}", sounds::StepTempo::ALL.map(|t| t.as_str()).join(", ")))?),
            None => None,
        };
        if let Some(t) = tempo {
            self.set_step_tempo(t);
        }
        match e.own {
            Some(true) if !self.step_is_own() => self.own_sounds(h, o),
            Some(false) if self.step_is_own() || self.cur_step_same().is_some() => {
                if self.step_is_own() {
                    self.share_sounds(h, o);
                    if self.step_is_own() {
                        return Err(if self.message.is_empty() { "The step keeps its sounds".into() } else { self.message.clone() });
                    }
                }
                self.same_as(None, h, o);
            }
            _ => {}
        }
        if let Some(i) = e.same_as {
            self.same_as(Some(i), h, o);
        }
        match e.scene_ii {
            Some(true) => {
                if !self.ensure_scene_ii() {
                    return Err(self.message.clone());
                }
                self.apply(h, o);
            }
            Some(false) => self.forget_scene(h, o),
            None => {}
        }
        if let Some(n) = e.play_scene {
            if self.on_ii() != (n == 2) {
                self.toggle_scene(h, o);
            }
        }
        self.button_lights(o);
        self.remote_step(self.pos.song, self.pos.step, h)
    }

    /// The step the current step was set to play the same sounds as (`SongSounds::same`).
    fn cur_step_same(&self) -> Option<String> {
        let g = &self.song()?.song_id;
        self.loaded.get(g)?.sounds.same.get(&self.step_id()?).cloned()
    }

    fn remote_set_song(&mut self, e: SongEdit, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        let timing = match e.timing.as_deref().map(str::to_lowercase).as_deref() {
            None => None,
            Some("free") => Some(sounds::Timing::Free),
            Some("grid") => Some(sounds::Timing::Grid),
            Some(t) => return Err(format!("Timing is free or grid, not '{t}'")),
        };
        super::finite(&[("swing", e.swing)])?;
        if e == SongEdit::default() {
            return Err("Nothing to change".into());
        }
        let g = self.song().map(|s| s.song_id.clone()).ok_or("No song")?;
        let l = self.loaded.get_mut(&g).ok_or("The song is not loaded")?;
        let s = &mut l.sounds;
        let inv = SongEdit {
            transpose: e.transpose.map(|_| s.transpose),
            timing: e.timing.as_ref().map(|_| if s.timing == sounds::Timing::Grid { "grid".into() } else { "free".into() }),
            swing: e.swing.map(|_| s.swing),
            gapless: e.gapless.map(|_| s.gapless),
        };
        if let Some(t) = e.transpose {
            s.transpose = t.clamp(-12, 12);
        }
        if let Some(t) = timing {
            s.timing = t;
        }
        if let Some(v) = e.swing {
            s.swing = v.clamp(50.0, 75.0);
        }
        let flip = e.gapless.is_some_and(|v| v != s.gapless);
        let now = json!({ "transpose": s.transpose, "timing": if s.timing == sounds::Timing::Grid { "grid" } else { "free" }, "swing": s.swing, "gapless": e.gapless.unwrap_or(s.gapless) });
        self.message = "Claude changed the song's settings".into();
        self.mark = super::super::Mark::Nothing;
        self.edited();
        if flip {
            self.flip_gapless(h, o); // applies
        } else {
            self.apply(h, o);
        }
        self.tell_transport(o);
        Ok((now, Some(Ask::SetSong(inv))))
    }

    fn remote_perform_knob(&mut self, knob: u8, layer: Option<usize>, param: Option<ParamRef>, name: Option<String>, keep: Option<bool>, h: &mut dyn Hosts) -> Result<(Value, Option<Ask>), String> {
        if !(1..=PERFORM_KNOBS as u8).contains(&knob) {
            return Err(format!("Perform Q-Links are 1..{PERFORM_KNOBS}"));
        }
        let k = knob as usize - 1;
        let old = self.cur_step().and_then(|(st, _)| st.perform_knob(k).cloned());
        let new = match (layer, param) {
            (Some(layer), Some(p)) => {
                let s = self.slot_of(Target::Sound { layer })?;
                let (index, pname) = self.param_of(s, &p, h)?;
                let mut pk = PerformKnob::new(layer, index, name.as_deref().unwrap_or(&pname));
                pk.keep = keep.unwrap_or(false);
                Some(pk)
            }
            (None, None) if keep.is_some() || name.is_some() => {
                let mut pk = old.clone().ok_or_else(|| format!("Perform Q{knob} holds nothing: give it a layer and param"))?;
                if let Some(v) = keep {
                    pk.keep = v;
                }
                if let Some(n) = name {
                    pk.name = n;
                }
                Some(pk)
            }
            (None, None) => None,
            _ => return Err("Give both layer and param (or neither, to free it)".into()),
        };
        self.put_perform_knob(knob, new.clone(), h)?;
        Ok((json!({ "knob": knob, "now": new.map(|p| json!({ "name": p.name, "layer": p.layer, "param": p.param, "keep": p.keep })) }), Some(Ask::RestorePerformKnob { knob, value: old })))
    }

    fn put_perform_knob(&mut self, knob: u8, value: Option<PerformKnob>, h: &mut dyn Hosts) -> Result<(), String> {
        let k = (knob as usize).checked_sub(1).filter(|&k| k < PERFORM_KNOBS).ok_or_else(|| format!("Perform Q-Links are 1..{PERFORM_KNOBS}"))?;
        if !self.step_is_own() {
            return Err(format!("This step plays the sounds of {}: give it its own first (set_step own)", self.shared_name().unwrap_or_default()));
        }
        let st = self.own_step_mut().ok_or("No sounds here")?;
        if st.perform.len() < PERFORM_KNOBS {
            st.perform.resize(PERFORM_KNOBS, None);
        }
        st.perform[k] = value;
        self.mark = super::super::Mark::Nothing;
        self.edited();
        self.refresh_perform(h);
        self.changed = true;
        Ok(())
    }

    fn remote_set_midi_out(&mut self, layer: usize, settings: &Value, replace: bool, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        self.check_layer(layer)?;
        let old = self.cur_layers().unwrap().0[layer].out.clone().ok_or("That sound plays a plugin, not a MIDI out layer (add_midi_out makes one)")?;
        let base = if replace { MidiOut::default() } else { old.clone() };
        // A data byte over 127 would reach the instrument as a status byte, and a status that is
        // no channel message is never sent: refused, so neither is saved with the step. Checked
        // here, as asked: reading a layer leaves such messages out without a word.
        if let Some(c) = settings.get("send").and_then(Value::as_array).into_iter().flatten().find(|c| {
            let b: Vec<u64> = c.as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            b.len() != 3 || !(0x80..0xF0).contains(&b[0]) || b[1] > 127 || b[2] > 127
        }) {
            return Err(format!("send takes channel messages [status 128..239, number 0..127, value 0..127], not {c}"));
        }
        let mut m: MidiOut = patched(&base, settings)?;
        m.channel = m.channel.clamp(1, 16);
        for v in [&mut m.program, &mut m.msb, &mut m.lsb].into_iter().flatten() {
            *v = (*v).min(127);
        }
        let keep = m.clone();
        self.edit_layer_at(layer, o, move |l| l.out = Some(keep));
        self.message = "Claude changed a MIDI out layer".into();
        Ok((json!({ "layer": layer, "midi_out": m, "shown": self.midi_out_view(&m) }), Some(Ask::SetMidiOut { layer, settings: serde_json::to_value(&old).unwrap_or_default(), replace: true })))
    }

    fn remote_midi(&self) -> Value {
        let rows: Vec<Value> = self
            .midi
            .patches
            .iter()
            .zip(self.patches_view())
            .enumerate()
            .map(|(i, (p, v))| json!({ "row": i, "label": v.label, "goes_to": v.target, "in_this_set": v.here, "learning": v.learning, "row_data": p }))
            .collect();
        json!({
            "devices": self.midi_devices_view(),
            "aux_keyboard": { "device": self.midi.aux_device, "channel": self.midi.aux_channel },
            "keybed": { "aux": self.midi.keybed_aux(), "by_keys_keyboard": self.midi.main_keyboard() },
            "follow_pc": self.midi.follow_pc,
            "patches": rows,
            "roles": rig::midi::ROLES.iter().map(|r| r.name()).collect::<Vec<_>>(),
        })
    }

    fn remote_set_midi(&mut self, e: MidiEdit, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        if e == MidiEdit::default() {
            return Err("Nothing to change".into());
        }
        let mut inv = MidiEdit::default();
        if let Some(r) = &e.role {
            let role = Role::from_name(&r.role).ok_or_else(|| format!("A role is one of {}", rig::midi::ROLES.iter().map(|r| r.name()).collect::<Vec<_>>().join(", ")))?;
            let (input, output) = self.midi.port_of(&r.device).map_or((true, true), |p| (p.input, p.output));
            let now = if role == Role::Aux { self.midi.aux_device == r.device } else { self.midi.roles_of(&r.device, input, output).contains(&role) };
            if now != r.on {
                self.midi_role(&r.device, &r.role, o);
                inv.role = Some(rig::control::RoleEdit { on: now, ..r.clone() });
            }
        }
        if let Some(on) = e.keybed_aux {
            let now = self.midi.keybed_aux();
            if now != on {
                self.keybed_swap(o);
                inv.keybed_aux = Some(now);
            }
        }
        if let Some(on) = e.follow_pc {
            inv.follow_pc = Some(self.midi.follow_pc);
            self.midi.follow_pc = on;
            self.save_global();
        }
        self.changed = true;
        let v = self.remote_midi();
        Ok((json!({ "follow_pc": v["follow_pc"], "devices": v["devices"], "aux_keyboard": v["aux_keyboard"], "keybed": v["keybed"] }), (inv != MidiEdit::default()).then_some(Ask::SetMidi(inv))))
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_set_patch(&mut self, song: usize, step: usize, program: u8, msb: Option<u8>, lsb: Option<u8>, channel: u8, device: String) -> Result<(Value, Option<Ask>), String> {
        let s = self.set.song(song).ok_or_else(|| format!("No song {song}"))?;
        let seq = Self::sequence(s);
        let id = seq.get(step).ok_or_else(|| format!("Song {song} has steps 0..{}", seq.len()))?;
        if !(1..=128).contains(&program) {
            return Err("Programs are 1..128".into());
        }
        if channel > 16 || msb.is_some_and(|v| v > 127) || lsb.is_some_and(|v| v > 127) {
            return Err("Channel is 0 (any) or 1..16; banks are 0..127".into());
        }
        let row = rig::midi::Patch {
            device,
            channel,
            msb,
            lsb,
            program: Some(program - 1),
            song_id: s.song_id.clone(),
            step_id: if id == WHOLE_SONG { String::new() } else { id.clone() },
        };
        let at = self.midi.patches.iter().position(|p| p.song_id == row.song_id && p.step_id == row.step_id);
        let (i, inverse) = match at {
            Some(i) => {
                let o = &self.midi.patches[i];
                let back = o.program.map(|p| Ask::SetPatch { song, step, program: p + 1, msb: o.msb, lsb: o.lsb, channel: o.channel, device: o.device.clone() });
                self.midi.patches[i] = row;
                (i, back)
            }
            None => {
                // Taken back by what the row is, not where: the screen may remove rows before it.
                let back = Ask::RemovePatchRow { patch: row.clone() };
                self.midi.patches.push(row);
                (self.midi.patches.len() - 1, Some(back))
            }
        };
        self.save_global();
        self.changed = true;
        let v = self.remote_midi();
        Ok((json!({ "row": i, "follow_pc": v["follow_pc"], "patches": v["patches"] }), inverse))
    }

    /// The selected sound's device list (pianos or samples): its kind and the device's layer.
    fn device_list(&mut self, h: &mut dyn Hosts) -> Result<(String, String), String> {
        let s = self.sel_slot().ok_or("No sound")?;
        let p = self.open_s4(s, h).ok_or("That sound is not a device with pianos or samples")?;
        let list = p.view.panel.list.clone().ok_or("That device has no piano or sample list")?;
        Ok((list.kind, p.view.layer))
    }

    fn remote_device_sounds(&mut self, layer: usize, category: Option<&str>, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<Value, String> {
        let s = self.aim(Target::Sound { layer }, h, o)?;
        let (kind, dev_layer) = self.device_list(h)?;
        let a = Self::ask(h, s, json!({"q": "catalog", "kind": kind})).ok_or("The device does not answer")?;
        let (cats, at, playing, status) = rig::s4::catalog(&a, &dev_layer);
        let cur = rig::s4::current_id(&a, &dev_layer);
        let mut out = json!({
            "list": kind,
            "device_layer": dev_layer,
            "playing": playing,
            "status": status,
            "categories": cats.iter().map(|c| json!({ "name": c.name, "items": c.items, "installed": c.installed })).collect::<Vec<_>>(),
            "current_category": at.and_then(|i| cats.get(i)).map(|c| c.name.clone()),
        });
        if let Some(want) = category {
            let i = pick(cats.iter().map(|c| c.name.as_str()).enumerate(), want, "category")?;
            let b = Self::ask(h, s, json!({"q": "catalog", "kind": kind, "category": cats[i].name})).ok_or("The device does not answer")?;
            let items = rig::s4::items(&b, cur.as_deref());
            out["category"] = cats[i].name.clone().into();
            out["items"] = items.iter().map(|it| json!({ "id": it.id, "name": it.name, "size": it.label, "installed": it.installed, "current": it.current })).collect::<Vec<_>>().into();
        }
        Ok(out)
    }

    fn remote_set_settings(&mut self, e: SettingsEdit, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        if e == SettingsEdit::default() {
            return Err("Nothing to change".into());
        }
        super::finite(&[("eq_low_db", e.eq_low_db), ("eq_mid_db", e.eq_mid_db), ("eq_high_db", e.eq_high_db), ("line_db", e.line_db), ("boost_db", e.boost_db)])?;
        let inv = SettingsEdit {
            eq_low_db: e.eq_low_db.map(|_| self.eq[0]),
            eq_mid_db: e.eq_mid_db.map(|_| self.eq[1]),
            eq_high_db: e.eq_high_db.map(|_| self.eq[2]),
            hpf_hz: e.hpf_hz.map(|_| self.hpf_hz),
            mono: e.mono.as_ref().map(|_| self.mono.name().to_string()),
            limiter: e.limiter.map(|_| self.limiter),
            boost_db: e.boost_db.map(|_| self.boost_db),
            line_db: e.line_db.map(|_| self.line_db),
            clock_out: e.clock_out.map(|_| self.clock_out),
            scenes: e.scenes.map(|_| self.scenes),
            chord_detect: e.chord_detect.map(|_| self.chord_detect),
            tempo_source: e.tempo_source.as_ref().map(|_| self.tempo_source.as_str().to_string()),
        };
        let mono = match e.mono.as_deref() {
            Some(s) => Some(sounds::MonoMode::from_name(&s.to_lowercase()).ok_or_else(|| format!("mono is off, sum or left, not '{s}'"))?),
            None => None,
        };
        let source = match e.tempo_source.as_deref() {
            Some(s) => Some(sounds::TempoSource::parse(s).ok_or_else(|| format!("tempo_source is one of {}", sounds::TempoSource::ALL.map(|t| t.as_str()).join(", ")))?),
            None => None,
        };
        let mut eq = false;
        for (i, v) in [e.eq_low_db, e.eq_mid_db, e.eq_high_db].into_iter().enumerate() {
            if let Some(v) = v {
                self.eq[i] = v.clamp(-engine::eq::RANGE_DB, engine::eq::RANGE_DB);
                eq = true;
            }
        }
        if eq {
            o.render(ToRender::Eq(self.eq));
        }
        if let Some(hz) = e.hpf_hz {
            self.hpf_hz = sounds::snap_hpf_hz(hz);
            o.render(ToRender::Hpf(self.hpf_hz as f32));
        }
        if let Some(m) = mono {
            self.mono = m;
            o.render(ToRender::Mono(mono_code(m)));
        }
        if let Some(on) = e.limiter {
            self.limiter = on;
            o.render(ToRender::Limiter(on));
        }
        if let Some(v) = e.boost_db {
            self.boost_db = engine::volume::boost_step(v);
            o.render(ToRender::Boost(self.boost_db));
        }
        if let Some(v) = e.line_db {
            self.line_db = v.clamp(-40.0, 12.0);
            o.render(ToRender::LineGain(db_to_gain(self.line_db)));
        }
        if let Some(on) = e.scenes {
            self.scenes = on;
            if !on {
                self.scene_ii = false;
            }
        }
        if let Some(on) = e.clock_out {
            self.set_clock_out(on, o);
        }
        if let Some(on) = e.chord_detect {
            self.set_chord_detect(on, o);
        }
        if let Some(t) = source {
            self.set_tempo_source(t);
        }
        self.save_global();
        self.button_lights(o);
        self.changed = true;
        Ok((self.settings_json(), Some(Ask::SetSettings(inv))))
    }

    pub(super) fn settings_json(&self) -> Value {
        json!({
            "eq_low_db": r2(self.eq[0]), "eq_mid_db": r2(self.eq[1]), "eq_high_db": r2(self.eq[2]),
            "hpf_hz": self.hpf_hz, "mono": self.mono.name(),
            "limiter": self.limiter, "boost_db": self.boost_db, "line_db": r2(self.line_db), "clock_out": self.clock_out, "scenes": self.scenes,
            "chord_detect": self.chord_detect, "heard_key": self.harmony_view().1, "chord": self.harmony_view().2,
            "tempo_source": self.tempo_source.as_str(), "tempo_followed": self.followed_bpm().map(|b| (b * 10.0).round() / 10.0), "follow": self.follow_label(),
            "playing_scene": if self.on_ii() { 2 } else { 1 },
        })
    }
}
