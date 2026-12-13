// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sequencer on the brain's side (docs/sequencer.md): a song's parts to the render thread,
//! each part's layer in the current step, the step's cues, PLAY / PLAY START / STOP, part mutes,
//! MIDI file import, and what the PARTS tab shows.
//!
//! Ours (2026-12-10): the sequencer is off until it is turned on in Settings, and even then a
//! song without parts looks and works exactly as before. Parts play into a step's layer, found by
//! name, so each step's sound for that layer is what a part plays.

use super::*;
use crate::midiout::MAX_OUT;
use rig::parts::{Parts, MAX_PARTS};

/// How long a second STOP press counts as "now" rather than "at the next bar".
const STOP_AGAIN: Duration = Duration::from_secs(2);

/// The sequencer's state in the brain.
#[derive(Default)]
pub(super) struct Seq {
    /// The song whose parts the render thread has, the edit count and the transpose they went
    /// with.
    told: Option<(String, u64, i8)>,
    /// Bumped by every edit to the song's parts.
    pub(in crate::brain) gen: u64,
    /// The step whose cues went last (song, position in its steps).
    cued: Option<(String, usize)>,
    slots: Option<[u8; MAX_PARTS]>,
    /// From the render loop: each part's report, the transport's beat, parts playing,
    /// transport running.
    reports: [u32; MAX_PARTS],
    beat: f64,
    pub(super) playing: bool,
    running: bool,
    /// Parts muted this song (from the PARTS tab), reset to the parts' own when a song starts.
    mute: [bool; MAX_PARTS],
    /// MIDI files found for an import.
    pub(in crate::brain) files: Vec<(std::path::PathBuf, String)>,
    stop_pressed: Option<Instant>,
    /// TRACK MUTE is held: the pads are the parts pads (1-8 mutes, 9-12 variations, 13 fill,
    /// 14-16 sections). `pad_used`: a pad was pressed in this hold (no Mute on release).
    pub(super) held: bool,
    pad_used: bool,
    fill: bool,
    /// NEXT SEQ is held while the parts play: they vamp.
    pub(super) vamp: bool,
}

/// The pads' colours for parts 1-8, as the screen's part colours (`Palette.part1`..).
const PART_RGB: [[u8; 3]; MAX_PARTS] = [[40, 70, 127], [71, 61, 127], [0, 112, 102], [77, 112, 46], [127, 47, 81], [96, 48, 127], [115, 105, 37], [92, 94, 99]];

impl Brain {
    /// The current song's parts, when the sequencer is on and the song has any.
    pub(super) fn parts(&self) -> Option<&Parts> {
        if !self.sequencer {
            return None;
        }
        let song = self.song()?;
        let p = &self.loaded.get(&song.song_id)?.sounds.parts;
        (!p.is_empty()).then_some(p)
    }

    /// Tells the render thread what changed: the song's parts, the parts' layers in this step,
    /// and this step's cues. Called whenever a step is applied.
    pub(super) fn tell_parts(&mut self, o: &mut dyn Out) {
        let Some(parts) = self.parts().cloned() else {
            if self.seq.told.take().is_some() {
                o.render(ToRender::PartsStop { now: true });
                o.render(ToRender::Parts { addr: 0, transpose: 0 });
                self.seq.playing = false;
            }
            self.seq.cued = None;
            self.seq.slots = None;
            return;
        };
        let Some(song) = self.song().map(|s| s.song_id.clone()) else { return };
        let transpose = self.song_transpose();
        let new_song = self.seq.told.as_ref().is_none_or(|(g, ..)| *g != song);
        if new_song && self.seq.told.is_some() {
            // Another song: its parts start from PLAY, never from where the last song's were.
            o.render(ToRender::PartsStop { now: true });
            self.seq.playing = false;
            self.seq.vamp = false;
            self.seq.fill = false;
        }
        if self.seq.told != Some((song.clone(), self.seq.gen, transpose)) {
            o.render(ToRender::Parts { addr: crate::parts::to_addr(Box::new(parts.clone())), transpose });
            self.seq.told = Some((song.clone(), self.seq.gen, transpose));
            if new_song {
                // Every mute, past the song's parts too: one left from the last song would keep
                // its variations from matching and mute a part added later.
                for p in 0..MAX_PARTS {
                    let mute = parts.list.get(p).is_some_and(|part| part.mute);
                    self.seq.mute[p] = mute;
                    o.render(ToRender::PartMute { part: p as u8, mute });
                }
            }
        }
        let slots = self.part_slots(&parts);
        if self.seq.slots != Some(slots) {
            o.render(ToRender::PartSlots(slots));
            self.seq.slots = Some(slots);
        }
        let here = (song, self.pos.step);
        if self.seq.cued.as_ref() != Some(&here) {
            if self.seq.cued.as_ref().is_some_and(|(g, _)| *g == here.0) {
                if let Some(step) = self.step_id() {
                    o.render(ToRender::PartsCue(std::array::from_fn(|p| if p < parts.list.len() { parts.cue(&step, p).code() } else { -1 })));
                }
            }
            self.seq.cued = Some(here);
        }
    }

