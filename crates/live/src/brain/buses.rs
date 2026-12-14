// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The effects boards: a sound's chain and the shared sends after the reverb and the delay.
//!
//! Ours (2026-12-13, "one board everywhere"): every chain is a row of pedals, the FX rack
//! plugin's units and effect plugins alike. A shared send (send 3 is bus 0) plays its rack's
//! units when the FX rack plugin is installed, then its effect plugins in order, each in a host
//! of its own that takes the stage before it as its audio in. Without the rack plugin its first
//! effect plugin takes the send itself, so a player without it has shared FX too.

use super::*;
use rig::proto::{BusView, PedalView};

impl Brain {
    /// The shared sends after the reverb and the delay: the racks, at least `sounds::BUSES`.
    pub(super) fn bus_count(&self) -> usize {
        self.rack_slot.len().max(sounds::BUSES).min(sounds::MAX_RACKS)
    }

    /// Slot `s` runs one of a shared send's FX plugins.
    pub(super) fn is_bus_host(&self, s: usize) -> bool {
        self.bus_hosts.iter().flatten().flatten().any(|x| x.slot == s)
    }

    /// Something plays on shared send `r`: its rack, or one of its effect plugins that is on.
    pub(super) fn bus_live(&self, r: usize) -> bool {
        self.rack_slot.get(r).is_some() || !self.bus_chain(r).is_empty()
    }

    /// The FX plugin hosts shared send `r` plays through now (not off), in order: (slot, bus).
    /// Empty while its hosts do not match its plugins yet.
    pub(super) fn bus_chain(&self, r: usize) -> Vec<(usize, usize)> {
        let want = self.step_fx().bus_plugins.get(r).cloned().unwrap_or_default();
        let Some(hosts) = self.bus_hosts.get(r) else { return Vec::new() };
        if hosts.len() != want.len() || hosts.iter().zip(&want).any(|(x, w)| x.as_ref().is_some_and(|x| x.plugin != w.plugin)) {
            return Vec::new();
        }
        hosts.iter().zip(&want).filter(|(_, w)| !w.off).filter_map(|(x, _)| x.as_ref().map(|x| (x.slot, x.bus))).collect()
    }

    /// Starts, keeps or stops each shared send's FX plugin hosts so they are the current step's,
    /// then routes the sends through them.
    pub(super) fn give_bus_plugins(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let fx = self.step_fx();
        let n = self.bus_count().max(self.bus_hosts.len());
        self.bus_hosts.resize(n, Vec::new());
        let live_before: Vec<bool> = (0..n).map(|r| self.bus_live(r)).collect();
        let at = Instant::now();
        let until = at + BUS_TAIL;
        for r in 0..n {
            let want = fx.bus_plugins.get(r).cloned().unwrap_or_default();
            let mut had: Vec<fxplugins::FxHost> = std::mem::take(&mut self.bus_hosts[r]).into_iter().flatten().collect();
            // A plugin still ringing out from a step before is taken back as it is.
            for w in &want {
                if had.iter().filter(|x| x.plugin == w.plugin).count() < want.iter().filter(|x| x.plugin == w.plugin).count() {
                    // Not one PANIC silenced (its time is up): its buffer would be heard again.
                    if let Some(i) = self.bus_tails.iter().position(|(x, t)| x.plugin == w.plugin && *t > at) {
                        had.push(self.bus_tails.remove(i).0);
                    }
                }
            }
            if want.is_empty() && had.is_empty() {
                continue;
            }
            let (now, gone) = self.sync_fx_hosts_keeping(had, &want, h, o);
            self.bus_hosts[r] = now;
            // The ones this step does not use ring out: no new input (their own bus, which no
            // stage feeds now), their routing and return level as they were.
            for x in gone {
                o.render(ToRender::Input { slot: x.slot as u8, bus: Some(x.bus as u8) });
                self.bus_tails.push((x, until));
            }
        }
        for r in 0..n {
            self.route_bus(r, o);
        }
        // A sound heard only through the sends plays dry while none of its sends plays: once
        // one starts or stops, it is routed again.
        if (0..n).any(|r| self.bus_live(r) != live_before[r]) {
            self.route_step(o);
        }
    }

    /// Stops the shared sends' FX plugin hosts whose tails have rung out (`BUS_TAIL`). Called often.
    pub fn end_tails(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        if self.bus_tails.iter().all(|(_, until)| now < *until) {
            return;
        }
        let (done, ringing): (Vec<_>, Vec<_>) = std::mem::take(&mut self.bus_tails).into_iter().partition(|(_, until)| now >= *until);
        self.bus_tails = ringing;
        for (x, _) in done {
            self.stop_fx_host(x.slot, h, Some(&mut *o));
        }
    }

