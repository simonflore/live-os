// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control socket's answers (`brain::Remote`) without hardware: fake hosts, a recorded output.
//! The fakes are those of tests/brain.rs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::leds::Led;
use hostlink::ctl::{Param, Req, Resp};
use live::brain::{Brain, Hosts, Out, Paths, SlotStatus, ToRender};
use rig::control::{Ask, FxEdit, ParamRef, ParamValue, SoundEdit, Target};
use serde_json::Value;
use live::brain::Remote;
use rig::proto::Cmd;
use setlist::{EndRule, Entry, Position, Program, Set, Song, Step, Wire};
use vst2::PluginState;

#[derive(Default)]
struct FakeHosts {
    slots: HashMap<usize, (PathBuf, PluginState)>,
    params: HashMap<usize, Vec<f32>>,
    programs: HashMap<usize, i32>,
    /// MB the system has with no sounds; each sound takes 500. None: memory unknown.
    mem: Option<u64>,
    /// Resident memory per slot, MB, as the tests set it.
    rss: HashMap<usize, u64>,
    restarts: Vec<usize>,
    /// Slots told to take another sound in place (a device recalling a step's preset).
    set_states: Vec<usize>,
    /// The environment each slot's host was last started with.
    envs: HashMap<usize, Vec<(String, String)>>,
    /// Tempos told to each slot, in order.
    tempos: Vec<(usize, f64)>,
    /// Parameter names per slot where a test needs real ones ("P0"... otherwise).
    names: HashMap<usize, Vec<String>>,
}

impl Hosts for FakeHosts {
    fn assign_with(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)]) {
        self.envs.insert(slot, env.to_vec());
        self.assign(slot, plugin, state);
    }
    fn assign(&mut self, slot: usize, plugin: &Path, state: &PluginState) {
        self.slots.insert(slot, (plugin.to_path_buf(), state.clone()));
        let p = if state.params.is_empty() { vec![0.5; 6] } else { state.params.iter().map(|&(_, v)| v).collect() };
        self.params.insert(slot, p);
        self.programs.insert(slot, state.program);
    }
    fn release(&mut self, slot: usize) {
        self.slots.remove(&slot);
    }
    fn remember(&mut self, slot: usize, state: &PluginState) {
        if let Some(e) = self.slots.get_mut(&slot) {
            e.1 = state.clone(); // what a restart would load
        }
    }
    fn status(&self, slot: usize) -> SlotStatus {
        if self.slots.contains_key(&slot) { SlotStatus::Ok } else { SlotStatus::Empty }
    }
    fn rss_mb(&self, slot: usize) -> Option<u64> {
        self.rss.get(&slot).copied()
    }
    fn restart(&mut self, slot: usize) {
        self.restarts.push(slot);
        let state = self.slots[&slot].1.clone();
        self.programs.insert(slot, state.program); // comes back with what it was told to remember
        self.rss.insert(slot, 600);
    }
    fn mem_free_mb(&self) -> Option<u64> {
        self.mem.map(|m| m.saturating_sub(500 * self.slots.len() as u64))
    }
    fn call(&mut self, slot: usize, req: Req) -> Option<Resp> {
        let params = self.params.get_mut(&slot)?;
        let names = self.names.get(&slot).cloned().unwrap_or_default();
        let param = |i: usize, v: f32| {
            let name = names.get(i).cloned().unwrap_or(format!("P{i}"));
            let display = if name == "Rotary Speed" { ["Slow", "Fast", "Stop"][((v * 3.0) as usize).min(2)].to_string() } else { format!("{:.0}", v * 100.0) };
            Param { index: i as i32, name, value: v, display, label: "%".into() }
        };
        Some(match req {
            Req::Info => Resp::Info { name: "Fake".into(), num_params: params.len() as i32, num_programs: 3, program: self.programs[&slot], program_name: format!("Preset {}", self.programs[&slot]) },
            Req::Params { first, count } => Resp::Params { params: (first as usize..(first + count) as usize).filter(|&i| i < params.len()).map(|i| param(i, params[i])).collect() },
            Req::Nudge { index, delta } => {
                let v = &mut params[index as usize];
                *v = (*v + delta).clamp(0.0, 1.0);
                Resp::Param { param: param(index as usize, *v) }
            }
            Req::SetParam { index, value } => {
                params[index as usize] = value;
                Resp::Param { param: param(index as usize, value) }
            }
            Req::SetProgram { index } => {
                self.programs.insert(slot, index);
                Resp::Ok
            }
            Req::SetState { state } => {
                self.programs.insert(slot, state.program);
                if !state.params.is_empty() {
                    *params = state.params.iter().map(|&(_, v)| v).collect();
                }
                self.set_states.push(slot);
                Resp::Ok
            }
            Req::GetState => Resp::State { state: PluginState { program: self.programs[&slot], chunk: None, params: params.iter().enumerate().map(|(i, &v)| (i as i32, v)).collect() } },
            Req::Programs => Resp::Programs { names: vec!["A".into(), "B".into(), "C".into()] },
            Req::Tempo { bpm } => {
                self.tempos.push((slot, bpm));
                Resp::Ok
            }
            Req::Query { .. } => Resp::Error { message: "no queries".into() },
        })
    }
}

#[derive(Default)]
struct Rec {
    render: Vec<ToRender>,
    din: Vec<Vec<u8>>,
    leds: Vec<Led>,
}

impl Out for Rec {
    fn render(&mut self, c: ToRender) {
        self.render.push(c);
    }
    fn din(&mut self, b: &[u8]) {
        self.din.push(b.to_vec());
    }
    fn led(&mut self, l: Led) {
        self.leds.push(l);
    }
}

impl Rec {
    fn last_current(&self) -> Option<u64> {
        self.render.iter().rev().find_map(|c| if let ToRender::Current(m) = c { Some(*m) } else { None })
    }
}

fn step(id: &str, name: &str, pc: u8) -> Step {
    Step { step_id: id.into(), name: Some(name.into()), program: Some(Program { label: format!("A:{pc}"), wire: Some(Wire { channel: Some(2), msb: Some(0), lsb: Some(0), pc }) }) }
}

fn song(id: &str, steps: &[(&str, &str, u8)]) -> Song {
    Song {
        entry_id: format!("e-{id}"),
        song_id: id.into(),
        title: format!("Song {id}"),
        key: None,
        tempo: None,
        meter: None,
        count_in_bars: None,
        end_rule: EndRule::Stop,
        steps: steps.iter().map(|&(i, n, p)| step(i, n, p)).collect(),
        step_sequence: steps.iter().map(|&(i, _, _)| i.to_string()).collect(),
        program: None,
        chords: None,
        section_marker: None,
        group: None,
        medley_override: None,
    }
}

fn set() -> Set {
    Set {
        format: 1,
        setlist_id: "set".into(),
        name: "Test".into(),
        date: None,
        synced_at: None,
        medley_mode: false,
        device: "Keys".into(),
        entries: vec![
            Entry::Song(song("s1", &[("v", "Verse", 10), ("c", "Chorus", 11)])),
            Entry::Song(song("s2", &[("x", "Intro", 20)])),
            Entry::Song(song("s3", &[("y", "Intro", 30)])),
        ],
    }
}

fn brain(dir: &Path) -> Brain {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    Brain::new(Paths { sounds: dir.join("sounds"), plugins, set: dir.join("setlist.json") }, set(), Position::start())
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("live-brain-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}


/// A brain with two plugins installed (Piano, Organ), started on song 0 step 0.
fn started(name: &str) -> (PathBuf, Brain, FakeHosts, Rec) {
    let d = tmp(name);
    for p in ["Maker - VST - Piano", "Maker - VST - Organ"] {
        let f = d.join("plugins").join(p);
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("p.so"), b"").unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    (d, b, h, o)
}

fn ask(r: &mut Remote, b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, a: Ask) -> Value {
    r.answer(b, a, h, o).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_set_and_the_current_step_can_be_read() {
    let (_d, mut b, mut h, mut o) = started("remote-read");
    let mut r = Remote::new();
    let set = ask(&mut r, &mut b, &mut h, &mut o, Ask::Set);
    assert_eq!(set["songs"].as_array().unwrap().len(), 3);
    assert_eq!(set["songs"][0]["steps"][1]["name"], "Chorus");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Status);
    assert_eq!(st["song"]["title"], "Song s1");
    assert_eq!(st["step"]["name"], "Verse");
    let plugins = ask(&mut r, &mut b, &mut h, &mut o, Ask::Plugins);
    assert_eq!(plugins["plugins"].as_array().unwrap().len(), 2);
}

#[test]
fn the_set_says_which_songs_were_added_on_the_mpc_and_status_names_the_modes() {
    let (d, mut b, mut h, mut o) = started("remote-added");
    let mut r = Remote::new();
    // A Jam put in after the first song, as SHIFT + NEXT SEQ does.
    let cache = setlist::Cache::new(d.join("setlist.json"));
    let mut s = set();
    setlist::add_extra(&cache, &mut s, true, Some(0), Song::jam("Jam", "t1"), "x").unwrap();
    b.command(Cmd::ReloadSet, &mut h, &mut o);
    let set = ask(&mut r, &mut b, &mut h, &mut o, Ask::Set);
    assert_eq!(set["songs"][0]["added_on_mpc"], false);
    assert_eq!(set["songs"][1]["added_on_mpc"], true);
    assert_eq!(set["songs"][1]["jam"], true);
    assert_eq!(set["songs"][0]["parts"], serde_json::json!([]));
    assert_eq!(set["songs"][0]["pads"], 0);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Status);
    assert_eq!(st["simple"], false);
    assert_eq!(st["sequencer"], false);
    b.command(Cmd::Simple { on: true }, &mut h, &mut o);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Status)["simple"], true);
}

#[test]
fn a_sound_added_by_name_plays_and_can_be_taken_back() {
    let (_d, mut b, mut h, mut o) = started("remote-add");
    let mut r = Remote::new();
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "piano".into() });
    assert_eq!(a["added"], "Maker - VST - Piano");
    assert_eq!(a["layer"], 0);
    assert_eq!(a["step"]["sounds"][0]["plugin"], "Maker - VST - Piano");
    assert_ne!(o.last_current(), Some(0), "the new sound plays");
    assert!(r.answer(&mut b, Ask::AddSound { plugin: "Harp".into() }, &mut h, &mut o).is_err());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 0);
}