    /// Each part's slot in this step: the layer named as its target (a MIDI out layer's slot
    /// for one of those); none when the step has no such layer or it is muted.
    fn part_slots(&self, parts: &Parts) -> [u8; MAX_PARTS] {
        let mut out = [crate::parts::NO_SLOT; MAX_PARTS];
        let Some((layers, slots)) = self.cur_layers() else { return out };
        let on_ii = self.on_ii();
        for (p, part) in parts.list.iter().enumerate().take(MAX_PARTS) {
            let found = layers.iter().position(|l| l.name == part.target).or_else(|| {
                let want = rig::parts::norm(&part.target);
                layers.iter().position(|l| rig::parts::norm(&l.name) == want)
            });
            let Some(i) = found else { continue };
            let layer = &layers[i];
            if layer.muted(on_ii) {
                continue;
            }
            let slot = match &layer.out {
                Some(m) => {
                    let key = (m.device.clone(), m.channel.clamp(1, 16));
                    (0..MAX_OUT).find(|&k| self.midi.slots[k].as_ref() == Some(&key)).map(|k| SLOTS + k)
                }
                None => slots.get(i).copied().filter(|&s| s != NO_SLOT),
            };
            if let Some(s) = slot {
                out[p] = s as u8;
            }
        }
        out
    }

    /// PLAY START (`count_in`: the song's count-in in a Grid song) or PLAY: the parts start from
    /// bar 1 with what this step plays. False when the song has no parts.
    pub(super) fn start_parts(&mut self, count_in: bool, o: &mut dyn Out) -> bool {
        let Some(parts) = self.parts() else { return false };
        let Some(song) = self.song() else { return false };
        let grid = self.loaded.get(&song.song_id).is_some_and(|l| l.sounds.timing == sounds::Timing::Grid);
        let bars = if count_in && grid { song.count_in() } else { 0 };
        let now = parts.playing_at(&Self::sequence(song), self.pos.step);
        let clips: [i16; MAX_PARTS] = std::array::from_fn(|p| match now.get(p) {
            Some(Some(c)) => *c as i16,
            _ => -2,
        });
        self.tell_parts(o);
        o.render(ToRender::PartsPlay { clips, count_in: bars });
        self.seq.playing = true;
        self.seq.stop_pressed = None;
        self.message = match bars {
            0 => "Parts playing".into(),
            1 => "Count-in: 1 bar".into(),
            n => format!("Count-in: {n} bars"),
        };
        self.changed = true;
        true
    }

    /// STOP while the parts play: they stop at the next bar; a second press stops them now.
    pub(super) fn stop_parts(&mut self, o: &mut dyn Out) {
        let now = Instant::now();
        let again = self.seq.stop_pressed.is_some_and(|t| now.duration_since(t) < STOP_AGAIN);
        o.render(ToRender::PartsStop { now: again });
        if again {
            self.seq.playing = false;
            self.seq.stop_pressed = None;
            self.message = "Parts stopped".into();
        } else {
            self.seq.stop_pressed = Some(now);
            self.message = "Parts stop at the next bar · STOP again: now".into();
        }
        self.changed = true;
    }

    /// The parts' mutes as variation bits (bit 0 part 1).
    fn mute_bits(&self) -> u8 {
        self.seq.mute.iter().enumerate().fold(0u8, |b, (i, &m)| if m { b | 1 << i } else { b })
    }

