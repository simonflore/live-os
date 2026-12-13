// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control socket's questions about the set beyond sounds: songs added on the MPC (the
//! screen's NEW and JAM), the song's sequencer parts and its sample pads. Ours (2026-12-12, the
//! owner picked "live-mcp writes for songs, parts, pads and setups"): Claude goes through the
//! same code as the screen, and the set never moves on its own (`goto` does that).

use super::*;
use rig::control::{PadsEdit, PartsEdit};
use rig::parts::{Launch, Parts};
use rig::samples::{PadAssign, PadMode, PADS};

/// The pad's name on the MPC: A1..D16.
fn pad_name(p: u8) -> String {
    format!("{}{}", (b'A' + p / 16) as char, p % 16 + 1)
}

impl Brain {
    /// The questions this file answers.
    pub(super) fn remote_songs(&mut self, ask: Ask, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        if self.scratch.is_some() && !matches!(ask, Ask::PartFiles | Ask::SampleList) {
            return Err("Not on the scratch step: it lends the step for building sounds; scratch off first".into());
        }
        Ok(match ask {
            Ask::AddSong { title } => (self.remote_add_song(title, h, o)?, None),
            Ask::PartFiles => {
                self.scan_part_files();
                let files: Vec<Value> = self.seq.files.iter().enumerate().map(|(i, (p, label))| json!({ "index": i, "file": p.file_name().map(|n| n.to_string_lossy().into_owned()), "on": label })).collect();
                (json!({ "files": files }), None)
            }
            Ask::SetParts(e) => self.remote_set_parts(e, o)?,
            Ask::RestoreParts { parts } => {
                self.put_parts(parts, o)?;
                (json!({ "restored": true }), None)
            }
            Ask::SampleList => {
                let list: Vec<Value> = self
                    .desk
                    .lib
                    .list()
                    .into_iter()
                    .map(|(id, s)| json!({ "id": id, "name": s.name, "slices": s.playable().len(), "frames": s.frames, "tempo": s.tempo }))
                    .collect();
                (json!({ "samples": list, "pads": self.song_pads() }), None)
            }
            Ask::SetPads(e) => self.remote_set_pads(e, o)?,
            Ask::RestorePads { song, pads } => {
                self.put_pads(song, pads, o)?;
                (json!({ "restored": true }), None)
            }
            _ => return Err("not a question about songs".into()),
        })
    }

    /// A song after the one playing, written to the set's cache and kept across syncs, as the
    /// screen's NEW (a title) and JAM (none) do. The set is read again; the screen too.
    fn remote_add_song(&mut self, title: Option<String>, h: &mut dyn Hosts, o: &mut dyn Out) -> Result<Value, String> {
        let title = title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        if title.as_ref().is_some_and(|t| t.chars().count() > 60) {
            return Err("A song title is 1 to 60 characters".into());
        }
        let cache = setlist::Cache::new(&self.paths.set);
        // No set file yet: the song starts a set of its own, as on the screen.
        let real = self.paths.set.exists();
        let stamp: String = setlist::now_utc().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let song = match &title {
            Some(t) => setlist::Song::named(t, &stamp),
            None => setlist::Song::jam(&if real { self.set.next_jam_title() } else { "Jam".into() }, &stamp),
        };
        let shown = song.title.clone();
        let mut set = self.set.clone();
        let after = set.songs().count().checked_sub(1).map(|last| self.pos.song.min(last));
        let index = setlist::add_extra(&cache, &mut set, real, after, song, "On the fly").map_err(|e| format!("Song not added: {e}"))?;
        self.command(Cmd::ReloadSet, h, o);
        self.ask_screen("set", o);
        self.message = format!("Claude added {shown}");
        self.changed = true;
        Ok(json!({ "added": shown, "index": index, "jam": title.is_none(), "playing": self.pos.song, "note": "goto moves the set there" }))
    }

    fn song_parts(&self) -> Result<(String, &Parts), String> {
        let g = self.song().map(|s| s.song_id.clone()).ok_or("No song")?;
        let l = self.loaded.get(&g).ok_or("The song is not loaded")?;
        Ok((g, &l.sounds.parts))
    }

    fn parts_json(parts: &Parts) -> Value {
        json!(parts.list.iter().enumerate().map(|(i, p)| json!({ "part": i, "name": p.name, "target": p.target, "clips": p.clips.len(), "launch": p.launch })).collect::<Vec<_>>())
    }

