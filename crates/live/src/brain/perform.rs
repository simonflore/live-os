// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Perform page's Q-Links: pinned parameters, macros, keep.

use super::*;

impl Brain {
    /// The bypassed units of the chain the Sound page edits (`Layer::insert_kept`), eight long.
    pub(super) fn kept(&self) -> Vec<u16> {
        let mut k = if self.editing_insert {
            self.sel_layer().map(|l| l.insert_kept.clone()).unwrap_or_default()
        } else if let Some(r) = self.editing_rack {
            self.step_fx().rack_kept.get(r).cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        k.resize(fxunits::UNITS, 0);
        k
    }

    pub(super) fn set_kept(&mut self, mut kept: Vec<u16>) {
        if kept.iter().all(|&k| k == 0) {
            kept.clear();
        }
        if self.editing_insert {
            if let Some(l) = self.sel_layer_mut() {
                l.insert_kept = kept;
            }
        } else if let Some(r) = self.editing_rack {
            self.edit_step_fx(|f| {
                if f.rack_kept.len() <= r {
                    f.rack_kept.resize(r + 1, Vec::new());
                }
                f.rack_kept[r] = kept;
                while f.rack_kept.last().is_some_and(|k| k.is_empty()) {
                    f.rack_kept.pop();
                }
            });
        }
    }

    /// Reads the Perform Q-Links' parameters from their hosts.
    pub(super) fn refresh_perform(&mut self, h: &mut dyn Hosts) {
        let mut out = vec![KnobView::default(); PERFORM_KNOBS];
        let pins: Vec<(usize, usize, i32, String, bool, String)> = match self.cur_step() {
            Some((st, slots)) => (0..PERFORM_KNOBS)
                .filter_map(|k| {
                    st.perform_knob(k).and_then(|p| {
                        let name = if p.more.is_empty() { p.name.clone() } else { format!("{} +{}", p.name, p.more.len()) };
                        let source = self.knob_morph_source(k).map_or(String::new(), |s| s.label());
                        slots.get(p.layer).map(|&s| (k, s, p.param, name, p.keep, source))
                    })
                })
                .collect(),
            None => Vec::new(),
        };
        // A free Q-Link with morphs of its own turns them.
        if let Some((st, _)) = self.cur_step() {
            for (k, v) in out.iter_mut().enumerate() {
                let src = sounds::MorphSource::Knob(k as u8 + 1);
                if st.perform_knob(k).is_none() && st.has_morphs(src) {
                    let x = self.morph_at(src);
                    *v = KnobView { name: MORPH_KNOB.into(), display: format!("{:.0} %", x * 100.0), value: x, keep: false, source: String::new() };
                }
            }
        }
        self.perform_song = Some(self.pos.song);
        for (k, s, param, name, keep, source) in pins {
            out[k].name = name;
            out[k].keep = keep;
            out[k].source = source;
            if h.status(s) == SlotStatus::Ok {
                if let Some(Resp::Params { params }) = h.call(s, Req::Params { first: param, count: 1 }) {
                    if let Some(p) = params.first() {
                        out[k].display = show(&p.display, &p.label);
                        out[k].value = p.value;
                    }
                }
            }
        }
        self.perform = out;
    }

    /// Pins the Sound page's Q-Link `knob` to the same Perform Q-Link, or frees it.
    pub(super) fn pin_knob(&mut self, knob: u8, h: &mut dyn Hosts) {
        if !(1..=PERFORM_KNOBS as u8).contains(&knob) {
            return;
        }
        if self.editing_fx.is_some() {
            self.message = "Effect plugins can't go on the Perform page yet: pick the sound first".into();
            return;
        }
        let Some(param) = self.knob_param(knob) else { return };
        let sec = self.sections.get(self.section).map(|s| s.name.clone()).unwrap_or_default();
        let short = self.knobs.get(knob as usize - 1).map(|k| k.name.clone()).unwrap_or_default();
        let name = if sec.ends_with('…') || sec.is_empty() || self.on_quick() { short } else { format!("{sec} {short}") };
        let layer = self.selected;
        let Some(st) = self.own_step_mut() else { return };
        if layer >= st.layers.len() {
            return;
        }
        let pinned = st.pin(knob as usize - 1, PerformKnob::new(layer, param as i32, &name));
        let held = st.perform_knob(knob as usize - 1).map_or(0, |p| p.more.len() + 1);
        self.message = match (pinned, held) {
            (true, 1) => format!("Perform Q{knob}: {name}"),
            (true, n) => format!("Perform Q{knob} moves {n} parameters now, {name} too"),
            (false, 0) => format!("Perform Q{knob} freed"),
            (false, _) => format!("{name} off Perform Q{knob}"),
        };
        self.mark = Mark::Nothing;
        self.edited();
        self.refresh_perform(h);
    }

    /// Turns a Perform Q-Link: the parameter pinned there, on its layer.
    pub(super) fn perform_knob(&mut self, knob: u8, ticks: i32, h: &mut dyn Hosts) {
        if !(1..=PERFORM_KNOBS as u8).contains(&knob) {
            return;
        }
        let k = knob as usize - 1;
        let src = sounds::MorphSource::Knob(knob);
        if self.cur_step().is_some_and(|(st, _)| st.perform_knob(k).is_none() && st.has_morphs(src)) {
            let step = self.tick_step(KNOB_STEP * 2.0);
            let x = self.morph_at(src) + ticks as f32 * step;
            self.morph_moved(src, x);
            self.apply_morphs(h);
            self.touched = knob;
            return;
        }
        let step = self.tick_step(KNOB_STEP);
        self.perform_nudge(knob, ticks as f32 * step, Some(ticks), h);
    }

    /// A Perform Q-Link set to `x` (0..=1) by a learned controller (`rig::midi::ControlMap`):
    /// its morphs go there, or what is pinned on it moves by the difference from where the
    /// first parameter is, so parameters pinned together keep their distance.
    pub(super) fn perform_set(&mut self, knob: u8, x: f32, h: &mut dyn Hosts) {
        if !(1..=PERFORM_KNOBS as u8).contains(&knob) {
            return;
        }
        let k = knob as usize - 1;
        let src = sounds::MorphSource::Knob(knob);
        if self.cur_step().is_some_and(|(st, _)| st.perform_knob(k).is_none() && st.has_morphs(src)) {
            self.morph_moved(src, x.clamp(0.0, 1.0));
            self.apply_morphs(h);
            self.touched = knob;
            self.changed = true;
            return;
        }
        let delta = x.clamp(0.0, 1.0) - self.perform[k].value;
        if delta != 0.0 {
            self.perform_nudge(knob, delta, None, h);
        }
    }

    /// What is pinned on Perform Q-Link `knob` moved by `delta` (0..=1 scale); `ticks` when the
    /// Q-Link itself turned.
    fn perform_nudge(&mut self, knob: u8, delta: f32, ticks: Option<i32>, h: &mut dyn Hosts) {
        let k = knob as usize - 1;
        let targets: Vec<(usize, i32)> = self
            .cur_step()
            .and_then(|(st, slots)| st.perform_knob(k).map(|p| p.targets().into_iter().filter_map(|t| slots.get(t.layer).map(|&s| (s, t.param))).collect()))
            .unwrap_or_default();
        let mut moved = false;
        for (i, &(s, param)) in targets.iter().enumerate() {
            self.shapes.remove(&s); // a shared slot stays shared: on stage the Q-Link moves both
            // A Q-Link's first target carries what a stepped parameter has not taken yet
            // (`nudge`); a learned controller's set and the other targets nudge as they are.
            let r = match ticks {
                Some(t) if i == 0 => self.nudge(knob, s, param, t, KNOB_STEP, h),
                _ => match h.call(s, Req::Nudge { index: param, delta }) {
                    Some(Resp::Param { param }) => Some(param),
                    _ => None,
                },
            };
            if let Some(param) = r {
                if i == 0 {
                    self.perform[k].display = show(&param.display, &param.label);
                    self.perform[k].value = param.value;
                }
                moved = true;
            }
        }
        if moved {
            if targets.iter().any(|&(s, _)| self.sel_slot() == Some(s)) {
                self.refresh(h); // the Sound page shows the same parameter
            }
            self.touched = knob;
            self.mark = Mark::Nothing;
            self.edited();
            for &(s, _) in &targets {
                self.mark_slot(s);
            }
        }
    }
}
