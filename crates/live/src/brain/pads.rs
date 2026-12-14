// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Samples on pads, the brain's side (`docs/samples.md`): which pads the step plays, the kit sent
//! to the render loop, the pad router's role, the sample screens' ops, and the pad lights.

use super::*;
use crate::desk::Effect;
use crate::pads::{kit_from_addr, kit_to_addr, PadLayout, PadRole};
use rig::samples::{PadAssign, SampleOp};

/// The screens that edit a sample: the pads play its slices there.
pub(super) fn editing_screen(screen: &str) -> bool {
    matches!(screen, "chop" | "clean" | "send")
}

/// Frames a Q-Link detent moves a slice edge (10 ms), and the wheel's or SHIFT's (1 ms).
const NUDGE: i64 = 441;
const FINE: i64 = 44;

impl Brain {
    /// Chop or Clean is on the screen: the Q-Links, the wheel, PLAY and STOP work the sample.
    pub(super) fn sample_hands(&self) -> bool {
        matches!(self.screen.as_str(), "chop" | "clean") && self.desk.slices_len() > 0
    }

    /// Q1..Q4 on Chop: start, end, the mode's setting, zoom; on Clean: gain, fade in, fade out,
    /// zoom (docs/samples.md).
    pub(super) fn sample_knob(&mut self, knob: u8, ticks: i32, o: &mut dyn Out) {
        let step = if self.shift { FINE } else { NUDGE };
        let op = match (self.screen.as_str(), knob) {
            ("chop", 1) => SampleOp::Nudge { end: false, frames: ticks as i64 * step },
            ("chop", 2) => SampleOp::Nudge { end: true, frames: ticks as i64 * step },
            ("chop", 3) => SampleOp::Setting { delta: ticks },
            ("clean", 1) => SampleOp::Tool { tool: "gain".into(), delta: ticks },
            ("clean", 2) => SampleOp::Tool { tool: "fade_in".into(), delta: ticks },
            ("clean", 3) => SampleOp::Tool { tool: "fade_out".into(), delta: ticks },
            (_, 4) => SampleOp::Zoom { delta: ticks.signum() },
            _ => return,
        };
        self.samples_op(op, o);
    }

    /// The wheel nudges the selected slice's start by 1 ms (SHIFT: its end).
    pub(super) fn sample_wheel(&mut self, ticks: i32, o: &mut dyn Out) {
        self.samples_op(SampleOp::Nudge { end: self.shift, frames: ticks as i64 * FINE }, o);
    }

    /// The pads the step playing now has: the song's, with the step's own over them.
    pub(super) fn song_pads(&self) -> Vec<PadAssign> {
        let Some(song) = self.song() else { return Vec::new() };
        let Some(l) = self.loaded.get(&song.song_id) else { return Vec::new() };
        let step: &[PadAssign] = self.source().and_then(|src| l.sounds.steps.get(&src)).map_or(&[], |s| &s.pads);
        rig::samples::effective(&l.sounds.pads, step)
    }

    fn wanted_role(&self, pads: &[PadAssign]) -> PadRole {
        if self.seq.held {
            // The parts pads, while TRACK MUTE is held: every pad comes to the brain.
            PadRole::Steps
        } else if editing_screen(&self.screen) && self.desk.editing().is_some() {
            PadRole::Chop
        } else if self.screen == "padboard" {
            // The pad board: the pads play the song's, and a hit picks the pad to show.
            PadRole::Samples
        } else if self.pads_playing() && self.screen != "sound" {
            // The pads play notes (SHIFT + 16 LEVELS, or an MPC without keys): on every page
            // but the Sound page, whose pads and banks pick sounds and sections; over a kit too.
            PadRole::Notes
        } else if !pads.is_empty() && self.screen != "sound" {
            PadRole::Samples
        } else {
            PadRole::Steps
        }
    }