#[test]
fn parameters_are_set_by_name_or_index_and_undone_together() {
    let (_d, mut b, mut h, mut o) = started("remote-params");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let s = *h.slots.keys().next().unwrap();
    h.names.insert(s, ["Volume", "Cutoff", "Resonance", "Attack", "Decay", "Release"].iter().map(|s| s.to_string()).collect());
    let t = Target::Sound { layer: 0 };
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::Params { target: t, filter: Some("res".into()) });
    assert_eq!(p["matching"], 1);
    assert_eq!(p["params"][0][1], "Resonance");
    let set = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParams { target: t, params: vec![ParamValue { param: ParamRef::Name("cutoff".into()), value: 0.2 }, ParamValue { param: ParamRef::Index(3), value: 1.5 }] });
    assert_eq!(set["set"][0][1], "Cutoff");
    assert_eq!(h.params[&s][1], 0.2);
    assert_eq!(h.params[&s][3], 1.0, "values are clamped to 0..1");
    // A name that fits two parameters changes nothing.
    let e = r.answer(&mut b, Ask::SetParams { target: t, params: vec![ParamValue { param: ParamRef::Name("e".into()), value: 0.0 }] }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("could be"), "{e}");
    assert_eq!(h.params[&s][1], 0.2);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(h.params[&s][1], 0.5);
    assert_eq!(h.params[&s][3], 0.5);
}

#[test]
fn a_sounds_settings_change_and_come_back() {
    let (_d, mut b, mut h, mut o) = started("remote-sound");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    let edit = SoundEdit { level_db: Some(-6.0), lo: Some(36), hi: Some(59), reverb_send: Some(0.3), curve: Some("hard".into()), ..Default::default() };
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit });
    assert_eq!(a["keys"], "C2-B3");
    assert_eq!(a["curve"], "hard");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"][0]["level_db"], -6.0);
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Zone { zone, .. } if zone.lo == 36 && zone.hi == 59)), "the keys follow at once");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"][0]["level_db"], 0.0);
    assert_eq!(st["sounds"][0]["keys"]["lo"], 0);
    assert_eq!(st["sounds"][0]["curve"], "normal");
    assert!(r.answer(&mut b, Ask::SetSound { layer: 3, edit: SoundEdit { mute: Some(true), ..Default::default() } }, &mut h, &mut o).is_err());
}

#[test]
fn undo_waits_for_the_step_the_edit_was_made_on() {
    let (_d, mut b, mut h, mut o) = started("remote-undo-step");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-3.0), ..Default::default() } });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    let e = r.answer(&mut b, Ask::Undo, &mut h, &mut o).unwrap_err();
    assert!(e.contains("song 0 step 0"), "{e}");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"][0]["level_db"], 0.0);
}

#[test]
fn another_step_reads_from_its_file_but_edits_only_reach_the_current_one() {
    let (_d, mut b, mut h, mut o) = started("remote-other");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Save);
    // The chorus has no sounds of its own: it plays the verse's.
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: Some(0), step: Some(1) });
    assert_eq!(st["plays_sounds_of"], "Verse");
    assert_eq!(st["editable"], false);
    assert_eq!(st["sounds"].as_array().unwrap().len(), 1);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: Some(2), step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 0);
    assert!(r.answer(&mut b, Ask::Goto { song: 9, step: 0 }, &mut h, &mut o).is_err());
}

#[test]
fn the_reverb_and_delay_take_absolute_values() {
    let (_d, mut b, mut h, mut o) = started("remote-fx");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetFx(FxEdit { reverb_on: Some(true), reverb_decay: Some(0.8), delay_note: Some("1/8.".into()), ..Default::default() }));
    assert_eq!(a["delay_note"], "1/8.");
    assert_eq!(a["reverb_on"], true);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["fx"]["reverb_on"], true, "the step keeps its FX");
    assert!((a["reverb_decay"].as_f64().unwrap() - 0.8).abs() < 1e-6);
    assert!(r.answer(&mut b, Ask::SetFx(FxEdit { delay_note: Some("1/3".into()), ..Default::default() }), &mut h, &mut o).is_err());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Status);
    assert_eq!(st["fx"]["delay_note"], "1/4");
    assert_eq!(st["fx"]["reverb_decay"], 0.5);
    assert_eq!(st["fx"]["reverb_on"], false);
}

#[test]
fn played_notes_are_let_go_after_their_time() {
    let (_d, mut b, mut h, mut o) = started("remote-play");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Play { notes: vec![60, 64], velocity: 90, ms: 100, sustain_ms: None });
    assert!(o.render.contains(&ToRender::Keys([0x90, 60, 90])));
    r.tick(&mut o, Instant::now());
    assert!(!o.render.contains(&ToRender::Keys([0x80, 60, 0])), "still held");
    r.tick(&mut o, Instant::now() + Duration::from_millis(150));
    assert!(o.render.contains(&ToRender::Keys([0x80, 60, 0])));
    assert!(o.render.contains(&ToRender::Keys([0x80, 64, 0])));
}

#[test]
fn the_sustain_pedal_goes_down_before_the_notes_and_up_after_its_own_time() {
    let (_d, mut b, mut h, mut o) = started("remote-play-sustain");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Play { notes: vec![60], velocity: 90, ms: 100, sustain_ms: Some(300) });
    let at = |o: &Rec, m: [u8; 3]| o.render.iter().position(|x| *x == ToRender::Keys(m));
    let down = at(&o, [0xB0, 64, 127]).expect("pedal down");
    assert!(down < at(&o, [0x90, 60, 90]).unwrap(), "the pedal is down before the note");
    r.tick(&mut o, Instant::now() + Duration::from_millis(150));
    assert!(o.render.contains(&ToRender::Keys([0x80, 60, 0])), "the key is let go after ms");
    assert!(at(&o, [0xB0, 64, 0]).is_none(), "the pedal still holds it");
    r.tick(&mut o, Instant::now() + Duration::from_millis(350));
    assert!(at(&o, [0xB0, 64, 0]).is_some(), "the pedal comes up after sustain_ms");
}

#[test]
fn play_refuses_a_note_that_does_not_exist_and_plays_none() {
    let (_d, mut b, mut h, mut o) = started("remote-play-bad");
    let mut r = Remote::new();
    let e = r.answer(&mut b, Ask::Play { notes: vec![60, 200], velocity: 90, ms: 100, sustain_ms: None }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("0..127"), "{e}");
    assert!(!o.render.contains(&ToRender::Keys([0x90, 60, 90])), "nothing was played");
    r.tick(&mut o, Instant::now() + Duration::from_millis(150));
    assert!(!o.render.contains(&ToRender::Keys([0x80, 60, 0])), "and nothing is let go");
}

#[test]
fn a_sound_saved_as_a_preset_loads_onto_another_step_with_its_sound_and_settings() {
    let (d, mut b, mut h, mut o) = started("remote-preset-sound");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParams { target: Target::Sound { layer: 0 }, params: vec![ParamValue { param: ParamRef::Index(2), value: 0.9 }] });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-5.0), lo: Some(48), ..Default::default() } });
    let saved = ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "sound".into(), name: "Gospel Organ".into(), layer: Some(0), notes: Some("drawbars out".into()), tags: Some(vec!["organ".into()]), replace: false, layers: None });
    assert_eq!(saved["saved"], "Gospel Organ");
    assert!(d.join("library/sounds/gospel-organ.json").exists());
    assert!(r.answer(&mut b, Ask::SavePreset { kind: "sound".into(), name: "gospel organ".into(), layer: Some(0), notes: None, tags: None, replace: false, layers: None }, &mut h, &mut o).is_err(), "no overwrite by accident");
    let list = ask(&mut r, &mut b, &mut h, &mut o, Ask::Library { kind: None, filter: Some("drawbar".into()) });
    assert_eq!(list["presets"][0]["name"], "Gospel Organ");

    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    let l = ask(&mut r, &mut b, &mut h, &mut o, Ask::LoadPreset { kind: "sound".into(), name: "Gospel Organ".into() });
    assert_eq!(l["layer"], 0);
    assert_eq!(l["step"]["sounds"][0]["level_db"], -5.0);
    assert_eq!(l["step"]["sounds"][0]["keys"]["lo"], 48);
    let newest = *h.slots.keys().max().unwrap();
    assert_eq!(h.params[&newest][2], 0.9, "the preset's sound is on the new sound's plugin");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 0);
}

#[test]
fn a_step_preset_replaces_the_steps_sounds_and_undo_brings_them_back() {
    let (_d, mut b, mut h, mut o) = started("remote-preset-step");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 1, edit: SoundEdit { level_db: Some(-9.0), ..Default::default() } });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetFx(FxEdit { delay_on: Some(true), ..Default::default() }));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Ballad".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    // Song 2 has one Piano; the Ballad goes in its place.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 2, step: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { name: Some("Mine".into()), ..Default::default() } });
    let l = ask(&mut r, &mut b, &mut h, &mut o, Ask::LoadPreset { kind: "step".into(), name: "ballad".into() });
    let sounds = l["step"]["sounds"].as_array().unwrap();
    assert_eq!(sounds.len(), 2);
    assert_eq!(sounds[1]["level_db"], -9.0);
    assert_eq!(l["step"]["fx"]["delay_on"], true, "the preset brings its FX");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 1);
    assert_eq!(st["sounds"][0]["name"], "Mine");
    assert_eq!(st["fx"]["delay_on"], false);
}

