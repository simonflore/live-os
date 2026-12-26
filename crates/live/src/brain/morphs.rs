// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Morphs: a parameter swept between two values by the wheel, aftertouch, a pedal or a knob.

use super::*;

impl Brain {
    /// Where morph source `src` is, 0..1 (at rest until it moves).
    pub(super) fn morph_at(&self, src: sounds::MorphSource) -> f32 {
        self.morph_pos.get(&src).copied().unwrap_or(0.0)
    }

    /// Morph source `src` is at `x` now (0..1): its morphs follow at the next tick.
    pub(super) fn morph_moved(&mut self, src: sounds::MorphSource, x: f32) {
        self.morph_pos.insert(src, x.clamp(0.0, 1.0));
        self.morph_due.insert(src);
    }

    /// The current step's morphs as (slot, parameter, source, morph): its sounds' on their own
    /// plugin or chain, its racks'. Morphs whose plugin is not running are left out.
    pub(super) fn step_morphs(&self) -> Vec<(usize, i32, sounds::Morph)> {
        let Some((st, slots)) = self.cur_step() else { return Vec::new() };
        let mut out = Vec::new();
        for (l, &s) in st.layers.iter().zip(slots) {
            for m in &l.morphs {
                let slot = match m.on {
                    sounds::MorphOn::Sound => Some(s),
                    sounds::MorphOn::Chain => self.inserts.get(&s).map(|&(r, _)| r),
                    sounds::MorphOn::Rack(_) => None,
                };
                if let Some(slot) = slot.filter(|&x| x != NO_SLOT) {
                    out.push((slot, m.param, *m));
                }
            }
        }
        for m in &st.fx.morphs {
            if let sounds::MorphOn::Rack(r) = m.on {
                if let Some(&slot) = self.rack_slot.get(r as usize) {
                    out.push((slot, m.param, *m));
                }
            }
        }
        out
    }

    /// Moves the current step's morphs whose source moved (`all`: every one) to where their
    /// source is: each parameter to its place between its start and end. While a source is
    /// learned its morphs stay at their ends.
    pub(super) fn apply_morphs_of(&mut self, all: bool, h: &mut dyn Hosts) {
        if !all && self.morph_due.is_empty() {
            return;
        }
        let due = std::mem::take(&mut self.morph_due);
        // Several sources on one parameter add up, as on stage pianos (a program often puts the
        // wheel and the pedal on the same level): its first morph's start, plus each morph's
        // distance times where its source is.
        let mut groups: Vec<((usize, i32), f32, f32, bool)> = Vec::new(); // target, start, sum, due
        for (slot, param, m) in self.step_morphs() {
            let x = if self.morph_learn == Some(m.source) { 1.0 } else { self.morph_at(m.source) };
            let d = (m.to - m.from) * x;
            let is_due = all || due.contains(&m.source);
            match groups.iter_mut().find(|g| g.0 == (slot, param)) {
                Some(g) => {
                    g.2 += d;
                    g.3 |= is_due;
                }
                None => groups.push(((slot, param), m.from, d, is_due)),
            }
        }
        let mut moved: Vec<(usize, i32, f32)> = Vec::new();
        for ((slot, param), start, sum, is_due) in groups {
            if !is_due || h.status(slot) != SlotStatus::Ok {
                continue;
            }
            let v = (start + sum).clamp(0.0, 1.0);
            if let Some(Resp::Param { .. }) = h.call(slot, Req::SetParam { index: param, value: v }) {
                moved.push((slot, param, v));
            }
        }
        if moved.is_empty() {
            return;
        }
        // The Perform Q-Links and the Sound page show where the morphs took their parameters.
        let shown: Vec<(usize, usize, i32)> = match self.cur_step() {
            Some((st, slots)) => (0..PERFORM_KNOBS).filter_map(|k| st.perform_knob(k).and_then(|p| slots.get(p.layer).map(|&s| (k, s, p.param)))).collect(),
            None => Vec::new(),
        };
        for (k, s, param) in shown {
            if moved.iter().any(|&(ms, mp, _)| ms == s && mp == param) {
                if let Some(Resp::Params { params }) = h.call(s, Req::Params { first: param, count: 1 }) {
                    if let Some(p) = params.first() {
                        self.perform[k].display = show(&p.display, &p.label);
                        self.perform[k].value = p.value;
                    }
                }
            }
        }
        for k in 0..PERFORM_KNOBS {
            let src = sounds::MorphSource::Knob(k as u8 + 1);
            if self.perform[k].name == MORPH_KNOB {
                self.perform[k].value = self.morph_at(src);
                self.perform[k].display = format!("{:.0} %", self.morph_at(src) * 100.0);
            }
        }
        if self.screen == "sound" && self.sel_slot().is_some_and(|s| moved.iter().any(|&(ms, _, _)| ms == s)) {
            self.refresh(h);
        }
        self.changed = true;
    }

    pub(super) fn apply_morphs(&mut self, h: &mut dyn Hosts) {
        self.apply_morphs_of(false, h)
    }

