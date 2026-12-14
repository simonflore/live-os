// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Review tests for the control socket's answers (`brain::Remote`), without hardware. The fixture
//! is the one of `remote.rs`.
#![allow(dead_code, unused_imports)]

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
fn an_undo_that_fails_is_dropped_so_older_undos_stay_reachable() {
    let (_d, mut b, mut h, mut o) = started("review-undo-fails");
    let mut r = Remote::new();
    let s = named(&mut b, &mut h, &mut r, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(-6.0), ..Default::default() } });
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetParams { target: Target::Sound { layer: 0 }, params: vec![ParamValue { param: ParamRef::Name("cutoff".into()), value: 0.2 }] });
    // The plugin is restarting for a moment: its parameter edit cannot be taken back.
    let kept = h.slots.remove(&s).unwrap();
    let e = r.answer(&mut b, Ask::Undo, &mut h, &mut o).unwrap_err();
    assert!(e.contains("dropped"), "{e}");
    h.slots.insert(s, kept);
    // The older edit is next, not the failing one again.
    let u = ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert!(u["undone"].as_str().unwrap().contains("settings of sound 0"), "{u}");
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["level_db"], 0.0);
}

#[test]
fn undoing_a_new_program_change_row_removes_that_row_not_the_one_now_in_its_place() {
    let (_d, mut b, mut h, mut o) = started("review-patch-undo");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPatch { song: 1, step: 0, program: 5, msb: None, lsb: None, channel: 0, device: String::new() });
    // On the screen: a row for the step playing (song 0's verse), then the remote's row removed.
    b.command(Cmd::PatchAdd, &mut h, &mut o);
    b.command(Cmd::PatchRemove { row: 0 }, &mut h, &mut o);
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi);
    assert_eq!(m["patches"].as_array().unwrap().len(), 1);
    assert_eq!(m["patches"][0]["row_data"]["song_id"], "s1", "the screen's row is now row 0");
    let e = r.answer(&mut b, Ask::Undo, &mut h, &mut o).unwrap_err();
    assert!(e.contains("no longer"), "{e}");
    let m = ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi);
    assert_eq!(m["patches"].as_array().unwrap().len(), 1, "the screen's row stays");
    assert_eq!(m["patches"][0]["row_data"]["song_id"], "s1");
}

#[test]
fn undoing_a_new_program_change_row_finds_it_after_rows_before_it_went() {
    let (_d, mut b, mut h, mut o) = started("review-patch-undo-moved");
    let mut r = Remote::new();
    b.command(Cmd::PatchAdd, &mut h, &mut o); // row 0, song 0's verse
    ask(&mut r, &mut b, &mut h, &mut o, Ask::SetPatch { song: 1, step: 0, program: 5, msb: None, lsb: None, channel: 0, device: String::new() });
    b.command(Cmd::PatchRemove { row: 0 }, &mut h, &mut o);
    ask(&mut r, &mut b, &mut h, &mut o, Ask::Undo);
    assert!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Midi)["patches"].as_array().unwrap().is_empty());
}

#[test]
fn the_screen_gives_a_midi_out_layer_no_fx_of_its_own() {
    // A MIDI out layer makes no sound: a chain on it would be saved with the step and never run.
    let (_d, mut b, mut h, mut o) = started("review-midi-out-insert-screen");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let layer = ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut)["layer"].as_u64().unwrap() as usize;
    b.command(Cmd::SelectLayer { layer }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    let s = here(&mut r, &mut b, &mut h, &mut o);
    assert!(s["sounds"][layer]["own_fx"].is_null(), "{}", s["sounds"][layer]);
    // A plugin's sound still gets one.
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    assert!(!here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["own_fx"].is_null());
}