#[test]
fn a_step_preset_can_hold_only_some_of_the_steps_sounds() {
    // Ours (2026-12-12): a trial preset built beside a song's own sounds should not take them along.
    let (d, mut b, mut h, mut o) = started("remote-preset-some");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let v = ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Just Two".into(), layer: None, notes: None, tags: None, replace: false, layers: Some(vec![2, 1]) });
    assert_eq!(v["sounds"], 2, "{v}");
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::Preset { kind: "step".into(), name: "Just Two".into() });
    let names: Vec<&str> = p["sounds"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Organ", "Piano"], "in the step's order: {p}");
    // The step is not that preset: it keeps no link to it.
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert!(st["step"]["preset"].is_null(), "{st}");
    for bad in [vec![], vec![7], vec![0, 0]] {
        let e = r.answer(&mut b, Ask::SavePreset { kind: "step".into(), name: "Bad".into(), layer: None, notes: None, tags: None, replace: false, layers: Some(bad.clone()) }, &mut h, &mut o);
        assert!(e.is_err(), "{bad:?}");
    }
    assert!(r.answer(&mut b, Ask::SavePreset { kind: "sound".into(), name: "Bad".into(), layer: Some(0), notes: None, tags: None, replace: false, layers: Some(vec![0]) }, &mut h, &mut o).is_err(), "layers is for step presets");
    drop(d);
}

#[test]
fn a_step_preset_on_a_shared_step_gives_it_its_own_sounds_and_leaves_the_other_alone() {
    let (_d, mut b, mut h, mut o) = started("remote-preset-shared");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Two".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::RemoveSound { layer: 1 });
    // The chorus plays the verse's one piano; the preset gives it two sounds of its own.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 1 });
    assert!(r.answer(&mut b, Ask::RemoveSound { layer: 0 }, &mut h, &mut o).is_err(), "not on another step's sounds");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::LoadPreset { kind: "step".into(), name: "Two".into() });
    let verse = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: Some(0), step: Some(0) });
    assert_eq!(verse["sounds"].as_array().unwrap().len(), 1);
    let chorus = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(chorus["sounds"].as_array().unwrap().len(), 2);
    assert!(chorus["plays_sounds_of"].is_null());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let chorus = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(chorus["plays_sounds_of"], "Verse");
}

#[test]
fn presets_are_edited_renamed_and_deleted_into_the_trash() {
    let (d, mut b, mut h, mut o) = started("remote-preset-edit");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "sound".into(), name: "Keys".into(), layer: Some(0), notes: None, tags: None, replace: false, layers: None });
    let e = ask(&mut r, &mut b, &mut h, &mut o, Ask::EditPreset { kind: "sound".into(), name: "Keys".into(), new_name: Some("Bright Keys".into()), notes: Some("for the opener".into()), tags: None, layer: None, settings: Some(SoundEdit { reverb_send: Some(0.4), ..Default::default() }) });
    assert_eq!(e["name"], "Bright Keys");
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::Preset { kind: "sound".into(), name: "Bright Keys".into() });
    assert!((p["sounds"][0]["reverb_send"].as_f64().unwrap() - 0.4).abs() < 1e-6);
    assert!(!d.join("library/sounds/keys.json").exists());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::DeletePreset { kind: "sound".into(), name: "Bright Keys".into() });
    assert!(d.join("library/trash/sounds/bright-keys.json").exists());
    assert!(r.answer(&mut b, Ask::LoadPreset { kind: "sound".into(), name: "Bright Keys".into() }, &mut h, &mut o).is_err());
    assert!(r.answer(&mut b, Ask::Library { kind: Some("drums".into()), filter: None }, &mut h, &mut o).is_err());
}

fn song_file(d: &Path, g: &str) -> Option<String> {
    std::fs::read_to_string(rig::sounds::path(&d.join("sounds"), g)).ok()
}

#[test]
fn without_autosave_edits_wait_for_save_and_survive_moving_on() {
    let (d, mut b, mut h, mut o) = started("autosave-off");
    let mut r = Remote::new();
    b.command(Cmd::Autosave { on: false }, &mut h, &mut o);
    assert!(!rig::sounds::Global::load(&d.join("sounds")).autosave, "the setting is kept");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    assert!(song_file(&d, "s1").is_none(), "nothing written by itself");
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().dirty);
    // Two songs on, s1 is let go; its edit is kept and comes back.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 2, step: 0 });
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().unsaved, vec!["Song s1".to_string()]);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 1);
    b.save_all(&mut h);
    assert!(song_file(&d, "s1").is_none(), "not at shutdown either");
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(song_file(&d, "s1").unwrap().contains("Maker - VST - Piano"));
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().dirty);
}

#[test]
fn revert_drops_the_edits_not_saved() {
    let (d, mut b, mut h, mut o) = started("autosave-revert");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    assert!(song_file(&d, "s1").is_some(), "autosave is on by default");
    b.command(Cmd::Autosave { on: false }, &mut h, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.command(Cmd::Revert, &mut h, &mut o);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 1);
    assert_eq!(st["sounds"][0]["plugin"], "Maker - VST - Piano");
    // Autosave back on writes what is waiting.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.command(Cmd::Autosave { on: true }, &mut h, &mut o);
    assert!(song_file(&d, "s1").unwrap().contains("Maker - VST - Organ"));
}

fn param(r: &mut Remote, b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, i: usize) -> f64 {
    ask(r, b, h, o, Ask::Params { target: Target::Sound { layer: 0 }, filter: None })["params"][i][2].as_f64().unwrap()
}

#[test]
fn locked_edits_play_but_are_never_saved_and_drop_when_the_song_is_left() {
    use rig::sounds::SaveMode;
    let (d, mut b, mut h, mut o) = started("locked");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    let saved = song_file(&d, "s1").expect("autosave writes the piano");
    b.command(Cmd::SaveMode { mode: SaveMode::Locked }, &mut h, &mut o);
    let g = rig::sounds::Global::load(&d.join("sounds"));
    assert_eq!((g.save_mode(), g.autosave), (SaveMode::Locked, false), "kept; an older lived reads it as saving by hand");
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().save_mode, SaveMode::Locked);

    // Tweaks and new sounds play, and nothing writes them: not the timer, Save, or shutdown.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParams { target: Target::Sound { layer: 0 }, params: vec![ParamValue { param: ParamRef::Index(2), value: 0.9 }] });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    b.command(Cmd::Save, &mut h, &mut o);
    b.save_all(&mut h);
    assert_eq!(song_file(&d, "s1").unwrap(), saved);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.dirty, "Revert is offered");
    assert!(v.unsaved.is_empty(), "nothing waits for a Save");
    assert!(v.message.contains("Locked"), "{}", v.message);

    // Other steps of the song keep the tweak.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 1 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None })["sounds"].as_array().unwrap().len(), 2);
    assert!((param(&mut r, &mut b, &mut h, &mut o, 2) - 0.9).abs() < 1e-3);

    // Leaving the song drops it: back on it (still held warm), the stored sound plays.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 1);
    assert!((param(&mut r, &mut b, &mut h, &mut o, 2) - 0.5).abs() < 1e-3, "the stored value is back");
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().dirty);

    // Let go of entirely (two songs on) and back: the same.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 2, step: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None })["sounds"].as_array().unwrap().len(), 1);
    assert_eq!(song_file(&d, "s1").unwrap(), saved);
}

#[test]
fn locked_refuses_preset_and_remote_saves() {
    use rig::sounds::SaveMode;
    let (d, mut b, mut h, mut o) = started("locked-presets");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.command(Cmd::SavePreset { kind: "sound".into(), name: Some("Keep".into()) }, &mut h, &mut o);
    b.command(Cmd::SaveMode { mode: SaveMode::Locked }, &mut h, &mut o);
    b.command(Cmd::SavePreset { kind: "step".into(), name: Some("Nope".into()) }, &mut h, &mut o);
    b.command(Cmd::UpdatePreset { kind: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::DeletePreset { kind: "sound".into(), name: "Keep".into() }, &mut h, &mut o);
    let lib = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(lib.message.contains("Locked"), "{}", lib.message);
    let lib_dir = rig::library::dir_for(&d.join("sounds"));
    let names: Vec<String> = [rig::library::Kind::Sound, rig::library::Kind::Step].into_iter().flat_map(|k| rig::library::list(&lib_dir, k)).map(|p| p.name).collect();
    assert_eq!(names, vec!["Keep".to_string()], "nothing saved, updated or deleted");
    for a in [
        Ask::Save,
        Ask::SavePreset { kind: "step".into(), name: "Nope".into(), layer: None, notes: None, tags: None, replace: false, layers: None },
        Ask::UpdatePreset { kind: "sound".into(), layer: Some(0) },
        Ask::DeletePreset { kind: "sound".into(), name: "Keep".into() },
    ] {
        let e = r.answer(&mut b, a, &mut h, &mut o).unwrap_err();
        assert!(e.contains("Locked"), "{e}");
    }
    // Edits still go through.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParams { target: Target::Sound { layer: 0 }, params: vec![ParamValue { param: ParamRef::Index(2), value: 0.7 }] });
}

#[test]
fn switching_saving_modes_never_saves_locked_edits_or_loses_unsaved_ones() {
    use rig::sounds::SaveMode;
    let (d, mut b, mut h, mut o) = started("locked-switch");
    let mut r = Remote::new();
    // Saving by hand with an unsaved song: Locked waits for Save or Revert.
    b.command(Cmd::SaveMode { mode: SaveMode::Manual }, &mut h, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.command(Cmd::SaveMode { mode: SaveMode::Locked }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.save_mode, SaveMode::Manual);
    assert!(v.message.contains("Save or Revert"), "{}", v.message);
    b.command(Cmd::Save, &mut h, &mut o);
    let saved = song_file(&d, "s1").unwrap();
    b.command(Cmd::SaveMode { mode: SaveMode::Locked }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().save_mode, SaveMode::Locked);
    // Out of Locked to autosave: the locked edit is dropped, not written.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.command(Cmd::SaveMode { mode: SaveMode::Auto }, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    b.save_all(&mut h);
    assert_eq!(song_file(&d, "s1").unwrap(), saved);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None })["sounds"].as_array().unwrap().len(), 1);
    // From autosave, Locked first writes what the timer had not yet.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.command(Cmd::SaveMode { mode: SaveMode::Locked }, &mut h, &mut o);
    assert!(song_file(&d, "s1").unwrap().contains("Maker - VST - Organ"));
}