    fn remote_set_parts(&mut self, e: PartsEdit, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        let (_, before) = self.song_parts()?;
        let before = before.clone();
        if let Some(i) = e.import {
            if self.seq.files.is_empty() {
                self.scan_part_files();
            }
            if i >= self.seq.files.len() {
                return Err(format!("There are {} MIDI file(s): part_files lists them", self.seq.files.len()));
            }
            self.message.clear();
            self.import_parts(i, o);
            // An import that worked clears the file list (parts.rs); the same file again leaves
            // the same parts, which is no error.
            if !self.seq.files.is_empty() {
                return Err(if self.message.is_empty() { "Nothing imported".into() } else { self.message.clone() });
            }
        } else if e.clear {
            if before.is_empty() {
                return Err("The song has no parts".into());
            }
            self.clear_parts(o);
        } else {
            let p = e.part.ok_or("Say import, clear, or a part with its target or launch")?;
            if p >= before.list.len() {
                return Err(format!("The song has {} part(s): 0..{}", before.list.len(), before.list.len()));
            }
            let target = match e.target {
                Some(t) => {
                    let names: Vec<String> = self.cur_layers().map(|(ls, _)| ls.iter().map(|l| l.name.clone()).collect()).unwrap_or_default();
                    Some(names.get(t).cloned().ok_or_else(|| format!("The step has {} sound(s): 0..{}", names.len(), names.len()))?)
                }
                None => None,
            };
            let launch = match e.launch.as_deref() {
                Some(l) => Some(serde_json::from_value::<Launch>(json!(l.to_lowercase())).map_err(|_| format!("Launch is now, beat, bar or two_bars, not '{l}'"))?),
                None => None,
            };
            if target.is_none() && launch.is_none() {
                return Err("Nothing to change: give target or launch".into());
            }
            let mut parts = before.clone();
            if let Some(t) = target {
                parts.list[p].target = t;
            }
            if let Some(l) = launch {
                parts.list[p].launch = l;
            }
            self.put_parts(parts, o)?;
        }
        let (_, now) = self.song_parts()?;
        let now = Self::parts_json(now);
        self.message = "Claude changed the song's parts".into();
        Ok((json!({ "parts": now, "sequencer_on": self.sequencer }), Some(Ask::RestoreParts { parts: before })))
    }

    /// The song's parts replaced, saved with the song.
    fn put_parts(&mut self, parts: Parts, o: &mut dyn Out) -> Result<(), String> {
        let (g, _) = self.song_parts()?;
        let l = self.loaded.get_mut(&g).ok_or("The song is not loaded")?;
        l.sounds.parts = parts;
        self.seq.gen += 1;
        self.mark = super::super::Mark::Nothing;
        self.edited();
        self.tell_parts(o);
        self.changed = true;
        Ok(())
    }

    fn remote_set_pads(&mut self, e: PadsEdit, o: &mut dyn Out) -> Result<(Value, Option<Ask>), String> {
        if e.sample.is_none() && e.clear.is_empty() {
            return Err("Give a sample to put on pads, or pads to clear".into());
        }
        if let Some(p) = e.clear.iter().find(|&&p| p >= PADS) {
            return Err(format!("Pads are 0..{PADS} (A1 is 0), not {p}"));
        }
        let mut add = Vec::new();
        if let Some(want) = &e.sample {
            if e.pad >= PADS {
                return Err(format!("Pads are 0..{PADS} (A1 is 0), not {}", e.pad));
            }
            let list = self.desk.lib.list();
            let i = list.iter().position(|(id, _)| id == want).map_or_else(|| pick(list.iter().enumerate().map(|(i, (_, s))| (i, s.name.as_str())), want, "sample"), Ok)?;
            let (id, s) = &list[i];
            let mode = e.as_.as_deref().unwrap_or("slices");
            add = match mode {
                "slices" => (0..s.playable().len()).filter_map(|k| u8::try_from(e.pad as usize + k).ok().filter(|&p| p < PADS).map(|p| PadAssign::new(p, id, k))).collect(),
                "one" | "loop" => {
                    let mut a = PadAssign::new(e.pad, id, 0);
                    if mode == "loop" {
                        a.mode = PadMode::Loop;
                    }
                    vec![a]
                }
                m => return Err(format!("as is slices, one or loop, not '{m}'")),
            };
            if add.is_empty() {
                return Err("No pad in range".into());
            }
        }
        let before = self.pads_of(e.song)?;
        let mut pads = before.clone();
        pads.retain(|p| !e.clear.contains(&p.pad));
        for a in add {
            rig::samples::put(&mut pads, a);
        }
        self.put_pads(e.song, pads.clone(), o)?;
        self.message = "Claude changed the pads".into();
        let shown: Vec<Value> = pads.iter().map(|p| json!({ "pad": pad_name(p.pad), "sample": p.sample, "slice": p.slice })).collect();
        Ok((json!({ "whole_song": e.song, "pads": shown }), Some(Ask::RestorePads { song: e.song, pads: before })))
    }

    fn pads_of(&mut self, song: bool) -> Result<Vec<PadAssign>, String> {
        if song {
            let g = self.song().map(|s| s.song_id.clone()).ok_or("No song")?;
            Ok(self.loaded.get(&g).ok_or("The song is not loaded")?.sounds.pads.clone())
        } else {
            Ok(self.own_step_mut().ok_or("No step")?.pads.clone())
        }
    }

    /// The song's pads, or the step's own, replaced and saved; the pads play them at once.
    fn put_pads(&mut self, song: bool, pads: Vec<PadAssign>, o: &mut dyn Out) -> Result<(), String> {
        if song {
            let g = self.song().map(|s| s.song_id.clone()).ok_or("No song")?;
            self.loaded.get_mut(&g).ok_or("The song is not loaded")?.sounds.pads = pads;
        } else {
            self.own_step_mut().ok_or("No step")?.pads = pads;
        }
        self.mark = super::super::Mark::Nothing;
        self.edited();
        self.refresh_pads(false, o);
        self.changed = true;
        Ok(())
    }
}
