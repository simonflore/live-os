// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A sound's FX plugins (`Layer::fx_plugins`): effect plugins it plays through in series, each in
//! a host of its own that takes the stage before it as its audio in, as a rack does. Ours
//! (2026-12-13: "effect plugins as pedals", so a player without an FX rack plugin has FX). Each one plays a period after the stage before it (32 to 64 frames).

use super::*;
use rig::sounds::FxPlugin;

/// One running FX plugin of a sound.
#[derive(Debug, Clone)]
pub(super) struct FxHost {
    pub slot: usize,
    /// The bus it takes as its audio in.
    pub bus: usize,
    pub plugin: String,
    /// The settings it was last given or read back with.
    pub given: PluginState,
}

impl Brain {
    /// Starts, keeps or stops the FX plugin hosts of the sound on slot `s` so they are `want`, in
    /// that order.
    pub(super) fn give_fx_plugins(&mut self, s: usize, want: &[FxPlugin], h: &mut dyn Hosts, o: &mut dyn Out) {
        let had: Vec<FxHost> = self.fx_hosts.remove(&s).unwrap_or_default().into_iter().flatten().collect();
        let now = self.sync_fx_hosts(had, want, h, o);
        if now.iter().any(Option::is_some) {
            self.fx_hosts.insert(s, now);
        }
    }

    /// The hosts `had` made `want`, in that order. A host whose plugin is still wanted keeps
    /// running (moved, or given its new settings); the others stop. Off ones run too, so turning
    /// one back on is instant. One that can't start (no free slot or bus) stays a gap, so the
    /// rest keep their places. A new host takes a chain bus as its audio in.
    pub(super) fn sync_fx_hosts(&mut self, had: Vec<FxHost>, want: &[FxPlugin], h: &mut dyn Hosts, o: &mut dyn Out) -> Vec<Option<FxHost>> {
        let (now, gone) = self.sync_fx_hosts_keeping(had, want, h, o);
        for x in gone {
            self.stop_fx_host(x.slot, h, Some(&mut *o));
        }
        now
    }

    /// `sync_fx_hosts`, giving back the hosts no longer wanted instead of stopping them.
    pub(super) fn sync_fx_hosts_keeping(&mut self, mut had: Vec<FxHost>, want: &[FxPlugin], h: &mut dyn Hosts, o: &mut dyn Out) -> (Vec<Option<FxHost>>, Vec<FxHost>) {
        let mut now: Vec<Option<FxHost>> = Vec::with_capacity(want.len());
        for (i, w) in want.iter().enumerate().take(sounds::MAX_FX_PLUGINS) {
            // The same plugin at the same place first, else the first one of it left.
            let at = if had.get(i).is_some_and(|x| x.plugin == w.plugin) { Some(i) } else { had.iter().position(|x| x.plugin == w.plugin) };
            if let Some(at) = at {
                let mut host = had.remove(at);
                if host.given != w.state {
                    h.remember(host.slot, &w.state); // first: a host restarted mid-call comes back with it
                    if h.call(host.slot, Req::SetState { state: w.state.clone() }) == Some(Resp::Ok) {
                        host.given = w.state.clone();
                    }
                }
                now.push(Some(host));
                continue;
            }
            // No slot or chain bus left: a send's tail ringing out gives way first.
            let taken: Vec<usize> = self.chain_buses_taken().into_iter().chain(now.iter().flatten().map(|x| x.bus)).chain(had.iter().map(|x| x.bus)).collect();
            if self.free_slot().is_none() {
                self.drop_rack_spares(h); // a rack's spare gives way to a sound's effect
            }
            if (self.free_slot().is_none() || !CHAIN_BUSES.clone().any(|b| !taken.contains(&b))) && !self.bus_tails.is_empty() {
                let (x, _) = self.bus_tails.remove(0);
                self.stop_fx_host(x.slot, h, Some(&mut *o));
            }
            let taken: Vec<usize> = self.chain_buses_taken().into_iter().chain(now.iter().flatten().map(|x| x.bus)).chain(had.iter().map(|x| x.bus)).collect();
            let (Some(r), Some(bus)) = (self.free_slot(), CHAIN_BUSES.clone().find(|b| !taken.contains(b))) else {
                self.message = format!("No room for {}: too many effects held ready", sounds::short_name(&w.plugin));
                now.push(None);
                continue;
            };
            self.used[r] = true;
            self.assign(h, r, &w.plugin, &w.state);
            h.remember(r, &w.state);
            self.set_input(r, Some(bus as u8), o);
            o.render(ToRender::Gain { slot: r as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: r as u8, sends: [0.0; SENDS] });
            now.push(Some(FxHost { slot: r, bus, plugin: w.plugin.clone(), given: w.state.clone() }));
        }
        (now, had)
    }

