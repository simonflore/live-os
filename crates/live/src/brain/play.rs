// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Simple mode's Play page (docs/simple-mode.md): what the hardware does there, and the
//! per-song choice between sounds and chords.
//!
//! Ours (2026-12-10): one page over the same step data, not a second format. Pads 1-8
//! pick a sound, pads 9-16 turn the same sounds on and off, Q1-Q3 are the picked sound's first
//! page (its quick page when it has one), Q4 is always its level, the wheel browses presets and
//! a push loads the one shown. A song with sample pads keeps its pads playing samples.

use super::*;

/// dB a Q4 tick moves the picked sound's level by (before acceleration).
const LEVEL_TICK_DB: f32 = 0.5;

impl Brain {
    /// The current song's Play page shows its chords.
    pub(super) fn notes_on(&self) -> bool {
        self.song().is_some_and(|s| self.notes_songs.contains(&s.song_id))
    }

    /// Sounds or chords for the current song, kept with the global settings so each song opens
    /// on the view it was last left on.
    pub(super) fn set_notes(&mut self, on: bool) {
        let Some(id) = self.song().map(|s| s.song_id.clone()) else { return };
        let had = self.notes_songs.contains(&id);
        if on && !had {
            self.notes_songs.push(id);
        } else if !on && had {
            self.notes_songs.retain(|s| *s != id);
        } else {
            return;
        }
        self.changed = true;
        self.save_global();
    }

    /// Play came up: the Q-Links turn the picked sound's first page, not a panel left open on the
    /// Sound page.
    pub(super) fn play_shown(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.hero_for = None;
        self.panel = None;
        self.s4 = None;
        self.editing_rack = None;
        self.editing_insert = false;
        self.editing_fx = None;
        self.fx_bus = None;
        self.section = 0;
        self.page = 0;
        self.refresh(h);
        self.pad_lights(o);
    }

    /// On Play, a device whose panel names hero knobs gets them on Q1-Q3, unless the sound has
    /// a quick page of its own (the player's choice comes first). Looked up once per sound.
    pub(super) fn play_hero(&mut self, s: usize, h: &mut dyn Hosts) {
        if self.s4.is_some() || self.panel.is_some() || self.on_quick() || self.hero_for == Some(s) {
            return;
        }
        self.hero_for = Some(s);
        if let Some(mut p) = self.open_s4(s, h) {
            if !p.view.panel.hero.is_empty() {
                p.tab = rig::panel::PLAY_TAB.into();
                self.s4 = Some(p);
                self.page = 0;
            }
        }
    }

    /// Play went away: the hero knobs are Play's, not a panel to find open on the Sound page.
    pub(super) fn play_left(&mut self) {
        self.play_fx = false;
        self.hero_for = None;
        if self.s4.as_ref().is_some_and(|p| p.tab == rig::panel::PLAY_TAB) {
            self.s4 = None;
            self.section = 0;
            self.page = 0;
        }
    }

    pub(super) fn play_select(&mut self, layer: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.browse = None;
        self.play_fx = false;
        self.select(layer, h, o);
        self.play_shown(h, o);
    }

    pub(super) fn play_knob(&mut self, knob: u8, ticks: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.play_fx {
            return self.play_fx_knob(knob, ticks, h, o);
        }
        if knob == 4 {
            let db = ticks as f32 * LEVEL_TICK_DB * self.knob_gain;
            self.command(Cmd::Level { delta_db: db }, h, o);
        } else {
            self.knob(knob, ticks, h, o);
        }
    }

    /// The wheel turns through the picked sound's presets without loading them.
    pub(super) fn play_wheel(&mut self, ticks: i32, h: &mut dyn Hosts) {
        let Some(s) = self.sel_slot() else { return };
        let Some(Resp::Info { num_programs, program, .. }) = h.call(s, Req::Info) else { return };
        if num_programs <= 0 {
            self.message = "This plugin has no presets to step through".into();
            return;
        }
        if self.browse.is_none() && self.presets.len() != num_programs as usize {
            if let Some(Resp::Programs { names }) = h.call(s, Req::Programs) {
                self.presets = names;
            }
        }
        let from = self.browse.unwrap_or(program);
        self.browse = Some((from + ticks).rem_euclid(num_programs));
    }

    /// The wheel's push: the preset browsed to is loaded. False when nothing was being browsed.
    pub(super) fn play_push(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) -> bool {
        let Some(i) = self.browse.take() else { return false };
        self.set_program(i, h, o);
        true
    }

    pub(super) fn play_pad(&mut self, pad: u8, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(i) = (pad as usize).checked_sub(1) else { return }; // pads are 1-16
        if i < 8 {
            self.play_select(i, h, o);
        } else if i - 8 < self.cur_layers().map_or(0, |(l, _)| l.len()) {
            self.command(Cmd::LayerMute { layer: i - 8 }, h, o);
            self.pad_lights(o);
        }
    }

