// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The FX: the step's reverb and delay, the racks, a sound's own chain, and their units.

use super::*;

impl Brain {
    /// Starts the FX racks (`Global::racks`) with their units, when the table has a rack plugin
    /// and it is installed.
    pub(super) fn start_racks(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(rack) = self.devtab.rack_name().map(str::to_string) else { return };
        if !self.devtab.installed(&self.paths.plugins, &rack) {
            return;
        }
        for r in 0..self.racks_cfg.len() {
            let state = fxunits::clean_state();
            let Some(s) = self.free_slot() else {
                self.message = "No free slot for the FX racks".into();
                break;
            };
            self.used[s] = true;
            self.assign(h, s, &rack, &state);
            h.remember(s, &state);
            self.set_input(s, Some((FX_UNITS + r) as u8), o);
            self.rack_slot.push(s);
            self.rack_given.push(state);
        }
        self.rack_names = vec![String::new(); self.rack_slot.len()];
    }

    /// Slot `s` runs an FX rack.
    pub(super) fn is_rack(&self, s: usize) -> bool {
        self.rack_slot.contains(&s) || self.is_rack_extra(s)
    }

    /// What each rack's units are, read from their Type parameters.
    pub(super) fn read_rack_names(&mut self, h: &mut dyn Hosts) {
        for (r, &s) in self.rack_slot.iter().enumerate() {
            if h.status(s) != SlotStatus::Ok {
                continue;
            }
            let Some(Resp::Params { params }) = h.call(s, Req::Params { first: 0, count: (sounds::RACK_UNITS * sounds::RACK_PER_UNIT) as i32 }) else { continue };
            let on: Vec<String> = params.iter().step_by(sounds::RACK_PER_UNIT).map(|p| fxunits::by_name(&p.display).map_or(p.display.clone(), |i| fxunits::TYPES[i].label.to_string())).filter(|d| !d.is_empty() && d != "Off").collect();
            self.rack_names[r] = on.join(" · ");
            self.unit_kinds.insert(s, fxunits::unit_types(&params.iter().map(|p| p.value).collect::<Vec<f32>>()));
        }
    }

