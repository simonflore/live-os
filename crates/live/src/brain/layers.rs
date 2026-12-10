// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A step's sounds: adding, removing, swapping the plugin, zone, level, program.

use super::*;

impl Brain {
    pub(super) fn add_layer(&mut self, plugin: &str, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.add_layer_as(Layer::new(plugin), false, h, o)
    }

    /// `add_layer` with `layer`'s settings; with `keep_state` it starts with `layer`'s sound
    /// (a preset), else with the plugin's default or what its device holds.
    pub(super) fn add_layer_as(&mut self, mut layer: Layer, keep_state: bool, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.editing_rack = None;
        self.editing_insert = false;
        let plugin = layer.plugin.clone();
        let plugin = plugin.as_str();
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        let Some(step) = self.target_step() else { return };
        layer.device = None;
        let taken = self.loaded.get(&g).and_then(|l| l.sounds.steps.get(&step)).map(|st| st.layers.clone()).unwrap_or_default();
        let first = if keep_state { layer.state.clone() } else { PluginState::default() };
        match self.free_device(plugin, &first, &taken, h) {
            Err(e) => {
                self.message = e;
                return;
            }
            Ok(Some(d)) => {
                // It starts as the device sounds now; the step owns that from here.
                layer.device = Some(d);
                let s = self.device_slot[d as usize];
                self.read_back(s, h);
                if keep_state {
                    self.give_device(s, &layer.state, h);
                } else if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                    layer.state = state;
                }
                self.device_owner.insert(s, (g.clone(), step.clone()));
            }
            Ok(None) => {}
        }
        let on_step: Vec<usize> = self.loaded.get(&g).and_then(|l| l.slots.get(&step)).cloned().unwrap_or_default();
        let Some(slot) = self.instantiate(&layer, &on_step, h) else { return };
        let l = self.loaded.get_mut(&g).expect("current song is loaded");
        l.sounds.steps.entry(step.clone()).or_default().layers.push(layer);
        let slots = l.slots.entry(step.clone()).or_default();
        slots.push(slot);
        self.selected = slots.len() - 1;
        self.page = 0;
        self.message = format!("{} loading", sounds::short_name(plugin));
        self.loading_msg = Some(slot);
        self.mark = Mark::Step;
        self.edited();
        self.apply(h, o);
    }

    pub(super) fn remove_layer(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.editing_rack.take().is_some() || std::mem::take(&mut self.editing_insert) {
            return; // a rack's page was showing: nothing of the step's to remove
        }
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        let Some(src) = self.source() else { return };
        let sel = self.selected;
        let l = self.loaded.get_mut(&g).expect("current song is loaded");
        let (Some(st), Some(slots)) = (l.sounds.steps.get_mut(&src), l.slots.get_mut(&src)) else { return };
        if sel >= st.layers.len() {
            return;
        }
        st.remove_layer(sel);
        let s = slots.remove(sel);
        if self.drop_slot(s, h) {
            o.render(ToRender::Silence { slot: s as u8 });
        }
        self.mark = Mark::Step;
        self.edited();
        self.apply(h, o);
    }

    pub(super) fn set_plugin(&mut self, plugin: &str, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.editing_rack = None;
        self.editing_insert = false;
        let Some(s) = self.layer_slot() else {
            return self.add_layer(plugin, h, o);
        };
        if self.is_device(s) || self.devtab.kind(plugin).is_some() {
            // To or from a device: the layer is replaced, keeping where and how it plays.
            let Some(old) = self.cur_layers().and_then(|(l, _)| l.get(self.selected).cloned()) else { return };
            self.remove_layer(h, o);
            let before = self.cur_layers().map_or(0, |(l, _)| l.len());
            self.add_layer(plugin, h, o);
            if self.cur_layers().map_or(0, |(l, _)| l.len()) > before {
                self.edit_layer(o, |l| {
                    (l.lo, l.hi, l.transpose, l.level_db, l.mute, l.mute_ii) = (old.lo, old.hi, old.transpose, old.level_db, old.mute, old.mute_ii);
                    (l.vel_lo, l.vel_hi, l.curve) = (old.vel_lo, old.vel_hi, old.curve);
                });
            }
            return;
        }
        let mut fresh = None;
        if let Some(l) = self.sel_layer_mut() {
            let keep = (l.lo, l.hi, l.transpose, l.level_db, l.mute, l.mute_ii);
            *l = Layer::new(plugin);
            (l.lo, l.hi, l.transpose, l.level_db, l.mute, l.mute_ii) = keep;
            fresh = Some(l.clone());
        }
        let Some(fresh) = fresh else { return };
        if self.refs(s) > 1 {
            // Other steps keep the old sound; this one starts the new plugin on a slot of its own.
            let Some(own) = self.start_slot(&fresh, h) else { return };
            let (g, src, sel) = (self.song().map(|x| x.song_id.clone()), self.source(), self.selected);
            if let Some(v) = g.zip(src).and_then(|(g, src)| self.loaded.get_mut(&g)?.slots.get_mut(&src)) {
                v[sel] = own;
            }
        } else {
            o.render(ToRender::Silence { slot: s as u8 });
            self.assign(h, s, plugin, &PluginState::default());
            self.names.remove(&s);
            self.shapes.insert(s, (plugin.to_string(), PluginState::default()));
        }
        self.sections_for = None;
        self.message = format!("{} loading", sounds::short_name(plugin));
        self.loading_msg = self.layer_slot();
        self.page = 0;
        self.edited();
        self.apply(h, o);
    }

    pub(super) fn sel_layer_mut(&mut self) -> Option<&mut Layer> {
        let g = self.song()?.song_id.clone();
        let src = self.source()?;
        let sel = self.selected;
        self.loaded.get_mut(&g)?.sounds.steps.get_mut(&src)?.layers.get_mut(sel)
    }

    pub(super) fn edit_layer(&mut self, o: &mut dyn Out, f: impl FnOnce(&mut Layer)) {
        let Some(s) = self.layer_slot() else { return };
        let Some(l) = self.sel_layer_mut() else { return };
        let before = (l.lo, l.hi, l.transpose);
        let was = l.clone();
        f(l);
        let layer = l.clone();
        // A mute is the step's business: the sound itself is as its preset has it.
        if (Layer { mute: layer.mute, mute_ii: layer.mute_ii, ..was }) == layer {
            self.mark = Mark::Step;
        }
        if layer.is_midi_out() {
            // Its slot, zone and target are worked out with the step's other MIDI out layers;
            // a held note ends where it started (the routers and `midiout::Outs` keep it).
            self.refresh_midi(o);
            self.edited();
            return;
        }
        let zone = self.zone_of(&layer);
        // Held notes are cut only when the keys or the transpose changed, compared as the layer
        // has them (the zone's transpose adds the song's, which a level or a mute leaves alone).
        if before != (layer.lo, layer.hi, layer.transpose) {
            o.render(ToRender::Silence { slot: s as u8 });
        }
        o.render(ToRender::Zone { slot: s as u8, zone });
        o.render(ToRender::Arp { slot: s as u8, arp: layer.arp.as_ref().map(|a| a.settings()) });
        self.route(s, &layer, o);
        self.pad_lights(o);
        self.edited();
    }

    /// `edit_layer` on the sound at `layer` in the step; the selection stays where it was.
    pub(super) fn edit_layer_at(&mut self, layer: usize, o: &mut dyn Out, f: impl FnOnce(&mut Layer)) {
        if layer >= self.cur_layers().map_or(0, |(l, _)| l.len()) {
            return;
        }
        let sel = std::mem::replace(&mut self.selected, layer);
        self.edit_layer(o, f);
        self.selected = sel;
    }

    pub(super) fn set_zone(&mut self, lo: u8, hi: u8, o: &mut dyn Out) {
        let (lo, hi) = (lo.min(hi).min(127), hi.max(lo).min(127));
        self.edit_layer(o, |l| {
            l.lo = lo;
            l.hi = hi;
        });
    }

    pub(super) fn step_program(&mut self, delta: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(s) = self.sel_slot() else { return };
        let Some(Resp::Info { num_programs, program, .. }) = h.call(s, Req::Info) else { return };
        if num_programs <= 0 {
            self.message = "This plugin has no presets to step through".into();
            return;
        }
        let i = (program + delta).rem_euclid(num_programs);
        self.set_program(i, h, o);
    }

    pub(super) fn set_program(&mut self, index: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(s) = self.edit_slot(h, o) else { return };
        if let Some(Resp::Ok) = h.call(s, Req::SetProgram { index }) {
            self.edited();
            self.refresh(h);
            self.pad_lights(o);
        }
    }
}
