// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Sound page's Q-Links: sections, pages, the quick page, turning a parameter.

use super::*;

/// Ticks of a normal turn per value of a stepped parameter (a program, a choice, a switch);
/// faster turns take fewer (`accel`).
const TICKS_PER_VALUE: f32 = 3.0;
/// The most a Q-Link nudges a stepped parameter it does not know yet before it moves.
const CARRY_MAX: f32 = 0.5;

/// What one Q-Link last nudged (`Brain::nudge`).
#[derive(Default, Clone, Copy)]
pub(super) struct Carry {
    slot: usize,
    index: i32,
    /// The parameter's value after the last nudge.
    value: Option<f32>,
    /// Which way the turn goes (1, -1, 0 before the first tick).
    dir: f32,
    /// What the parameter did not take yet, added to the next nudge (learning its step).
    extra: f32,
    /// The parameter's step once it is known to be stepped.
    step: Option<f32>,
    /// Ticks counted towards the next value of a stepped parameter.
    ticks: f32,
}

impl Brain {
    /// The Sound page shows the selected sound's quick page.
    pub(super) fn on_quick(&self) -> bool {
        self.quick_on && self.section == 0
    }

    /// The quick page is the first section while the selected sound (not a rack or its own
    /// chain) has one; the page shown stays where it was when one is set or taken off.
    pub(super) fn sync_quick(&mut self) {
        let want = !self.on_chain() && self.sel_layer().is_some_and(|l| l.has_quick());
        if want == self.quick_on {
            return;
        }
        if want {
            self.sections.insert(0, Section { name: QUICK.into(), start: 0, end: 0 });
            self.section += 1;
        } else {
            self.sections.remove(0);
            if self.section == 0 {
                self.page = 0;
            }
            self.section = self.section.saturating_sub(1);
        }
        self.quick_on = want;
    }

    /// Puts the Sound page's Q-Link `knob` on the selected sound's quick page, or takes it off.
    pub(super) fn quick_knob(&mut self, knob: u8, h: &mut dyn Hosts) {
        if !(1..=PERFORM_KNOBS as u8).contains(&knob) {
            return;
        }
        if self.on_chain() {
            self.message = "The quick page is a sound's: pick a sound first".into();
            return;
        }
        let Some(param) = self.knob_param(knob) else { return };
        let name = self.knobs.get(knob as usize - 1).map(|k| k.name.clone()).unwrap_or_default();
        let Some(l) = self.sel_layer_mut() else { return };
        let on = l.toggle_quick(knob as usize - 1, param as i32);
        self.message = if on { format!("Quick Q{knob}: {name}") } else { format!("{name} off the quick page") };
        self.edited();
        self.refresh(h);
    }

    /// The selected layer's parameter index under a knob, if that knob has one.
    pub(super) fn knob_param(&self, knob: u8) -> Option<usize> {
        if let Some(p) = &self.s4 {
            let pages = p.view.panel.knob_pages(&p.tab);
            let field = pages
                .get(self.page)
                .unwrap_or(&pages[0])
                .get(knob as usize - 1)?;
            return devpanel::find(&p.view.params, field).map(|q| q.index as usize);
        }
        if let Some(p) = &self.panel {
            let bank = p.skin.tabs.get(p.tab)?.banks.get(self.page)?;
            return bank[knob as usize - 1].map(|i| i as usize);
        }
        if self.on_quick() {
            return self.sel_layer()?.quick_param(knob as usize - 1).map(|p| p as usize);
        }
        let sec = self.sections.get(self.section)?;
        let i = sec.start + self.page * 4 + knob as usize - 1;
        (i < sec.end).then_some(i)
    }

    pub(super) fn pick_section(&mut self, index: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        if index >= self.sections.len() {
            return;
        }
        if self.panel.take().is_some() | self.s4.take().is_some() {
            // A section of parameters instead of the panel.
            self.section = index;
            self.page = 0;
        } else if index == self.section {
            self.page = (self.page + 1) % self.sections[index].pages(); // tap again: next page
        } else {
            self.section = index;
            self.page = 0;
        }
        self.refresh(h);
        self.pad_lights(o);
    }