    /// The values of Perform Q-Link `k`'s targets now.
    pub(super) fn morph_values(&self, k: usize, h: &mut dyn Hosts) -> Option<Vec<f32>> {
        let (st, slots) = self.cur_step()?;
        let p = st.perform_knob(k)?;
        let mut out = Vec::new();
        for t in p.targets() {
            let s = *slots.get(t.layer)?;
            out.push(param_value(h, s, t.param)?);
        }
        Some(out)
    }

    /// The source of Perform Q-Link `k`'s own morph (wheel, aftertouch or pedal on its first
    /// parameter), if it has one.
    pub(super) fn knob_morph_source(&self, k: usize) -> Option<sounds::MorphSource> {
        let (st, _) = self.cur_step()?;
        let p = st.perform_knob(k)?;
        let l = st.layers.get(p.layer)?;
        l.morphs.iter().find(|m| m.same_target(sounds::MorphOn::Sound, p.param) && !matches!(m.source, sounds::MorphSource::Knob(_))).map(|m| m.source)
    }

    /// What the Sound page edits, as a morph's plugin: the selected sound, its own chain or a rack.
    pub(super) fn morph_on(&self) -> sounds::MorphOn {
        if self.editing_insert {
            sounds::MorphOn::Chain
        } else if let Some(r) = self.editing_rack {
            sounds::MorphOn::Rack(r as u8)
        } else {
            sounds::MorphOn::Sound
        }
    }

    /// The morphs of what the Sound page edits: the selected sound's own (sound and chain), or a
    /// rack's (the step's).
    pub(super) fn edit_morphs(&self) -> Vec<sounds::Morph> {
        match self.morph_on() {
            sounds::MorphOn::Rack(r) => self.step_fx().morphs.into_iter().filter(|m| m.on == sounds::MorphOn::Rack(r)).collect(),
            _ => self.sel_layer().map(|l| l.morphs.clone()).unwrap_or_default(),
        }
    }

    pub(super) fn edit_morphs_mut(&mut self, f: impl FnOnce(&mut Vec<sounds::Morph>)) {
        match self.morph_on() {
            sounds::MorphOn::Rack(_) => self.edit_step_fx(|fx| f(&mut fx.morphs)),
            _ => {
                if let Some(l) = self.sel_layer_mut() {
                    f(&mut l.morphs);
                }
                self.edited();
            }
        }
    }

    /// A Sound page edit moved parameter `param` of what it edits from `old` to `new`. While a
    /// source is learned that sets its morph's end (a new morph starts at `old`); otherwise a
    /// morphed parameter's start and end move along, as a stage piano's knob keeps its morph amount.
    pub(super) fn morph_edit(&mut self, param: i32, old: f32, new: f32) {
        let on = self.morph_on();
        match self.morph_learn {
            Some(src) => {
                self.edit_morphs_mut(|l| sounds::set_morph(l, src, on, param, old, new));
                self.changed = true;
            }
            None => {
                if !self.edit_morphs().iter().any(|m| m.same_target(on, param)) {
                    return;
                }
                let d = new - old;
                self.edit_morphs_mut(|l| {
                    for m in l.iter_mut().filter(|m| m.same_target(on, param)) {
                        m.from = (m.from + d).clamp(0.0, 1.0);
                        m.to = (m.to + d).clamp(0.0, 1.0);
                    }
                });
            }
        }
    }

    /// Whether a Sound page edit of `param` needs its value before (`morph_edit`).
    pub(super) fn morph_watch(&self, param: i32) -> bool {
        if self.editing_fx.is_some() {
            return false; // an FX plugin has no morphs
        }
        let on = self.morph_on();
        self.morph_learn.is_some() || self.edit_morphs().iter().any(|m| m.same_target(on, param))
    }

    /// Starts or ends learning source `src`'s morphs (None: done). Starting puts that source's
    /// morphs at their ends, so what is heard is what the source at full plays; ending drops the
    /// morphs that move nothing and puts every morph where its source is.
    pub(super) fn morph_learn(&mut self, src: Option<sounds::MorphSource>, h: &mut dyn Hosts, o: &mut dyn Out) {
        if let Some(sounds::MorphSource::Knob(k)) = src {
            if self.cur_step().is_some_and(|(st, _)| (k as usize).checked_sub(1).and_then(|k| st.perform_knob(k)).is_some()) {
                self.message = format!("Q{k} on Perform holds a parameter: take it off to morph with it");
                self.changed = true;
                return;
            }
        }
        let was = std::mem::replace(&mut self.morph_learn, src);
        if was.is_some() {
            if let Some(st) = self.cur_step_mut() {
                for l in &mut st.layers {
                    sounds::prune_morphs(&mut l.morphs);
                }
                sounds::prune_morphs(&mut st.fx.morphs);
            }
            self.edited();
        }
        self.message = match src {
            Some(s) => format!("Morph {}: turn what it should move to where it goes at full", s.label()),
            None => "Morphs set".into(),
        };
        self.apply_morphs_of(true, h);
        self.refresh_midi(o);
        self.refresh(h);
        self.refresh_perform(h);
        self.changed = true;
    }