#[test]
fn the_screen_saves_and_loads_presets_and_gets_the_library_when_it_changes() {
    let (_d, mut b, mut h, mut o) = started("screen-presets");
    let mut r = Remote::new();
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().library, Some(vec![]), "a first view carries the library");
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().library, None, "then only when it changes");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.command(Cmd::SavePreset { kind: "step".into(), name: None }, &mut h, &mut o);
    b.command(Cmd::SavePreset { kind: "step".into(), name: None }, &mut h, &mut o);
    b.command(Cmd::SavePreset { kind: "sound".into(), name: None }, &mut h, &mut o);
    let lib = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().library.unwrap();
    let names: Vec<&str> = lib.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["Song s1 · Verse", "Song s1 · Verse 2", "Piano · Song s1"]);
    assert_eq!(lib[0].kind, "step");
    assert_eq!(lib[0].sounds, vec!["Piano".to_string()]);
    // An empty step starts from the step preset.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.command(Cmd::LoadPreset { kind: "step".into(), name: "Song s1 · Verse".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 1);
    b.command(Cmd::LoadPreset { kind: "sound".into(), name: "Piano · Song s1".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers.len(), 2);
    b.command(Cmd::DeletePreset { kind: "step".into(), name: "Song s1 · Verse 2".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().library.unwrap().len(), 2);
    b.command(Cmd::LoadPreset { kind: "step".into(), name: "Nope".into() }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("No step preset"));
}

#[test]
fn a_step_preset_that_does_not_fit_leaves_the_step_as_it_was() {
    let (_d, mut b, mut h, mut o) = started("remote-preset-nofit");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Ballad".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 2, step: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { name: Some("Mine".into()), level_db: Some(-4.0), ..Default::default() } });
    // Room for what runs now plus one sound: the Ballad's second sound will not fit.
    h.mem = Some(500 * h.slots.len() as u64 + 100);
    let e = r.answer(&mut b, Ask::LoadPreset { kind: "step".into(), name: "ballad".into() }, &mut h, &mut o);
    assert!(e.is_err(), "{e:?}");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    let sounds = st["sounds"].as_array().unwrap();
    assert_eq!(sounds.len(), 1, "{st}");
    assert_eq!(sounds[0]["name"], "Mine");
    assert_eq!(sounds[0]["level_db"], -4.0);
}

#[test]
fn undo_is_refused_once_the_steps_sounds_changed_on_the_screen() {
    let (_d, mut b, mut h, mut o) = started("remote-undo-moved");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 1, edit: SoundEdit { level_db: Some(-20.0), ..Default::default() } });
    // On the screen: the Piano goes, another Piano comes; place 1 is the new Piano now.
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    b.command(Cmd::RemoveLayer, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Maker - VST - Piano".into() }, &mut h, &mut o);
    let e = r.answer(&mut b, Ask::Undo, &mut h, &mut o);
    assert!(e.is_err(), "{e:?}");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"][0]["level_db"], -20.0, "the Organ keeps its edit: {st}");
    assert_eq!(st["sounds"][1]["level_db"], 0.0, "the new Piano is untouched: {st}");
}

#[test]
fn a_send_turned_up_switches_on_the_steps_unit_as_on_the_screen() {
    let (_d, mut b, mut h, mut o) = started("remote-send-on");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { reverb_send: Some(0.5), ..Default::default() } });
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["fx"]["reverb_on"], true, "{st}");
}

#[test]
fn a_send_that_switches_a_unit_on_says_so_and_undo_switches_it_off_again() {
    // Seen 2026-12-12: a reverb send set through live-mcp left the step's reverb on after the
    // undo, and the reply never mentioned it.
    let (_d, mut b, mut h, mut o) = started("remote-send-on-undo");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let v = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { reverb_send: Some(0.5), ..Default::default() } });
    assert_eq!(v["step_fx_switched_on"], serde_json::json!(["reverb"]), "{v}");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["fx"]["reverb_on"], false, "{st}");
    assert_eq!(st["sounds"][0]["reverb_send"], 0.0, "{st}");
    // A unit already on is left alone and not reported.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetFx(FxEdit { reverb_on: Some(true), ..Default::default() }));
    let v = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { reverb_send: Some(0.5), ..Default::default() } });
    assert!(v.get("step_fx_switched_on").is_none(), "{v}");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["fx"]["reverb_on"], true, "it was on before this edit: {st}");
}

#[test]
fn meters_give_each_sounds_peak_and_the_outputs_since_the_last_reset() {
    // Ours (2026-12-12): levels Claude can read, so "chords around -6 dBFS" is measured.
    let (_d, mut b, mut h, mut o) = started("remote-meters");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 1, edit: SoundEdit { level_db: Some(-6.0), ..Default::default() } });
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Meters { reset: true });
    assert_eq!(m["sounds"].as_array().unwrap().len(), 2, "{m}");
    assert!(m["out_peak_db"].is_null(), "nothing heard yet: {m}");
    b.hold_meters(&[0.5; live::brain::SLOTS + 8], 0.7, 1.5);
    b.hold_meters(&[0.25; live::brain::SLOTS + 8], 0.2, 0.0);
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Meters { reset: false });
    let db = |v: &Value| v.as_f64().unwrap();
    assert!((db(&m["sounds"][0]["peak_db"]) - -6.0).abs() < 0.1, "the highest since the reset: {m}");
    assert!((db(&m["sounds"][1]["peak_db"]) - -12.0).abs() < 0.1, "after its level: {m}");
    assert!((db(&m["out_peak_db"]) - -3.1).abs() < 0.1, "{m}");
    assert!((db(&m["limiter_db"]) - -1.5).abs() < 0.01, "{m}");
    assert_eq!(m["sounds"][1]["name"], "Organ");
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Meters { reset: true });
    assert!(m["sounds"][0]["peak_db"].is_number(), "a reset answers first, then clears: {m}");
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Meters { reset: false });
    assert!(m["sounds"][0]["peak_db"].is_null(), "{m}");
    assert!(!Ask::Meters { reset: true }.writes(), "reading meters is no edit");
}

/// Every file under `dir` and its bytes, for "nothing was written".
fn files(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.insert(p.clone(), std::fs::read(&p).unwrap());
        }
    }
    out
}

#[test]
fn the_scratch_step_builds_sounds_without_touching_the_song_and_gives_the_step_back() {
    // Seen 2026-12-12: a trial preset built on the step playing (Auto saving) rewrote that
    // song's file. Ours: a scratch step borrows the current step empty, is never written, and
    // leaving it puts the step back as it was.
    let (d, mut b, mut h, mut o) = started("remote-scratch");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Save);
    let before = files(&d.join("sounds"));
    let v = ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    assert_eq!(v["scratch"], true, "{v}");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Status);
    assert_eq!(st["scratch"], true, "{st}");
    assert_eq!(st["sounds"].as_array().unwrap().len(), 0, "the scratch step starts empty: {st}");
    assert!(r.answer(&mut b, Ask::Undo, &mut h, &mut o).is_err(), "edits from before are not undone onto it");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-3.0), reverb_send: Some(0.3), ..Default::default() } });
    let saved = ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Trial".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    assert_eq!(saved["sounds"], 1);
    assert!(r.answer(&mut b, Ask::Save, &mut h, &mut o).is_err(), "save is refused on the scratch step");
    // Time passes: autosave does not write it.
    b.tick(&mut h, Instant::now() + Duration::from_secs(30));
    assert_eq!(files(&d.join("sounds")), before, "no song file changed while on the scratch step");
    let v = ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: false });
    assert_eq!(v["scratch"], false, "{v}");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    let names: Vec<&str> = st["sounds"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Piano"], "the step is back: {st}");
    assert_eq!(st["fx"]["reverb_on"], false, "its FX too: {st}");
    b.tick(&mut h, Instant::now() + Duration::from_secs(60));
    assert_eq!(files(&d.join("sounds")), before, "and leaving wrote nothing either");
    assert!(r.answer(&mut b, Ask::Scratch { on: false }, &mut h, &mut o).is_err(), "not on the scratch step");
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::Preset { kind: "step".into(), name: "Trial".into() });
    assert_eq!(p["sounds"][0]["name"], "Organ", "the preset stays in the library: {p}");
}

/// A song on its saved Piano, then on the scratch step with an Organ built there.
fn on_scratch(name: &str) -> (PathBuf, Brain, FakeHosts, Rec, Remote, std::collections::BTreeMap<PathBuf, Vec<u8>>) {
    let (d, mut b, mut h, mut o) = started(name);
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Save);
    let before = files(&d.join("sounds"));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    (d, b, h, o, r, before)
}

fn names_of(v: &Value) -> Vec<String> {
    v["sounds"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect()
}

#[test]
fn trying_presets_is_refused_on_the_scratch_step() {
    // Reported 2026-12-12 (review of #96): trying presets snapshotted the scratch step, and Done
    // after scratch off put the scratch sounds on the song's step.
    let (d, mut b, mut h, mut o, mut r, before) = on_scratch("scratch-try");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Trial".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    b.command(Cmd::TryPresets { kind: "step".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    assert_eq!(names_of(&here(&mut r, &mut b, &mut h, &mut o)), ["Organ"], "nothing tried on the scratch step");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: false });
    b.command(Cmd::TryEnd, &mut h, &mut o);
    assert_eq!(names_of(&here(&mut r, &mut b, &mut h, &mut o)), ["Piano"]);
    b.tick(&mut h, Instant::now() + Duration::from_secs(30));
    assert_eq!(files(&d.join("sounds")), before);
}

#[test]
fn edits_on_the_scratch_step_cannot_be_undone_onto_the_song_after_moving_away() {
    // Reported 2026-12-12: the undo list was cleared only by scratch off, so after leaving by
    // goto an undo of add_sound removed the song's own Piano.
    let (_d, mut b, mut h, mut o) = started("scratch-undo-goto");
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() }); // the same names as the song's step
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    assert!(r.answer(&mut b, Ask::Undo, &mut h, &mut o).is_err(), "nothing left to undo");
    assert_eq!(names_of(&here(&mut r, &mut b, &mut h, &mut o)), ["Piano"]);
}