    /// TRACK MUTE held or let go in a song with parts: while it is held the pads are the parts
    /// pads, whatever they were (steps, samples). A tap with no pad is TRACK MUTE as before.
    pub(super) fn parts_hold(&mut self, down: bool, h: &mut dyn Hosts, o: &mut dyn Out) {
        if down {
            self.seq.held = true;
            self.seq.pad_used = false;
            self.message = "Parts pads: 1-8 mute · 9-12 variations (SHIFT: keep) · 13 fill · 14-16 back, again, next".into();
        } else {
            self.seq.held = false;
            if self.seq.fill {
                self.seq.fill = false;
                o.render(ToRender::PartsFill(false));
            }
            if !self.seq.pad_used {
                self.command(Cmd::Mute, h, o);
            } else if self.message.starts_with("Parts pads") {
                self.message.clear();
            }
        }
        self.refresh_pads(false, o);
        self.changed = true;
    }

    /// A pad while TRACK MUTE is held.
    pub(super) fn parts_pad(&mut self, pad: u8, velocity: u8, h: &mut dyn Hosts, o: &mut dyn Out) {
        if velocity == 0 {
            if pad == 13 && self.seq.fill {
                self.seq.fill = false;
                o.render(ToRender::PartsFill(false));
                self.pad_lights(o);
            }
            return;
        }
        self.seq.pad_used = true;
        match pad {
            1..=8 => self.toggle_part_mute(pad as usize - 1, o),
            9..=12 => self.variation((pad - 9) as usize, self.shift, o),
            13 => {
                self.seq.fill = true;
                o.render(ToRender::PartsFill(true));
                self.message = "Fill".into();
            }
            14 => self.pedal_action(rig::pedals::Action::PrevStep, h, o),
            15 => self.section_again(o),
            16 => self.pedal_action(rig::pedals::Action::NextStep, h, o),
            _ => {}
        }
        self.pad_lights(o);
        self.changed = true;
    }

    /// Variation `v` (A-D): its mutes at each part's boundary; `store`: keep the mutes now as it.
    pub(super) fn variation(&mut self, v: usize, store: bool, o: &mut dyn Out) {
        if v >= rig::parts::VARIATIONS || self.parts().is_none() {
            return;
        }
        let letter = (b'A' + v as u8) as char;
        if store {
            let bits = self.mute_bits();
            let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
            let Some(l) = self.loaded.get_mut(&g) else { return };
            l.sounds.parts.set_variation(v, bits);
            self.seq.gen += 1;
            self.mark = Mark::Nothing;
            self.edited();
            self.tell_parts(o);
            self.say(&format!("Variation {letter} kept"));
            return;
        }
        let Some(bits) = self.parts().and_then(|p| p.variation(v)) else {
            return self.say(&format!("Variation {letter} is empty: SHIFT + its pad keeps the mutes now"));
        };
        let n = self.parts().map_or(0, |p| p.list.len()).min(MAX_PARTS);
        for p in 0..n {
            let mute = bits & 1 << p != 0;
            if self.seq.mute[p] != mute {
                self.seq.mute[p] = mute;
                o.render(ToRender::PartMute { part: p as u8, mute });
            }
        }
        self.say(&format!("Variation {letter}"));
    }

    /// The step's section from its start again, at each part's boundary.
    fn section_again(&mut self, o: &mut dyn Out) {
        let Some(song) = self.song() else { return };
        let Some(parts) = self.parts() else { return };
        let now = parts.playing_at(&Self::sequence(song), self.pos.step);
        let cue: [i16; MAX_PARTS] = std::array::from_fn(|p| match now.get(p) {
            Some(Some(c)) => *c as i16,
            Some(None) => -2,
            None => -1,
        });
        o.render(ToRender::PartsCue(cue));
        self.message = "Section again from the next bar".into();
    }

    /// NEXT SEQ held while the parts play: vamp (the bar just played repeats) until let go.
    pub(super) fn vamp_button(&mut self, down: bool, o: &mut dyn Out) {
        if down == self.seq.vamp {
            return;
        }
        self.seq.vamp = down;
        o.render(ToRender::PartsVamp(down));
        self.message = if down { "Vamp: this bar again until NEXT SEQ is let go".into() } else { "Vamp off".into() };
        self.changed = true;
    }