    /// Send the pads' role and kit when they changed (`force`: the kit's buffers changed).
    pub(super) fn refresh_pads(&mut self, force: bool, o: &mut dyn Out) {
        let pads = self.song_pads();
        let role = self.wanted_role(&pads);
        if !self.pad_role_sent || role != self.pad_role {
            self.pad_role = role;
            self.pad_role_sent = true;
            o.render(ToRender::Pads(role.code()));
        }
        if role == PadRole::Notes {
            let layout = self.pad_layout();
            if self.pad_layout_sent != Some(layout) {
                self.pad_layout_sent = Some(layout);
                o.render(ToRender::PadLayout(layout));
            }
        }
        let bar = self.bar_beats();
        let ports: Vec<(String, Option<u8>)> = pads.iter().filter_map(|p| p.midi.as_ref()).map(|m| (m.device.clone(), self.pad_port(&m.device))).collect();
        let want = (pads, role == PadRole::Chop, (bar.to_bits(), ports));
        if force || self.kit_sent.as_ref() != Some(&want) {
            let kit = if want.1 {
                self.desk.chop_kit()
            } else {
                let ports = want.2 .1.clone();
                let port_of = move |name: &str| ports.iter().find(|(n, _)| n == name).and_then(|(_, p)| *p);
                self.desk.kit(&want.0, &crate::desk::KitTime { bar_beats: bar, port_of: &port_of })
            };
            o.render(ToRender::Kit(kit_to_addr(kit)));
            self.kit_sent = Some(want);
        }
        self.pad_lights(o);
    }

    /// The song's bar in quarter notes (4/4: 4, 6/8: 3).
    pub(super) fn bar_beats(&self) -> f64 {
        let m = self.song().map(|s| s.meter_or_default()).unwrap_or(setlist::Meter { beats: 4, unit: 4 });
        let unit = if matches!(m.unit, 1 | 2 | 4 | 8 | 16 | 32) { m.unit } else { 4 };
        m.beats.max(1) as f64 * 4.0 / unit as f64
    }

    /// The render loop's port of a MIDI pad's device, when it is plugged in and takes MIDI.
    pub(super) fn pad_port(&self, device: &str) -> Option<u8> {
        self.midi.port_of(device).filter(|p| p.present && p.output).map(|p| p.id)
    }

    pub(super) fn samples_op(&mut self, op: SampleOp, o: &mut dyn Out) {
        if self.board_op(&op, o) {
            return;
        }
        let fx = self.desk.op(op);
        self.take_effect(fx, o);
    }

    pub(super) fn take_effect(&mut self, fx: Effect, o: &mut dyn Out) {
        if let Some((pads, whole_song)) = fx.send {
            self.store_pads(pads, whole_song);
        }
        self.refresh_pads(fx.kit, o);
        if let Some((pad, velocity)) = fx.hit {
            o.render(ToRender::PadHit { pad: pad as u8, velocity });
        }
        self.changed = true;
    }

    fn store_pads(&mut self, pads: Vec<PadAssign>, whole_song: bool) {
        if whole_song {
            let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
            let Some(l) = self.loaded.get_mut(&g) else { return };
            for p in pads {
                rig::samples::put(&mut l.sounds.pads, p);
            }
        } else if let Some(st) = self.own_step_mut() {
            for p in pads {
                rig::samples::put(&mut st.pads, p);
            }
        }
        self.mark = super::Mark::Nothing;
        self.edited();
    }

    /// The render loop is done with a kit: free it here.
    pub(super) fn retire_kit(&mut self, addr: usize) {
        // SAFETY: the render loop hands back each kit it got from `refresh_pads` once.
        drop(unsafe { kit_from_addr(addr) });
    }

    /// The pads play notes: the player's pick, else the MPC's default (on without keys).
    pub(super) fn pads_playing(&self) -> bool {
        self.pads_on.unwrap_or(self.pads_keyless)
    }

    /// The root and scale the pads play in: the PADS window's, else the song's key as played
    /// (C major without one). Ours: MPC OS sets them in its Pad Perform window only.
    pub(super) fn pad_key(&self) -> (u8, rig::harmony::Scale) {
        let song = self.song_key();
        let tonic = self.pads.root.or(song.map(|k| k.tonic)).unwrap_or(0);
        let scale = match self.pads.scale {
            rig::harmony::Scale::Key => song.map_or(rig::harmony::Scale::Major, |k| k.scale()),
            s => s,
        };
        (tonic, scale)
    }

    /// The pads' layout, as the render loop plays it.
    pub(super) fn pad_layout(&self) -> PadLayout {
        let (tonic, scale) = self.pad_key();
        let mut l = PadLayout::new(self.pads.kind, tonic, scale.steps());
        l.set_chord(self.pads.chord, self.pads.chromatic_chord);
        l.octave = self.pads.octave;
        l.bank = self.note_bank;
        l
    }

    /// SHIFT + 16 LEVELS, MPC OS's Notes key on the MPC Key 37: the pads play notes, or go back
    /// to what they did. On, the PADS window opens (MPC OS's Pad Perform window); off, it closes.
    pub(super) fn toggle_pads(&mut self, o: &mut dyn Out) {
        self.pads_on = Some(!self.pads_playing());
        self.note_pads_held = 0;
        self.refresh_pads(false, o);
        if !self.pads_playing() {
            self.ask_screen("pads-off", o);
            self.say("PADS: back to steps · SHIFT + 16 LEVELS: notes");
        } else {
            self.ask_screen("pads", o);
            self.say_note_bank();
        }
        self.save_global();
    }