    pub(super) fn turn_page(&mut self, delta: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.pages == 0 {
            return;
        }
        self.page = (self.page as i32 + delta).clamp(0, self.pages as i32 - 1) as usize;
        self.refresh(h);
        self.pad_lights(o);
    }

    /// What one Q-Link tick moves when a whole step is `base`: finest with SHIFT held whatever
    /// the speed, otherwise by how fast the Q-Link turns (`accel`).
    pub(super) fn tick_step(&self, base: f32) -> f32 {
        if self.shift {
            base * accel::SHIFT_FINE
        } else {
            base * self.knob_gain
        }
    }

    /// Q-Link `knob` turns parameter `index` of slot `s` by `ticks`, each of a whole step `base`
    /// at a normal speed (`tick_step`). A stepped parameter (a program, a choice) rounds a nudge
    /// smaller than its step back to where it was: what did not move is carried, growing, into the
    /// next tick until it moves, and from then on the parameter's step is known and it moves one
    /// value every `TICKS_PER_VALUE` ticks (fewer when turned fast). Ours (2026-12-10, seen on
    /// OB-Xd's Patch: down moved, up never did). None: nothing moved this tick.
    pub(super) fn nudge(&mut self, knob: u8, s: usize, index: i32, ticks: i32, base: f32, h: &mut dyn Hosts) -> Option<hostlink::ctl::Param> {
        let delta = ticks as f32 * self.tick_step(base);
        let Some(k) = usize::from(knob).checked_sub(1).filter(|&k| k < 4) else {
            return match h.call(s, Req::Nudge { index, delta }) {
                Some(Resp::Param { param }) => Some(param),
                _ => None,
            };
        };
        let mut c = self.carry[k];
        if c.slot != s || c.index != index {
            c = Carry { slot: s, index, ..Carry::default() };
        }
        if c.dir * delta < 0.0 {
            (c.extra, c.ticks) = (0.0, 0.0); // a turn back the other way starts afresh
        }
        c.dir = delta.signum();
        let sent = match c.step.filter(|&st| st > 2.0 * delta.abs()) {
            Some(st) => {
                let speed = if self.shift { 1.0 } else { self.knob_gain.max(1.0) };
                c.ticks += ticks.unsigned_abs() as f32 * speed / TICKS_PER_VALUE;
                let n = c.ticks.floor();
                if n < 1.0 {
                    self.carry[k] = c;
                    return None;
                }
                c.ticks -= n;
                // n steps and a little more upwards, so a plugin that rounds down and one that
                // rounds to the nearest both land n values on, either way.
                (c.dir * n + 0.4) * st
            }
            None => delta + c.extra,
        };
        let Some(Resp::Param { param }) = h.call(s, Req::Nudge { index, delta: sent }) else {
            self.carry[k] = c;
            return None;
        };
        let moved = c.value.map(|v| (param.value - v).abs());
        let stuck = moved.is_some_and(|m| m < 1e-6);
        let edge = (delta > 0.0 && param.value >= 1.0) || (delta < 0.0 && param.value <= 0.0);
        if c.step.is_none() {
            if stuck && !edge {
                c.extra = (1.5 * (c.extra + delta)).clamp(-CARRY_MAX, CARRY_MAX);
            } else {
                // A step taken only once carried, or one larger than asked (a plugin that rounds a
                // nudge down jumps a whole value the other way): the parameter is stepped.
                let jumped = moved.filter(|&m| m > 1e-6 && (c.extra != 0.0 || m > 1.5 * sent.abs()));
                if jumped.is_some() {
                    c.step = jumped;
                }
                c.extra = 0.0;
            }
        }
        c.value = Some(param.value);
        self.carry[k] = c;
        Some(param)
    }

