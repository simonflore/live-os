// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The arpeggiator on the surface (design "Live OS arpeggiator", 2026-12-09): ARP and LATCH,
//! the Q-Links while ARP is held, and the song transport the arps lock to.
//!
//! Ours. A tap on ARP turns the step's arps on or off (a step without one gives the selected
//! sound one); held, the Q-Links are Rate, Gate, Octaves and Fill (SHIFT: Swing) for every arp of
//! the step. LATCH latches them. Each change is an edit of the step, saved like any other.

use super::*;
use rig::arp::Arp;

/// Q-Link detents per stepped value (rate, octaves).
const DETENTS: i32 = 3;

impl Brain {
    /// The step's sounds that have an arp, by index.
    pub(super) fn arp_layers(&self) -> Vec<usize> {
        self.cur_layers().map(|(ls, _)| ls.iter().enumerate().filter(|(_, l)| l.arp.is_some()).map(|(i, _)| i).collect()).unwrap_or_default()
    }

    /// Any arp of the step is on / latched (the button lamps).
    pub(super) fn arp_lamps(&self) -> (bool, bool) {
        let Some((ls, _)) = self.cur_layers() else { return (false, false) };
        let on = ls.iter().filter_map(|l| l.arp.as_ref()).any(|a| a.on);
        let latched = ls.iter().filter_map(|l| l.arp.as_ref()).any(|a| a.on && a.latch);
        (on, latched)
    }

    fn each_arp(&mut self, o: &mut dyn Out, f: impl Fn(&mut Arp)) {
        for i in self.arp_layers() {
            self.edit_layer_at(i, o, |l| {
                if let Some(a) = l.arp.as_mut() {
                    f(a);
                }
            });
        }
    }

    /// ARP down or up: a tap toggles, a hold lends the Q-Links.
    pub(super) fn arp_button(&mut self, down: bool, o: &mut dyn Out) {
        if down {
            self.arp_held = true;
            self.arp_turned = false;
            self.arp_acc = [0; 4];
            self.changed = true;
            return;
        }
        self.arp_held = false;
        self.changed = true;
        if self.arp_turned {
            return;
        }
        if self.arp_layers().is_empty() {
            if self.sel_layer().is_none() {
                self.say("No sound to arpeggiate on this step");
                return;
            }
            self.edit_layer(o, |l| l.arp = Some(Arp::default()));
            let name = self.sel_layer().map(|l| l.name.clone()).unwrap_or_default();
            self.say(&format!("Arp on {name}: hold ARP and turn the Q-Links to shape it"));
        } else {
            let on = !self.arp_lamps().0;
            self.each_arp(o, |a| a.on = on);
            self.say(if on { "Arp on" } else { "Arp off: the sounds play straight" });
        }
        self.button_lights(o);
    }

    /// LATCH: the step's arps keep playing after the keys are up.
    pub(super) fn latch_button(&mut self, o: &mut dyn Out) {
        if self.arp_layers().is_empty() {
            self.say("No arp on this step: tap ARP first");
            return;
        }
        let on = !self.arp_lamps().1;
        self.each_arp(o, |a| a.latch = on);
        self.say(if on { "Latched" } else { "Latch off" });
        self.button_lights(o);
    }

    /// A Q-Link turned while ARP is held.
    pub(super) fn arp_knob(&mut self, knob: u8, ticks: i32, o: &mut dyn Out) {
        if self.arp_layers().is_empty() || !(1..=4).contains(&knob) {
            return;
        }
        self.arp_turned = true;
        let k = knob as usize - 1;
        // Stepped values move once every few detents, so a turn lands where it was meant.
        let steps = {
            self.arp_acc[k] += ticks;
            let s = self.arp_acc[k] / DETENTS;
            self.arp_acc[k] -= s * DETENTS;
            s
        };
        let fine = ticks as f32 * self.knob_gain;
        let shift = self.shift;
        match (knob, shift) {
            (1, _) if steps != 0 => self.each_arp(o, |a| a.rate = a.rate.step(steps)),
            (2, _) => self.each_arp(o, |a| a.gate = (a.gate + fine * 0.01).clamp(0.05, 1.0)),
            (3, _) if steps != 0 => self.each_arp(o, |a| a.octaves = (a.octaves as i32 + steps).clamp(1, 4) as u8),
            (4, false) => self.each_arp(o, |a| a.fill = (a.fill + fine * 0.01).clamp(0.0, 1.0)),
            (4, true) => self.each_arp(o, |a| a.swing = (a.swing + fine * 0.5).clamp(-25.0, 25.0)),
            _ => {}
        }
        if let Some(a) = self.arp_layers().first().and_then(|&i| self.cur_layers()?.0.get(i)?.arp.clone()) {
            self.message = match (knob, shift) {
                (1, _) => format!("Arp rate {}", a.rate.label()),
                (2, _) => format!("Arp gate {:.0}%", a.gate * 100.0),
                (3, _) => format!("Arp octaves {}", a.octaves),
                (4, false) => format!("Arp fill {:.0}", a.fill * 100.0),
                _ => format!("Arp swing {:+.1}", a.swing),
            };
        }
        self.changed = true;
    }