#[test]
fn a_number_that_is_not_finite_is_refused_not_dropped() {
    use rig::control::{SettingsEdit, SongEdit};
    let (_d, mut b, mut h, mut o) = started("review-non-finite");
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    let before = here(&mut r, &mut b, &mut h, &mut o);
    let status = ask(&mut r, &mut b, &mut h, &mut o, Ask::Status);
    let bad = [f32::INFINITY, f32::NAN];
    for v in bad {
        let asks = vec![
            Ask::SetSong(SongEdit { swing: Some(v), ..Default::default() }),
            Ask::SetSettings(SettingsEdit { eq_low_db: Some(v), ..Default::default() }),
            Ask::SetSettings(SettingsEdit { line_db: Some(v), ..Default::default() }),
            Ask::SetSound { layer: 0, edit: SoundEdit { level_db: Some(v), ..Default::default() } },
            Ask::SetSound { layer: 0, edit: SoundEdit { reverb_send: Some(v), ..Default::default() } },
            Ask::SetSound { layer: 0, edit: SoundEdit { expression_heel_db: Some(v), ..Default::default() } },
            Ask::SetFx(FxEdit { reverb_db: Some(v), ..Default::default() }),
            Ask::SetFx(FxEdit { delay_feedback: Some(v), ..Default::default() }),
            Ask::SetMorph { target: Target::Sound { layer: 0 }, source: "wheel".into(), param: ParamRef::Name("cutoff".into()), from: None, to: v },
            Ask::SetMorph { target: Target::Sound { layer: 0 }, source: "wheel".into(), param: ParamRef::Name("cutoff".into()), from: Some(v), to: 1.0 },
        ];
        for a in asks {
            let what = format!("{a:?}");
            let e = r.answer(&mut b, a, &mut h, &mut o).expect_err(&what);
            assert!(e.contains("number"), "{what}: {e}");
        }
    }
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o), before, "nothing changed");
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::Status)["settings"], status["settings"]);
}

#[test]
fn a_sound_name_is_refused_when_empty_or_longer_than_the_screen_takes() {
    let (_d, mut b, mut h, mut o) = started("review-sound-name");
    let mut r = Remote::new();
    named(&mut b, &mut h, &mut r, &mut o);
    for bad in ["", "   ", &"x".repeat(25)] {
        let e = r.answer(&mut b, Ask::SetSound { layer: 0, edit: SoundEdit { name: Some(bad.to_string()), ..Default::default() } }, &mut h, &mut o).unwrap_err();
        assert!(e.contains("name"), "{e}");
    }
    assert_eq!(here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["name"], "Piano");
    let ok = ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { name: Some("  Warm keys  ".into()), ..Default::default() } });
    assert_eq!(ok["name"], "Warm keys", "trimmed as the screen trims");
    let max = "y".repeat(24);
    assert_eq!(ask(&mut r, &mut b, &mut h, &mut o, Ask::SetSound { layer: 0, edit: SoundEdit { name: Some(max.clone()), ..Default::default() } })["name"], max.as_str());
}

#[test]
fn a_plugin_question_aimed_at_a_midi_out_layer_says_it_is_one() {
    let (_d, mut b, mut h, mut o) = started("review-midi-out-plugin");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddMidiOut);
    let t = Target::Sound { layer: 0 };
    for a in [
        Ask::Params { target: t, filter: None },
        Ask::Presets { target: t },
        Ask::SetPreset { target: t, index: 0 },
        Ask::SetParams { target: t, params: vec![ParamValue { param: ParamRef::Index(0), value: 0.5 }] },
        Ask::SetMorph { target: t, source: "wheel".into(), param: ParamRef::Index(0), from: None, to: 1.0 },
    ] {
        let what = format!("{a:?}");
        let e = r.answer(&mut b, a, &mut h, &mut o).expect_err(&what);
        assert!(e.contains("MIDI out layer") && e.contains("no plugin parameters"), "{what}: {e}");
    }
}

