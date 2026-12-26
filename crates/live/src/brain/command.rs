// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the screen asks for: one `Cmd` at a time.

use super::*;

impl Brain {
    /// A command from the screen.
    pub fn command(&mut self, c: Cmd, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.changed = true;
        // Browsing waits for rest (`rest`); anything else first loads what was picked, so it acts
        // on the preset shown. Ending trying drops a pick, as it puts the step back anyway.
        match c {
            Cmd::Program { .. } | Cmd::SetProgram { .. } | Cmd::TryPresets { .. } | Cmd::TryMove { .. } | Cmd::TryLetter { .. } => {}
            Cmd::Presets | Cmd::Library | Cmd::Wheel { .. } | Cmd::EngineStats { .. } | Cmd::Levels { .. } => {}
            Cmd::TryEnd if self.rest.is_some_and(|(r, _)| r == rest::Rested::Try) => self.rest = None,
            _ => self.load_picked(h, o),
        }
        match c {
            Cmd::Presets => {
                if let Some(s) = self.sel_slot() {
                    if let Some(Resp::Programs { names }) = h.call(s, Req::Programs) {
                        self.presets = names;
                    }
                }
            }
            Cmd::Hello => {
                // A screen (re)connected: whatever help it had open is gone.
                self.help_until = None;
                self.library_send = true;
                self.desk.resend();
                self.lists_sent = None;
            }
            Cmd::Next => self.next(h, o),
            // While trying presets, back one preset, as `next` goes on one.
            Cmd::Prev if self.trying.is_some() => self.try_move(-1, h, o),
            Cmd::Prev => {
                if let Some(p) = self.set.prev_position(self.pos) {
                    self.go(p, h, o);
                }
            }
            Cmd::Goto { song, step } => {
                if let Some(p) = self.set.step_position(song, step) {
                    self.go(p, h, o);
                }
            }
            Cmd::ReloadSet => match setlist::Cache::new(&self.paths.set).load() {
                Ok(set) => {
                    // The same placed song, wherever the sync moved it (the screen follows it
                    // the same way); its number only when it is gone from the set.
                    let entry = self.song().map(|s| s.entry_id.clone());
                    self.set = set;
                    let mut p = self.pos;
                    if let Some(i) = entry.and_then(|e| self.set.songs().position(|s| s.entry_id == e)) {
                        p.song = i;
                    }
                    let p = self.set.clamp_position(p);
                    self.go(p, h, o);
                }
                Err(e) => self.message = e.to_string(),
            },
            Cmd::SelectLayer { layer } if self.screen == "play" => self.play_select(layer, h, o),
            Cmd::SelectLayer { layer } => self.select(layer, h, o),
            Cmd::AddLayer { plugin } => self.add_layer(&plugin, h, o),
            Cmd::RemoveLayer => self.remove_layer(h, o),
            Cmd::MoveLayer { from, to } => self.move_layer(from, to, h, o),
            Cmd::RenameLayer { layer, name } => self.rename_layer(layer, &name),
            Cmd::PlayFx { on } => self.set_play_fx(on, h, o),
            Cmd::SetPlugin { plugin } => self.set_plugin(&plugin, h, o),
            Cmd::Program { delta } => self.step_program(delta, h, o),
            Cmd::SetProgram { index } => self.pick_program(index, h, o),
            Cmd::Page { delta } => self.turn_page(delta, h, o),
            Cmd::Panel { tab } => self.open_panel(tab, h, o),
            Cmd::PanelSet { param, value } => self.panel_set(param, value, h, o),
            Cmd::PanelFocus { param } => self.panel_focus(param, h),
            Cmd::ResetParam { param } => self.reset_param(param, h, o),
            Cmd::ResetKnob { knob } => {
                if (1..=4).contains(&knob) && !self.sel_layer().is_some_and(|l| l.is_midi_out() && !self.on_chain()) {
                    if let Some(i) = self.knob_param(knob) {
                        self.reset_param(i as i32, h, o);
                    }
                }
            }
            Cmd::S4Cat { index } => {
                if let Some(p) = self.s4.as_mut() {
                    p.cat_pick = Some(index);
                }
                self.refresh(h);
            }
            Cmd::S4Pick { id } => self.s4_pick(&id, h, o),
            Cmd::S4Tab { tab } => {
                if let Some(p) = self.s4.as_mut() {
                    if p.tab != tab {
                        p.tab = tab;
                        self.page = 0;
                    }
                }
                self.refresh(h);
                self.pad_lights(o);
            }
            Cmd::Rescan => {
                        self.plugins = offer(&self.devtab, list_plugins(&self.paths.plugins));
                self.effects = effects_of(&self.devtab, &self.paths.plugins);
                self.line_in_plugins = line_in_plugins(&self.paths.plugins, &self.plugins);
                self.skins.clear();
                self.skin_seen.borrow_mut().clear();
                self.panel_seen.borrow_mut().clear();
                self.changed = true;
            }
            Cmd::Section { index } => {
                if index != self.section {
                    self.pick_section(index, h, o)
                }
            }
            Cmd::Knob { knob, delta } if self.screen == "play" => self.play_knob(knob, delta, h, o),
            Cmd::Knob { knob, delta } => self.knob(knob, delta, h, o),
            Cmd::PinKnob { knob } => self.pin_knob(knob, h),
            Cmd::QuickKnob { knob } => self.quick_knob(knob, h),
            Cmd::PerformKnob { knob, delta } => self.perform_knob(knob, delta, h),
            Cmd::Zone { lo, hi } => self.set_zone(lo, hi, o),
            Cmd::LearnZone => {
                self.learning = if self.learning.is_some() { None } else { Some(None) };
                self.message = if self.learning.is_some() { "Play the lowest key, then the highest".into() } else { String::new() };
                self.pad_lights(o);
            }
            Cmd::Transpose { delta } => self.edit_layer(o, |l| l.transpose = (l.transpose as i32 + delta).clamp(-48, 48) as i8),
            Cmd::Level { delta_db } => self.edit_layer(o, |l| l.level_db = (l.level_db + delta_db).clamp(-40.0, 12.0)),
            Cmd::Mute => {
                if let Some(s) = self.layer_slot().filter(|&s| s < 64) {
                    self.scene_ringing &= !(1u64 << s);
                }
                let ii = self.on_ii();
                self.edit_layer(o, move |l| if ii { l.mute_ii = !l.mute_ii } else { l.mute = !l.mute })
            }
            Cmd::Scene => self.toggle_scene(h, o),
            Cmd::ForgetScene => self.forget_scene(h, o),
            Cmd::SceneLayer { layer } => self.scene_layer(layer, h, o),
            Cmd::LayerSolo { layer } => {
                self.scene_ringing = 0;
                let key = self.cur_layers().and_then(|(ls, slots)| Some(solo_key(layer, ls.get(layer)?, *slots.get(layer)?)));
                if let Some(s) = key.filter(|&s| s != NO_SLOT) {
                    if !self.solo.remove(&s) {
                        self.solo.insert(s);
                    }
                    self.apply(h, o);
                }
            }
            Cmd::LayerLevel { layer, delta_db } => self.edit_layer_at(layer, o, |l| l.level_db = (l.level_db + delta_db).clamp(-40.0, 12.0)),
            Cmd::LayerMute { layer } => {
                if let Some(&s) = self.cur_layers().and_then(|(_, slots)| slots.get(layer)).filter(|&&s| s < 64) {
                    self.scene_ringing &= !(1u64 << s);
                }
                let ii = self.on_ii();
                self.edit_layer_at(layer, o, move |l| if ii { l.mute_ii = !l.mute_ii } else { l.mute = !l.mute })
            }
            Cmd::Curve => self.edit_layer(o, |l| l.curve = l.curve.next()),
            Cmd::Channel { delta } => {
                self.edit_layer(o, |l| {
                    l.channel = (l.channel as i32 + delta).rem_euclid(17) as u8;
                    l.aux = false;
                });
                self.refresh_midi(o);
            }
            Cmd::AddMidiOut => self.add_midi_out(h, o),
            Cmd::MidiLayer { field, delta } => self.midi_layer(&field, delta, o),
            Cmd::ArpEdit { field, delta } => self.arp_edit(&field, delta, o),
            Cmd::ScaleEdit { field, delta } => self.scale_edit(&field, delta, o),
            Cmd::PadPerform { field, delta } => self.pad_perform_edit(&field, delta, o),
            Cmd::MidiRole { device, role } => self.midi_role(&device, &role, o),
            Cmd::MidiPanic { device } => self.midi_device_panic(&device, o),
            Cmd::DeviceShape { device, field, delta } => self.device_shape(&device, &field, delta, o),
            Cmd::MapLearn { device, target } => self.map_learn(&device, &target, o),
            Cmd::MapRemove { device, row } => self.map_remove(&device, row, o),
            Cmd::FollowPc { on } => {
                self.midi.follow_pc = on;
                self.save_global();
                self.message = if on { "Follow PC: program changes move the set".into() } else { "Follow PC off".into() };
                self.changed = true;
            }
            Cmd::PatchAdd => self.patch_add(),
            Cmd::PatchLearn { row } => self.patch_learn(row),
            Cmd::PatchRemove { row } => self.patch_remove(row),
            Cmd::AuxKeyboard { field, delta } => self.aux_keyboard(&field, delta, o),
            Cmd::Expression => self.edit_layer(o, |l| l.expression = if l.expression.is_some() { None } else { Some(sounds::EXPRESSION_HEEL_DB) }),
            Cmd::ExpressionHeel { delta_db } => self.edit_layer(o, |l| {
                if let Some(h) = &mut l.expression {
                    *h = (*h + delta_db).round().clamp(-60.0, -1.0);
                }
            }),
            Cmd::Sustain => self.edit_layer(o, |l| l.sustain = !l.sustain),
            Cmd::Bend => self.edit_layer(o, |l| l.bend = !l.bend),
            Cmd::Modwheel => self.edit_layer(o, |l| l.modwheel = !l.modwheel),
            Cmd::Aftertouch => self.edit_layer(o, |l| l.aftertouch = !l.aftertouch),
            Cmd::Fade { delta } => self.edit_layer(o, |l| l.fade = (l.fade as i32 + delta).clamp(0, sounds::MAX_FADE as i32) as u8),
            Cmd::SongTranspose { delta } => {
                if let Some(g) = self.song().map(|s| s.song_id.clone()) {
                    if let Some(l) = self.loaded.get_mut(&g) {
                        l.sounds.transpose = (l.sounds.transpose as i32 + delta).clamp(-12, 12) as i8;
                        self.message = format!("Song transpose {:+}", l.sounds.transpose);
                        self.mark = Mark::Nothing;
                        self.edited();
                        self.apply(h, o);
                    }
                }
            }
            Cmd::SongGapless => {
                if self.song().is_some_and(|s| self.loaded.contains_key(&s.song_id)) {
                    self.mark = Mark::Nothing;
                    self.edited();
                    self.flip_gapless(h, o);
                }
            }
            Cmd::MorphSource { knob } if (1..=PERFORM_KNOBS as u8).contains(&knob) => {
                let k = knob as usize - 1;
                let values = self.morph_values(k, h);
                let cur = self.knob_morph_source(k);
                let next = sounds::MorphSource::next(cur);
                if let (Some(values), Some(st)) = (values, self.cur_step_mut()) {
                    if let Some(p) = st.perform_knob(k).cloned() {
                        for (t, v) in p.targets().iter().zip(values) {
                            let Some(l) = st.layers.get_mut(t.layer) else { continue };
                            l.morphs.retain(|m| !(Some(m.source) == cur && m.same_target(sounds::MorphOn::Sound, t.param)));
                            if let Some(src) = next {
                                sounds::set_morph(&mut l.morphs, src, sounds::MorphOn::Sound, t.param, v, v);
                            }
                        }
                        self.message = match next {
                            Some(src) => format!("Q{knob} follows the {}: now turn it to where the {} at full should take it, then Set end", src.label(), src.label()),
                            None => format!("Q{knob}: no morph"),
                        };
                        self.edited();
                        self.refresh_perform(h);
                        self.refresh_midi(o);
                    }
                }
            }
            Cmd::MorphEnd { knob } if (1..=PERFORM_KNOBS as u8).contains(&knob) => {
                let k = knob as usize - 1;
                let values = self.morph_values(k, h);
                let cur = self.knob_morph_source(k);
                if let (Some(values), Some(src), Some(st)) = (values, cur, self.cur_step_mut()) {
                    if let Some(p) = st.perform_knob(k).cloned() {
                        for (t, v) in p.targets().iter().zip(values) {
                            if let Some(l) = st.layers.get_mut(t.layer) {
                                sounds::set_morph(&mut l.morphs, src, sounds::MorphOn::Sound, t.param, v, v);
                            }
                        }
                        self.message = format!("Q{knob}: morph end set");
                        self.edited();
                    }
                }
            }
            Cmd::MorphLearn { source } if source == "midi" => {
                // The next controller moved on a USB MIDI device becomes the source.
                self.morph_learn_cc = true;
                self.message = "Move a knob, slider or pedal on your MIDI controller".into();
                self.changed = true;
            }
            Cmd::MorphLearn { source } => {
                self.morph_learn_cc = false;
                let src = sounds::MorphSource::from_label(&source);
                self.morph_learn(src, h, o);
            }
            Cmd::MorphRemove { index } => self.morph_remove(index, h, o),
            Cmd::MorphEdit { index, field, delta } => self.morph_nudge(index, &field, delta, h),
            Cmd::MorphCopy { index, source, all } => self.morph_copy(index, &source, all, h, o),
            Cmd::MorphSource { .. } | Cmd::MorphEnd { .. } => {}
            Cmd::Rotary => {
                self.rotary(h);
                self.button_lights(o);
                self.changed = true;
            }
            Cmd::LearnExpression => {
                self.expression_learning = !self.expression_learning;
                if self.expression_learning {
                    self.message = "Move the expression pedal".into();
                }
            }
            Cmd::Velocity { lo, hi } => {
                let (lo, hi) = (lo.clamp(1, 127), hi.clamp(1, 127));
                self.edit_layer(o, |l| (l.vel_lo, l.vel_hi) = (lo.min(hi), hi.max(lo)))
            }
            Cmd::OwnSounds => self.own_sounds(h, o),
            Cmd::ShareSounds => self.share_sounds(h, o),
            Cmd::SameAs { step } => self.same_as(step, h, o),
            Cmd::LineLevel { delta_db } => {
                self.line_db = (self.line_db + delta_db).clamp(-40.0, 12.0);
                o.render(ToRender::LineGain(db_to_gain(self.line_db)));
                self.save_global();
            }
            Cmd::LearnPedal { action } => {
                self.pedals.learning = rig::pedals::Action::parse(&action);
                if let Some(a) = self.pedals.learning {
                    self.message = format!("Press the pedal for {}", a.label().to_lowercase());
                }
            }
            Cmd::Eq { band, delta_db } => {
                if let Some(v) = self.eq.get_mut(band as usize) {
                    *v = (*v + delta_db).clamp(-engine::eq::RANGE_DB, engine::eq::RANGE_DB);
                    o.render(ToRender::Eq(self.eq));
                    self.save_global();
                    self.changed = true;
                }
            }
            Cmd::Hpf { delta } => {
                self.hpf_hz = sounds::step_hpf_hz(self.hpf_hz, delta);
                o.render(ToRender::Hpf(self.hpf_hz as f32));
                self.message = if self.hpf_hz == 0 { "Master HPF off".into() } else { format!("Master HPF {} Hz", self.hpf_hz) };
                self.save_global();
                self.changed = true;
            }
            Cmd::Mono => {
                self.mono = self.mono.next();
                o.render(ToRender::Mono(mono_code(self.mono)));
                self.message = format!("Output: {}", self.mono.label());
                self.save_global();
                self.changed = true;
            }
            Cmd::ForgetPedals => {
                self.pedals.bindings.clear();
                self.pedals.learning = None;
                self.message = "Pedals forgotten (the MPC's own FS jack still steps)".into();
                self.save_global();
            }
            Cmd::LearnCc => self.toggle_learn_cc(),
            Cmd::ForgetCc => self.forget_cc(o),
            Cmd::KeepKnob { knob } => {
                if (1..=PERFORM_KNOBS as u8).contains(&knob) {
                    if let Some(st) = self.own_step_mut() {
                        let on = st.toggle_keep(knob as usize - 1);
                        self.message = format!("Perform Q{knob}: keep value {}", if on { "on" } else { "off" });
                        self.mark = Mark::Nothing;
                        self.edited();
                        self.refresh_perform(h);
                        self.refresh_midi(o);
                    }
                }
            }
            Cmd::EngineStats { open } => self.engine_stats_open(open),
            Cmd::Levels { open } => self.levels_open(open),
            Cmd::LevelsMatch => self.levels_match(o),
            Cmd::LevelsSave => self.levels_save(o),
            Cmd::LevelsRevert => self.levels_revert(o),
            Cmd::LevelsNudge { row, db } => {
                if let Some(g) = self.levels_row(row) {
                    self.levels_nudge(&g, db, o);
                }
            }
            Cmd::LevelsForget { row } => {
                if let Some(g) = self.levels_row(row) {
                    self.levels_forget(&g);
                }
            }
            Cmd::Boost => {
                self.boost_db = engine::volume::next_boost(self.boost_db);
                o.render(ToRender::Boost(self.boost_db));
                self.message = format!("Output boost {}", if self.boost_db > 0.0 { format!("+{} dB", self.boost_db as i32) } else { "off".into() });
                self.save_global();
            }
            Cmd::Limiter => {
                self.limiter = !self.limiter;
                o.render(ToRender::Limiter(self.limiter));
                self.save_global();
            }
            Cmd::Look { light } => {
                self.light = light;
                self.save_global();
            }
            Cmd::TextSize { size } => {
                self.text_size = size.min(2);
                self.save_global();
                self.changed = true;
            }
            Cmd::HelpKey { on } => {
                self.hide_help = !on;
                self.message = format!("Help key {}", if on { "shown" } else { "hidden" });
                self.save_global();
                self.changed = true;
            }
            Cmd::ClockOut { on } => self.set_clock_out(on, o),
            Cmd::FootswitchReversed { on } => self.set_footswitch_reversed(on, o),
            Cmd::ChordDetect { on } => self.set_chord_detect(on, o),
            Cmd::StepTempo { mode } => {
                let all = sounds::StepTempo::ALL;
                let next = all[(all.iter().position(|&t| t == self.step_tempo()).unwrap_or(0) + 1) % all.len()];
                if let Some(t) = if mode == "next" { Some(next) } else { sounds::StepTempo::parse(&mode) } {
                    self.set_step_tempo(t);
                }
            }
            Cmd::TempoSource { source } => {
                let all = sounds::TempoSource::ALL;
                let next = all[(all.iter().position(|&t| t == self.tempo_source).unwrap_or(0) + 1) % all.len()];
                if let Some(t) = if source == "next" { Some(next) } else { sounds::TempoSource::parse(&source) } {
                    self.set_tempo_source(t);
                }
            }
            Cmd::KeybedAux => self.keybed_swap(o),
            Cmd::KeybedOctave { delta } => {
                // C3..C6 moved stays on 0..127: four down reaches C-1, three up C9.
                self.keybed_oct = (self.keybed_oct as i32 + delta as i32).clamp(-4, 3) as i8;
                o.render(ToRender::KeybedOctave(self.keybed_oct));
                self.message = match self.keybed_oct {
                    0 => "Keys C3 to C6".into(),
                    k => format!("Keys {} to {}", note_name((48 + 12 * k as i32) as u8), note_name((84 + 12 * k as i32) as u8)),
                };
                self.button_lights(o);
            }
            Cmd::Simple { on } => {
                self.simple = on;
                self.message = format!("{} mode", if on { "Simple" } else { "Full" });
                self.save_global();
            }
            Cmd::Notes { on } => self.set_notes(on),
            Cmd::Sequencer { on } => self.set_sequencer(on, o),
            Cmd::PartMute { part } => self.toggle_part_mute(part, o),
            Cmd::PartTarget { part, delta } => self.cycle_part_target(part, delta, o),
            Cmd::PartsFiles => self.scan_part_files(),
            Cmd::PartsImport { file } => self.import_parts(file, o),
            Cmd::PartsClear => self.clear_parts(o),
            Cmd::PartsPlay { count_in } => {
                if !self.start_parts(count_in, o) {
                    self.say("This song has no parts");
                }
            }
            Cmd::PartsVariation { v, store } => {
                self.variation(v, store, o);
                self.pad_lights(o);
            }
            Cmd::PartsStop => {
                if self.seq.playing {
                    self.stop_parts(o);
                }
            }
            Cmd::Scenes { on } => {
                self.scenes = on;
                if !on {
                    self.scene_ii = false;
                }
                self.message = format!("Scenes {}", if on { "on" } else { "off" });
                self.save_global();
                self.apply(h, o);
                self.button_lights(o);
            }
            Cmd::Save => {
                self.faulted = false; // the player looked and chose to keep it
                self.scratch_end(h, o); // the song's own sounds are saved, never the scratch's
                match self.save_mode {
                    SaveMode::Manual | SaveMode::Locked => self.save_now(h),
                    SaveMode::Auto => {
                        if let Some(g) = self.song().map(|s| s.song_id.clone()) {
                            self.save_song(&g, h);
                        }
                    }
                }
            }
            Cmd::Revert => self.revert(h, o),
            Cmd::Library => self.read_library(),
            Cmd::LoadPreset { kind, name } => {
                if let Err(e) = self.load_preset(&kind, &name, h, o) {
                    self.message = e;
                }
            }
            Cmd::TryPresets { kind, from, letter, source } => self.try_presets(&kind, from, letter, source, h, o),
            Cmd::TryMove { delta } => self.try_move(delta, h, o),
            Cmd::TryLetter { delta } => self.try_letter(delta, h, o),
            Cmd::TryKeep => self.try_keep(h, o),
            Cmd::TryEnd => self.try_end(h, o),
            Cmd::SavePreset { .. } | Cmd::UpdatePreset { .. } | Cmd::DeletePreset { .. } if self.save_mode == SaveMode::Locked => {
                self.message = LOCKED.into();
            }
            Cmd::SavePreset { kind, name } => {
                let name = match name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
                    Some(n) => n,
                    None => {
                        let base = self.preset_name_base(&kind);
                        self.free_preset_name(&kind, &base)
                    }
                };
                let layer = (kind == "sound").then_some(self.selected);
                if let Err(e) = self.save_preset(&kind, name, layer, None, String::new(), Vec::new(), false, h) {
                    self.message = e;
                }
            }
            Cmd::UpdatePreset { kind } => {
                let layer = (kind == "sound").then_some(self.selected);
                if let Err(e) = self.update_preset(&kind, layer, h) {
                    self.message = e;
                }
            }
            Cmd::DeletePreset { kind, name } => {
                match rig::library::Kind::parse(&kind).ok_or("not a kind".to_string()).and_then(|k| rig::library::remove(&rig::library::dir_for(&self.paths.sounds), k, &name)) {
                    Ok(()) => self.message = format!("{name} moved to the trash"),
                    Err(e) => self.message = e,
                }
                self.read_library();
            }
            Cmd::VoiceIn { source } => match rig::sounds::VoiceIn::parse(&source) {
                Some(v) => self.set_voice_in(v, h, o),
                None => self.message = format!("No voice source {source}"),
            },
            Cmd::AudioIn { source } => {
                let v = if source == "default" { Some(None) } else { rig::sounds::VoiceIn::parse(&source).map(Some) };
                match v {
                    Some(v) if self.sel_layer().is_some_and(|l| self.line_in_plugins.contains(&l.plugin)) => {
                        self.edit_layer(o, move |l| l.audio_in = v);
                        self.apply(h, o); // the line in to the mix or not
                    }
                    Some(_) => self.message = "This sound takes no audio".into(),
                    None => self.message = format!("No audio in {source}"),
                }
            }
            Cmd::Autosave { on } => self.set_save_mode(if on { SaveMode::Auto } else { SaveMode::Manual }, h, o),
            Cmd::SaveMode { mode } => self.set_save_mode(mode, h, o),
            Cmd::Panic => {
                self.midi_panic();
                o.render(ToRender::Panic);
                // A plugin's own latched arp ignores all notes off: what the step does not play
                // leaves the mix at once, not after its tail (2026-12-13, Bad Name's JE-8086).
                self.quiet_left(o);
            }
            Cmd::Restart => {
                if self.save_mode == SaveMode::Manual {
                    self.save_now(h);
                }
                eprintln!("lived: restarting (asked for)");
                self.message = "Restarting".into();
                self.changed = true;
                o.render(ToRender::Exit(crate::setups::EXIT_RESTART));
            }
            Cmd::PowerKey => self.power_key(Instant::now(), h, o),
            Cmd::Power { choice } => match crate::power::Choice::parse(&choice) {
                Some(c) => {
                    let step = self.power.choose(c);
                    self.power_step(step, h, o);
                }
                None => self.message = format!("Not a power choice: {choice}"),
            },
            Cmd::Fx { unit, param, delta } => self.set_fx(unit, &param, delta, o),
            Cmd::FxToSong => self.fx_to_song(o),
            Cmd::SetSend { unit, value } => {
                let u = unit as usize;
                let now = match self.sel_layer() {
                    Some(l) if u < FX_UNITS => l.sends[u],
                    Some(l) => l.rack_sends.get(u - FX_UNITS).copied().unwrap_or(0.0),
                    None => return,
                };
                let to = (value.clamp(0.0, 1.0) * 20.0).round() / 20.0;
                if (to - now).abs() > 1e-4 {
                    self.command(Cmd::Send { unit, delta: to - now }, h, o);
                }
            }
            Cmd::Send { unit, delta } => {
                let u = unit as usize;
                let racks = self.bus_count();
                let step = |x: f32| ((x + delta) * 20.0).round().clamp(0.0, 20.0) / 20.0;
                if u < FX_UNITS {
                    self.edit_layer(o, |l| l.sends[u] = step(l.sends[u]));
                    // A send turned up to a unit the step has off switches it on.
                    let sent = self.sel_layer().is_some_and(|l| l.sends[u] > 0.0);
                    let fx = self.step_fx();
                    if sent && delta > 0.0 && !(if u == 0 { fx.reverb } else { fx.delay }) {
                        self.edit_step_fx(|f| if u == 0 { f.reverb = true } else { f.delay = true });
                        self.render_fx(o);
                    }
                } else if u < FX_UNITS + racks {
                    self.edit_layer(o, |l| {
                        let r = u - FX_UNITS;
                        if l.rack_sends.len() <= r {
                            l.rack_sends.resize(r + 1, 0.0);
                        }
                        l.rack_sends[r] = step(l.rack_sends[r]);
                        while l.rack_sends.last() == Some(&0.0) {
                            l.rack_sends.pop();
                        }
                    });
                }
            }
            Cmd::Insert => {
                let Some(s) = self.layer_slot() else { return };
                // A MIDI out layer makes no sound: a chain on it would be saved with the step
                // and never run (the control socket refuses it too).
                if self.sel_layer_mut().is_some_and(|l| l.is_midi_out()) {
                    self.message = "A MIDI out layer makes no sound here, so it has no FX of its own".into();
                    return;
                }
                if self.sel_layer_mut().is_some_and(|l| l.insert.is_none()) {
                    if let Some(l) = self.sel_layer_mut() {
                        l.insert = Some(PluginState::default());
                    }
                    self.edited();
                    let page = (self.section, self.page);
                    self.apply(h, o); // starts the chain and plays through it
                    (self.section, self.page) = page;
                }
                if self.inserts.contains_key(&s) {
                    self.editing_rack = None;
                    self.editing_insert = true;
                    self.editing_fx = None;
                    self.fx_bus = None;
                    self.sections_for = None;
                    self.presets.clear();
                    self.refresh(h);
                    self.ask_screen("sound", o);
                }
            }
            Cmd::EditBus { bus } => self.edit_bus(bus, h, o),
            Cmd::EditUnit { unit } => self.edit_unit(unit, h, o),
            Cmd::BoardOverview => self.board_overview(h, o),
            Cmd::BusReturn { bus, delta_db } => self.bus_return(bus, delta_db, o),
            Cmd::AddFx { plugin } => self.add_fx_plugin(&plugin, h, o),
            Cmd::EditFx { index } => self.edit_fx_plugin(index, h, o),
            Cmd::BypassFx { index } => self.bypass_fx_plugin(index, h, o),
            Cmd::MoveFx { index, delta } => self.move_fx_plugin(index, delta, h, o),
            Cmd::RemoveFx { index } => self.remove_fx_plugin(index, h, o),
            Cmd::FxType { unit, kind } => self.fx_type(unit, kind, h, o),
            Cmd::FxStep { unit, delta } => {
                let Some(&t) = self.chain_types.get(unit) else { return };
                let kept = self.kept().get(unit).copied().unwrap_or(0) as usize;
                let from = if t == 0 { kept } else { t };
                if from != 0 {
                    self.fx_type(unit, fxunits::step_in_family(from, delta), h, o);
                }
            }
            Cmd::FxBypass { unit } => self.fx_bypass(unit, h, o),
            Cmd::FxMove { unit, delta } => self.fx_move(unit, delta, h, o),
            Cmd::RemoveInsert => {
                self.editing_insert = false;
                self.editing_fx = None;
                self.fx_bus = None;
                if self.sel_layer_mut().is_some_and(|l| l.insert.is_some()) {
                    self.edit_layer(o, |l| l.insert = None);
                    self.sections_for = None;
                    self.refresh(h);
                }
            }
            Cmd::EditRack { rack } => {
                if rack < self.rack_slot.len() {
                    self.editing_insert = false;
                    self.editing_fx = None;
                    self.fx_bus = Some(rack);
                    self.editing_rack = Some(rack);
                    self.sections_for = None;
                    self.presets.clear();
                    self.refresh(h);
                    self.ask_screen("sound", o);
                }
            }
            Cmd::Show { name } => {
                self.ask_screen(&name, o);
                self.changed = true;
            }
            Cmd::Note { note, velocity } => o.render(ToRender::Keys([if velocity > 0 { 0x90 } else { 0x80 }, note.min(127), velocity.min(127)])),
            Cmd::Wheel { run: cmd, step } => {
                self.wheel = (!cmd.is_empty()).then_some((cmd, step));
            }
            Cmd::Help { on } => {
                self.help_until = on.then(|| Instant::now() + HELP_IDLE);
            }
            Cmd::Screen { name } => {
                if name != self.screen {
                    self.wheel = None;
                }
                let was = self.screen != "sound";
                let was_editing = pads::editing_screen(&self.screen);
                let to_play = name == "play" && self.screen != "play";
                if self.screen == "play" && name != "play" {
                    self.play_left();
                }
                self.screen = name;
                self.browse = None;
                if to_play {
                    self.play_shown(h, o);
                }
                if was_editing && !pads::editing_screen(&self.screen) {
                    o.render(ToRender::PadHit { pad: engine::sampler::PREVIEW as u8, velocity: 0 });
                }
                if was != (self.screen != "sound") || self.screen == "play" {
                    self.pad_lights(o);
                }
                self.refresh_pads(false, o);
            }
            Cmd::Samples { op } => self.samples_op(op, o),
        }
    }
}