#[test]
fn the_scratch_step_gives_back_the_whole_song_pins_presets_and_song_settings_included() {
    // Reported 2026-12-12: the round trip lost the step's Perform Q-Link pins, and song-wide
    // edits made on the scratch step (transpose) stayed, to be written with the next edit.
    let (d, mut b, mut h, mut o) = started("scratch-whole-song");
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPerformKnob { knob: 1, layer: Some(0), param: Some(ParamRef::Name("Cutoff".into())), name: None, keep: None });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Save);
    let saved = files(&d.join("sounds"));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSong(rig::control::SongEdit { transpose: Some(2), timing: None, swing: None, gapless: None }));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: false });
    let st = here(&mut r, &mut b, &mut h, &mut o);
    assert_eq!(st["perform_knobs"][0]["name"], "Cutoff", "the pin is back: {st}");
    assert_eq!(st["song"]["transpose"], 0, "the song's transpose is back: {st}");
    b.tick(&mut h, Instant::now() + Duration::from_secs(30));
    assert_eq!(files(&d.join("sounds")), saved, "nothing to write: the song is as it was saved");
}

#[test]
fn saving_on_the_screen_ends_the_scratch_step_and_keeps_the_edits_from_before() {
    // Reported 2026-12-12: Save on the screen (and at shutdown) skipped the song while it was
    // lent, saying nothing, so edits made before scratch were lost.
    use rig::sounds::SaveMode;
    let (d, mut b, mut h, mut o) = started("scratch-save-screen");
    let mut r = Remote::new();
    b.command(Cmd::SaveMode { mode: SaveMode::Manual }, &mut h, &mut o);
    named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(!b.on_scratch(), "Save gives the step back first");
    let written: String = files(&d.join("sounds")).values().map(|v| String::from_utf8_lossy(v).to_string()).collect();
    assert!(written.contains("Piano") && !written.contains("Organ"), "the song's own sounds were saved, not the scratch's");
}

#[test]
fn shutdown_ends_the_scratch_step_before_saving() {
    let (d, mut b, mut h, mut o, mut r, _) = on_scratch("scratch-shutdown");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: false });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-4.0), ..Default::default() } });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    b.leave_scratch(&mut h, &mut o);
    b.save_all(&mut h);
    assert!(!b.on_scratch());
    let written: String = files(&d.join("sounds")).values().map(|v| String::from_utf8_lossy(v).to_string()).collect();
    assert!(written.contains("-4.0") || written.contains("-4"), "the edit from before scratch was written: {written}");
}

#[test]
fn revert_and_changing_the_save_mode_end_the_scratch_step() {
    // Reported 2026-12-12: Revert reloaded the song with the scratch still set, so saving stayed
    // off and a later scratch off put the old snapshot over the player's edits.
    use rig::sounds::SaveMode;
    let (_d, mut b, mut h, mut o, mut r, _) = on_scratch("scratch-revert");
    b.command(Cmd::Revert, &mut h, &mut o);
    assert!(!b.on_scratch());
    assert_eq!(names_of(&here(&mut r, &mut b, &mut h, &mut o)), ["Piano"]);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    b.command(Cmd::SaveMode { mode: SaveMode::Locked }, &mut h, &mut o);
    assert!(!b.on_scratch());
    assert_eq!(names_of(&here(&mut r, &mut b, &mut h, &mut o)), ["Piano"]);
}

#[test]
fn undoing_a_send_switches_off_only_the_unit_it_switched_on() {
    // Reported 2026-12-12: the undo put both units back, so a delay switched on afterwards on
    // the screen went off too.
    let (_d, mut b, mut h, mut o) = started("send-undo-one-unit");
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { reverb_send: Some(0.4), ..Default::default() } });
    b.command(Cmd::Fx { unit: 1, param: "on".into(), delta: 1.0 }, &mut h, &mut o);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["fx"]["delay_on"], true);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let fx = &here(&mut r, &mut b, &mut h, &mut o)["fx"];
    assert_eq!(fx["reverb_on"], false, "{fx}");
    assert_eq!(fx["delay_on"], true, "the player's delay stays on: {fx}");
}

#[test]
fn moving_the_set_leaves_the_scratch_step_first() {
    let (d, mut b, mut h, mut o) = started("remote-scratch-goto");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Save);
    let before = files(&d.join("sounds"));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Status)["scratch"], false);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Step { song: None, step: None });
    assert_eq!(st["sounds"].as_array().unwrap().len(), 1, "{st}");
    assert_eq!(st["sounds"][0]["name"], "Piano");
    b.tick(&mut h, Instant::now() + Duration::from_secs(30));
    assert_eq!(files(&d.join("sounds")), before);
}

fn exits(o: &Rec) -> Vec<u8> {
    o.render.iter().filter_map(|r| if let ToRender::Exit(c) = r { Some(*c) } else { None }).collect()
}

#[test]
fn the_power_button_asks_first_and_a_second_press_saves_and_powers_off() {
    let (d, mut b, mut h, mut o) = started("power-save");
    let mut r = Remote::new();
    b.command(Cmd::Autosave { on: false }, &mut h, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let t0 = Instant::now();
    b.power_key(t0, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.power, v.unsaved.len()), (1, 1), "asks, and the screen can name the unsaved song");
    // The same press arriving from the second device does nothing.
    b.power_key(t0 + Duration::from_millis(20), &mut h, &mut o);
    assert!(exits(&o).is_empty());
    assert!(song_file(&d, "s1").is_none());
    b.power_key(t0 + Duration::from_secs(2), &mut h, &mut o);
    assert_eq!(exits(&o), vec![live::power::EXIT_POWER_OFF]);
    assert!(song_file(&d, "s1").unwrap().contains("Maker - VST - Piano"), "saved before powering off");
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().power, 2);
}

#[test]
fn the_power_prompt_goes_away_by_itself_or_on_cancel_and_the_sound_plays_on() {
    let (_d, mut b, mut h, mut o) = started("power-cancel");
    let t0 = Instant::now();
    b.power_key(t0, &mut h, &mut o);
    b.command(Cmd::Power { choice: "cancel".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().power, 0);
    b.power_key(t0 + Duration::from_secs(1), &mut h, &mut o);
    b.tick(&mut h, t0 + Duration::from_secs(12));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().power, 0);
    // A press after the prompt went away asks again.
    b.power_key(t0 + Duration::from_secs(13), &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().power, 1);
    assert!(exits(&o).is_empty());
    assert!(!o.render.contains(&ToRender::Panic), "asking never stops the sound");
}

#[test]
fn powering_off_can_drop_unsaved_edits() {
    let (d, mut b, mut h, mut o) = started("power-discard");
    let mut r = Remote::new();
    b.command(Cmd::Autosave { on: false }, &mut h, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    b.power_key(Instant::now(), &mut h, &mut o);
    b.command(Cmd::Power { choice: "discard".into() }, &mut h, &mut o);
    assert_eq!(exits(&o), vec![live::power::EXIT_POWER_OFF]);
    b.save_all(&mut h); // what lived's stop does next
    assert!(song_file(&d, "s1").is_none(), "dropped, as asked");
}

#[test]
fn a_sound_from_a_preset_shows_it_is_changed_and_saves_back_to_it_or_as_a_new_one() {
    let (d, mut b, mut h, mut o) = started("screen-preset-update");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    b.command(Cmd::SavePreset { kind: "sound".into(), name: Some("Gospel".into()) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let link = v.sound_preset.expect("saving it makes it come from the preset");
    assert_eq!((link.name.as_str(), link.changed, link.gone), ("Gospel", false, false));
    assert_eq!(v.save_names, vec!["Gospel 2".to_string(), "Song s1 · Verse".to_string()]);

    // On another song's step: loaded from the preset, unchanged; a mute does not change it.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    b.command(Cmd::LoadPreset { kind: "sound".into(), name: "Gospel".into() }, &mut h, &mut o);
    b.command(Cmd::Mute, &mut h, &mut o);
    b.command(Cmd::Mute, &mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().sound_preset.unwrap().changed);
    // A parameter does; so does its level.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParams { target: Target::Sound { layer: 0 }, params: vec![ParamValue { param: ParamRef::Index(2), value: 0.7 }] });
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().sound_preset.unwrap().changed);
    b.command(Cmd::Level { delta_db: -3.0 }, &mut h, &mut o);

    // UPDATE PRESET writes it over (the old one in the trash) and it is unchanged again.
    b.command(Cmd::UpdatePreset { kind: "sound".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.message.contains("Updated preset Gospel"), "{}", v.message);
    assert!(!v.sound_preset.unwrap().changed);
    let p = rig::library::load(&d.join("library"), rig::library::Kind::Sound, "Gospel").unwrap();
    assert_eq!(p.layers[0].level_db, -3.0);
    assert!(p.layers[0].preset.is_none(), "a sound preset does not point at itself");
    assert!(d.join("library/trash/sounds/gospel.json").exists());
    // The song keeps its own copy, and the name it came from.
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(song_file(&d, "s2").unwrap().contains("\"Gospel\""));

    // SAVE AS NEW: a new preset, which the sound comes from from now on; a taken name is refused.
    b.command(Cmd::Level { delta_db: -3.0 }, &mut h, &mut o);
    b.command(Cmd::SavePreset { kind: "sound".into(), name: Some("gospel".into()) }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("exists already"));
    b.command(Cmd::SavePreset { kind: "sound".into(), name: Some("Gospel Soft".into()) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.sound_preset.unwrap().name, "Gospel Soft");
    assert_eq!(rig::library::load(&d.join("library"), rig::library::Kind::Sound, "Gospel").unwrap().layers[0].level_db, -3.0, "the first one as it was");

    // A sound that came from no preset has nothing to update.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.sound_preset.is_none());
    b.command(Cmd::UpdatePreset { kind: "sound".into() }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("did not start from a preset"));
    // Adding it left the first sound's link alone.
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    let link = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().sound_preset.unwrap();
    assert_eq!((link.name.as_str(), link.changed), ("Gospel Soft", false));
}

#[test]
fn a_step_from_a_step_preset_is_updated_and_an_imported_one_keeps_its_original() {
    let (d, mut b, mut h, mut o) = started("screen-preset-step-update");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Ballad".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    // Make it look imported, as an importer writes it.
    let lib = d.join("library");
    let mut p = rig::library::load(&lib, rig::library::Kind::Step, "Ballad").unwrap();
    p.tags = vec!["import".into(), "B1".into()];
    rig::library::save(&lib, &p, true).unwrap();
    b.command(Cmd::Library, &mut h, &mut o);

    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 2, step: 0 });
    b.command(Cmd::LoadPreset { kind: "step".into(), name: "Ballad".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let link = v.step_preset.unwrap();
    assert_eq!((link.name.as_str(), link.changed), ("Ballad", false));
    // A sound added changes the step, not the sound's own link (it has none).
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.step_preset.unwrap().changed);
    assert!(v.sound_preset.is_none());
    b.command(Cmd::UpdatePreset { kind: "step".into() }, &mut h, &mut o);
    let p = rig::library::load(&lib, rig::library::Kind::Step, "Ballad").unwrap();
    assert_eq!(p.layers.len(), 2);
    assert_eq!(p.tags, ["import", "B1", "edited"]);
    assert_eq!(rig::library::original(&lib, rig::library::Kind::Step, "Ballad").unwrap().layers.len(), 1, "the import as it was");
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().step_preset.unwrap().changed);
    // A preset deleted since: it can only be saved as a new one.
    b.command(Cmd::DeletePreset { kind: "step".into(), name: "Ballad".into() }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().step_preset.unwrap().gone);
    b.command(Cmd::UpdatePreset { kind: "step".into() }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("no longer in the library"));
}

// The parts beyond plugin sounds (2026-12-10): arps, morphs, scenes, the song, Perform
// Q-Links, MIDI out layers, the program-change table and the global settings.

fn named(b: &mut Brain, h: &mut FakeHosts, r: &mut Remote, o: &mut Rec) -> usize {
    ask(r, b, h, o, Ask::AddSound { plugin: "Piano".into() });
    let s = *h.slots.keys().next().unwrap();
    h.names.insert(s, ["Volume", "Cutoff", "Resonance", "Attack", "Decay", "Release"].iter().map(|s| s.to_string()).collect());
    s
}

fn here(r: &mut Remote, b: &mut Brain, h: &mut FakeHosts, o: &mut Rec) -> Value {
    ask(r, b, h, o, Ask::Step { song: None, step: None })
}

#[test]
fn an_arp_is_made_from_a_pattern_and_settings_and_undone_whole() {
    let (_d, mut b, mut h, mut o) = started("remote-arp");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let pats = ask(&mut r, &mut b, &mut h, &mut o, Ask::ArpPatterns);
    let first = pats["patterns"][1]["name"].as_str().unwrap().to_string();
    let settings = serde_json::json!({ "rate": "eighth", "octaves": 9, "velocity": { "fixed": 90 } });
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetArp { layer: 0, remove: false, pattern: Some(first.to_lowercase()), settings: Some(settings), replace: false });
    assert_eq!(a["arp"]["rate"], "eighth", "settings come after the pattern");
    assert_eq!(a["arp"]["octaves"], 4, "kept in range");
    assert_eq!(a["arp"]["velocity"], serde_json::json!({ "fixed": 90 }));
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Arp { arp: Some(s), .. } if s.on)), "the arp plays at once");
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["arp"]["rate"], "eighth");
    // Only the fields named change.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetArp { layer: 0, remove: false, pattern: None, settings: Some(serde_json::json!({ "latch": true })), replace: false });
    let st = here(&mut r, &mut b, &mut h, &mut o);
    assert_eq!((st["sounds"][0]["arp"]["latch"].clone(), st["sounds"][0]["arp"]["rate"].clone()), (serde_json::json!(true), serde_json::json!("eighth")));
    let e = r.answer(&mut b, Ask::SetArp { layer: 0, remove: false, pattern: Some("Polka".into()), settings: None, replace: false }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("Polka"), "{e}");
    let e = r.answer(&mut b, Ask::SetArp { layer: 0, remove: false, pattern: None, settings: Some(serde_json::json!({ "mode": "sideways" })), replace: false }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("not understood"), "{e}");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["arp"]["latch"], false);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["arp"].is_null(), "no arp again");
}

