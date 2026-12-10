// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Which step plays whose sounds: own, shared with an earlier step, same as another.

use super::*;

impl Brain {
    /// The current step gets a copy of the sounds it plays, as they sound now.
    pub(super) fn own_sounds(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let (Some(g), Some(here), Some(src)) = (self.song().map(|s| s.song_id.clone()), self.step_id(), self.source()) else { return };
        if here == src {
            self.message = "This step already has its own sounds".into();
            return;
        }
        self.persist(&g, h); // fresh states in the copy
        let copy = self.loaded[&g].sounds.steps[&src].clone();
        // The copy plays on the same slots until its sound is edited (`edit_slot`): no second
        // device plugin in memory for a step that only changes level, zone or touch.
        let slots: Vec<usize> = self.loaded[&g].slots.get(&src).cloned().unwrap_or_default();
        let l = self.loaded.get_mut(&g).expect("current song is loaded");
        l.sounds.same.remove(&here);
        l.sounds.steps.insert(here.clone(), copy);
        l.slots.insert(here, slots);
        self.message = "This step has its own sounds now".into();
        self.mark = Mark::Nothing;
        self.edited();
        self.apply(h, o);
    }

    /// The current step plays another step's sounds again; its own are removed.
    pub(super) fn share_sounds(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let (Some(g), Some(here)) = (self.song().map(|s| s.song_id.clone()), self.step_id()) else { return };
        let l = self.loaded.get_mut(&g).expect("current song is loaded");
        if l.sounds.steps.len() <= 1 {
            self.message = "The only step with sounds keeps them".into();
            return;
        }
        if l.sounds.steps.remove(&here).is_some() {
            for s in l.slots.remove(&here).unwrap_or_default() {
                if self.drop_slot(s, h) {
                    o.render(ToRender::Silence { slot: s as u8 });
                }
            }
            self.mark = Mark::Nothing;
            self.edited();
            self.apply(h, o);
        }
    }

    /// The current step plays the same sounds as step `to` of the song, its own removed; None:
    /// the nearest earlier step's again.
    pub(super) fn same_as(&mut self, to: Option<usize>, h: &mut dyn Hosts, o: &mut dyn Out) {
        let (Some(song), Some(here)) = (self.song().cloned(), self.step_id()) else { return };
        let g = song.song_id.clone();
        let target = match to {
            None => None,
            Some(i) => {
                let Some(t) = Self::sequence(&song).get(i).cloned() else { return };
                if t == here || !self.loaded.get(&g).is_some_and(|l| l.sounds.steps.contains_key(&t)) {
                    self.message = "Pick a step with its own sounds".into();
                    self.changed = true;
                    return;
                }
                Some(t)
            }
        };
        let l = self.loaded.get_mut(&g).expect("current song is loaded");
        if target.is_some() && l.sounds.steps.remove(&here).is_some() {
            for s in l.slots.remove(&here).unwrap_or_default() {
                if self.drop_slot(s, h) {
                    o.render(ToRender::Silence { slot: s as u8 });
                }
            }
        }
        let l = self.loaded.get_mut(&g).expect("current song is loaded");
        match &target {
            Some(t) => {
                l.sounds.same.insert(here, t.clone());
                self.message = format!("The same sounds as {}", step_name(&song, t));
            }
            None => {
                l.sounds.same.remove(&here);
                self.message = "The sounds of the step before".into();
            }
        }
        self.selected = 0;
        self.mark = Mark::Nothing;
        self.edited();
        self.apply(h, o);
    }
}
