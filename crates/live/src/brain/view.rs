// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The view the screen gets.

use super::*;

impl Brain {
    /// A sound's peak as heard, from the render loop's per-slot peaks (`take_view`, `Ask::Meters`).
    pub(super) fn layer_peak(&self, l: &Layer, s: usize, ii: bool, peaks: &[f32]) -> f32 {
        match self.out_slot_of(l) {
            Some(k) => peaks.get(SLOTS + k).copied().unwrap_or(0.0),
            None if l.is_midi_out() => 0.0,
            // Peaks are taken before a slot's level (`Engine::slot_pre_peak`): a sound
            // with its own chain is heard as the chain's output, which has its level.
            None => match self.inserts.get(&s) {
                Some(&(r, _)) if l.insert.is_some() => peaks.get(r).copied().unwrap_or(0.0),
                _ if l.muted(ii) => 0.0,
                _ => peaks.get(s).copied().unwrap_or(0.0) * 10f32.powf(l.level_db / 20.0),
            },
        }
    }

    /// The view, if anything changed since the last call. `peaks` are per slot; line and out peaks too.
    pub fn take_view(&mut self, h: &dyn Hosts, peaks: &[f32], line_peak: f32, out_peak: f32, force: bool) -> Option<View> {
        if !(self.changed || force) {
            return None;
        }
        let usb_peak = std::mem::take(&mut self.usb_peak);
        self.changed = false;
        let library = std::mem::take(&mut self.library_send).then(|| self.library.clone());
        let samples_view = self.desk.take_view(false);
        let board = (self.screen == "padboard").then(|| self.board_view());
        let wave = self.desk.take_wave(false);
        let lists = (&self.plugins, &self.presets, &self.effects);
        let lists_same = self.lists_sent.as_ref().is_some_and(|(a, b, c)| (a, b, c) == lists);
        if !lists_same {
            self.lists_sent = Some((self.plugins.clone(), self.presets.clone(), self.effects.clone()));
        }
        let step_fx = self.step_fx();
        let song = self.song();
        let ii = self.on_ii();
        let two = self.cur_step().is_some_and(|(st, _)| st.scene_ii);
        let mut layers = Vec::new();
        if let Some((ls, slots)) = self.cur_layers() {
            for (i, (l, &s)) in ls.iter().zip(slots).enumerate() {
                let status = match h.status(s) {
                    _ if l.is_midi_out() => "midi",
                    SlotStatus::Ok => "ok",
                    SlotStatus::Loading => "loading",
                    SlotStatus::Stopped => "stopped",
                    SlotStatus::Empty => "empty",
                };
                layers.push(LayerView {
                    name: self.device_name(l, s), // "Stage Piano 2": the device it plays on
                    plugin: l.plugin.clone(),
                    preset: if let Some(m) = &l.out {
                        m.label()
                    } else if i == self.selected {
                        self.preset.clone()
                    } else {
                        self.names.get(&s).cloned().unwrap_or_default()
                    },
                    lo: l.lo,
                    hi: l.hi,
                    transpose: l.transpose,
                    level_db: l.level_db,
                    mute: l.muted(ii),
                    in_ii: !two || !l.mute_ii,
                    in_i: !two || !l.mute,
                    solo: self.solo.contains(&solo_key(i, l, s)),
                    channel: l.channel,
                    status: status.into(),
                    peak: self.layer_peak(l, s, ii, peaks),
                    vel_lo: l.vel_lo,
                    vel_hi: l.vel_hi,
                    curve: l.curve.label().to_lowercase(),
                    sends: l.sends.iter().copied().chain((0..self.bus_count()).map(|r| l.rack_sends.get(r).copied().unwrap_or(0.0))).collect(),
                    insert: l.insert.as_ref().map(|_| self.inserts.get(&s).and_then(|(r, _)| self.insert_names.get(r)).cloned().unwrap_or_default()),
                    fx_plugins: l.fx_plugins.iter().map(|p| rig::proto::FxPluginView { plugin: p.plugin.clone(), on: !p.off }).collect(),
                    expression: l.expression,
                    sustain: l.sustain,
                    bend: l.bend,
                    modwheel: l.modwheel,
                    aftertouch: l.aftertouch,
                    modwheel_morph: l.has_morph_source(sounds::MorphSource::Wheel),
                    aftertouch_morph: l.has_morph_source(sounds::MorphSource::Aftertouch),
                    fade: l.fade,
                    panel: self.has_skin(&l.plugin) || self.has_own_panel(&l.plugin),
                    played_by: l.played_by(),
                    keyboard: self.keyboard_of(l),
                    input: l.input.clone(),
                    aux: l.aux,
                    aux_keys: l.aux_keys,
                    takes_audio: self.line_in_plugins.contains(&l.plugin),
                    audio_in: l.audio_in.map_or("", |v| v.as_str()).into(),
                    midi_out: l.out.as_ref().map(|m| self.midi_out_view(m)),
                    arp: l.arp.clone(),
                    scale: l.scale,
                    lock: self.lock_label(l),
                    lock_key: l.scale.as_ref().map(|k| self.lock_key(k).map_or("no key".into(), |k| format!("{} {}", rig::harmony::NAMES[k.tonic as usize], if k.minor { "minor" } else { "major" }))).unwrap_or_default(),
                    lock_notes: { let sn = self.snap_of(l); sn.allowed | sn.passing },
                    morphs: {
                        let mut v: Vec<String> = Vec::new();
                        for m in &l.morphs {
                            if !v.contains(&m.source.label()) {
                                v.push(m.source.label());
                            }
                        }
                        v.join(" ")
                    },
                });
            }
        }
        let here = self.step_id();
        let src = self.source();
        let shared_from = match (&here, &src, song) {
            (Some(h), Some(s), Some(song)) if h != s => Some(step_name(song, s)),
            _ => None,
        };
        let step = src.as_ref().and_then(|s| song.and_then(|song| self.loaded.get(&song.song_id)).and_then(|l| l.sounds.steps.get(s)));
        let same_as = here.as_ref().is_some_and(|h| song.and_then(|s| self.loaded.get(&s.song_id)).is_some_and(|l| l.sounds.same.contains_key(h) && !l.sounds.steps.contains_key(h)));
        let sound_steps: Vec<(usize, String)> = song
            .and_then(|s| self.loaded.get(&s.song_id).map(|l| (s, l)))
            .map(|(s, l)| {
                let mut seen: Vec<String> = Vec::new();
                let mut out = Vec::new();
                for (i, id) in Self::sequence(s).into_iter().enumerate() {
                    if l.sounds.steps.contains_key(&id) && !seen.contains(&id) {
                        out.push((i, step_name(s, &id)));
                        seen.push(id);
                    }
                }
                out
            })
            .unwrap_or_default();
        let scene = match step {
            Some(st) if st.scene_ii && self.scenes => 1 + self.scene_ii as u8,
            _ => 0,
        };
        let list = |v: &Vec<String>| if lists_same { Vec::new() } else { v.clone() };
        let view = View {
            song: self.pos.song,
            step: self.pos.step,
            shared_from,
            same_as,
            sound_steps,
            layers,
            selected: self.selected,
            s4: self.s4.as_ref().map(|p| p.view.clone()),
            panel: self.panel.as_ref().map(|p| PanelView { folder: p.folder.to_string_lossy().into_owned(), tab: p.tab, bank: self.page, params: p.params.clone() }),
            plugins_dir: self.paths.plugins.to_string_lossy().into_owned(),
            sections: self.sections.iter().map(|s| s.name.clone()).collect(),
            section: self.section,
            page: self.page,
            pages: self.pages,
            knobs: self.knobs.clone(),
            morphs: self.morph_views.clone(),
            morph_learn: if self.morph_learn_cc { "midi".into() } else { self.morph_learn.map_or(String::new(), |m| m.label()) },
            touched: self.touched,
            learning: self.learning.is_some(),
            dirty: self.dirty_since.is_some() || (self.save_mode != SaveMode::Auto && self.song().and_then(|s| self.loaded.get(&s.song_id)).is_some_and(|l| l.edited)),
            save_mode: self.save_mode,
            unsaved: self.unsaved_titles(),
            power: if self.power.powering_off() { 2 } else { self.power.is_open() as u8 },
            power_left: self.power_left,
            library,
            sound_preset: self.cur_step().and_then(|(st, _)| st.layers.get(self.selected)).and_then(|l| l.preset.as_ref()).map(|r| self.preset_link(rig::library::Kind::Sound, r)),
            step_preset: self.cur_step().and_then(|(st, _)| st.preset.as_ref()).map(|r| self.preset_link(rig::library::Kind::Step, r)),
            save_names: if self.layer_count() > 0 { vec![self.new_preset_name("sound"), self.new_preset_name("step")] } else { Vec::new() },
            samples: samples_view,
            board,
            wave,
            playhead: self.desk.playhead.and_then(|p| self.desk.preview_frame(p)),
            plugins: list(&self.plugins),
            presets: list(&self.presets),
            program: self.program,
            learning_cc: self.learning_cc,
            song_transpose: self.song_transpose(),
            song_gapless_off: self.song().and_then(|s| self.loaded.get(&s.song_id)).is_some_and(|l| !l.sounds.gapless),
            not_gapless: self.not_gapless(),
            expression_cc: self.expression_cc,
            expression: self.expression,
            expression_learning: self.expression_learning,
            rotary_fast: self.rotary_fast,
            scene,
            lists_same,
            tempo_tapped: self.tapped_bpm(),
            pedals: self
                .pedals
                .bindings
                .iter()
                .map(|b| match b.hold {
                    Some(hold) => format!("{}: {}, hold: {}", msg_name(b.msg), b.tap.label(), hold.label()),
                    None => format!("{}: {}", msg_name(b.msg), b.tap.label()),
                })
                .collect(),
            pedal_learning: self.pedals.learning.map(|a| a.label().to_string()),
            eq: self.eq.to_vec(),
            hpf_hz: self.hpf_hz,
            mono: self.mono.name().into(),
            reverb_on: step_fx.reverb,
            delay_on: step_fx.delay,
            reverb_db: step_fx.units.reverb_db,
            reverb_decay: step_fx.units.reverb_decay,
            delay_db: step_fx.units.delay_db,
            delay_note: step_fx.units.delay_note.label().to_string(),
            delay_ms: step_fx.units.delay_note.ms(song.and_then(|s| s.tempo)),
            delay_feedback: step_fx.units.delay_feedback,
            line_db: self.line_db,
            limiter: self.limiter,
            boost_db: self.boost_db,
            light: self.light,
            text_size: self.text_size,
            hide_help: self.hide_help,
            scenes: self.scenes,
            clock_out: self.clock_out,
            footswitch_reversed: self.footswitch_reversed,
            chord_detect: self.chord_detect,
            pads: self.pads_view(),
            heard_key: self.harmony_view().1,
            step_tempo: self.step_tempo().as_str().into(),
            follow: self.follow_label().into(),
            tempo_followed: self.followed_bpm().unwrap_or(0.0),
            tempo_source: self.tempo_source.as_str().into(),
            tempo_source_label: self.tempo_source.label().into(),
            chord: self.harmony_view().2,
            keys_as_aux: self.keys_as_aux(),
            // No keys of its own (`MidiState::keyless`): nothing to swap, so the top bar's KEYS
            // key doesn't show "AUX" for a keyboard that is simply the keys.
            keybed_aux: self.midi.keybed_aux() && !self.midi.keyless,
            keybed_auto: self.midi.main_keyboard() && !self.midi.keyless,
            aux_device: self.midi.aux_device.clone(),
            aux_channel: self.midi.aux_channel,
            aux_present: self.aux_present(),
            has_aux: self.cur_layers().is_some_and(|(ls, _)| ls.iter().any(|l| l.aux)),
            midi_devices: self.midi_devices_view(),
            midi_missing: self.midi_missing(),
            follow_pc: self.midi.follow_pc,
            simple: self.simple,
            notes: self.notes_on(),
            play_fx: self.play_fx && self.screen == "play",
            browse: self.browse.map(|i| self.presets.get(i as usize).cloned().unwrap_or_else(|| format!("Preset {}", i + 1))),
            trying: self.trying_view(),
            patches: self.patches_view(),
            keybed_octave: self.keybed_oct,
            keys_down: crate::zone::notes_of(self.keys_down),
            limit_db: self.limit_db,
            mix_peak: self.mix.mix_peak,
            fx_peaks: self.mix.fx_peaks.to_vec(),
            spectrum: self.mix.spectrum.clone(),
            line_peak,
            out_peak,
            voice_in: self.voice_in.as_str().into(),
            usb_audio: self.usb_audio.clone(),
            usb_peak,
            // On the scratch step the screen always says so: whatever else it reports comes after.
            message: match (&self.scratch, self.message.as_str()) {
                (Some(_), m) if !m.starts_with(scratch::SCRATCH_MSG) => if m.is_empty() { scratch::SCRATCH_MSG.to_string() } else { format!("{} · {m}", scratch::SCRATCH_MSG) },
                _ => self.message.clone(),
            },
            screen: self.screen_ask.clone(),
            screen_seq: self.screen_seq,
            section_rgb: (0..self.sections.len()).map(|i| self.section_rgb(i)).collect(),
            units: self.unit_views(),
            fx_pedals: self.pedal_board(),
            board_bus: self.fx_bus,
            buses: self.bus_views(peaks),
            perform: self.perform.clone(),
            pinned: (1..=PERFORM_KNOBS as u8)
                .map(|k| {
                    let here = self.knob_param(k);
                    step.and_then(|st| st.perform_knob(k as usize - 1)).is_some_and(|p| p.layer == self.selected && Some(p.param as usize) == here)
                })
                .collect(),
            quick: (1..=PERFORM_KNOBS as u8)
                .map(|k| {
                    let here = self.knob_param(k);
                    self.quick_on && here.is_some() && self.sel_layer().and_then(|l| l.quick_param(k as usize - 1)).map(|p| p as usize) == here
                })
                .collect(),
            mem_free_mb: self.mem_free,
            dropouts: self.dropouts,
            dropout_recent: self.dropout_at.is_some(),
            load_pct: self.load_pct,
            late: self.late_heard.iter().sum(),
            late_total: self.late.iter().sum(),
            late_recent: self.late_at.is_some(),
            step_heavy_pct: self.heavy_key().map_or(0, |k| self.heavy.pct(&k)),
            late_who: self.late_who.clone(),
            engine_stats: self.stats_sheet.as_ref().and_then(|s| s.view.clone()),
            levels: self.levels_view(),
            levels_measured: self.levels_measured(),
            levels_pending: !self.levels.proposed.is_empty(),
            arp_midi: self.arp_midi_view(),
            arp_held: self.arp_held,
            shift: self.shift,
            song_grid: song.and_then(|s| self.loaded.get(&s.song_id)).is_some_and(|l| l.sounds.timing == sounds::Timing::Grid),
            song_swing: song.and_then(|s| self.loaded.get(&s.song_id)).map_or(50.0, |l| l.sounds.swing),
            racks: self.rack_names.clone(),
            editing_rack: self.editing_rack,
            editing_insert: self.editing_insert,
            editing_fx: self.editing_fx,
            effects: list(&self.effects),
            has_rack_plugin: self.devtab.rack_name().is_some_and(|r| self.devtab.installed(&self.paths.plugins, r)),
            sequencer: self.sequencer,
            parts: self.parts_view(),
        };
        self.midi.rx = [false; crate::midiout::MAX_PORTS];
        self.midi.tx = [false; crate::midiout::MAX_PORTS];
        Some(view)
    }

    /// For the view's level meters: something plays, so views keep coming.
    pub fn touch(&mut self) {
        self.changed = true;
    }
}
