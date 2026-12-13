// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The audio inputs: the voice input, USB audio in, and the USB out strips.

use super::*;

impl Brain {
    /// Where a vocoder's voice comes from (the Settings card), saved.
    pub fn set_voice_in(&mut self, v: rig::sounds::VoiceIn, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.voice_in = v;
        self.save_global();
        self.apply(h, o);
        self.message = match v {
            rig::sounds::VoiceIn::Auto => "Vocoder voice: USB mic when plugged in, else line in".into(),
            rig::sounds::VoiceIn::Line => "Vocoder voice: line in".into(),
            rig::sounds::VoiceIn::Usb => "Vocoder voice: USB mic".into(),
        };
        self.changed = true;
    }

    /// The USB audio input plugged in now (`crate::usbaudio::Device::label`), or none.
    pub fn set_usb_audio(&mut self, label: Option<String>, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.usb_audio != label {
            let presence = self.usb_audio.is_some() != label.is_some();
            if let Some(l) = &label {
                self.message = format!("USB audio in: {l}");
            } else if self.usb_audio.is_some() {
                self.message = "USB audio in unplugged".into();
            }
            self.usb_audio = label;
            self.changed = true;
            if presence {
                self.apply(h, o); // sounds on Auto move between the USB mic and the line in
            }
        }
    }

    /// Where a sound that takes audio (a vocoder) gets it: its own choice, else the Settings
    /// default; Auto is the USB mic while one is plugged in, else the line in. None for a sound
    /// that takes no audio.
    pub(super) fn audio_bus(&self, l: &Layer) -> Option<u8> {
        if !self.line_in_plugins.contains(&l.plugin) {
            return None;
        }
        let usb = match l.audio_in.unwrap_or(self.voice_in) {
            rig::sounds::VoiceIn::Line => false,
            rig::sounds::VoiceIn::Usb => true,
            rig::sounds::VoiceIn::Auto => self.usb_audio.is_some(),
        };
        Some(if usb { engine::USB_IN_BUS } else { engine::LINE_IN_BUS } as u8)
    }

    /// The USB input's level since the last view (shown on the Settings card).
    pub fn set_usb_peak(&mut self, peak: f32) {
        self.usb_peak = self.usb_peak.max(peak);
    }

    /// The mixer's strips as USB pairs: the step's sounds in order (a sound with its own FX as
    /// its chain's output, a MIDI out sound silent), then the line in, the reverb, the delay and
    /// the racks. The returns always have their pair, so they do not move when one is unused.
    pub(super) fn usb_strips(&self) -> [u8; engine::usbout::PAIRS] {
        let mut out = [USB_NONE; engine::usbout::PAIRS];
        let mut strips: Vec<u8> = Vec::new();
        if let Some((ls, slots)) = self.cur_layers() {
            for (l, &s) in ls.iter().zip(slots) {
                strips.push(if s == NO_SLOT || l.is_midi_out() {
                    USB_NONE
                } else {
                    // The last stage it plays through: its last FX plugin that is on, else its own chain.
                    self.fx_chain(s, l).last().map(|&(f, _)| f).or_else(|| l.insert.as_ref().and(self.inserts.get(&s)).map(|&(r, _)| r)).unwrap_or(s) as u8
                });
            }
        }
        strips.push(USB_LINE);
        strips.push(USB_REVERB);
        strips.push(USB_DELAY);
        strips.extend(self.rack_slot.iter().map(|&r| r as u8));
        for (o, s) in out.iter_mut().zip(strips) {
            *o = s;
        }
        out
    }
}