    /// The current step's sounds routed again (their level, chain and sends).
    fn route_step(&self, o: &mut dyn Out) {
        let Some((st, slots)) = self.cur_step() else { return };
        for (layer, &s) in st.layers.iter().zip(slots).filter(|(l, &s)| s != NO_SLOT && !l.is_midi_out()) {
            self.route(s, layer, o);
        }
    }

    /// Shared send `r` through its stages: its rack (which takes the send), then its FX plugins
    /// that are on, each into the next; the last one into the mix at the send's return level.
    pub(super) fn route_bus(&self, r: usize, o: &mut dyn Out) {
        let send = (FX_UNITS + r) as u8;
        let plugins = self.bus_chain(r);
        for x in self.bus_hosts.get(r).into_iter().flatten().flatten().filter(|x| !plugins.iter().any(|&(f, _)| f == x.slot)) {
            o.render(ToRender::Input { slot: x.slot as u8, bus: Some(x.bus as u8) });
            o.render(ToRender::Gain { slot: x.slot as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: x.slot as u8, sends: [0.0; SENDS] });
        }
        let rack = self.rack_slot.get(r).copied();
        let mut stages: Vec<usize> = rack.into_iter().collect();
        for (i, &(slot, bus)) in plugins.iter().enumerate() {
            // The first plugin takes the send itself when there is no rack before it.
            let input = if i == 0 && rack.is_none() { send } else { bus as u8 };
            o.render(ToRender::Input { slot: slot as u8, bus: Some(input) });
            stages.push(slot);
        }
        for (i, &slot) in stages.iter().enumerate() {
            match plugins.get(if rack.is_some() { i } else { i + 1 }) {
                Some(&(_, next)) => {
                    let mut into = [0.0; SENDS];
                    into[next] = 1.0;
                    o.render(ToRender::Gain { slot: slot as u8, gain: 0.0 });
                    o.render(ToRender::Sends { slot: slot as u8, sends: into });
                }
                None => {
                    o.render(ToRender::Gain { slot: slot as u8, gain: db_to_gain(self.bus_return_db(r)) });
                    o.render(ToRender::Sends { slot: slot as u8, sends: [0.0; SENDS] });
                }
            }
        }
    }

    /// Shared send `r`'s return level, dB.
    pub(super) fn bus_return_db(&self, r: usize) -> f32 {
        // A file edited by hand or damaged holds any number: the same -60 ..= +6 dB as the control.
        self.step_fx().bus_db.get(r).copied().filter(|d| d.is_finite()).unwrap_or(0.0).clamp(-60.0, 6.0)
    }

    /// Shared send `bus`'s return level, by `delta_db` (-60 ..= +6 dB).
    pub(super) fn bus_return(&mut self, bus: usize, delta_db: f32, o: &mut dyn Out) {
        if bus >= self.bus_count() || self.own_step_mut().is_none() {
            return;
        }
        let to = ((self.bus_return_db(bus) + delta_db) * 2.0).round().clamp(-120.0, 12.0) / 2.0;
        self.edit_step_fx(|f| {
            if f.bus_db.len() <= bus {
                f.bus_db.resize(bus + 1, 0.0);
            }
            f.bus_db[bus] = to;
            while f.bus_db.last() == Some(&0.0) {
                f.bus_db.pop();
            }
        });
        self.message = format!("Send {} return {to:+.1} dB", bus + 3);
        self.route_bus(bus, o);
    }

    /// The Sound page shows shared send `bus`'s board, no pedal's knobs yet.
    pub(super) fn edit_bus(&mut self, bus: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        if bus >= self.bus_count() {
            return;
        }
        self.editing_insert = false;
        self.editing_fx = None;
        self.editing_rack = None;
        self.fx_bus = Some(bus);
        self.panel = None;
        self.s4 = None;
        self.sections_for = None;
        self.presets.clear();
        self.refresh(h);
        self.ask_screen("sound", o);
        self.changed = true;
    }

    /// Unit `unit` of the FX rack plugin on the board shown: its knobs on the Q-Links (the
    /// sound's own chain is added if it has none).
    pub(super) fn edit_unit(&mut self, unit: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        if unit >= fxunits::UNITS {
            return;
        }
        match self.fx_bus {
            Some(r) => {
                if r >= self.rack_slot.len() {
                    return;
                }
                self.editing_insert = false;
                self.editing_fx = None;
                self.editing_rack = Some(r);
            }
            None => {
                if !self.editing_insert {
                    self.command(Cmd::Insert, h, o);
                    if !self.editing_insert {
                        return;
                    }
                }
                self.editing_fx = None;
            }
        }
        self.panel = None;
        self.s4 = None;
        self.sections_for = None;
        self.refresh(h);
        self.section = unit.min(self.sections.len().saturating_sub(1));
        self.page = 0;
        self.refresh(h);
        self.pad_lights(o);
        self.changed = true;
    }