    /// Writes the racks' units into the global settings.
    pub(super) fn save_racks(&mut self, h: &mut dyn Hosts) {
        for (r, &s) in self.rack_slot.clone().iter().enumerate() {
            if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                h.remember(s, &state);
                self.racks_cfg[r] = state;
            }
        }
        self.rack_dirty = false;
        self.save_global();
    }

    /// Starts the sound on slot `s` its own chain with `state`'s units, or gives the chain it
    /// has those units if it holds others. When an existing chain is still ringing with another
    /// sound, it is moved to `bus_tails` to ring out and a fresh chain takes `state` (when a
    /// slot and bus are free), avoiding an in-place SetState glitch on Own FX.
    pub(super) fn give_insert(&mut self, s: usize, state: &PluginState, h: &mut dyn Hosts, o: &mut dyn Out) {
        let mut state = state.clone();
        fxunits::with_clocks(&mut state); // a chain given before keeps no Clock of its old units
        let state = &state;
        if let Some(&(r, bus)) = self.inserts.get(&s) {
            if self.inputs.get().get(r).copied().flatten() != Some(bus as u8) {
                self.set_input(r, Some(bus as u8), o);
            }
            if self.insert_given.get(&r) != Some(state) {
                let now = Instant::now();
                let ringing = self.keys_held & 1 << s != 0 || self.sounding(s, now) || self.sounding(r, now);
                if ringing && self.retire_ringing_insert(s, r, bus, now) {
                    // Retired the ringing insert to `bus_tails`; fall through to start a fresh one.
                } else {
                    h.remember(r, state); // first: a host restarted mid-call comes back with this sound
                    if h.call(r, Req::SetState { state: state.clone() }) == Some(Resp::Ok) {
                        self.insert_given.insert(r, state.clone());
                        self.read_insert_name(r, h);
                    }
                    return;
                }
            } else {
                return;
            }
        }
        let taken = self.chain_buses_taken();
        let (Some(r), Some(bus)) = (self.slot_for_sound(h), CHAIN_BUSES.clone().find(|b| !taken.contains(b))) else {
            self.message = "No room for another sound's own effects".into();
            return;
        };
        let Some(rack) = self.devtab.rack_name().map(str::to_string) else {
            self.message = "No FX rack plugin (devices.json)".into();
            return;
        };
        self.used[r] = true;
        self.assign(h, r, &rack, state);
        h.remember(r, state);
        self.set_input(r, Some(bus as u8), o);
        self.inserts.insert(s, (r, bus));
        self.insert_given.insert(r, state.clone());
        self.insert_names.insert(r, String::new());
        self.insert_at.insert(r, Instant::now());
        self.unit_kinds.remove(&r);
    }

    /// Moves a still-ringing Own FX insert on slot `r` (bus `bus`) into `bus_tails` so its tail
    /// finishes cleanly while a fresh host takes `s`'s new chain. Returns false if no free slot or
    /// chain bus exists to replace it (caller falls back to in-place SetState).
    fn retire_ringing_insert(&mut self, s: usize, r: usize, bus: usize, now: Instant) -> bool {
        let Some(rack) = self.devtab.rack_name().map(str::to_string) else { return false };
        let taken = self.chain_buses_taken();
        if self.free_slot().is_none() || !CHAIN_BUSES.clone().any(|b| !taken.contains(&b)) {
            return false;
        }
        let given = self.insert_given.remove(&r).unwrap_or_else(fxunits::clean_state);
        self.inserts.remove(&s);
        self.insert_at.remove(&r);
        self.insert_names.remove(&r);
        self.unit_kinds.remove(&r);
        self.bus_tails.push((fxplugins::FxHost { slot: r, bus, plugin: rack, given }, now + BUS_TAIL));
        true
    }

    /// Preloads the Own FX insert of idle slot `s` ahead of a transition (`ready_ahead`) so the
    /// host is already running and loaded before the player steps onto the song. Its input bus
    /// and silence are applied on the next `quiet_idle` (and `apply`).
    pub(super) fn preload_insert(&mut self, s: usize, state: &PluginState, h: &mut dyn Hosts) {
        let Some(rack) = self.devtab.rack_name().map(str::to_string) else { return };
        if !self.devtab.installed(&self.paths.plugins, &rack) {
            return;
        }
        let mut state = state.clone();
        fxunits::with_clocks(&mut state);
        if let Some(&(r, _)) = self.inserts.get(&s) {
            if self.insert_given.get(&r) != Some(&state) && h.status(r) == SlotStatus::Ok {
                h.remember(r, &state);
                if h.call(r, Req::SetState { state: state.clone() }) == Some(Resp::Ok) {
                    self.insert_given.insert(r, state);
                    self.read_insert_name(r, h);
                }
            }
            return;
        }
        // Leave headroom for instruments and spares.
        let free = (0..NO_SLOT).filter(|&x| !self.used[x]).count();
        if free <= 2 || !self.room_for(&rack, h) {
            return;
        }
        let taken = self.chain_buses_taken();
        let (Some(r), Some(bus)) = (self.free_slot(), CHAIN_BUSES.clone().find(|b| !taken.contains(b))) else {
            return;
        };
        self.used[r] = true;
        self.assign(h, r, &rack, &state);
        h.remember(r, &state);
        self.inserts.insert(s, (r, bus));
        self.insert_given.insert(r, state);
        self.insert_names.insert(r, String::new());
        self.insert_at.insert(r, Instant::now());
        self.unit_kinds.remove(&r);
    }

    /// Chain `r`'s units as read (`read_insert_name`) against those it was given: not them, it is
    /// read again at the next poll, and given its sound again once `CHAIN_RECHECK` has gone by
    /// (a host still loading answers with the plugin's defaults for a moment). Seen 16 Dec 2026
    /// (Domino to Insomnia): chains that came up on slots just let go by second pianos stayed
    /// without units and silent for over a minute. Only a chain given as parameters can be told.
    pub(super) fn check_insert(&mut self, r: usize, h: &mut dyn Hosts, now: Instant) {
        let Some(given) = self.insert_given.get(&r).filter(|g| g.chunk.is_none() && !g.params.is_empty()) else { return };
        let mut values = vec![0.0; sounds::RACK_UNITS * sounds::RACK_PER_UNIT];
        for &(i, v) in &given.params {
            if let Some(x) = values.get_mut(i as usize) {
                *x = v;
            }
        }
        let want = fxunits::unit_types(&values);
        if self.unit_kinds.get(&r).is_some_and(|k| *k == want) {
            self.insert_at.remove(&r);
            return;
        }
        let seen = self.unit_kinds.remove(&r); // read again at the next poll
        let since = *self.insert_at.entry(r).or_insert(now);
        if now.saturating_duration_since(since) < CHAIN_RECHECK {
            return;
        }
        let given = given.clone();
        eprintln!("lived brain: slot {r}: its chain plays units {seen:?}, not {want:?}: given them again");
        h.remember(r, &given);
        if h.call(r, Req::SetState { state: given }) == Some(Resp::Ok) {
            self.read_insert_name(r, h);
        }
        self.insert_at.insert(r, now);
    }

    /// What a chain's units are, read from their Type parameters.
    pub(super) fn read_insert_name(&mut self, r: usize, h: &mut dyn Hosts) {
        if let Some(Resp::Params { params }) = h.call(r, Req::Params { first: 0, count: (sounds::RACK_UNITS * sounds::RACK_PER_UNIT) as i32 }) {
            let on: Vec<String> = params.iter().step_by(sounds::RACK_PER_UNIT).map(|p| fxunits::by_name(&p.display).map_or(p.display.clone(), |i| fxunits::TYPES[i].label.to_string())).filter(|d| !d.is_empty() && d != "Off").collect();
            self.insert_names.insert(r, on.join(" · "));
            self.unit_kinds.insert(r, fxunits::unit_types(&params.iter().map(|p| p.value).collect::<Vec<f32>>()));
        }
    }

    /// Slot `s` runs a sound's own chain.
    pub(super) fn is_insert(&self, s: usize) -> bool {
        self.inserts.values().any(|&(r, _)| r == s)
    }

    /// A layer's sends as the engine takes them: after its level, the racks' after the units'.
    pub(super) fn sends_of(l: &Layer) -> [f32; SENDS] {
        let g = l.gain();
        std::array::from_fn(|i| if i < FX_UNITS { l.sends[i] } else if i < FX_UNITS + sounds::MAX_RACKS { l.rack_sends.get(i - FX_UNITS).copied().unwrap_or(0.0) } else { 0.0 } * g)
    }

    /// The FX units as they are set, the delay timed to this song's tempo.
    pub(super) fn render_fx(&self, o: &mut dyn Out) {
        let v = self.fx_values();
        self.fx_sent.set(Some(v));
        o.render(ToRender::Fx { reverb_gain: v[0], reverb_decay: v[1], delay_gain: v[2], delay_ms: v[3], delay_feedback: v[4] });
    }

    /// The current step's shared FX (the step whose sounds play here); clean when it has none.
    pub(super) fn step_fx(&self) -> sounds::StepFx {
        self.cur_step().map(|(st, _)| st.fx.clone()).unwrap_or_default()
    }

    /// Changes the current step's shared FX (those of the step whose sounds play here).
    pub(super) fn edit_step_fx(&mut self, f: impl FnOnce(&mut sounds::StepFx)) {
        let Some(st) = self.own_step_mut() else { return };
        f(&mut st.fx);
        self.mark = Mark::Step;
        self.edited();
    }

    /// The racks get the current step's units, where they hold others.
    /// At a move, a rack that sounds which left still ring into takes its spare instead, and
    /// rings out with them (`swap_rack`).
    pub(super) fn give_racks(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let fx = self.step_fx();
        let mut changed = false;
        for (r, &s) in self.rack_slot.clone().iter().enumerate() {
            let want = Self::rack_want(&fx, r);
            if self.rack_given.get(r) != Some(&want) {
                if !self.leaving.is_empty() && self.swap_rack(r, &want, h, o) {
                    changed = true;
                    continue;
                }
                // A host still loading gets the step's units once it is up (`poll_hosts`).
                if h.status(s) == SlotStatus::Ok {
                    self.pending_state.remove(&s);
                    changed |= self.hand_rack(r, s, want, h);
                } else {
                    h.remember(s, &want); // a host restarted meanwhile comes back with these
                    self.pending_state.insert(s, want);
                }
            }
        }
        if changed {
            self.read_rack_names(h);
        }
    }

    /// Hands rack `r` (on slot `s`) the units `want`; true when it took them.
    pub(super) fn hand_rack(&mut self, r: usize, s: usize, want: PluginState, h: &mut dyn Hosts) -> bool {
        h.remember(s, &want); // first: a host restarted mid-call comes back with this sound
        if h.call(s, Req::SetState { state: want.clone() }) != Some(Resp::Ok) {
            return false;
        }
        if let Some(g) = self.rack_given.get_mut(r) {
            *g = want;
        }
        if self.editing_rack == Some(r) {
            self.sections_for = None;
        }
        true
    }

    pub(super) fn set_fx(&mut self, unit: u8, param: &str, delta: f32, o: &mut dyn Out) {
        let known = matches!((unit, param), (0 | 1, "on") | (0 | 1, "level") | (0, "decay") | (1, "time") | (1, "feedback"));
        if !known {
            return;
        }
        self.edit_step_fx(|sf| {
            let f = &mut sf.units;
            match (unit, param) {
                (0, "on") => sf.reverb = !sf.reverb,
                (1, "on") => sf.delay = !sf.delay,
                (0, "level") => f.reverb_db = (f.reverb_db + delta).clamp(-40.0, 6.0),
                (1, "level") => f.delay_db = (f.delay_db + delta).clamp(-40.0, 6.0),
                (0, "decay") => f.reverb_decay = ((f.reverb_decay + delta * 0.1) * 10.0).round().clamp(0.0, 10.0) / 10.0,
                (1, "time") => f.delay_note = f.delay_note.step(delta.signum() as i32),
                (1, "feedback") => f.delay_feedback = ((f.delay_feedback + delta * 0.1) * 20.0).round().clamp(0.0, 18.0) / 20.0,
                _ => {}
            }
            // Turning a unit's level or settings means using it.
            if param != "on" {
                if unit == 0 {
                    sf.reverb = true;
                } else {
                    sf.delay = true;
                }
            }
        });
        self.render_fx(o);
    }

    /// Every step of the current song gets this step's shared FX.
    pub(super) fn fx_to_song(&mut self, o: &mut dyn Out) {
        let fx = self.step_fx();
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        if let Some(l) = self.loaded.get_mut(&g) {
            for st in l.sounds.steps.values_mut() {
                st.fx = fx.clone();
            }
        }
        self.edited();
        self.message = "FX on every step of this song".into();
        self.render_fx(o);
    }

    /// The chain's units for the view.
    pub(super) fn unit_views(&self) -> Vec<rig::proto::UnitView> {
        if self.chain_types.is_empty() {
            return Vec::new();
        }
        let kept = self.kept();
        self.chain_types.iter().zip(kept).map(|(&t, k)| rig::proto::UnitView { kind: if t == 0 { k } else { t as u16 }, on: t != 0 }).collect()
    }

    /// Section `i`'s colour: a chain's unit in its family's, anything else by its name.
    pub(super) fn section_rgb(&self, i: usize) -> [u8; 3] {
        match self.unit_views().get(i) {
            Some(u) => {
                let c = fxunits::FAMILIES[fxunits::TYPES[(u.kind as usize).min(fxunits::TYPES.len() - 1)].family as usize].rgb;
                if u.on { c } else { [c[0] / 3, c[1] / 3, c[2] / 3] }
            }
            None => self.sections.get(i).map_or([0, 0, 0], |s| section_colour(&s.name)),
        }
    }

    /// After a chain's unit types changed: its sections again (the knobs its units use), with
    /// unit `unit` on the Q-Links.
    pub(super) fn after_unit_change(&mut self, s: usize, unit: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.after_edit(s, h);
        self.sections_for = None;
        self.refresh(h);
        self.section = unit.min(self.sections.len().saturating_sub(1));
        self.page = 0;
        self.refresh(h);
        self.pad_lights(o);
        self.changed = true;
    }

    /// Unit `unit` of the chain the Sound page edits becomes type `kind` (0: Off, and no longer
    /// bypassed either).
    pub(super) fn fx_type(&mut self, unit: usize, kind: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        if unit >= fxunits::UNITS || kind >= fxunits::TYPES.len() || !(self.editing_rack.is_some() || self.editing_insert) {
            return;
        }
        let Some(s) = self.edit_slot(h, o) else { return };
        h.call(s, Req::SetParam { index: (unit * fxunits::PER_UNIT) as i32, value: fxunits::type_value(kind) });
        let mut kept = self.kept();
        kept[unit] = 0;
        self.set_kept(kept);
        self.message = if kind == 0 { format!("Unit {} removed", unit + 1) } else { fxunits::TYPES[kind].label.to_string() };
        self.after_unit_change(s, unit, h, o);
    }

    /// Unit `unit` bypassed (Off in the chain, its type kept), or on again.
    pub(super) fn fx_bypass(&mut self, unit: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(&t) = self.chain_types.get(unit) else { return };
        let mut kept = self.kept();
        let to = match (t, kept[unit]) {
            (0, 0) => return, // nothing there
            (0, k) => {
                kept[unit] = 0;
                k as usize
            }
            (t, _) => {
                kept[unit] = t as u16;
                0
            }
        };
        let Some(s) = self.edit_slot(h, o) else { return };
        h.call(s, Req::SetParam { index: (unit * fxunits::PER_UNIT) as i32, value: fxunits::type_value(to) });
        self.set_kept(kept);
        self.message = format!("{} {}", fxunits::TYPES[if to == 0 { t } else { to }].label, if to == 0 { "bypassed" } else { "on" });
        self.after_unit_change(s, unit, h, o);
    }

    /// Unit `unit` swaps with the next or previous unit in use (its type, knobs and bypass).
    pub(super) fn fx_move(&mut self, unit: usize, delta: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let views = self.unit_views();
        let used: Vec<usize> = (0..views.len()).filter(|&u| views[u].kind != 0).collect();
        let Some(at) = used.iter().position(|&u| u == unit) else { return };
        let Some(&other) = used.get((at as i32 + delta.signum()) as usize).filter(|_| at as i32 + delta.signum() >= 0) else { return };
        let Some(s) = self.edit_slot(h, o) else { return };
        let n = fxunits::PER_UNIT;
        let read = |h: &mut dyn Hosts, u: usize| match h.call(s, Req::Params { first: (u * n) as i32, count: n as i32 }) {
            Some(Resp::Params { params }) => params.into_iter().map(|p| p.value).collect::<Vec<f32>>(),
            _ => Vec::new(),
        };
        let (a, b) = (read(h, unit), read(h, other));
        if a.len() != n || b.len() != n {
            return;
        }
        // The Type first, so the knobs land on the type they belong to.
        for (u, vals) in [(unit, &b), (other, &a)] {
            for (i, v) in vals.iter().enumerate() {
                h.call(s, Req::SetParam { index: (u * n + i) as i32, value: *v });
            }
        }
        // Their Clocks too, where the rack plugin has them (from 2026-12-13).
        let clock = |h: &mut dyn Hosts, u: usize| match h.call(s, Req::Params { first: (sounds::RACK_CLOCKS + u) as i32, count: 1 }) {
            Some(Resp::Params { params }) => params.first().map(|p| p.value),
            _ => None,
        };
        if let (Some(ca), Some(cb)) = (clock(h, unit), clock(h, other)) {
            if ca != cb {
                h.call(s, Req::SetParam { index: (sounds::RACK_CLOCKS + unit) as i32, value: cb });
                h.call(s, Req::SetParam { index: (sounds::RACK_CLOCKS + other) as i32, value: ca });
            }
        }
        let mut kept = self.kept();
        kept.swap(unit, other);
        self.set_kept(kept);
        self.after_unit_change(s, other, h, o);
    }
}