    /// The PADS window: `field` ("on", "kind", "root", "scale", "octave", "chord") steps by
    /// `delta`.
    pub(super) fn pad_perform_edit(&mut self, field: &str, delta: i32, o: &mut dyn Out) {
        use rig::sounds::{cycle, ChromaticChord, PadChord, PadKind};
        let p = &mut self.pads;
        match field {
            "on" => return self.toggle_pads(o),
            "kind" => p.kind = cycle(&PadKind::ALL, p.kind, delta),
            // None (the song's key), then C to B.
            "root" => {
                let now = p.root.map_or(0, |r| r as i32 + 1);
                let next = (now + delta).rem_euclid(13);
                p.root = (next > 0).then(|| (next - 1) as u8);
            }
            "scale" => p.scale = cycle(&rig::harmony::Scale::ALL, p.scale, delta),
            "octave" => p.octave = (p.octave as i32 + delta).clamp(-2, 4) as i8,
            "chord" if p.kind == PadKind::ChromaticChords => p.chromatic_chord = cycle(&ChromaticChord::ALL, p.chromatic_chord, delta),
            "chord" => p.chord = cycle(&PadChord::ALL, p.chord, delta),
            _ => return,
        }
        self.refresh_pads(false, o);
        if self.pad_role == PadRole::Notes {
            self.say_note_bank();
        }
        self.save_global();
        self.changed = true;
    }

    /// PAD BANK while the pads play notes: A-D, SHIFT for E-H. True when it was taken.
    pub(super) fn note_bank_button(&mut self, b: usize, o: &mut dyn Out) -> bool {
        if self.pad_role != PadRole::Notes || b >= 4 {
            return false;
        }
        self.note_bank = crate::pads::note_bank(b as u8, self.shift);
        self.refresh_pads(false, o);
        self.say_note_bank();
        true
    }

    /// A pad playing notes went down or up (the render loop tells): it lights while held.
    pub(super) fn note_pad(&mut self, pad: u8, down: bool, o: &mut dyn Out) {
        let bit = 1u16 << (pad.clamp(1, 16) - 1);
        if down {
            self.note_pads_held |= bit;
        } else {
            self.note_pads_held &= !bit;
        }
        if self.pad_role == PadRole::Notes {
            self.pad_lights(o);
        }
    }

    /// What the pads play, in words ("Chords 1-3-5 in E minor").
    pub(super) fn pads_label(&self) -> String {
        use rig::sounds::PadKind;
        let (tonic, scale) = self.pad_key();
        let key = format!("{} {}", rig::harmony::NAMES[tonic as usize % 12], scale.label().to_lowercase());
        match self.pads.kind {
            PadKind::Chromatic => format!("Chromatic from {}", rig::harmony::NAMES[tonic as usize % 12]),
            PadKind::Notes => format!("Notes in {key}"),
            PadKind::Chords => format!("Chords {} in {key}", self.pads.chord.label()),
            PadKind::ChromaticChords => format!("{} chords on {key}", self.pads.chromatic_chord.label()),
        }
    }

    /// What each pad of the bank plays, for the PADS window: a note name, or a chord's name.
    pub(super) fn pad_names(&self) -> Vec<String> {
        let l = self.pad_layout();
        (1..=16)
            .map(|p| {
                let n = l.notes(self.note_bank, p);
                match n.as_slice() {
                    [] => String::new(),
                    [one] => super::note_name(*one),
                    many => rig::harmony::Chord::of_notes(many).map_or_else(|| super::note_name(many[0]), |c| c.name()),
                }
            })
            .collect()
    }

    /// The PADS window's view.
    pub(super) fn pads_view(&self) -> rig::proto::PadsView {
        use rig::sounds::PadKind;
        let p = &self.pads;
        rig::proto::PadsView {
            on: self.pads_playing(),
            kind: p.kind.label().into(),
            root: p.root.map_or("Song".into(), |r| rig::harmony::NAMES[r as usize % 12].into()),
            scale: p.scale.label().into(),
            octave: p.octave,
            chord: match p.kind {
                PadKind::Chords => p.chord.label().into(),
                PadKind::ChromaticChords => p.chromatic_chord.label().into(),
                _ => String::new(),
            },
            label: self.pads_label(),
            bank: self.note_bank,
            names: self.pad_names(),
        }
    }