    /// A double tap: parameter `param` of the sound the Sound page edits goes back to its zero,
    /// when it has one. A native panel knows each parameter's range; a plugin's own parameter
    /// goes by its name and display (`accel::generic_centre`).
    pub(super) fn reset_param(&mut self, param: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let centre = match &self.s4 {
            Some(p) => p.view.params.iter().find(|q| q.index == param).map(|q| (q.field.clone(), q.centre())),
            None => {
                let Some(s) = self.edit_slot(h, o) else { return };
                match h.call(s, Req::Params { first: param, count: 1 }) {
                    Some(Resp::Params { params }) => params.first().map(|p| (p.name.clone(), accel::generic_centre(&p.name, &p.display))),
                    _ => None,
                }
            }
        };
        let Some((name, centre)) = centre else { return };
        let Some(v) = centre else {
            self.message = format!("{name} has no centre to go back to");
            self.changed = true;
            return;
        };
        let Some(s) = self.edit_slot(h, o) else { return };
        if param_value(h, s, param).is_some_and(|now| (now - v).abs() < 1e-6) {
            return;
        }
        self.set_edited(s, param, v, h);
        self.after_edit(s, h);
        self.refresh(h);
        self.message = format!("{name} back to centre");
        self.changed = true;
    }

    pub(super) fn knob(&mut self, knob: u8, ticks: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        if !(1..=4).contains(&knob) {
            return;
        }
        if !self.on_chain() && self.sel_layer().is_some_and(|l| l.is_midi_out()) {
            return self.midi_knob(knob, ticks, o);
        }
        let Some(index) = self.knob_param(knob) else { return };
        if self.s4.is_some() {
            return self.s4_knob(knob, index as i32, ticks, h, o);
        }
        let Some(s) = self.edit_slot(h, o) else { return };
        let index = index as i32;
        let old = if self.morph_watch(index) { param_value(h, s, index) } else { None };
        if let Some(param) = self.nudge(knob, s, index, ticks, KNOB_STEP, h) {
            if let Some(old) = old {
                self.morph_edit(index, old, param.value);
            }
            if let Some(k) = self.knobs.get_mut(knob as usize - 1) {
                let sec = self.sections.get(self.section).map(|s| s.name.clone()).unwrap_or_default();
                *k = KnobView { display: show(&param.display, &param.label), name: short_param(&param.name, &sec), value: param.value, keep: false, source: String::new() };
            }
            self.touched = knob;
            if self.panel.is_some() {
                self.read_panel(s, h);
            }
            self.after_edit(s, h);
        }
    }

    /// After a parameter of slot `s` changed: what it belongs to is marked changed (a sound, its
    /// own chain or a rack).
    pub(super) fn after_edit(&mut self, s: usize, h: &mut dyn Hosts) {
        if self.editing_fx.is_some() && self.sel_slot() == Some(s) {
            self.fx_plugin_edited(s, h);
        } else if self.editing_insert {
            if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                h.remember(s, &state);
                self.insert_given.insert(s, state.clone());
                if let Some(l) = self.sel_layer_mut() {
                    l.insert = Some(state);
                }
            }
            self.read_insert_name(s, h);
            self.edited();
        } else if let Some(r) = self.editing_rack {
            // The rack's units are the current step's.
            if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
                h.remember(s, &state);
                if let Some(g) = self.rack_given.get_mut(r) {
                    *g = state.clone();
                }
                self.edit_step_fx(|f| {
                    if f.racks.len() <= r {
                        f.racks.resize(r + 1, PluginState::default());
                    }
                    f.racks[r] = state;
                });
            }
            self.read_rack_names(h);
        } else {
            // Slot `s` may be another sound than the selected one (a Perform Q-Link, Claude).
            self.mark = Mark::Step;
            self.edited();
            self.mark_slot(s);
        }
    }
}