#[test]
fn a_morph_is_set_by_name_listed_and_its_parameter_left_at_rest_when_removed() {
    let (_d, mut b, mut h, mut o) = started("remote-morph");
    let mut r = Remote::new();
    let s = named(&mut b, &mut h, &mut r, &mut o);
    let t = Target::Sound { layer: 0 };
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetMorph { target: t, source: "wheel".into(), param: ParamRef::Name("cutoff".into()), from: None, to: 0.9 });
    let m = &here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["morphs"][0];
    assert_eq!((m["source"].clone(), m["name"].clone(), m["from"].clone(), m["to"].clone()), (serde_json::json!("wheel"), serde_json::json!("Cutoff"), serde_json::json!(0.5), serde_json::json!(0.9)));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetMorph { target: t, source: "pedal".into(), param: ParamRef::Index(0), from: Some(0.0), to: 1.0 });
    assert_eq!(h.params[&s][0], 0.0, "the pedal at rest puts Volume at its start");
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["morphs"].as_array().unwrap().len(), 2);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::RemoveMorph { target: t, source: "pedal".into(), param: ParamRef::Name("Volume".into()) });
    assert_eq!(h.params[&s][0], 0.0, "left where the source at rest put it");
    assert!(r.answer(&mut b, Ask::RemoveMorph { target: t, source: "pedal".into(), param: ParamRef::Index(0) }, &mut h, &mut o).is_err());
    assert!(r.answer(&mut b, Ask::SetMorph { target: t, source: "knee".into(), param: ParamRef::Index(0), from: None, to: 1.0 }, &mut h, &mut o).is_err());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["morphs"].as_array().unwrap().len(), 2, "undo brings it back");
    // A Perform Q-Link that turns a parameter is no morph source.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPerformKnob { knob: 1, layer: Some(0), param: Some(ParamRef::Name("Resonance".into())), name: None, keep: None });
    let e = r.answer(&mut b, Ask::SetMorph { target: t, source: "q1".into(), param: ParamRef::Index(4), from: None, to: 1.0 }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("Q1"), "{e}");
}

#[test]
fn perform_knobs_are_pinned_by_name_kept_and_freed() {
    let (_d, mut b, mut h, mut o) = started("remote-perform");
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPerformKnob { knob: 2, layer: Some(0), param: Some(ParamRef::Name("Attack".into())), name: None, keep: Some(true) });
    let k = &here(&mut r, &mut b, &mut h, &mut o)["perform_knobs"][1];
    assert_eq!((k["name"].clone(), k["param"].clone(), k["keep"].clone()), (serde_json::json!("Attack"), serde_json::json!(3), serde_json::json!(true)));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPerformKnob { knob: 2, layer: None, param: None, name: Some("Swell".into()), keep: None });
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["perform_knobs"][1]["name"], "Swell");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPerformKnob { knob: 2, layer: None, param: None, name: None, keep: None });
    assert!(here(&mut r, &mut b, &mut h, &mut o)["perform_knobs"][1].is_null(), "freed");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["perform_knobs"][1]["name"], "Swell");
    assert!(r.answer(&mut b, Ask::SetPerformKnob { knob: 5, layer: Some(0), param: Some(ParamRef::Index(0)), name: None, keep: None }, &mut h, &mut o).is_err());
}

#[test]
fn scenes_steps_and_the_song_are_set_absolutely() {
    let (_d, mut b, mut h, mut o) = started("remote-structure");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    use rig::control::{SettingsEdit, SongEdit, StepEdit};
    let e = r.answer(&mut b, Ask::SetStep(StepEdit { scene_ii: Some(true), ..Default::default() }), &mut h, &mut o).unwrap_err();
    assert!(e.contains("Scenes are off"), "{e}");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSettings(SettingsEdit { scenes: Some(true), ..Default::default() }));
    // A sound on scene II only gives the step a scene II.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 1, edit: SoundEdit { scene: Some("ii".into()), ..Default::default() } });
    let st = here(&mut r, &mut b, &mut h, &mut o);
    assert_eq!((st["scene_ii"].clone(), st["sounds"][0]["scene"].clone(), st["sounds"][1]["scene"].clone()), (serde_json::json!(true), serde_json::json!("both"), serde_json::json!("ii")));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetStep(StepEdit { play_scene: Some(2), ..Default::default() }));
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Status)["settings"]["playing_scene"], 2);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetStep(StepEdit { scene_ii: Some(false), ..Default::default() }));
    let st = here(&mut r, &mut b, &mut h, &mut o);
    assert_eq!((st["scene_ii"].clone(), st["sounds"][1]["scene"].clone()), (serde_json::json!(false), Value::Null));
    // The chorus borrows the verse's sounds until it gets its own, and gives them back.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 1 });
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["plays_sounds_of"], "Verse");
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetStep(StepEdit { own: Some(true), ..Default::default() }));
    assert!(st["plays_sounds_of"].is_null());
    assert_eq!(st["sounds"].as_array().unwrap().len(), 2);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetStep(StepEdit { own: Some(false), ..Default::default() }));
    assert_eq!(st["plays_sounds_of"], "Verse");
    assert!(r.answer(&mut b, Ask::SetStep(StepEdit { same_as: Some(1), ..Default::default() }), &mut h, &mut o).is_err(), "not itself");
    // The song's settings come back with undo.
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSong(SongEdit { transpose: Some(30), timing: Some("Grid".into()), swing: Some(60.0), gapless: None }));
    assert_eq!((a["transpose"].clone(), a["timing"].clone()), (serde_json::json!(12), serde_json::json!("grid")));
    assert!(r.answer(&mut b, Ask::SetSong(SongEdit { timing: Some("loose".into()), ..Default::default() }), &mut h, &mut o).is_err());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = here(&mut r, &mut b, &mut h, &mut o);
    assert_eq!((st["song"]["transpose"].clone(), st["song"]["timing"].clone(), st["song"]["swing"].clone()), (serde_json::json!(0), serde_json::json!("free"), serde_json::json!(50.0)));
    // Gapless: on by default, off and back with undo.
    assert_eq!(st["song"]["gapless"], true);
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSong(SongEdit { gapless: Some(false), ..Default::default() }));
    assert_eq!(a["gapless"], false);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["song"]["gapless"], false);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["song"]["gapless"], true);
}