    /// Pads 1-8 as on the Sound page (bright the picked sound), pads 9-16 each sound's on/off:
    /// lit in its colour while it plays, faint red when off.
    pub(super) fn play_pad_lights(&self, o: &mut dyn Out) {
        let ii = self.on_ii();
        let muted: Vec<bool> = self.cur_layers().map(|(l, _)| l.iter().map(|x| x.muted(ii)).collect()).unwrap_or_default();
        for i in 0..8usize {
            let c = rig::proto::LAYER_RGB[i];
            let (pick, on) = match muted.get(i) {
                None => ([0, 0, 0], [0, 0, 0]),
                Some(&m) => {
                    let pick = if i == self.selected { c } else { [c[0] / 8, c[1] / 8, c[2] / 8] };
                    (pick, if m { [12, 0, 0] } else { c })
                }
            };
            o.led(Led::Pad { index: i as u8, rgb: pick });
            o.led(Led::Pad { index: 8 + i as u8, rgb: on });
        }
        self.button_lights(o);
    }
}

/// How far one Q-Link tick moves the lit sounds' sends on the FX row (before acceleration).
const SEND_TICK: f32 = 0.01;

impl Brain {
    /// The FX row opens (or closes): Q1 reverb and Q2 delay move the sends of every lit sound
    /// together, Q3 the reverb's decay, Q4 the delay's time. Ours (2026-12-10): Simple's one
    /// place for the step's space; each sound's own sends stay on the Mixer and the Sound page.
    pub(super) fn set_play_fx(&mut self, on: bool, h: &mut dyn Hosts, o: &mut dyn Out) {
        let on = on && self.screen == "play";
        if on == self.play_fx {
            return;
        }
        self.play_fx = on;
        self.browse = None;
        if !on {
            self.play_shown(h, o);
        }
        self.refresh(h);
        self.changed = true;
    }

    /// The sounds the FX row moves: those that play into the mix now (on, not MIDI out).
    fn lit_layers(&self) -> Vec<usize> {
        let ii = self.on_ii();
        self.cur_layers()
            .map(|(ls, _)| ls.iter().enumerate().filter(|(_, l)| !l.is_midi_out() && !l.mute && !(ii && l.mute_ii)).map(|(i, _)| i).collect())
            .unwrap_or_default()
    }

    /// The lit sounds' send to unit `u`, on average.
    fn lit_send(&self, u: usize) -> f32 {
        let lit = self.lit_layers();
        let Some((ls, _)) = self.cur_layers() else { return 0.0 };
        if lit.is_empty() {
            return 0.0;
        }
        lit.iter().map(|&i| ls[i].sends[u]).sum::<f32>() / lit.len() as f32
    }

    /// The FX row's four Q-Links, for the view.
    pub(super) fn play_fx_knobs(&self) -> Vec<KnobView> {
        let fx = self.step_fx();
        let send = |u: usize, on: bool, name: &str| {
            let v = self.lit_send(u);
            let display = if !on || v <= 0.0 { "Off".to_string() } else { format!("{:.0}%", v * 100.0) };
            KnobView { name: name.into(), display, value: if on { v } else { 0.0 }, keep: false, source: String::new() }
        };
        vec![
            send(0, fx.reverb, "Reverb"),
            send(1, fx.delay, "Delay"),
            KnobView { name: "Decay".into(), display: format!("{:.0}%", fx.units.reverb_decay * 100.0), value: fx.units.reverb_decay, keep: false, source: String::new() },
            KnobView { name: "Time".into(), display: fx.units.delay_note.label().into(), value: rig::sounds::DelayNote::ALL.iter().position(|n| *n == fx.units.delay_note).unwrap_or(0) as f32 / 3.0, keep: false, source: String::new() },
        ]
    }

    /// A Q-Link on the open FX row.
    pub(super) fn play_fx_knob(&mut self, knob: u8, ticks: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        match knob {
            1 | 2 => {
                let u = knob as usize - 1;
                let d = ticks as f32 * SEND_TICK * self.knob_gain;
                for i in self.lit_layers() {
                    self.edit_layer_at(i, o, |l| l.sends[u] = ((l.sends[u] + d).clamp(0.0, 1.0) * 100.0).round() / 100.0);
                }
                // Sending to a unit the step has off switches it on; all sends at zero, off.
                let fx = self.step_fx();
                let on = if u == 0 { fx.reverb } else { fx.delay };
                let want = self.lit_send(u) > 0.0;
                if on != want && (want || ticks < 0) {
                    self.edit_step_fx(|f| if u == 0 { f.reverb = want } else { f.delay = want });
                    self.render_fx(o);
                }
            }
            3 => self.set_fx(0, "decay", ticks as f32 * 0.25 * self.knob_gain, o),
            4 => {
                self.fx_time_ticks += ticks;
                if self.fx_time_ticks.abs() >= 4 {
                    let d = self.fx_time_ticks.signum() as f32;
                    self.fx_time_ticks = 0;
                    self.set_fx(1, "time", d, o);
                }
            }
            _ => return,
        }
        self.refresh(h);
        self.changed = true;
    }
}