#[test]
fn a_restored_step_keeps_its_numbers_in_range() {
    // RestoreStep is an undo-internal ask, but any socket client can send it: what it stores is
    // brought into range like the screen's own edits (review 10 Dec, round two).
    use rig::sounds::{Layer, Morph, MorphOn, MorphSource, StepFx};
    let (_d, mut b, mut h, mut o) = started("review-restore-step-range");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let plugin = here(&mut r, &mut b, &mut h, &mut o)["sounds"][0]["plugin"].as_str().unwrap().to_string();
    let mut l = Layer::new(&plugin);
    l.level_db = 99.0;
    l.sends = [f32::NAN, 2.0];
    l.rack_sends = vec![f32::INFINITY, -1.0, 0.5];
    l.morphs = vec![
        Morph { source: MorphSource::Knob(1), on: MorphOn::Sound, param: 0, from: f32::NAN, to: 0.5 },
        Morph { source: MorphSource::Knob(1), on: MorphOn::Sound, param: 1, from: -3.0, to: 7.0 },
        Morph { source: MorphSource::Knob(1), on: MorphOn::Sound, param: -4, from: 0.1, to: 0.9 },
    ];
    let fx = StepFx {
        bus_db: vec![f32::NAN, 50.0],
        morphs: vec![Morph { source: MorphSource::Knob(2), on: MorphOn::Rack(0), param: 2, from: 0.0, to: f32::INFINITY }],
        ..StepFx::default()
    };
    ask(&mut r, &mut b, &mut h, &mut o, Ask::RestoreStep { own: true, layers: vec![l], scene_ii: false, fx });
    let s = here(&mut r, &mut b, &mut h, &mut o);
    let snd = &s["sounds"][0];
    assert_eq!(snd["level_db"], 12.0, "{snd}");
    assert_eq!(snd["reverb_send"], 0.0, "{snd}");
    assert_eq!(snd["delay_send"], 1.0, "{snd}");
    assert_eq!(snd["rack_sends"], serde_json::json!([0.0, 0.0, 0.5]), "{snd}");
    let morphs = snd["morphs"].as_array().unwrap();
    assert_eq!(morphs.len(), 1, "a morph with a number that is not finite, or no parameter, goes: {snd}");
    assert_eq!((morphs[0]["from"].as_f64(), morphs[0]["to"].as_f64()), (Some(0.0), Some(1.0)), "{snd}");
    assert_eq!(s["rack_morphs"], serde_json::json!([]), "{s}");
    // What is saved holds no return level out of range.
    b.command(Cmd::Save, &mut h, &mut o);
    let saved = std::fs::read_dir(_d.join("sounds")).unwrap().filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok()).find(|t| t.contains("bus_db")).expect("a saved song with return levels");
    let j: Value = serde_json::from_str(&saved).unwrap();
    let step = j["steps"].as_object().unwrap().values().next().unwrap();
    assert_eq!(step["fx"]["bus_db"], serde_json::json!([0.0, 6.0]), "{step}");
}

#[test]
fn a_preset_name_notes_and_tags_have_a_size_limit() {
    let (_d, mut b, mut h, mut o) = started("review-preset-sizes");
    let mut r = Remote::new();
    ask(&mut r, &mut b, &mut h, &mut o, Ask::AddSound { plugin: "Piano".into() });
    let save = |name: String, notes: Option<String>, tags: Option<Vec<String>>| Ask::SavePreset { kind: "sound".into(), name, layer: Some(0), notes, tags, replace: false, layers: None };
    let e = r.answer(&mut b, save("x".repeat(65), None, None), &mut h, &mut o).unwrap_err();
    assert!(e.contains("at most 64"), "{e}");
    let e = r.answer(&mut b, save("Warm".into(), Some("n".repeat(4001)), None), &mut h, &mut o).unwrap_err();
    assert!(e.contains("notes"), "{e}");
    let e = r.answer(&mut b, save("Warm".into(), None, Some(vec!["".into()])), &mut h, &mut o).unwrap_err();
    assert!(e.contains("tag"), "{e}");
    let e = r.answer(&mut b, save("Warm".into(), None, Some((0..33).map(|i| format!("t{i}")).collect())), &mut h, &mut o).unwrap_err();
    assert!(e.contains("32 tags"), "{e}");
    ask(&mut r, &mut b, &mut h, &mut o, save("Warm".into(), Some("soft".into()), Some(vec!["keys".into()])));
    let e = r.answer(&mut b, Ask::EditPreset { kind: "sound".into(), name: "Warm".into(), new_name: Some("y".repeat(65)), notes: None, tags: None, layer: None, settings: None }, &mut h, &mut o).unwrap_err();
    assert!(e.contains("at most 64"), "{e}");
}