    /// No pedal's knobs: the board alone (with the sound's sends, or the send's return).
    pub(super) fn board_overview(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.editing_insert = false;
        self.editing_fx = None;
        self.editing_rack = None;
        self.panel = None;
        self.s4 = None;
        self.sections_for = None;
        self.refresh(h);
        self.pad_lights(o);
        self.changed = true;
    }

    /// The pedals of the FX rack plugin's units on chain slot `r`, bypassed ones (`kept`) too.
    fn unit_pedals(&self, r: usize, kept: &[u16], selected: Option<usize>) -> Vec<PedalView> {
        let Some(kinds) = self.unit_kinds.get(&r) else { return Vec::new() };
        (0..fxunits::UNITS)
            .filter_map(|u| {
                let t = kinds.get(u).copied().unwrap_or(0);
                let k = if t == 0 { kept.get(u).copied().unwrap_or(0) as usize } else { t };
                (k != 0 && k < fxunits::TYPES.len()).then(|| PedalView {
                    unit: u as i32,
                    plugin: -1,
                    kind: k as u16,
                    name: fxunits::TYPES[k].label.to_string(),
                    maker: String::new(),
                    on: t != 0,
                    selected: selected == Some(u),
                    panel: false,
                })
            })
            .collect()
    }

    /// The pedals of effect plugins `v`, plugin `selected`'s marked.
    fn plugin_pedals(&self, v: &[sounds::FxPlugin], selected: Option<usize>) -> Vec<PedalView> {
        v.iter()
            .enumerate()
            .map(|(i, p)| {
                let parts: Vec<&str> = p.plugin.split(" - ").collect();
                PedalView {
                    unit: -1,
                    plugin: i as i32,
                    kind: 0,
                    name: sounds::short_name(&p.plugin),
                    maker: if parts.len() >= 3 { parts[0].to_string() } else { String::new() },
                    on: !p.off,
                    selected: selected == Some(i),
                    panel: self.has_skin(&p.plugin),
                }
            })
            .collect()
    }

    /// Shared send `r`'s pedals: its rack's units, then its effect plugins.
    fn bus_pedals(&self, r: usize) -> Vec<PedalView> {
        let fx = self.step_fx();
        let here = self.fx_bus == Some(r);
        let unit = (here && self.editing_rack == Some(r)).then_some(self.section);
        let fxsel = if here { self.editing_fx } else { None };
        let mut v = self.rack_slot.get(r).map(|&s| self.unit_pedals(s, fx.rack_kept.get(r).map_or(&[][..], |k| &k[..]), unit)).unwrap_or_default();
        v.extend(self.plugin_pedals(fx.bus_plugins.get(r).map_or(&[][..], |p| &p[..]), fxsel));
        v
    }

    /// The board the Sound page's FX tab shows: the shared send's, or the selected sound's (its
    /// own chain's units, then its effect plugins).
    pub(super) fn pedal_board(&self) -> Vec<PedalView> {
        if let Some(r) = self.fx_bus {
            return self.bus_pedals(r);
        }
        let Some(l) = self.sel_layer() else { return Vec::new() };
        let unit = self.editing_insert.then_some(self.section);
        let mut v = match (l.insert.as_ref(), self.layer_slot().and_then(|s| self.inserts.get(&s))) {
            (Some(_), Some(&(r, _))) => self.unit_pedals(r, &l.insert_kept, unit),
            _ => Vec::new(),
        };
        v.extend(self.plugin_pedals(&l.fx_plugins, self.editing_fx));
        v
    }

    /// The shared sends for the FX page.
    /// `peaks` are per slot, before a slot's level: a send's is its last stage's at the return.
    pub(super) fn bus_views(&self, peaks: &[f32]) -> Vec<BusView> {
        (0..self.bus_count())
            .map(|r| {
                let last = self.bus_chain(r).last().map(|&(s, _)| s).or_else(|| self.rack_slot.get(r).copied());
                let peak = last.and_then(|s| peaks.get(s)).map_or(0.0, |p| p * db_to_gain(self.bus_return_db(r)));
                BusView { pedals: self.bus_pedals(r), return_db: self.bus_return_db(r), peak }
            })
            .collect()
    }
}
