// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The surface's lights: pads, buttons, steps.

use super::*;

impl Brain {
    /// Pads 1-8 show the step's layers in their colours (bright the selected one, dim the
    /// others, faint red a muted one), pads 9-16 the parameter sections (bright the current one).
    pub(super) fn pad_lights(&self, o: &mut dyn Out) {
        if self.seq.held {
            return self.parts_pad_lights(o);
        }
        if self.sample_pad_lights(o) {
            return;
        }
        if self.screen == "play" {
            return self.play_pad_lights(o);
        }
        if self.screen != "sound" {
            return self.step_lights(o);
        }
        let ii = self.on_ii();
        let layers: Vec<bool> = self.cur_layers().map(|(l, _)| l.iter().map(|x| x.muted(ii)).collect()).unwrap_or_default();
        for i in 0..8usize {
            let c = rig::proto::LAYER_RGB[i];
            let rgb = match layers.get(i) {
                None => [0, 0, 0],
                Some(true) => [12, 0, 0],
                Some(false) if i == self.selected => c,
                Some(false) => [c[0] / 8, c[1] / 8, c[2] / 8],
            };
            o.led(Led::Pad { index: i as u8, rgb });
        }
        let bank = self.section / 8;
        for i in 0..8usize {
            let rgb = match self.sections.get(bank * 8 + i) {
                None => [0, 0, 0],
                Some(_) => {
                    let c = self.section_rgb(bank * 8 + i);
                    if bank * 8 + i == self.section { c } else { [c[0] / 7, c[1] / 7, c[2] / 7] }
                }
            };
            o.led(Led::Pad { index: 8 + i as u8, rgb });
        }
        for (b, button) in [Button::BankA, Button::BankB, Button::BankC, Button::BankD].into_iter().enumerate() {
            let value = if b * 8 >= self.sections.len() { 0 } else if b == bank { 3 } else { 1 };
            o.led(Led::Button { note: button.note(), value });
        }
        o.led(Led::Button { note: Button::KeyRanges.note(), value: if self.learning.is_some() { 3 } else { 1 } });
        self.button_lights(o);
    }

    /// The buttons that do something are lit (bright while they are on), the rest dark.
    pub(super) fn button_lights(&self, o: &mut dyn Out) {
        for (button, on) in [
            (Button::Minus, false),
            (Button::Plus, false),
            (Button::PlayStart, false),
            (Button::Stop, false),
            (Button::QLink, self.on_quick()),
            (Button::Mixer, self.screen == "mixer"),
            (Button::Menu, false),
            (Button::TrackEdit, false),
            (Button::FullLevel, false),
            // Panic stays lit as the engine lit it at the start (HARDWARE.md: value 1 showed
            // nothing on ERASE).
            (Button::Erase, true),
            (Button::Rec, self.learning_cc),
            (Button::SampleEdit, self.editing_insert),
            (Button::TapTempo, self.tapped.is_some()),
            (Button::TrackMute, false),
            (Button::Copy, false),
            (Button::Sounds, self.screen == "sound"),
            (Button::Main, self.screen == "perform" || self.screen == "play"),
            (Button::NextSeq, self.screen == "setlist"),
            (Button::Browser, false),
            (Button::NoteRepeat, self.rotary_fast),
            (Button::TcOnOff, self.on_ii()),
            (Button::Arp, self.arp_lamps().0),
            (Button::Latch, self.arp_lamps().1),
            (Button::Levels16, self.midi.keybed_aux()),
        ] {
            o.led(Led::Button { note: button.note(), value: if on { 3 } else { 1 } });
        }
        // The octave buttons as on the MPC: off when the keybed is home, brighter per octave moved.
        let far = |o: i8| o.unsigned_abs().min(3);
        o.led(Led::Button { note: Button::OctDown.note(), value: if self.keybed_oct < 0 { far(self.keybed_oct) } else { 0 } });
        o.led(Led::Button { note: Button::OctUp.note(), value: if self.keybed_oct > 0 { far(self.keybed_oct) } else { 0 } });
    }

    /// On stage, pads 1-16 are the song's steps: the step playing bright, the others dim in the
    /// colour of their kind (verse, chorus, bridge…), pads past the song dark.
    pub(super) fn step_lights(&self, o: &mut dyn Out) {
        let song = self.song();
        let n = song.map_or(0, |s| s.sequence_len());
        for i in 0..16usize {
            let rgb = if i >= n {
                [0, 0, 0]
            } else {
                let name = song.and_then(|s| s.step_at(i)).and_then(|st| st.name.clone()).unwrap_or_default();
                let c = step_colour(&name);
                if i == self.pos.step { c } else { [c[0] / 9, c[1] / 9, c[2] / 9] }
            };
            o.led(Led::Pad { index: i as u8, rgb });
        }
        for button in [Button::BankA, Button::BankB, Button::BankC, Button::BankD] {
            o.led(Led::Button { note: button.note(), value: 0 });
        }
        o.led(Led::Button { note: Button::KeyRanges.note(), value: 0 });
        self.button_lights(o);
    }
}
