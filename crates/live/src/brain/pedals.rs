// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Pedals: learned pedal messages and what each does.

use super::*;

impl Brain {
    /// A message from a pedal-capable input (MIDI IN, a Bluetooth or USB controller) at `now`.
    pub fn pedal(&mut self, e: FromRender, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        let (m, din) = match e {
            FromRender::MidiIn(m) => (m, true),
            FromRender::Pedal(m) => (m, false),
            _ => return,
        };
        if din && self.device_control(crate::zone::PORT_DIN, m, h, o) {
            return;
        }
        if m[0] & 0xF0 == 0xB0 && m[1] != 64 && self.expression_learning {
            self.expression_learning = false;
            self.expression_cc = m[1];
            self.message = format!("Expression pedal: controller {}", m[1]);
            self.save_global();
            self.changed = true;
            return;
        }
        if m[0] & 0xF0 == 0xB0 && m[1] == self.expression_cc {
            self.expression = m[2] as f32 / 127.0;
            self.morph_moved(sounds::MorphSource::Expression, self.expression);
            if let Some((layers, slots)) = self.cur_layers() {
                for (l, &s) in layers.iter().zip(slots) {
                    // A layer with no slot of its own (no plugin, or one that did not start)
                    // has no trim to set: `NO_SLOT` is a real slot's number in the engine.
                    if l.expression.is_some() && s != NO_SLOT {
                        o.render(ToRender::Trim { slot: s as u8, gain: l.expression_gain(self.expression) });
                    }
                }
            }
            self.changed = true;
            return;
        }
        match self.pedals.on_msg(m, now) {
            rig::pedals::Heard::Do(a) => self.pedal_action(a, h, o),
            rig::pedals::Heard::Learned(b) => {
                self.message = format!("{}: {}", msg_name(b.msg), b.tap.label());
                self.save_global();
                self.changed = true;
            }
            rig::pedals::Heard::Taken => {}
            rig::pedals::Heard::No if din && self.learning_cc => self.learn_cc(m, o),
            rig::pedals::Heard::No => {}
        }
    }

    /// Held pedals: their hold action once they have been down long enough.
    pub fn pedal_tick(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        if let Some(a) = self.pedals.tick(now) {
            self.pedal_action(a, h, o);
        }
    }

    pub(super) fn pedal_action(&mut self, a: rig::pedals::Action, h: &mut dyn Hosts, o: &mut dyn Out) {
        use rig::pedals::Action;
        if self.trying.is_some() {
            match a {
                Action::NextStep => return self.try_move(1, h, o),
                Action::PrevStep => return self.try_move(-1, h, o),
                Action::NextSong => return self.try_letter(1, h, o),
                Action::PrevSong => return self.try_letter(-1, h, o),
                _ => {}
            }
        }
        let p = match a {
            Action::NextStep => self.set.next_position(self.pos),
            Action::PrevStep => self.set.prev_position(self.pos),
            Action::NextSong => self.set.song_position(self.pos.song + 1),
            Action::PrevSong => self.pos.song.checked_sub(1).and_then(|s| self.set.song_position(s)),
            Action::Rotary => {
                self.rotary(h);
                self.button_lights(o);
                None
            }
            Action::Scene => {
                self.toggle_scene(h, o);
                None
            }
        };
        if let Some(p) = p {
            self.go(p, h, o);
        }
        self.changed = true;
    }
}