    fn say_note_bank(&mut self) {
        let (l, bank) = (self.pad_layout(), self.note_bank);
        let roots: Vec<u8> = (1..=16).filter_map(|p| l.notes(bank, p).first()).collect();
        let range = match (roots.first(), roots.last()) {
            (Some(&lo), Some(&hi)) => format!("{}–{}", super::note_name(lo), super::note_name(hi)),
            _ => "no notes".into(),
        };
        let letter = (b'A' + bank) as char;
        let what = self.pads_label();
        self.say(&format!("PADS: {what} · bank {letter}: {range} · SHIFT + pad: the page's own"));
    }

    /// The pads in Pad Perform's way: the root in the selected sound's colour, the rest of the
    /// scale dim (Chromatic: the notes outside it nearly dark), a pad held white, pads past 127
    /// dark.
    fn note_pad_lights(&self, o: &mut dyn Out) {
        let c = rig::proto::LAYER_RGB[self.selected % rig::proto::LAYER_RGB.len()];
        let l = self.pad_layout();
        for i in 0..16u8 {
            let rgb = match l.notes(self.note_bank, i + 1).first() {
                None => [0, 0, 0],
                Some(_) if self.note_pads_held & (1 << i) != 0 => [127, 127, 127],
                Some(n) if l.is_root(n) => c,
                Some(n) if !l.in_scale(n) => [2, 2, 2],
                Some(_) => [c[0] / 6, c[1] / 6, c[2] / 6],
            };
            o.led(Led::Pad { index: i, rgb });
        }
        for (b, button) in [Button::BankA, Button::BankB, Button::BankC, Button::BankD].into_iter().enumerate() {
            o.led(Led::Button { note: button.note(), value: if self.note_bank as usize % 4 == b { 3 } else { 1 } });
        }
        o.led(Led::Button { note: Button::KeyRanges.note(), value: if self.learning.is_some() { 3 } else { 1 } });
        self.button_lights(o);
    }

    /// What the render thread says the sample pads do (`Meters::pads`), with the time for the
    /// blink of the pads that wait: the lights follow when it changes.
    pub fn set_pad_state(&mut self, bits: [u64; 2], bank: u8, now: std::time::Instant, o: &mut dyn Out) {
        // Waiting pads blink at 4 Hz (as MPC OS blinks a clip that waits for its launch).
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let epoch = *EPOCH.get_or_init(|| now);
        let blink = bits[1] != 0 && (now.saturating_duration_since(epoch).as_millis() / 125) % 2 == 0;
        let state = (bits, bank.min(3), blink);
        if state == self.pad_state {
            return;
        }
        if bits != self.pad_state.0 {
            self.changed = true; // the screen's pad board shows them too
        }
        self.pad_state = state;
        if matches!(self.pad_role, PadRole::Samples) {
            self.pad_lights(o);
        }
    }

    /// Pads lit for samples: assigned pads of the bank in their colours (dim), bright while they
    /// play, blinking while they wait for their beat or bar; the rest dark. Returns false when
    /// the pads are not showing samples.
    pub(super) fn sample_pad_lights(&self, o: &mut dyn Out) -> bool {
        let ([playing, waiting], bank, blink) = self.pad_state;
        let first = bank as u16 * 16;
        let lit: Vec<u16> = match self.pad_role {
            PadRole::Steps => return false,
            PadRole::Notes => {
                self.note_pad_lights(o);
                return true;
            }
            PadRole::Samples => self.kit_sent.as_ref().map(|(p, ..)| p.iter().map(|a| a.pad as u16).filter(|&p| (first..first + 16).contains(&p)).map(|p| p - first).collect()).unwrap_or_default(),
            PadRole::Chop => {
                let n = self.desk.slices_len().min(16);
                (0..n as u16).collect()
            }
        };
        let samples = matches!(self.pad_role, PadRole::Samples);
        for i in 0..16u16 {
            let c = rig::proto::LAYER_RGB[i as usize % rig::proto::LAYER_RGB.len()];
            let dim = [c[0] / 3, c[1] / 3, c[2] / 3];
            let k = (first + i) as u64;
            let rgb = if !lit.contains(&i) {
                [0, 0, 0]
            } else if samples && playing >> k & 1 == 1 {
                c
            } else if samples && waiting >> k & 1 == 1 {
                if blink { c } else { dim }
            } else {
                dim
            };
            o.led(Led::Pad { index: i as u8, rgb });
        }
        true
    }
}