    /// Takes away morph `index` of what the Sound page edits (`MorphView::index`).
    pub(super) fn morph_remove(&mut self, index: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(m) = self.edit_morphs().get(index).copied() else { return };
        let Some(slot) = self.sel_slot() else { return };
        self.edit_morphs_mut(|l| {
            if let Some(i) = l.iter().position(|x| *x == m) {
                l.remove(i);
            }
        });
        // The parameter stays where the source at rest leaves it.
        h.call(slot, Req::SetParam { index: m.param, value: m.from });
        self.shapes.remove(&slot); // that value is saved with the sound
        self.message = "Morph removed".into();
        self.refresh_midi(o);
        self.refresh(h);
        self.changed = true;
    }

    /// Nudges the start (`field` "from") or end ("to") of morph `index` of what the Sound page
    /// edits by `delta`, and puts its parameter where its source is now, so the change is heard.
    pub(super) fn morph_nudge(&mut self, index: usize, field: &str, delta: f32, h: &mut dyn Hosts) {
        let Some(m) = self.edit_morphs().get(index).copied() else { return };
        let to_end = match field {
            "from" => false,
            "to" => true,
            _ => return,
        };
        let mut new = m;
        if to_end {
            new.to = (m.to + delta).clamp(0.0, 1.0);
        } else {
            new.from = (m.from + delta).clamp(0.0, 1.0);
        }
        if new == m {
            return;
        }
        self.edit_morphs_mut(|l| {
            if let Some(x) = l.iter_mut().find(|x| **x == m) {
                *x = new;
            }
        });
        // Sources on one parameter share the start of its first morph (`apply_morphs_of`):
        // a new start moves theirs along.
        if !to_end {
            let d = new.from - m.from;
            self.edit_morphs_mut(|l| {
                for x in l.iter_mut().filter(|x| x.same_target(m.on, m.param) && x.source != m.source) {
                    x.from = (x.from + d).clamp(0.0, 1.0);
                }
            });
        }
        self.message = format!("{} morph {}: {:.0} %", m.source.label(), if to_end { "end" } else { "start" }, if to_end { new.to } else { new.from } * 100.0);
        self.apply_morphs_of(true, h);
        self.refresh(h);
        self.changed = true;
    }

    /// Copies morph `index` of what the Sound page edits (`all`: every morph of its source
    /// there) to source `to`, each with its own start and end. A morph `to` already has on the
    /// same parameter takes the copied range.
    pub(super) fn morph_copy(&mut self, index: usize, to: &str, all: bool, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(m) = self.edit_morphs().get(index).copied() else { return };
        let Some(src) = sounds::MorphSource::from_label(to) else { return };
        if src == m.source {
            return;
        }
        if let sounds::MorphSource::Knob(k) = src {
            if self.cur_step().is_some_and(|(st, _)| (k as usize).checked_sub(1).and_then(|k| st.perform_knob(k)).is_some()) {
                self.message = format!("Q{k} on Perform holds a parameter: take it off to morph with it");
                self.changed = true;
                return;
            }
        }
        let list: Vec<sounds::Morph> = if all { self.edit_morphs().into_iter().filter(|x| x.source == m.source).collect() } else { vec![m] };
        self.edit_morphs_mut(|l| {
            for c in &list {
                match l.iter_mut().find(|x| x.source == src && x.same_target(c.on, c.param)) {
                    Some(x) => {
                        x.from = c.from;
                        x.to = c.to;
                    }
                    None => l.push(sounds::Morph { source: src, ..*c }),
                }
            }
        });
        let n = list.len();
        self.message = format!(
            "{} copied to the {}: both move {}, and add up when both move",
            if n == 1 { "Morph".to_string() } else { format!("{n} {} morphs", m.source.label()) },
            src.label(),
            if n == 1 { "it" } else { "them" }
        );
        self.apply_morphs_of(true, h);
        self.refresh_midi(o);
        self.refresh(h);
        self.changed = true;
    }

    /// The Sound page's morph list, with each parameter's name from its plugin.
    pub(super) fn refresh_morph_views(&mut self, h: &mut dyn Hosts) {
        let on = self.morph_on();
        let list = self.edit_morphs();
        let chain = self.layer_slot().and_then(|s| self.inserts.get(&s)).map(|&(r, _)| r);
        let (sound, rack) = (self.layer_slot(), self.sel_slot());
        let mut out = Vec::new();
        for (index, m) in list.iter().enumerate() {
            let slot = match m.on {
                sounds::MorphOn::Sound => sound,
                sounds::MorphOn::Chain => chain,
                sounds::MorphOn::Rack(_) => rack,
            };
            let name = slot
                .and_then(|s| match h.call(s, Req::Params { first: m.param, count: 1 }) {
                    Some(Resp::Params { params }) => params.into_iter().next().map(|p| p.name),
                    _ => None,
                })
                .unwrap_or_else(|| format!("#{}", m.param));
            let prefix = if m.on == sounds::MorphOn::Chain && on != sounds::MorphOn::Chain { "FX " } else { "" };
            out.push(rig::proto::MorphView { index, source: m.source.label(), name: format!("{prefix}{name}"), from: m.from, to: m.to, here: m.on == on });
        }
        self.morph_views = out;
    }
}