    /// Stops one FX plugin host and frees its slot.
    pub(super) fn stop_fx_host(&mut self, r: usize, h: &mut dyn Hosts, o: Option<&mut dyn Out>) {
        self.release_host(r, h);
        self.used[r] = false;
        self.names.remove(&r);
        self.shapes.remove(&r);
        self.rss_base.remove(&r);
        self.rotary_param.remove(&r);
        self.tempo_told.remove(&r);
        if let Some(o) = o {
            o.render(ToRender::Silence { slot: r as u8 });
            o.render(ToRender::Gain { slot: r as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: r as u8, sends: [0.0; SENDS] });
            self.set_input(r, None, o);
        }
    }

    /// Stops every FX plugin host of the sound on slot `s`; the slots stopped.
    pub(super) fn drop_fx_hosts(&mut self, s: usize, h: &mut dyn Hosts) -> Vec<usize> {
        let hosts = self.fx_hosts.remove(&s).unwrap_or_default();
        hosts.iter().flatten().map(|x| x.slot).inspect(|&r| self.stop_fx_host(r, h, None)).collect()
    }

    /// The buses the sounds' own chains and FX plugins take now.
    pub(super) fn chain_buses_taken(&self) -> Vec<usize> {
        self.inserts
            .values()
            .map(|&(_, b)| b)
            .chain(self.fx_hosts.values().chain(&self.bus_hosts).flatten().flatten().chain(self.bus_tails.iter().map(|(x, _)| x)).map(|x| x.bus))
            .chain(self.rack_tails.iter().map(|t| t.bus))
            .chain(self.fx_tail.iter().flat_map(|t| [t.reverb_bus, t.delay_bus]).flatten())
            .collect()
    }

    /// Slot `s` runs one of a sound's FX plugins.
    pub(super) fn is_fx_host(&self, s: usize) -> bool {
        self.fx_hosts.values().chain(&self.bus_hosts).flatten().flatten().chain(self.bus_tails.iter().map(|(x, _)| x)).any(|x| x.slot == s)
    }

    /// The FX plugin hosts of the sound on slot `s` that `layer` plays through now (not off), in
    /// order: (slot, bus), without one that could not start. Empty while its hosts do not match
    /// its FX plugins yet.
    pub(super) fn fx_chain(&self, s: usize, layer: &Layer) -> Vec<(usize, usize)> {
        let Some(hosts) = self.fx_hosts.get(&s) else { return Vec::new() };
        if hosts.len() != layer.fx_plugins.len() || hosts.iter().zip(&layer.fx_plugins).any(|(x, w)| x.as_ref().is_some_and(|x| x.plugin != w.plugin)) {
            return Vec::new();
        }
        hosts.iter().zip(&layer.fx_plugins).filter(|(_, w)| !w.off).filter_map(|(x, _)| x.as_ref().map(|x| (x.slot, x.bus))).collect()
    }

    /// The host slot of FX plugin `i` of the board shown: the selected sound's, or the shared
    /// send's (`fx_bus`).
    pub(super) fn fx_slot(&self, i: usize) -> Option<usize> {
        let hosts = match self.fx_bus {
            Some(r) => self.bus_hosts.get(r)?,
            None => self.fx_hosts.get(&self.layer_slot()?)?,
        };
        hosts.get(i)?.as_ref().map(|x| x.slot)
    }

    /// The effect plugins of the board shown: the selected sound's, or the shared send's.
    pub(super) fn board_plugins(&self) -> Vec<FxPlugin> {
        match self.fx_bus {
            Some(r) => self.step_fx().bus_plugins.get(r).cloned().unwrap_or_default(),
            None => self.sel_layer().map(|l| l.fx_plugins.clone()).unwrap_or_default(),
        }
    }

    /// The Sound page edits something other than the selected sound's own plugin: a rack, its
    /// own chain or one of its FX plugins.
    pub(super) fn on_chain(&self) -> bool {
        self.editing_rack.is_some() || self.editing_insert || self.editing_fx.is_some()
    }

    /// Changes the FX plugins of the board shown with `f`, then plays them as they are now.
    fn edit_fx_plugins(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, f: impl FnOnce(&mut Vec<FxPlugin>) -> bool) -> bool {
        if let Some(r) = self.fx_bus {
            // First whether the step can take it: `f` may tell its caller what it did.
            if self.own_step_mut().is_none() {
                return false;
            }
            let mut v = self.board_plugins();
            if !f(&mut v) {
                return false;
            }
            self.edit_step_fx(|fx| {
                if fx.bus_plugins.len() <= r {
                    fx.bus_plugins.resize(r + 1, Vec::new());
                }
                fx.bus_plugins[r] = v;
                while fx.bus_plugins.last().is_some_and(Vec::is_empty) {
                    fx.bus_plugins.pop();
                }
            });
        } else {
            let Some(l) = self.sel_layer_mut() else { return false };
            if !f(&mut l.fx_plugins) {
                return false;
            }
            self.mark = Mark::Selected;
            self.edited();
        }
        let page = (self.section, self.page);
        self.apply(h, o); // starts, moves or stops the hosts and routes through them
        (self.section, self.page) = page;
        true
    }