    /// An arp edit from the screen (`Cmd::ArpEdit`) on the selected sound, or the song's timing.
    pub(super) fn arp_edit(&mut self, field: &str, delta: i32, o: &mut dyn Out) {
        match field {
            "timing" | "song_swing" => {
                let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
                let Some(l) = self.loaded.get_mut(&g) else { return };
                if field == "timing" {
                    l.sounds.timing = if l.sounds.timing == sounds::Timing::Grid { sounds::Timing::Free } else { sounds::Timing::Grid };
                    self.message = if l.sounds.timing == sounds::Timing::Grid { "Song plays to the grid".into() } else { "Song plays free: arps start on the keys".into() };
                } else {
                    l.sounds.swing = (l.sounds.swing + delta.signum() as f32).clamp(50.0, 75.0);
                    self.message = format!("Song swing {:.0}%", l.sounds.swing);
                }
                self.mark = Mark::Nothing;
                self.edited();
                self.tell_transport(o);
            }
            "add" => {
                if self.sel_layer().is_some_and(|l| l.arp.is_none()) {
                    self.edit_layer(o, |l| l.arp = Some(Arp::default()));
                    self.button_lights(o);
                }
            }
            "remove" => {
                self.edit_layer(o, |l| l.arp = None);
                self.button_lights(o);
            }
            "pattern" => {
                let Some(p) = rig::arp_lib::PATTERNS.get(delta.max(0) as usize) else { return };
                self.edit_layer(o, |l| p.apply(l.arp.get_or_insert_with(Arp::default)));
                self.message = format!("Arp pattern {}: {}", p.name, p.style.to_lowercase());
                self.button_lights(o);
            }
            "midi_list" => self.arp_midi_scan(),
            "midi_file" => self.arp_midi_file(delta.max(0) as usize, o),
            "midi_bar" => {
                self.arp_midi_bar = (self.arp_midi_bar as i32 + delta.signum()).clamp(1, 999) as u32;
                self.changed = true;
            }
            "midi_track" => self.arp_midi_track(delta, o),
            f => {
                if self.sel_layer().and_then(|l| l.arp.as_ref()).is_none() {
                    return;
                }
                let f = f.to_string();
                self.edit_layer(o, |l| {
                    if let Some(a) = l.arp.as_mut() {
                        a.edit(&f, delta);
                    }
                });
                if matches!(field, "on" | "latch") {
                    self.button_lights(o);
                }
            }
        }
    }

    /// Looks for MIDI files: the `midi` folder beside the sounds, and USB sticks and SD cards.
    pub(super) fn arp_midi_scan(&mut self) {
        let mut places: Vec<(std::path::PathBuf, String)> = Vec::new();
        if let Some(base) = self.paths.sounds.parent() {
            places.push((base.join("midi"), String::new()));
        }
        for d in samples::media::drives() {
            places.push((d.path.clone(), d.label.clone()));
        }
        self.arp_midi = find_midi(&places);
        self.arp_midi_pick = None;
        self.message = match self.arp_midi.len() {
            0 => "No MIDI files: put .mid files on a USB stick or in the midi folder".into(),
            n => format!("{n} MIDI files"),
        };
        self.changed = true;
    }