#[test]
fn a_midi_out_layer_is_added_and_shaped_and_the_program_table_filled() {
    let (_d, mut b, mut h, mut o) = started("remote-midi");
    let mut r = Remote::new();
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut);
    let layer = a["layer"].as_u64().unwrap() as usize;
    assert_eq!(a["step"]["sounds"][layer]["midi_out"]["device"], "MIDI");
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetMidiOut { layer, settings: serde_json::json!({ "channel": 2, "program": 4, "msb": 200, "pass": { "sustain": false } }), replace: false });
    assert_eq!((m["midi_out"]["channel"].clone(), m["midi_out"]["program"].clone(), m["midi_out"]["msb"].clone()), (serde_json::json!(2), serde_json::json!(4), serde_json::json!(127)));
    assert_eq!(m["midi_out"]["pass"]["notes"], true, "the other switches stay");
    assert_eq!(m["midi_out"]["pass"]["sustain"], false);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][layer]["midi_out"]["channel"], 1);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    assert!(r.answer(&mut b, Ask::SetMidiOut { layer: layer + 1, settings: serde_json::json!({}), replace: false }, &mut h, &mut o).is_err(), "a plugin's sound has no MIDI out settings");
    // Program 5 on any channel calls up song 2's intro; a second row for that step changes it.
    use rig::control::MidiEdit;
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetMidi(MidiEdit { follow_pc: Some(true), ..Default::default() }));
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPatch { song: 1, step: 0, program: 5, msb: None, lsb: None, channel: 0, device: String::new() });
    assert_eq!(p["patches"][0]["goes_to"], "Song s2 · Intro");
    assert_eq!(p["patches"][0]["row_data"]["program"], 4, "sent as 4, shown as 5");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPatch { song: 1, step: 0, program: 7, msb: Some(1), lsb: None, channel: 2, device: String::new() });
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi);
    assert_eq!((m["follow_pc"].clone(), m["patches"].as_array().unwrap().len()), (serde_json::json!(true), 1));
    assert_eq!(m["patches"][0]["label"], "PC 7 · bank 1/– ch 2");
    assert!(r.answer(&mut b, Ask::SetPatch { song: 1, step: 0, program: 0, msb: None, lsb: None, channel: 0, device: String::new() }, &mut h, &mut o).is_err());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi)["patches"][0]["label"], "PC 5");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::RemovePatch { row: 0 });
    assert!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi)["patches"].as_array().unwrap().is_empty());
}

#[test]
fn the_mpc_keys_go_to_aux_and_back_with_undo() {
    let (_d, mut b, mut h, mut o) = started("remote-keybed");
    let mut r = Remote::new();
    use rig::control::MidiEdit;
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi)["keybed"]["aux"], false);
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetMidi(MidiEdit { keybed_aux: Some(true), ..Default::default() }));
    assert_eq!(m["keybed"]["aux"], true);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi)["keybed"]["aux"], false);
}

#[test]
fn a_sound_removed_from_a_step_with_a_midi_out_layer_comes_back_on_undo() {
    let (_d, mut b, mut h, mut o) = started("remote-midi-out-undo");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut);
    let layer = a["layer"].as_u64().unwrap() as usize;
    ask(&mut r, &mut b, &mut h, &mut o, Ask::RemoveSound { layer: 0 });
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"].as_array().unwrap().len(), layer, "the piano is gone");
    let back = r.answer(&mut b, Ask::Undo, &mut h, &mut o);
    assert!(back.is_ok(), "{back:?}");
    let s = here(&mut r, &mut b, &mut h, &mut o);
    assert_eq!(s["sounds"].as_array().unwrap().len(), layer + 1, "both sounds are back");
    assert_eq!(s["sounds"][layer]["midi_out"]["device"], "MIDI", "the MIDI out layer in its place");
}

#[test]
fn a_step_preset_with_a_midi_out_layer_loads() {
    let (_d, mut b, mut h, mut o) = started("remote-midi-out-preset");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut);
    let saved = r.answer(&mut b, Ask::SavePreset { kind: "step".into(), name: "Piano and out".into(), layer: None, notes: None, tags: None, replace: false, layers: None }, &mut h, &mut o);
    assert!(saved.is_ok(), "saving: {saved:?}");
    let back = r.answer(&mut b, Ask::LoadPreset { kind: "step".into(), name: "Piano and out".into() }, &mut h, &mut o);
    assert!(back.is_ok(), "loading: {back:?}");
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][1]["midi_out"]["device"], "MIDI", "the MIDI out layer came with it");
}

#[test]
fn own_fx_that_was_not_added_is_answered_as_an_error_not_as_done() {
    // A MIDI out layer makes no sound, so it gets no FX chain of its own.
    let (_d, mut b, mut h, mut o) = started("remote-midi-out-insert");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut);
    let a = r.answer(&mut b, Ask::Insert { layer: 0, on: true }, &mut h, &mut o);
    assert!(a.is_err(), "{a:?}");
    assert!(r.answer(&mut b, Ask::Params { target: Target::Insert { layer: 0 }, filter: None }, &mut h, &mut o).is_err(), "there is no chain");
}

#[test]
fn a_midi_out_layer_refuses_messages_that_are_not_midi() {
    let (_d, mut b, mut h, mut o) = started("remote-midi-send");
    let mut r = Remote::new();
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut);
    let layer = a["layer"].as_u64().unwrap() as usize;
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetMidiOut { layer, settings: serde_json::json!({ "send": [[176, 74, 64]] }), replace: false });
    // A data byte over 127 reaches the instrument as a status byte; a status outside 128..239 is no channel message.
    for bad in [serde_json::json!([[176, 74, 200]]), serde_json::json!([[176, 200, 1]]), serde_json::json!([[74, 1, 1]]), serde_json::json!([[240, 1, 1]])] {
        let e = r.answer(&mut b, Ask::SetMidiOut { layer, settings: serde_json::json!({ "send": bad }), replace: false }, &mut h, &mut o).unwrap_err();
        assert!(e.contains("0..127"), "{e}");
    }
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][layer]["midi_out"]["send"], serde_json::json!([[176, 74, 64]]), "nothing changed");
}

#[test]
fn global_settings_reach_the_engine_and_come_back() {
    let (_d, mut b, mut h, mut o) = started("remote-settings");
    let mut r = Remote::new();
    use rig::control::SettingsEdit;
    let s = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSettings(SettingsEdit { limiter: Some(false), eq_low_db: Some(3.0), line_db: Some(-6.0), ..Default::default() }));
    assert_eq!((s["limiter"].clone(), s["eq_low_db"].clone(), s["line_db"].clone()), (serde_json::json!(false), serde_json::json!(3.0), serde_json::json!(-6.0)));
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Limiter(false))));
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Eq(e) if e[0] == 3.0)));
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let st = ask(&mut r, &mut b, &mut h, &mut o, Ask::Status);
    assert_eq!((st["settings"]["limiter"].clone(), st["settings"]["eq_low_db"].clone()), (serde_json::json!(true), serde_json::json!(0.0)));
}

#[test]
fn device_sounds_are_only_for_a_device_with_a_catalogue() {
    let (_d, mut b, mut h, mut o) = started("remote-device");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let e = r.answer(&mut b, Ask::DeviceSounds { layer: 0, category: None }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("not a device"), "{e}");
    assert!(r.answer(&mut b, Ask::PickDeviceSound { layer: 0, item: "x".into() }, &mut h, &mut o).is_err());
}

/// Song 0's verse plays "Mine" (a Piano), saved; the library holds step presets "Alpha" (an
/// Organ) and "Beta" (Piano + Organ) and the sound preset "Solo Organ".
fn trying_ready(name: &str) -> (PathBuf, Brain, FakeHosts, Rec, Remote) {
    let (d, mut b, mut h, mut o) = started(name);
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Alpha".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "sound".into(), name: "Solo Organ".into(), layer: Some(0), notes: None, tags: None, replace: false, layers: None });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset { kind: "step".into(), name: "Beta".into(), layer: None, notes: None, tags: None, replace: false, layers: None });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::RemoveSound { layer: 0 });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { name: Some("Mine".into()), ..Default::default() } });
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    assert!(song_file(&d, "s1").unwrap().contains("Mine"));
    (d, b, h, o, r)
}

/// Browsing has rested: a preset picked is loaded (`Brain::rest_tick`).
fn rest(b: &mut Brain, h: &mut FakeHosts, o: &mut Rec) {
    b.rest_tick(h, o, Instant::now() + Duration::from_secs(1));
}

fn sound_names(r: &mut Remote, b: &mut Brain, h: &mut FakeHosts, o: &mut Rec) -> Vec<String> {
    let st = ask(r, b, h, o, Ask::Step { song: None, step: None });
    st["sounds"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap_or("").to_string()).collect()
}

#[test]
fn trying_presets_plays_them_one_by_one_and_done_puts_the_step_back_unsaved() {
    let (d, mut b, mut h, mut o, mut r) = trying_ready("try-done");
    let before = song_file(&d, "s1").unwrap();
    b.command(Cmd::TryPresets { kind: "step".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o).len(), 1, "Alpha: one organ");
    let t = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.expect("trying");
    assert_eq!((t.name.as_str(), t.index, t.total), ("Alpha", 1, 2));
    b.command(Cmd::TryMove { delta: 1 }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o).len(), 2, "Beta: piano and organ");
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    b.save_all(&mut h);
    assert_eq!(song_file(&d, "s1").unwrap(), before, "nothing tried is written");
    b.command(Cmd::TryMove { delta: 1 }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.unwrap().name, "Alpha", "wraps around");
    b.command(Cmd::TryEnd, &mut h, &mut o);
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o), vec!["Mine".to_string()]);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.is_none());
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    assert!(song_file(&d, "s1").unwrap().contains("Mine"));
}

/// Going through library presets quickly: the name follows each move, and only the preset it
/// rests on is loaded onto the step ("browse, then load on rest", 12 Dec 2026).
#[test]
fn going_through_presets_quickly_loads_only_where_it_rests() {
    let (_d, mut b, mut h, mut o, mut r) = trying_ready("try-rest");
    b.command(Cmd::TryPresets { kind: "step".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    for _ in 0..3 {
        b.command(Cmd::TryMove { delta: 1 }, &mut h, &mut o);
    }
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.unwrap().name, "Beta", "the name at once");
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o), vec!["Mine".to_string()], "the step plays on until it rests");
    rest(&mut b, &mut h, &mut o);
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o).len(), 2, "Beta, loaded once it rests");
}