    /// The pads while TRACK MUTE is held: parts in their colours (dim when muted), the stored
    /// variations (bright: the one the mutes match), fill, and the three section pads.
    pub(super) fn parts_pad_lights(&self, o: &mut dyn Out) {
        let n = self.parts().map_or(0, |p| p.list.len()).min(MAX_PARTS);
        for p in 0..MAX_PARTS {
            let c = PART_RGB[p];
            let rgb = if p >= n { [0, 0, 0] } else if self.seq.mute[p] { [c[0] / 10, c[1] / 10, c[2] / 10] } else { c };
            o.led(engine::leds::Led::Pad { index: p as u8, rgb });
        }
        let bits = self.mute_bits();
        for v in 0..rig::parts::VARIATIONS {
            let rgb = match self.parts().and_then(|p| p.variation(v)) {
                None => [0, 0, 0],
                Some(b) if b == bits => [110, 110, 110],
                Some(_) => [24, 24, 24],
            };
            o.led(engine::leds::Led::Pad { index: 8 + v as u8, rgb });
        }
        o.led(engine::leds::Led::Pad { index: 12, rgb: if self.seq.fill { [127, 127, 127] } else { [40, 40, 40] } });
        for i in 13..16u8 {
            o.led(engine::leds::Led::Pad { index: i, rgb: [20, 20, 20] });
        }
    }

    /// The render loop's report (`lived`'s meters).
    pub fn set_parts_meters(&mut self, reports: &[u32; MAX_PARTS], beat: f64, playing: bool, running: bool) {
        if self.parts().is_none() {
            return;
        }
        let seen = (*reports, beat.to_bits(), playing, running);
        if seen != (self.seq.reports, self.seq.beat.to_bits(), self.seq.playing, self.seq.running) {
            self.seq.reports = *reports;
            self.seq.beat = beat;
            self.seq.playing = playing;
            self.seq.running = running;
            self.changed = true;
        }
    }

    /// The Settings toggle: the sequencer in use or not, saved with the global settings.
    pub(super) fn set_sequencer(&mut self, on: bool, o: &mut dyn Out) {
        self.sequencer = on;
        self.message = format!("Sequencer {}", if on { "on" } else { "off" });
        self.save_global();
        self.tell_parts(o);
        self.changed = true;
    }

    /// A part muted or unmuted (the PARTS tab, at its boundary); not saved.
    pub(super) fn toggle_part_mute(&mut self, p: usize, o: &mut dyn Out) {
        if p >= MAX_PARTS {
            return; // a hand-edited song may list more parts than play
        }
        let Some(name) = self.parts().and_then(|ps| ps.list.get(p)).map(|pt| pt.name.clone()) else { return };
        self.seq.mute[p] = !self.seq.mute[p];
        o.render(ToRender::PartMute { part: p as u8, mute: self.seq.mute[p] });
        self.message = format!("{name} {}", if self.seq.mute[p] { "muted" } else { "on" });
        self.changed = true;
    }

    /// Part `p` plays into the next (or previous) layer of this step, saved with the song.
    pub(super) fn cycle_part_target(&mut self, p: usize, delta: i32, o: &mut dyn Out) {
        let names: Vec<String> = self.cur_layers().map(|(ls, _)| ls.iter().map(|l| l.name.clone()).collect()).unwrap_or_default();
        if names.is_empty() || self.parts().is_none_or(|ps| p >= ps.list.len()) {
            return;
        }
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        let Some(l) = self.loaded.get_mut(&g) else { return };
        let part = &mut l.sounds.parts.list[p];
        let at = names.iter().position(|n| *n == part.target).map_or(0, |i| (i as i32 + delta).rem_euclid(names.len() as i32) as usize);
        part.target = names[at].clone();
        self.message = format!("{} plays into {}", part.name, part.target);
        self.seq.gen += 1;
        self.mark = Mark::Nothing;
        self.edited();
        self.tell_parts(o);
    }

    /// Looks for MIDI files to import as parts (the same places as the arp's MIDI import).
    pub(super) fn scan_part_files(&mut self) {
        self.arp_midi_scan();
        self.seq.files = self.arp_midi.clone();
    }