    /// A MIDI file picked: its tracks with notes are offered; with only one, its lane is made.
    fn arp_midi_file(&mut self, i: usize, o: &mut dyn Out) {
        let Some((path, _)) = self.arp_midi.get(i).cloned() else { return };
        let smf = match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| rig::smf::parse(&b).map_err(|e| e.to_string())) {
            Ok(s) => s,
            Err(e) => {
                self.say(&format!("Can't read {}: {e}", file_name(&path)));
                return;
            }
        };
        let tracks = smf.tracks();
        self.arp_midi_bar = 1;
        self.arp_midi_pick = Some((i, smf));
        self.changed = true;
        match tracks.len() {
            0 => self.say(&format!("{} has no notes", file_name(&path))),
            1 => self.arp_midi_track(tracks[0].0 as i32, o),
            n => self.message = format!("{}: {n} tracks, pick the one with the arp", file_name(&path)),
        }
    }

    /// The selected sound's lane from track `track` of the picked file, from the picked bar.
    fn arp_midi_track(&mut self, track: i32, o: &mut dyn Out) {
        let Some((i, smf)) = self.arp_midi_pick.as_ref() else { return };
        let name = self.arp_midi.get(*i).map(|(p, _)| file_name(p)).unwrap_or_default();
        let notes = rig::arp_lib::figure(smf, Some(track.max(0) as u16), self.arp_midi_bar);
        let (ppq, beats) = (smf.ppq, smf.meter.map_or(4, |m| m.0));
        let track_name = smf.names.get(track.max(0) as usize).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| format!("track {}", track + 1));
        if notes.is_empty() {
            self.say(&format!("No notes in {track_name} from bar {}", self.arp_midi_bar));
            return;
        }
        let mut learned = None;
        self.edit_layer(o, |l| learned = rig::arp_lib::from_notes(l.arp.get_or_insert_with(Arp::default), ppq, beats, &notes));
        let Some(l) = learned else { return };
        let mut msg = format!("Lane from {name} · {track_name}: {} steps of {}", l.steps, l.rate.label());
        if l.cut {
            msg.push_str(", cut at 32");
        }
        if l.off_grid > 0 {
            msg.push_str(&format!(", {} notes off the grid moved", l.off_grid));
        }
        self.say(&msg);
        self.button_lights(o);
    }

    /// The MIDI files the ARP tab lists ("name · USB"), the picked file and its tracks, the bar.
    pub(super) fn arp_midi_view(&self) -> rig::proto::ArpMidiView {
        let files = self.arp_midi.iter().map(|(p, from)| if from.is_empty() { file_name(p) } else { format!("{} · {from}", file_name(p)) }).collect();
        let (tracks, file) = match &self.arp_midi_pick {
            Some((i, smf)) => (
                smf.tracks()
                    .into_iter()
                    .map(|(t, name, notes)| rig::proto::ArpTrackView { track: t, name: if name.is_empty() { format!("Track {}", t + 1) } else { name }, notes })
                    .collect(),
                Some(*i),
            ),
            None => (Vec::new(), None),
        };
        rig::proto::ArpMidiView { files, file, tracks, bar: self.arp_midi_bar }
    }

    /// The song transport: tempo, meter, swing and Grid or Free, told when the song or any of
    /// them changes. Its bar 1 is when the song becomes current, or PLAY START.
    pub(super) fn tell_transport(&mut self, o: &mut dyn Out) {
        let Some(song) = self.song() else {
            if self.transport_told.take().is_some() {
                o.render(ToRender::TransportStop);
            }
            return;
        };
        let g = song.song_id.clone();
        let meter = song.meter_or_default();
        let bpm = self.tapped_bpm().or(song.tempo).filter(|t| (20.0..=300.0).contains(t)).unwrap_or(120.0);
        let (grid, swing) = self.loaded.get(&g).map_or((false, 50.0), |l| (l.sounds.timing == sounds::Timing::Grid, l.sounds.swing));
        let start = self.transport_told.as_ref().is_none_or(|(t, ..)| *t != g);
        let m = (meter.beats, meter.unit);
        if !start && self.transport_told == Some((g.clone(), bpm, grid, swing, m)) {
            return;
        }
        o.render(ToRender::Transport { bpm, beats: meter.beats, unit: meter.unit, swing, grid, start });
        self.transport_told = Some((g, bpm, grid, swing, m));
    }

    /// PLAY START in a song: bar 1 is now.
    pub(super) fn restart_transport(&mut self, o: &mut dyn Out) {
        self.transport_told = None;
        self.tell_transport(o);
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// MIDI files (.mid, .midi, .smf) under each place, three folders deep at most, by name; at
/// most 300.
fn find_midi(places: &[(std::path::PathBuf, String)]) -> Vec<(std::path::PathBuf, String)> {
    fn walk(dir: &std::path::Path, depth: u8, from: &str, out: &mut Vec<(std::path::PathBuf, String)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            if out.len() >= 300 {
                return;
            }
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                if depth > 0 {
                    walk(&p, depth - 1, from, out);
                }
            } else if name.ends_with(".mid") || name.ends_with(".midi") || name.ends_with(".smf") {
                out.push((p, from.to_string()));
            }
        }
    }
    let mut out = Vec::new();
    for (dir, from) in places {
        walk(dir, 3, from, &mut out);
    }
    out.sort_by_key(|(p, _)| file_name(p).to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn midi_files_are_found_by_extension_and_depth() {
        let d = std::env::temp_dir().join(format!("arp-midi-{}", std::process::id()));
        let deep = d.join("a/b/c/d");
        std::fs::create_dir_all(&deep).unwrap();
        for f in ["Song.MID", "a/riff.midi", "a/b/notes.txt", "a/b/c/d/too-deep.mid", ".hidden.mid"] {
            std::fs::write(d.join(f), b"").unwrap();
        }
        let found = super::find_midi(&[(d.clone(), "USB".into())]);
        let names: Vec<String> = found.iter().map(|(p, _)| super::file_name(p)).collect();
        assert_eq!(names, vec!["riff.midi", "Song.MID"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
