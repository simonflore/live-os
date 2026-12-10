// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Scene I and II of a step.

use super::*;

impl Brain {
    /// The step plays its scene II now: it has one and the player switched to it.
    pub(super) fn on_ii(&self) -> bool {
        self.scenes && self.scene_ii && self.cur_step().is_some_and(|(st, _)| st.scene_ii)
    }

    /// Gives the step a scene II, a copy of scene I, when it has none. False when it can't.
    pub(super) fn ensure_scene_ii(&mut self) -> bool {
        if self.cur_step().is_some_and(|(st, _)| st.scene_ii) {
            return true;
        }
        if self.cur_step().is_none_or(|(st, _)| st.layers.is_empty()) {
            self.message = "Scene II needs sounds on the step".into();
            self.changed = true;
            return false;
        }
        let Some(st) = self.cur_step_mut() else { return false };
        st.add_scene_ii();
        self.edited();
        true
    }

    /// A sound's scene button in the mixer: it plays on scene I and II, I only or II only.
    pub(super) fn scene_layer(&mut self, layer: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        if !self.scenes || layer >= self.cur_layers().map_or(0, |(l, _)| l.len()) || !self.ensure_scene_ii() {
            return;
        }
        // I+II, then I, then II (2026-12-08); muted on both comes back as I+II.
        self.edit_layer_at(layer, o, |l| {
            (l.mute, l.mute_ii) = match (l.mute, l.mute_ii) {
                (false, false) => (false, true),
                (false, true) => (true, false),
                _ => (false, false),
            }
        });
        self.apply(h, o);
        self.button_lights(o);
    }

    /// The scene button or pedal: scene I and II in turn. A step without a scene II gets one,
    /// a copy of scene I, so the player mutes on II what should differ.
    pub(super) fn toggle_scene(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        if !self.scenes {
            return;
        }
        if !self.on_ii() {
            if !self.ensure_scene_ii() {
                return;
            }
            self.scene_ii = true;
        } else {
            self.scene_ii = false;
        }
        self.message = format!("Scene {}", if self.scene_ii { "II" } else { "I" });
        self.apply(h, o);
        self.button_lights(o);
    }

    /// Takes the step's scene II away.
    pub(super) fn forget_scene(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(st) = self.cur_step_mut() else { return };
        if !st.scene_ii {
            return;
        }
        st.scene_ii = false;
        for l in &mut st.layers {
            l.mute_ii = false;
        }
        self.scene_ii = false;
        self.edited();
        self.message = "Scene II removed".into();
        self.apply(h, o);
        self.button_lights(o);
    }
}