    /// The song's parts from MIDI file `i` of the scan: they replace the song's parts.
    pub(super) fn import_parts(&mut self, i: usize, o: &mut dyn Out) {
        let Some((path, _)) = self.seq.files.get(i).cloned() else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let smf = match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| rig::smf::parse(&b).map_err(|e| e.to_string())) {
            Ok(s) => s,
            Err(e) => return self.say(&format!("Can't read {name}: {e}")),
        };
        let Some(song) = self.song().cloned() else { return };
        // The song's steps in order of first use, by name, for the file's markers.
        let mut steps: Vec<(String, String)> = Vec::new();
        for id in Self::sequence(&song) {
            if !steps.iter().any(|(s, _)| *s == id) {
                let n = song.step(&id).and_then(|s| s.name.clone()).unwrap_or_else(|| id.clone());
                steps.push((id, n));
            }
        }
        let layers: Vec<String> = self.cur_layers().map(|(ls, _)| ls.iter().map(|l| l.name.clone()).collect()).unwrap_or_default();
        let got = match rig::parts::from_smf(&smf, &steps, &layers) {
            Ok(got) => got,
            Err(e) => return self.say(&format!("Can't use {name}: {e}")),
        };
        if got.parts.is_empty() {
            return self.say(&format!("{name} has no notes"));
        }
        let n = got.parts.list.len();
        let mut msg = format!("{n} part{} from {name}", if n == 1 { "" } else { "s" });
        if !got.matched.is_empty() {
            msg.push_str(&format!(", sections for {}", got.matched.join(", ")));
        } else {
            msg.push_str(", one clip for the whole song");
        }
        if !got.unmatched.is_empty() {
            msg.push_str(&format!(" · no step for {}", got.unmatched.join(", ")));
        }
        let Some(l) = self.loaded.get_mut(&song.song_id) else { return };
        l.sounds.parts = got.parts;
        self.seq.gen += 1;
        self.seq.files.clear();
        self.mark = Mark::Nothing;
        self.edited();
        self.tell_parts(o);
        self.say(&msg);
    }

    /// The song's parts removed (saved with the song).
    pub(super) fn clear_parts(&mut self, o: &mut dyn Out) {
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        let Some(l) = self.loaded.get_mut(&g) else { return };
        if l.sounds.parts.is_empty() {
            return;
        }
        l.sounds.parts = Parts::default();
        self.seq.gen += 1;
        self.mark = Mark::Nothing;
        self.edited();
        self.tell_parts(o);
        self.say("Parts removed from this song");
    }

    /// The PARTS tab: None while the sequencer is off or there is no song.
    pub(super) fn parts_view(&self) -> Option<rig::proto::PartsView> {
        if !self.sequencer {
            return None;
        }
        let song = self.song()?;
        let l = self.loaded.get(&song.song_id)?;
        let parts = &l.sounds.parts;
        let meter = song.meter_or_default();
        let bar_beats = (meter.beats.max(1) as f64 * 4.0 / meter.unit.max(1) as f64).max(0.25);
        let (bar, beat) = if self.seq.running {
            let bars = (self.seq.beat / bar_beats).floor();
            (bars as i32 + 1, ((self.seq.beat - bars * bar_beats) / (4.0 / meter.unit.max(1) as f64)).floor() as u8 + 1)
        } else {
            (0, 0)
        };
        let slots = self.part_slots(parts);
        let layer = |p: usize| self.cur_layers().and_then(|(ls, _)| ls.iter().find(|l| l.name == parts.list[p].target).map(|l| l.name.clone()));
        let lanes = parts
            .list
            .iter()
            .enumerate()
            .take(MAX_PARTS)
            .map(|(p, part)| {
                let r = crate::parts::Report::unpack(self.seq.reports[p]);
                let clip = r.clip.and_then(|c| part.clips.get(c as usize)).map(|c| c.name.clone()).unwrap_or_default();
                let state = if slots[p] == crate::parts::NO_SLOT {
                    "no layer"
                } else if self.seq.mute[p] || r.muted {
                    "muted"
                } else if r.queued {
                    "queued"
                } else if r.clip.is_some() && self.seq.playing {
                    "playing"
                } else {
                    "stopped"
                };
                rig::proto::PartLane { name: part.name.clone(), target: layer(p).unwrap_or_else(|| part.target.clone()), clip, state: state.into(), permille: r.permille, clips: part.clips.len() as u16 }
            })
            .collect();
        let bits = self.mute_bits();
        let variations: Vec<i32> = (0..rig::parts::VARIATIONS).map(|v| parts.variation(v).map_or(-1, |b| b as i32)).collect();
        Some(rig::proto::PartsView {
            variation: variations.iter().position(|&b| b == bits as i32).map_or(-1, |v| v as i32),
            variations,
            held: self.seq.held,
            fill: self.seq.fill,
            vamp: self.seq.vamp,
            playing: self.seq.playing,
            grid: l.sounds.timing == sounds::Timing::Grid,
            count_in: song.count_in(),
            bar,
            beat,
            lanes,
            files: self.seq.files.iter().map(|(p, from)| {
                let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if from.is_empty() { n } else { format!("{n} · {from}") }
            }).collect(),
        })
    }
}