#[test]
fn a_tried_preset_added_to_the_song_is_saved() {
    let (d, mut b, mut h, mut o, mut r) = trying_ready("try-keep");
    b.command(Cmd::TryPresets { kind: "step".into(), from: Some("Beta".into()), letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.command(Cmd::TryKeep, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.is_none());
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    let f = song_file(&d, "s1").unwrap();
    assert!(!f.contains("Mine") && f.contains("Beta"), "{f}");
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o).len(), 2);
}

#[test]
fn moving_on_while_trying_puts_the_step_back_first() {
    let (_d, mut b, mut h, mut o, mut r) = trying_ready("try-move");
    b.command(Cmd::TryPresets { kind: "step".into(), from: Some("Beta".into()), letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 1, step: 0 });
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.is_none());
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Goto { song: 0, step: 0 });
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o), vec!["Mine".to_string()]);
}

#[test]
fn while_trying_the_engines_next_and_the_footswitch_step_through_presets_not_the_set() {
    // Seen 2026-12-13 in review of the shortcut guide: on the unit a plain + (and a footswitch tap)
    // reaches the brain as the engine's fast Next, not as the button, and moved the set on.
    let (_d, mut b, mut h, mut o, _r) = trying_ready("try-next");
    b.command(Cmd::TryPresets { kind: "step".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.surface(live::brain::FromRender::Next, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.song, v.step), (0, 0), "the set stays where it is");
    assert_eq!(v.trying.unwrap().name, "Beta");
    b.surface(live::brain::FromRender::Prev, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.song, v.step), (0, 0), "the set stays where it is");
    assert_eq!(v.trying.unwrap().name, "Alpha");
}

#[test]
fn while_trying_the_screens_next_and_prev_both_step_through_presets() {
    // Review 2026-12-13: the screen's NEXT (Cmd::Next) stepped the presets, its PREV (Cmd::Prev)
    // moved the set and ended trying.
    let (_d, mut b, mut h, mut o, _r) = trying_ready("try-cmd-prev");
    b.command(Cmd::TryPresets { kind: "step".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.unwrap().name, "Beta");
    b.command(Cmd::Prev, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.song, v.step), (0, 0), "the set stays where it is");
    assert_eq!(v.trying.expect("still trying").name, "Alpha");
}

#[test]
fn while_trying_the_wheel_and_next_step_through_presets_not_the_set() {
    let (_d, mut b, mut h, mut o, _r) = trying_ready("try-keys");
    b.command(Cmd::TryPresets { kind: "step".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.surface(live::brain::FromRender::Wheel(1), &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.unwrap().name, "Beta");
    b.surface(live::brain::FromRender::Button { button: engine::controls::Button::Plus, down: true }, &mut h, &mut o);
    b.surface(live::brain::FromRender::Button { button: engine::controls::Button::Plus, down: false }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.song, v.step), (0, 0), "the set stays where it is");
    assert_eq!(v.trying.unwrap().name, "Alpha");
}

#[test]
fn trying_sound_presets_plays_each_alone() {
    let (_d, mut b, mut h, mut o, mut r) = trying_ready("try-sound");
    b.command(Cmd::TryPresets { kind: "sound".into(), from: None, letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.unwrap().name, "Solo Organ");
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o).len(), 1);
    b.command(Cmd::TryEnd, &mut h, &mut o);
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o), vec!["Mine".to_string()]);
}

#[test]
fn keeping_a_tried_sound_preset_preserves_existing_layers_and_filters_by_source() {
    let (d, mut b, mut h, mut o, mut r) = trying_ready("try-sound-keep-source");
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SavePreset {
        kind: "sound".into(),
        name: "Factory Pad".into(),
        layer: Some(0),
        notes: None,
        tags: Some(vec!["factory".into()]),
        replace: false,
        layers: None,
    });
    // Source filter "factory" sees only Factory Pad (not Solo Organ).
    b.command(Cmd::TryPresets { kind: "sound".into(), from: None, letter: None, source: Some("factory".into()) }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    let t = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.expect("trying");
    assert_eq!((t.name.as_str(), t.total, t.source.as_str()), ("Factory Pad", 1, "factory"));
    assert_eq!(sound_names(&mut r, &mut b, &mut h, &mut o).len(), 1, "solo preview while auditioning");
    // Keeping restores the step's original "Mine" layer and appends "Factory Pad".
    b.command(Cmd::TryKeep, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.is_none());
    let names = sound_names(&mut r, &mut b, &mut h, &mut o);
    assert_eq!(names.len(), 2, "original layer preserved + sound added: {names:?}");
    assert_eq!(names[0], "Mine");
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    let f = song_file(&d, "s1").unwrap();
    assert!(f.contains("Mine") && f.contains("Factory Pad"), "{f}");
}

#[test]
fn pushing_the_wheel_while_trying_adds_the_preset_to_the_song() {
    let (d, mut b, mut h, mut o, _r) = trying_ready("try-push");
    b.command(Cmd::TryPresets { kind: "step".into(), from: Some("Beta".into()), letter: None, source: None }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.surface(live::brain::FromRender::Button { button: engine::controls::Button::WheelPush, down: true }, &mut h, &mut o);
    b.surface(live::brain::FromRender::Button { button: engine::controls::Button::WheelPush, down: false }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().trying.is_none());
    b.tick(&mut h, Instant::now() + Duration::from_secs(5));
    let f = song_file(&d, "s1").unwrap();
    assert!(!f.contains("Mine") && f.contains("Beta"), "{f}");
}

#[test]
fn the_screen_says_it_is_on_the_scratch_step_until_it_ends() {
    // Ours (2026-12-12, review of PR 96): the player at the MPC sees an empty step while Claude
    // builds there; a later message ("Claude changed …") must not hide that nothing is saved.
    let (_d, mut b, mut h, mut o) = started("remote-scratch-screen");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: true });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-3.0), ..Default::default() } });
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.message.contains("Scratch step"), "{}", v.message);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Scratch { on: false });
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.message.contains("Scratch step"), "{}", v.message);
}

#[test]
fn a_song_added_through_the_socket_goes_after_the_one_playing_and_the_set_stays() {
    let (d, mut b, mut h, mut o) = started("remote-add-song");
    // A set file exists, as after any sync.
    setlist::Cache::new(d.join("setlist.json")).save(&set()).unwrap();
    let mut r = Remote::new();
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSong { title: Some("Wonderwall".into()) });
    assert_eq!((a["index"].clone(), a["jam"].clone()), (serde_json::json!(1), serde_json::json!(false)));
    let a = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSong { title: None });
    assert_eq!(a["added"], "Jam");
    let set = ask(&mut r, &mut b, &mut h, &mut o, Ask::Set);
    let titles: Vec<&str> = set["songs"].as_array().unwrap().iter().map(|s| s["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Song s1", "Jam", "Wonderwall", "Song s2", "Song s3"]);
    assert_eq!(set["current"]["song"], 0, "the set did not move");
    // Kept across a sync: the extras file beside the cache has both.
    let extras = std::fs::read_to_string(d.join(setlist::EXTRAS_FILE)).unwrap();
    assert!(extras.contains("Wonderwall") && extras.contains("Jam"));
    assert!(r.answer(&mut b, Ask::AddSong { title: Some("x".repeat(61)) }, &mut h, &mut o).is_err());
}

#[test]
fn parts_come_from_a_midi_file_and_pads_from_the_library_and_both_undo() {
    let (d, mut b, mut h, mut o) = started("remote-parts-pads");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Organ".into() });
    let midi = d.join("midi");
    std::fs::create_dir_all(&midi).unwrap();
    let note = |key, start| rig::smf::Note { track: 0, channel: 0, key, vel: 100, start, len: 240 };
    std::fs::write(midi.join("song.mid"), rig::smf::write_with_markers(480, 120.0, &[note(40, 0), note(45, 1920)], &[(0, "Verse"), (1920, "Chorus")])).unwrap();
    let files = ask(&mut r, &mut b, &mut h, &mut o, Ask::PartFiles);
    assert_eq!(files["files"][0]["file"], "song.mid");
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParts(rig::control::PartsEdit { import: Some(0), ..Default::default() }));
    assert_eq!(p["parts"].as_array().unwrap().len(), 1);
    // The same file again is no error: the parts are just the same.
    ask(&mut r, &mut b, &mut h, &mut o, Ask::PartFiles);
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParts(rig::control::PartsEdit { import: Some(0), ..Default::default() }));
    assert_eq!(p["parts"].as_array().unwrap().len(), 1);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParts(rig::control::PartsEdit { part: Some(0), target: Some(1), launch: Some("beat".into()), ..Default::default() }));
    assert_eq!((p["parts"][0]["target"].clone(), p["parts"][0]["launch"].clone()), (serde_json::json!("Organ"), serde_json::json!("beat")));
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Set)["songs"][0]["parts"].as_array().unwrap().len(), 1);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Set)["songs"][0]["parts"], serde_json::json!([]), "both undone");

    // A sample in the library, on pads from B1 for the whole song.
    let lib = samples::Library::new(d.join("samples"));
    let id = lib.add("Two hits", "", &samples::Audio::new(44100, vec![vec![0.25f32; 44100]]), None).unwrap();
    let l = ask(&mut r, &mut b, &mut h, &mut o, Ask::SampleList);
    assert_eq!(l["samples"][0]["id"], id.as_str());
    let p = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPads(rig::control::PadsEdit { sample: Some("two hits".into()), pad: 16, as_: Some("one".into()), song: true, clear: vec![] }));
    assert_eq!(p["pads"][0]["pad"], "B1");
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Set)["songs"][0]["pads"], 1);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Set)["songs"][0]["pads"], 0);
    assert!(r.answer(&mut b, Ask::SetPads(rig::control::PadsEdit { sample: Some("none such".into()), ..Default::default() }), &mut h, &mut o).is_err());
}