    /// Adds effect `plugin` at the end of the FX plugins of the board shown and edits it.
    pub(super) fn add_fx_plugin(&mut self, plugin: &str, h: &mut dyn Hosts, o: &mut dyn Out) {
        if !self.effects.iter().any(|p| p == plugin) {
            self.message = format!("{} is not an installed effect", sounds::short_name(plugin));
            return;
        }
        if self.fx_bus.is_none() {
            if self.sel_layer().is_some_and(|l| l.is_midi_out()) {
                self.message = "A MIDI out layer makes no sound here, so it has no FX of its own".into();
                return;
            }
            if self.sel_layer().is_none() || self.layer_slot().is_none_or(|s| s == NO_SLOT) {
                return;
            }
        } else if self.cur_step().is_none() {
            return;
        }
        if self.board_plugins().len() >= sounds::MAX_FX_PLUGINS {
            self.message = format!("{} effect plugins at most here", sounds::MAX_FX_PLUGINS);
            return;
        }
        let plugin = plugin.to_string();
        let added = self.edit_fx_plugins(h, o, |v| {
            v.push(FxPlugin { plugin: plugin.clone(), ..Default::default() });
            true
        });
        if added {
            let i = self.board_plugins().len().saturating_sub(1);
            if self.fx_slot(i).is_none() {
                // It could not start: take it off again and keep the "No room" message.
                let message = std::mem::take(&mut self.message);
                self.edit_fx_plugins(h, o, |v| v.pop().is_some());
                self.message = message;
                return;
            }
            self.message = format!("{} added", sounds::short_name(&plugin));
            self.edit_fx_plugin(i, h, o);
        }
    }

    /// The Sound page edits the selected sound's FX plugin `i`.
    pub(super) fn edit_fx_plugin(&mut self, i: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.fx_slot(i).is_none() {
            return;
        }
        self.editing_rack = None;
        self.editing_insert = false;
        self.editing_fx = Some(i);
        self.panel = None;
        self.s4 = None;
        self.sections_for = None;
        self.presets.clear();
        self.refresh(h);
        self.ask_screen("sound", o);
        self.changed = true;
    }

    /// The selected sound's FX plugin `i` bypassed, or on again.
    pub(super) fn bypass_fx_plugin(&mut self, i: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        let mut name = String::new();
        let mut on = false;
        self.edit_fx_plugins(h, o, |v| {
            let Some(p) = v.get_mut(i) else { return false };
            p.off = !p.off;
            name = sounds::short_name(&p.plugin);
            on = !p.off;
            true
        });
        if !name.is_empty() {
            self.message = format!("{name} {}", if on { "on" } else { "bypassed" });
        }
    }

    /// The selected sound's FX plugin `i` swaps places with the next (`delta` 1) or previous one.
    pub(super) fn move_fx_plugin(&mut self, i: usize, delta: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let to = i as i32 + delta.signum();
        let mut moved = false;
        self.edit_fx_plugins(h, o, |v| {
            if to < 0 || to as usize >= v.len() || i >= v.len() {
                return false;
            }
            v.swap(i, to as usize);
            moved = true;
            true
        });
        let follow = match self.editing_fx {
            Some(e) if e == i => Some(to as usize),
            Some(e) if e == to as usize => Some(i),
            _ => None,
        };
        if let (true, Some(e)) = (moved, follow) {
            self.editing_fx = Some(e);
            self.sections_for = None;
            self.refresh(h);
        }
    }

    /// Takes the selected sound's FX plugin `i` out.
    pub(super) fn remove_fx_plugin(&mut self, i: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        let mut name = String::new();
        let removed = self.edit_fx_plugins(h, o, |v| {
            if i >= v.len() {
                return false;
            }
            name = sounds::short_name(&v.remove(i).plugin);
            true
        });
        if removed {
            self.message = format!("{name} removed");
            for r in self.prune(h) {
                o.render(ToRender::Silence { slot: r as u8 });
            }
            if self.editing_fx.is_some() {
                self.editing_fx = None;
                self.sections_for = None;
                self.refresh(h);
            }
        }
    }

    /// After a parameter of the FX plugin being edited changed: its settings into the sound.
    pub(super) fn fx_plugin_edited(&mut self, r: usize, h: &mut dyn Hosts) {
        let Some(i) = self.editing_fx else { return };
        let Some(Resp::State { state }) = h.call(r, Req::GetState) else { return };
        h.remember(r, &state);
        if let Some(b) = self.fx_bus {
            if let Some(host) = self.bus_hosts.get_mut(b).and_then(|v| v.get_mut(i)).and_then(Option::as_mut) {
                host.given = state.clone();
            }
            self.edit_step_fx(|fx| {
                if let Some(p) = fx.bus_plugins.get_mut(b).and_then(|v| v.get_mut(i)) {
                    p.state = state;
                }
            });
            return;
        }
        if let Some(host) = self.layer_slot().and_then(|s| self.fx_hosts.get_mut(&s)).and_then(|v| v.get_mut(i)).and_then(Option::as_mut) {
            host.given = state.clone();
        }
        if let Some(p) = self.sel_layer_mut().and_then(|l| l.fx_plugins.get_mut(i)) {
            p.state = state;
        }
        self.mark = Mark::Selected;
        self.edited();
    }
}
