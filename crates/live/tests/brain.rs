// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The brain without hardware: fake hosts, a recorded output.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::leds::Led;
use hostlink::ctl::{Param, Req, Resp};
use live::zone::Zone;
use live::brain::{Brain, FromRender, Hosts, Out, Paths, SlotStatus, ToRender};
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
    /// Anonymous (unshared) memory per slot, MB, as the tests set it.
    anon: HashMap<usize, u64>,
    restarts: Vec<usize>,
    /// Slots told to take another sound in place (a device recalling a step's preset).
    set_states: Vec<usize>,
    /// The environment each slot's host was last started with.
    envs: HashMap<usize, Vec<(String, String)>>,
    /// Tempos told to each slot, in order.
    tempos: Vec<(usize, f64)>,
    /// Parameter names per slot where a test needs real ones ("P0"... otherwise).
    names: HashMap<usize, Vec<String>>,
    /// Devices' query answers (`rig::s4demo`), by slot.
    demos: HashMap<usize, rig::s4demo::Demo>,
    /// Where a test wants the order of host calls and renders: shared with `Rec::log`.
    log: Option<Rc<RefCell<Vec<String>>>>,
    /// Hosts start as a real one does, still loading (unreachable) until a test lets them in.
    slow_start: bool,
    loading: std::collections::HashSet<usize>,
    /// A host still loading takes no memory yet, as a real one whose samples are not in yet.
    lazy_mem: bool,
    /// Slots stopped for crash-looping, until restarted.
    stopped: std::collections::HashSet<usize>,
    /// Parameters (by index, any slot) that take only this many values, rounded down as OB-Xd's
    /// Patch does.
    stepped: HashMap<i32, f32>,
    /// What `engine_stats` reports, as a test sets it.
    stats: Option<live::brain::RawStats>,
    /// Hosts started (`assign`), counted.
    assigned: usize,
    /// Taking over a playing engine's hosts (`Hosts::adopting`).
    adopting: bool,
    /// Kill order told per slot (`Hosts::kill_order`), the latest.
    scores: HashMap<usize, i32>,
    /// The sounds told to play together (`Hosts::together`), the latest: now, next.
    together: (u64, u64),
    /// Presets loaded (`Req::SetProgram`), by slot, in order.
    loads: Vec<(usize, i32)>,
    /// Slots last started as light hosts (effects, beside the engine) vs instruments.
    light: HashMap<usize, bool>,
    /// Slots whose host is up but refuses `SetState` (a state from another plugin version).
    refuse_state: std::collections::HashSet<usize>,
}

impl Hosts for FakeHosts {
    fn engine_stats(&self) -> Option<live::brain::RawStats> {
        self.stats.clone()
    }
    fn assign_as(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)], light: bool) {
        self.light.insert(slot, light);
        self.assign_with(slot, plugin, state, env);
    }
    fn assign_with(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)]) {
        self.envs.insert(slot, env.to_vec());
        if let Some((_, k)) = env.iter().find(|(k, _)| k == "PLUGIN_DEVICE").filter(|(_, k)| k != "fx") {
            self.demos.insert(slot, rig::s4demo::Demo::new(k, "A"));
        }
        // A plugin outside the device table with its own panel file answers like the piano.
        // (A plain plugin's file says what its parameters are, `fields`: that one answers nothing.)
        if rig::panel::Panel::load(&plugin.join(rig::panel::PANEL_FILE)).is_ok_and(|p| p.fields.is_empty()) {
            self.demos.insert(slot, rig::s4demo::Demo::new("piano", "A"));
        }
        self.assign(slot, plugin, state);
    }
    fn assign(&mut self, slot: usize, plugin: &Path, state: &PluginState) {
        self.assigned += 1;
        if self.slow_start {
            self.loading.insert(slot);
        }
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
        if self.stopped.contains(&slot) {
            SlotStatus::Stopped
        } else if self.loading.contains(&slot) {
            SlotStatus::Loading
        } else if self.slots.contains_key(&slot) {
            SlotStatus::Ok
        } else {
            SlotStatus::Empty
        }
    }
    fn rss_mb(&self, slot: usize) -> Option<u64> {
        self.rss.get(&slot).copied()
    }
    fn anon_mb(&self, slot: usize) -> Option<u64> {
        self.anon.get(&slot).copied()
    }
    fn adopting(&self) -> bool {
        self.adopting
    }
    fn together(&mut self, now: u64, next: u64) {
        self.together = (now, next);
    }
    fn kill_order(&mut self, slot: usize, score: i32) {
        self.scores.insert(slot, score);
    }
    fn restart(&mut self, slot: usize) {
        self.restarts.push(slot);
        self.stopped.remove(&slot);
        let state = self.slots[&slot].1.clone();
        self.programs.insert(slot, state.program); // comes back with what it was told to remember
        self.rss.insert(slot, 600);
    }
    fn mem_free_mb(&self) -> Option<u64> {
        let n = self.slots.keys().filter(|s| !(self.lazy_mem && self.loading.contains(s))).count();
        self.mem.map(|m| m.saturating_sub(500 * n as u64))
    }
    fn call(&mut self, slot: usize, req: Req) -> Option<Resp> {
        if let (Some(log), Req::GetState) = (&self.log, &req) {
            log.borrow_mut().push(format!("get state {slot}"));
        }
        if self.loading.contains(&slot) {
            return None; // its control socket is not up yet
        }
        let params = self.params.get_mut(&slot)?;
        let names = self.names.get(&slot).cloned().unwrap_or_default();
        let param = |i: usize, v: f32| {
            let name = names.get(i).cloned().unwrap_or(format!("P{i}"));
            let display = if name == "Rotary Speed" { ["Slow", "Fast", "Stop"][((v * 3.0) as usize).min(2)].to_string() } else if name == "Leslie" { ["Stop", "Slow", "Fast"][((v * 3.0) as usize).min(2)].to_string() } else { format!("{:.0}", v * 100.0) };
            Param { index: i as i32, name, value: v, display, label: "%".into() }
        };
        if let Some(d) = self.demos.get_mut(&slot) {
            match &req {
                Req::Query { q } => return Some(Resp::Answer { json: d.answer(q) }),
                Req::SetParam { index, value } if *index as usize >= params.len() => {
                    d.set(*index, *value);
                    return Some(Resp::Param { param: Param { index: *index, name: String::new(), value: *value, display: String::new(), label: String::new() } });
                }
                _ => {}
            }
        }
        Some(match req {
            Req::Info => Resp::Info { name: "Fake".into(), num_params: params.len() as i32, num_programs: 3, program: self.programs[&slot], program_name: format!("Preset {}", self.programs[&slot]) },
            Req::Params { first, count } => Resp::Params { params: (first as usize..(first + count) as usize).filter(|&i| i < params.len()).map(|i| param(i, params[i])).collect() },
            Req::Nudge { index, delta } => {
                let n = self.stepped.get(&index).copied();
                let v = &mut params[index as usize];
                *v = (*v + delta).clamp(0.0, 1.0);
                if let Some(n) = n {
                    *v = (*v * n + 1e-4).floor() / n;
                }
                Resp::Param { param: param(index as usize, *v) }
            }
            Req::SetParam { index, value } => {
                params[index as usize] = value;
                Resp::Param { param: param(index as usize, value) }
            }
            Req::SetProgram { index } => {
                self.programs.insert(slot, index);
                self.loads.push((slot, index));
                Resp::Ok
            }
            Req::SetState { .. } if self.refuse_state.contains(&slot) => {
                self.set_states.push(slot);
                Resp::Error { message: "refused".into() }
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
            _ => Resp::Ok,
        })
    }
}

#[derive(Default)]
struct Rec {
    render: Vec<ToRender>,
    din: Vec<Vec<u8>>,
    leds: Vec<Led>,
    log: Option<Rc<RefCell<Vec<String>>>>,
    /// Messages to USB MIDI devices (`Out::midi` past DIN): port and bytes.
    usb: Vec<(u8, Vec<u8>)>,
    /// What lived was last told about the footswitch's polarity (`Out::footswitch_reversed`).
    footswitch_reversed: Option<bool>,
}

impl Out for Rec {
    fn footswitch_reversed(&mut self, on: bool) {
        self.footswitch_reversed = Some(on);
    }
    fn render(&mut self, c: ToRender) {
        if let (Some(log), ToRender::Current(m)) = (&self.log, &c) {
            log.borrow_mut().push(format!("current {m:b}"));
        }
        self.render.push(c);
    }
    fn din(&mut self, b: &[u8]) {
        self.din.push(b.to_vec());
    }
    fn led(&mut self, l: Led) {
        self.leds.push(l);
    }
    fn midi(&mut self, port: u8, b: &[u8]) {
        if port == live::zone::PORT_DIN {
            self.din(b);
        } else {
            self.usb.push((port, b.to_vec()));
        }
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

#[test]
fn a_new_layer_plays_on_its_step_and_on_steps_without_their_own() {
    let d = tmp("layer");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(o.last_current(), Some(0), "nothing plays before a sound is added");
    assert!(o.din.is_empty(), "the setlist's program changes are not sent: an outside instrument is a MIDI out layer now");

    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let m = o.last_current().unwrap();
    assert_eq!(m.count_ones(), 1);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 1);
    assert_eq!(v.knobs.len(), 4, "the first page of four parameters");
    assert_eq!(v.pages, 2);

    // Chorus has no sounds of its own: it plays the verse's.
    b.surface(FromRender::Next, &mut h, &mut o);
    assert_eq!(o.last_current(), Some(m));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.shared_from.as_deref(), Some("Verse"));
}

#[test]
fn usb_pairs_follow_the_mixer_sounds_then_line_in_reverb_and_delay() {
    use live::brain::{USB_DELAY, USB_LINE, USB_NONE, USB_REVERB};
    let d = tmp("usb-strips");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let m = o.last_current().unwrap();
    let strips = o.render.iter().rev().find_map(|c| if let ToRender::UsbStrips(s) = c { Some(*s) } else { None }).expect("told");
    let slots: Vec<u8> = (0..64).filter(|i| m & (1 << i) != 0).map(|i| i as u8).collect();
    assert_eq!(slots.len(), 2);
    let mut sounds = strips[..2].to_vec();
    sounds.sort_unstable();
    assert_eq!(sounds, slots, "the two sounds first");
    assert_eq!(&strips[2..5], &[USB_LINE, USB_REVERB, USB_DELAY]);
    assert!(strips[5..].iter().all(|&s| s == USB_NONE), "no racks in this rig: {strips:?}");
}

#[test]
fn the_loading_message_goes_once_the_sound_is_in() {
    let d = tmp("loading-msg");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.message.ends_with(" loading"), "{}", v.message);
    b.poll_hosts(&mut h); // the fake host is in at once
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.message, "", "seen 9 Dec: \"Stage Organ loading\" stayed after the organ was in");
}

#[test]
fn own_sounds_copies_and_edits_stay_on_that_step() {
    let d = tmp("own");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let verse = o.last_current().unwrap();
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::OwnSounds, &mut h, &mut o);
    assert_eq!(o.last_current().unwrap(), verse, "the copy shares the verse's slot until its sound changes");
    assert_eq!(h.slots.len(), 1);
    b.command(Cmd::Level { delta_db: -3.0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "a level is the step's own, not the plugin's: still shared");
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    let chorus = o.last_current().unwrap();
    assert_ne!(chorus, verse, "a knob turn gives the chorus its own slot");
    assert_eq!(h.slots.len(), 2);
    let cs = chorus.trailing_zeros() as usize;
    let vs = verse.trailing_zeros() as usize;
    assert!((h.params[&cs][0] - 0.55).abs() < 1e-4);
    assert!((h.params[&vs][0] - 0.5).abs() < 1e-4, "the verse is untouched");
}

#[test]
fn edits_are_saved_and_come_back() {
    let d = tmp("save");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
        b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
        b.surface(FromRender::Knob { knob: 2, delta: -20 }, &mut h, &mut o);
        b.command(Cmd::Zone { lo: 48, hi: 60 }, &mut h, &mut o);
        b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    assert!((h.slots[&s].1.params[1].1 - 0.4).abs() < 1e-4, "the tweak is back");
    assert!(o.render.contains(&ToRender::Zone { slot: s as u8, zone: Zone { lo: 48, hi: 60, ..Zone::default() } }));
}

#[test]
fn a_restarted_host_comes_back_with_the_last_saved_sound() {
    let d = tmp("remember");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 20 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let s = *h.slots.keys().next().unwrap();
    assert!((h.slots[&s].1.params[0].1 - 0.6).abs() < 1e-4, "the host's restart state follows the autosave");
}

#[test]
fn held_keys_reach_the_screen_and_only_a_change_sends_a_view() {
    let d = tmp("keysdown");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let _ = b.take_view(&h, &[], 0.0, 0.0, true);
    let mut k = live::zone::KeysDown::default();
    k.note([0x90, 60, 100]);
    k.note([0x90, 100, 100]);
    b.set_keys_down(k.bits());
    let v = b.take_view(&h, &[], 0.0, 0.0, false).expect("a key went down: a new view");
    assert_eq!(v.keys_down, vec![60, 100]);
    b.set_keys_down(k.bits());
    assert!(b.take_view(&h, &[], 0.0, 0.0, false).is_none(), "the same keys: no view");
    b.set_keys_down([0, 0]);
    assert!(b.take_view(&h, &[], 0.0, 0.0, false).unwrap().keys_down.is_empty());
}

#[test]
fn zone_learn_takes_the_next_two_keys() {
    let d = tmp("learn");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Pad".into() }, &mut h, &mut o);
    b.surface(FromRender::Button { button: engine::controls::Button::KeyRanges, down: true }, &mut h, &mut o);
    b.surface(FromRender::Key(72), &mut h, &mut o);
    b.surface(FromRender::Key(60), &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as u8;
    assert_eq!(o.render.iter().rev().find(|c| matches!(c, ToRender::Zone { .. })), Some(&ToRender::Zone { slot: s, zone: Zone { lo: 60, hi: 72, ..Zone::default() } }));
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().learning);
}

/// Browsing has rested: a preset picked is loaded (`Brain::rest_tick`).
fn rest(b: &mut Brain, h: &mut FakeHosts, o: &mut Rec) {
    b.rest_tick(h, o, Instant::now() + std::time::Duration::from_secs(1));
}

/// Ours, 12 Dec 2026: "browse, then load on rest". Flicking through presets showed each name and
/// loaded each preset, so a fast turn queued loads the player had already passed. The name follows
/// the wheel at once; only the preset it rests on is loaded.
#[test]
fn flicking_through_presets_loads_only_the_one_it_rests_on() {
    let d = tmp("restflick");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    for _ in 0..5 {
        b.command(Cmd::Program { delta: 1 }, &mut h, &mut o);
    }
    assert!(h.loads.is_empty(), "nothing is loaded while browsing");
    assert_eq!(h.programs[&s], 0, "the sound playing stays");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.program, 2, "the highlight follows at once");
    assert_eq!(v.layers[0].preset, "C");
    b.rest_tick(&mut h, &mut o, Instant::now());
    assert!(h.loads.is_empty(), "not before it rests");
    rest(&mut b, &mut h, &mut o);
    assert_eq!(h.loads, [(s, 2)], "one load, of the last pick");
    rest(&mut b, &mut h, &mut o);
    assert_eq!(h.loads.len(), 1);
}

/// The same for taps on the preset sheet: a newer pick takes the place of one waiting.
#[test]
fn tapping_presets_quickly_loads_only_the_last() {
    let d = tmp("resttap");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    for i in [1, 0, 2] {
        b.command(Cmd::SetProgram { index: i }, &mut h, &mut o);
    }
    assert!(h.loads.is_empty());
    rest(&mut b, &mut h, &mut o);
    assert_eq!(h.loads, [(s, 2)]);
}

/// An edit made before browsing rests lands on the preset picked, not on the one it leaves.
#[test]
fn an_edit_right_after_a_pick_loads_the_pick_first() {
    let d = tmp("restedit");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    b.command(Cmd::Level { delta_db: -6.0 }, &mut h, &mut o);
    assert_eq!(h.loads, [(s, 2)], "loaded before the edit");
    rest(&mut b, &mut h, &mut o);
    assert_eq!(h.loads.len(), 1, "and not again");
}

#[test]
fn songs_out_of_reach_are_let_go() {
    let d = tmp("letgo");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1);
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 0, "song 1 is two songs back: its host is released");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "and comes back, from its saved file");
}

#[test]
fn the_song_just_played_stays_warm_for_its_tail_and_going_back() {
    let d = tmp("warm");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "song 1 is one back: still loaded, so its tail rings out");
    assert!(!o.render.iter().any(|c| matches!(c, ToRender::Silence { .. })), "and nothing cut it");
}

#[test]
fn low_memory_lets_go_of_the_song_before() {
    let d = tmp("lowmem");
    let mut h = FakeHosts { mem: Some(650), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "kept at first");
    b.tick(&mut h, Instant::now());
    assert_eq!(h.slots.len(), 0, "150 MB free is too little: the song before goes");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "and comes back from its file");
}

/// Seen 13 Dec: a bench drove memory under 350 MB on Angels, the guard let go of the songs
/// around it, and they stayed gone with 1.6 GB free again until the set moved. Once memory is
/// back (and a minute after it ran short, so it cannot bounce), they are loaded again.
#[test]
fn the_songs_around_come_back_once_memory_is_back() {
    let d = tmp("rewarm");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
        b.save_all(&mut h);
    }
    let mut h = FakeHosts { mem: Some(2000), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "the next song's piano is loaded ahead");
    let t0 = Instant::now();
    h.mem = Some(700); // 200 MB free
    b.tick(&mut h, t0);
    assert_eq!(h.slots.len(), 0, "memory short: the next song goes");
    let says = |b: &mut Brain, h: &FakeHosts| b.take_view(h, &[], 0.0, 0.0, true).unwrap().message;
    assert!(says(&mut b, &h).starts_with("Memory low"));
    h.mem = Some(2000);
    b.tick(&mut h, t0 + Duration::from_secs(5));
    b.rewarm(&mut h, &mut o, t0 + Duration::from_secs(5));
    assert_eq!(h.slots.len(), 0, "not at once: it would bounce");
    b.tick(&mut h, t0 + Duration::from_secs(61));
    b.rewarm(&mut h, &mut o, t0 + Duration::from_secs(61));
    assert_eq!(h.slots.len(), 1, "memory back: the next song is loaded again");
    assert_eq!(last_gain(&o, *h.slots.keys().next().unwrap()), Some(0.0), "and not heard until its step plays");
    b.rewarm(&mut h, &mut o, t0 + Duration::from_secs(92));
    assert!(!says(&mut b, &h).starts_with("Memory low"), "seen 14 Dec: it stayed with 567 MB free and the songs back");
}

/// Two songs around that do not both fit: loading one lets the other go. That counts as memory
/// running short, so the next try waits, instead of the two taking turns every 30 s.
#[test]
fn songs_around_that_do_not_both_fit_do_not_take_turns() {
    let d = tmp("rewarm-turns");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        for song in 0..3 {
            b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
            b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
            b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
        }
        rest(&mut b, &mut h, &mut o);
        b.save_all(&mut h);
    }
    let mut h = FakeHosts { mem: Some(5000), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 3, "the three songs are loaded");
    for s in h.slots.keys().copied().collect::<Vec<_>>() {
        h.rss.insert(s, 900);
    }
    let t0 = Instant::now();
    let s = |x: u64| t0 + Duration::from_secs(x);
    b.tick(&mut h, s(0));
    h.mem = Some(1800); // 300 MB free
    b.tick(&mut h, s(5));
    assert_eq!(h.slots.len(), 2, "short: the song before goes");
    h.mem = Some(1900); // 900 MB free: room to try, not for a 900 MB piano beside the next song's
    // Which songs' pianos run, by their programs (a slot number can be taken again).
    let progs = |h: &FakeHosts| { let mut v: Vec<i32> = h.slots.keys().map(|s| h.programs[s]).collect(); v.sort(); v };
    let n = h.assigned;
    b.rewarm(&mut h, &mut o, s(66));
    assert_eq!(progs(&h), vec![2, 3], "the song before does not fit beside the next: the next song stays");
    let after = progs(&h);
    b.rewarm(&mut h, &mut o, s(97));
    b.rewarm(&mut h, &mut o, s(128));
    assert!(h.assigned <= n + 1, "one try, then it waits: {} hosts started", h.assigned - n);
    assert_eq!(progs(&h), after, "no turn-taking every 30 s: the next try waits");
}

/// Ours (review 2026-12-13): a song around that does not fit for long loads, runs memory short
/// and goes again. Each time the guard lets it go on the same song, the next try waits twice as
/// long (up to `REWARM_MAX`), so it does not load and drop every minute; a move starts over.
#[test]
fn songs_around_that_keep_running_memory_short_wait_longer_each_time() {
    let d = tmp("rewarm-backoff");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
        b.save_all(&mut h);
    }
    let mut h = FakeHosts { mem: Some(2000), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let t0 = Instant::now();
    let s = |x: u64| t0 + Duration::from_secs(x);
    h.mem = Some(700);
    b.tick(&mut h, s(0));
    assert_eq!(h.slots.len(), 0, "short: the next song goes");
    h.mem = Some(2000);
    b.rewarm(&mut h, &mut o, s(61));
    assert_eq!(h.slots.len(), 1, "first time: back after a minute");
    h.mem = Some(700);
    b.tick(&mut h, s(70));
    assert_eq!(h.slots.len(), 0, "short again");
    h.mem = Some(2000);
    b.rewarm(&mut h, &mut o, s(70 + 61));
    assert_eq!(h.slots.len(), 0, "second time on this song: not after one minute");
    b.rewarm(&mut h, &mut o, s(70 + 121));
    assert_eq!(h.slots.len(), 1, "but after two");
}

#[test]
fn a_sound_that_does_not_fit_is_refused_not_loaded() {
    let d = tmp("nomem");
    let mut h = FakeHosts { mem: Some(700), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "200 MB free: no second sound");
}

/// Seen 9 Dec: a MeowSynth (about 50 MB) was refused on the song being played with 395 MB
/// free, under a flat 500 MB rule. A sound is refused only when what its plugin takes would
/// leave too little.
#[test]
fn a_small_sound_fits_where_a_flat_rule_refused_it() {
    let d = tmp("smallmem");
    let mut h = FakeHosts { mem: Some(900), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    let first = *h.slots.keys().next().unwrap();
    h.rss.insert(first, 50);
    assert_eq!(h.mem_free_mb(), Some(400));
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 2, "400 MB free and a Synth takes 50: it fits");
}

#[test]
fn untouched_songs_write_no_file() {
    let d = tmp("untouched");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.save_all(&mut h);
    assert!(std::fs::read_dir(d.join("sounds")).map_or(true, |r| r.count() == 0));
}

#[test]
fn pads_pick_sounds_only_on_the_sound_page() {
    let d = tmp("pads");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "B".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().selected, 1);
    b.surface(FromRender::Pad { pad: 1, velocity: 100 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().selected, 1, "perform page: pads are left alone");
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Pad { pad: 1, velocity: 100 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().selected, 0);
}

#[test]
fn qlinks_on_stage_reach_only_pinned_parameters() {
    let d = tmp("pin");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    let slot = *h.slots.keys().next().unwrap();
    // Perform page, nothing pinned: a Q-Link turn changes nothing.
    b.surface(FromRender::Knob { knob: 2, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&slot][1], 0.5);
    // Sound page: SHIFT + touch Q2 without turning pins parameter 1 to Perform Q2.
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: true }, &mut h, &mut o);
    b.surface(FromRender::KnobTouch { knob: 2, down: true }, &mut h, &mut o);
    b.surface(FromRender::KnobTouch { knob: 2, down: false }, &mut h, &mut o);
    b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: false }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.pinned, [false, true, false, false]);
    assert_eq!(v.perform[1].display, "50 %");
    // A fine turn with SHIFT held is not a pin.
    b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: true }, &mut h, &mut o);
    b.surface(FromRender::KnobTouch { knob: 3, down: true }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 3, delta: 1 }, &mut h, &mut o);
    b.surface(FromRender::KnobTouch { knob: 3, down: false }, &mut h, &mut o);
    b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: false }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().pinned, [false, true, false, false]);
    // Back on stage: Q2 turns the pinned parameter, Q1 nothing.
    b.command(Cmd::Screen { name: "perform".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 2, delta: 10 }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert!(h.params[&slot][1] > 0.5);
    assert_eq!(h.params[&slot][0], 0.5);
    // Saved with the song.
    b.save_all(&mut h);
    let file = std::fs::read_to_string(std::fs::read_dir(d.join("sounds")).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert!(file.contains("\"perform\""), "{file}");
}

#[test]
fn on_stage_pads_pick_the_steps_of_the_song() {
    let d = tmp("padsteps");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    // Pad 2 = step 2 (Chorus).
    b.surface(FromRender::Pad { pad: 2, velocity: 90 }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 1 });
    // The pads show the steps: pad 2 bright, pad 1 dim, pad 3 (no step 3) dark.
    let pad = |o: &Rec, i: u8| o.leds.iter().rev().find_map(|l| if let Led::Pad { index, rgb } = l { (*index == i).then_some(*rgb) } else { None }).unwrap();
    let (p1, p2, p3) = (pad(&o, 0), pad(&o, 1), pad(&o, 2));
    assert!(p2.iter().map(|&c| c as u32).sum::<u32>() > p1.iter().map(|&c| c as u32).sum::<u32>());
    assert_ne!(p1, [0, 0, 0]);
    assert_eq!(p3, [0, 0, 0]);
    // A pad past the song's steps does nothing; a release does nothing.
    b.surface(FromRender::Pad { pad: 5, velocity: 90 }, &mut h, &mut o);
    b.surface(FromRender::Pad { pad: 1, velocity: 0 }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 1 });
    // On the Sound page the pads pick sounds again, and show them.
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Pad { pad: 1, velocity: 90 }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 1 });
}

#[test]
fn the_global_layer_outlives_songs_and_restarts() {
    let d = tmp("global");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Limiter(true))), "the limiter starts on");
    b.command(Cmd::LineLevel { delta_db: -6.0 }, &mut h, &mut o);
    b.command(Cmd::Limiter, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.line_db, v.limiter), (-6.0, false));
    // A restart comes back with them.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Limiter(false))));
    assert!(o.render.iter().any(|c| matches!(c, ToRender::LineGain(g) if (*g - 0.501).abs() < 0.01)));
    b.set_limit_db(-4.5);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().limit_db, -4.5);
}

#[test]
fn a_macro_qlink_moves_all_its_parameters_and_keep_carries_its_value() {
    let d = tmp("macro");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    let pin = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, knob| {
        b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: true }, h, o);
        b.surface(FromRender::KnobTouch { knob, down: true }, h, o);
        b.surface(FromRender::KnobTouch { knob, down: false }, h, o);
        b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: false }, h, o);
    };
    // Q1 on page 1 (param 0), then Q1 on page 2 (param 4): both on Perform Q1.
    pin(&mut b, &mut h, &mut o, 1);
    b.command(Cmd::Page { delta: 1 }, &mut h, &mut o);
    pin(&mut b, &mut h, &mut o, 1);
    let slot = *h.slots.keys().next().unwrap();
    b.command(Cmd::Screen { name: "perform".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert!(h.params[&slot][0] > 0.5 && h.params[&slot][4] > 0.5, "{:?}", h.params[&slot]);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.perform[0].name.ends_with("+1"), "{}", v.perform[0].name);
    // Keep value: the next step (its own copy of the sound) starts where this one left Q1.
    b.command(Cmd::KeepKnob { knob: 1 }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().perform[0].keep);
    let here = h.params[&slot][0];
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::OwnSounds, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 20 }, &mut h, &mut o); // the chorus pushes further
    let chorus = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().perform[0].value;
    assert!(chorus > here);
    b.command(Cmd::Prev, &mut h, &mut o);
    let verse = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().perform[0].value;
    assert!((verse - chorus).abs() < 1e-6, "kept {chorus}, got {verse}");
}

#[test]
fn a_midi_out_layer_learns_its_instruments_knobs_and_sends_them_after_its_program() {
    let d = tmp("learncc");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    // REC on a plugin's sound: nothing to learn into.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::LearnCc, &mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().learning_cc);
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "program".into(), delta: 11 }, &mut h, &mut o);
    // Not learning: MIDI IN's messages change nothing.
    b.surface(FromRender::MidiIn([0xB1, 80, 10]), &mut h, &mut o);
    b.command(Cmd::LearnCc, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().learning_cc);
    o.din.clear();
    b.surface(FromRender::MidiIn([0xB1, 80, 20]), &mut h, &mut o);
    b.surface(FromRender::MidiIn([0xB1, 80, 64]), &mut h, &mut o); // the last value counts
    b.surface(FromRender::MidiIn([0xB1, 7, 100]), &mut h, &mut o);
    b.surface(FromRender::MidiIn([0xB1, 0, 3]), &mut h, &mut o); // bank select: the layer's own
    b.surface(FromRender::MidiIn([0x91, 60, 100]), &mut h, &mut o); // a note: not a setting
    assert!(!o.din.iter().any(|m| m[0] == 0xC0), "learning never sends the program again: {:?}", o.din);
    b.command(Cmd::LearnCc, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.learning_cc);
    assert_eq!(v.layers[1].midi_out.as_ref().unwrap().send, 2);
    // After a panic, back on this step: program first, then the learned settings.
    b.command(Cmd::Panic, &mut h, &mut o);
    o.din.clear();
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(o.din, vec![vec![0xC0, 10], vec![0xB1, 7, 100], vec![0xB1, 80, 64]]);
    b.command(Cmd::ForgetCc, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[1].midi_out.as_ref().unwrap().send, 0);
}

#[test]
fn songs_with_the_same_sound_share_one_instance() {
    let d = tmp("sharesongs");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Stage".into() }, &mut h, &mut o);
        b.command(Cmd::Next, &mut h, &mut o);
        b.command(Cmd::Next, &mut h, &mut o); // song 2
        b.command(Cmd::AddLayer { plugin: "Stage".into() }, &mut h, &mut o);
        b.save_all(&mut h);
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o); // songs 1 and 2 held, both with the same untouched Stage
    assert_eq!(h.slots.len(), 1, "one instance for both");
    let shared = *h.slots.keys().next().unwrap();
    // Moving on to song 3 lets go of song 1, but song 2 still plays on the slot.
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 2, step: 0 });
    assert!(h.slots.contains_key(&shared));
    assert!(!o.render.contains(&ToRender::Silence { slot: shared as u8 }));
}

#[test]
fn a_learned_pedal_steps_on_tap_and_moves_songs_on_hold() {
    let d = tmp("pedal");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::LearnPedal { action: "next_step".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().pedal_learning.as_deref(), Some("Next step"));
    let t0 = Instant::now();
    b.pedal(FromRender::Pedal([0xB0, 20, 127]), &mut h, &mut o, t0); // learned, nothing moves
    b.pedal(FromRender::Pedal([0xB0, 20, 0]), &mut h, &mut o, t0);
    assert_eq!(b.position(), Position { song: 0, step: 0 });
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.pedal_learning, None);
    assert_eq!(v.pedals, vec!["CC 20 · ch 1: Next step, hold: Next song".to_string()]);
    // Tap: next step.
    let t = t0 + Duration::from_secs(1);
    b.pedal(FromRender::Pedal([0xB0, 20, 127]), &mut h, &mut o, t);
    b.pedal(FromRender::Pedal([0xB0, 20, 0]), &mut h, &mut o, t + Duration::from_millis(100));
    assert_eq!(b.position(), Position { song: 0, step: 1 });
    // Hold: next song, at once.
    let t = t0 + Duration::from_secs(2);
    b.pedal(FromRender::Pedal([0xB0, 20, 127]), &mut h, &mut o, t);
    b.pedal_tick(&mut h, &mut o, t + Duration::from_millis(800));
    assert_eq!(b.position(), Position { song: 1, step: 0 });
    // A pedal on MIDI IN learns the same way.
    b.command(Cmd::LearnPedal { action: "prev_step".into() }, &mut h, &mut o);
    b.pedal(FromRender::MidiIn([0xB1, 64, 127]), &mut h, &mut o, t0 + Duration::from_secs(4));
    b.pedal(FromRender::MidiIn([0xB1, 64, 0]), &mut h, &mut o, t0 + Duration::from_secs(4));
    b.pedal(FromRender::MidiIn([0xB1, 64, 127]), &mut h, &mut o, t0 + Duration::from_secs(5));
    b.pedal(FromRender::MidiIn([0xB1, 64, 0]), &mut h, &mut o, t0 + Duration::from_millis(5100));
    assert_eq!(b.position(), Position { song: 0, step: 0 }, "at a song's start a step back goes to the song before");
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 1, step: 0 });
    b.pedal(FromRender::MidiIn([0xB1, 64, 127]), &mut h, &mut o, t0 + Duration::from_secs(6));
    b.pedal_tick(&mut h, &mut o, t0 + Duration::from_millis(6800));
    assert_eq!(b.position(), Position { song: 0, step: 0 }, "held: the song before, from its start");
    // Kept in global.json.
    let h = FakeHosts::default();
    let mut b = brain(&d);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().pedals.len(), 2);
}

#[test]
fn the_master_eq_is_global_and_kept() {
    let d = tmp("eq");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Eq { band: 0, delta_db: -3.0 }, &mut h, &mut o);
    b.command(Cmd::Eq { band: 2, delta_db: 20.0 }, &mut h, &mut o);
    assert_eq!(o.render.last(), Some(&ToRender::Eq([-3.0, 0.0, 12.0])), "clamped to ±12");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(o.render.contains(&ToRender::Eq([-3.0, 0.0, 12.0])));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().eq, vec![-3.0, 0.0, 12.0]);
}

#[test]
fn after_a_caught_fault_autosave_waits_for_a_save_by_hand() {
    let d = tmp("faultsave");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    // Every file under the test folder but the global settings, by path.
    fn walk(p: &std::path::Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for e in std::fs::read_dir(p).unwrap().flatten() {
            if e.path().is_dir() {
                walk(&e.path(), out);
            } else if e.file_name() != "global.json" {
                out.push((e.path(), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    let files = || {
        let mut v = Vec::new();
        walk(&d, &mut v);
        v.sort();
        v
    };
    let before = files();
    assert!(!before.is_empty(), "autosave wrote the song");
    b.fault("test");
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("Autosave waits"));
    b.command(Cmd::Zone { lo: 48, hi: 60 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(6));
    assert!(files() == before, "nothing written while faulted");
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(files() != before, "a save by hand writes");
    b.command(Cmd::Zone { lo: 40, hi: 60 }, &mut h, &mut o);
    let saved = files();
    b.tick(&mut h, Instant::now() + Duration::from_secs(9));
    assert!(files() != saved, "and autosave is back");
}

#[test]
fn a_dropout_shows_for_a_minute_and_the_count_stays() {
    let d = tmp("health");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let t = std::time::Instant::now();
    b.set_health(0, 30, t);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.dropouts, v.dropout_recent, v.load_pct), (0, false, 30));
    b.set_health(2, 95, t + std::time::Duration::from_secs(1));
    let v = b.take_view(&h, &[], 0.0, 0.0, false).expect("a dropout makes a view");
    assert_eq!((v.dropouts, v.dropout_recent), (2, true));
    b.set_health(2, 30, t + std::time::Duration::from_secs(62));
    let v = b.take_view(&h, &[], 0.0, 0.0, false).expect("clearing makes a view");
    assert_eq!((v.dropouts, v.dropout_recent), (2, false));
}

#[test]
fn a_late_plugin_is_named_for_a_minute_and_the_count_stays() {
    let d = tmp("late");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Maker - VST - Stage".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    let t = std::time::Instant::now();
    let mut missed = [0u64; live::brain::SLOTS];
    b.set_late(&missed, &missed, t);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.late, v.late_recent, v.late_who.as_str()), (0, false, ""));
    missed[s] = 7;
    b.set_late(&missed, &missed, t + std::time::Duration::from_secs(1));
    let v = b.take_view(&h, &[], 0.0, 0.0, false).expect("a late plugin makes a view");
    assert_eq!((v.late, v.late_recent, v.late_who.as_str()), (7, true, "Stage"));
    // More of the same asks for no view of its own: the count rides with the meters.
    missed[s] = 9;
    b.set_late(&missed, &missed, t + std::time::Duration::from_secs(2));
    assert!(b.take_view(&h, &[], 0.0, 0.0, false).is_none());
    b.set_late(&missed, &missed, t + std::time::Duration::from_secs(63));
    let v = b.take_view(&h, &[], 0.0, 0.0, false).expect("clearing makes a view");
    assert_eq!((v.late, v.late_recent, v.late_who.as_str()), (9, false, ""));
}

/// Seen 2026-12-13: thousands of late blocks from hosts no one heard (silent, loaded ahead),
/// while the player heard almost nothing. The warning and the count on screen are the heard
/// gaps; every late block still counts in the total.
#[test]
fn only_heard_gaps_warn() {
    let d = tmp("late-heard");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Maker - VST - Stage".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    let t = std::time::Instant::now();
    let (mut missed, mut heard) = ([0u64; live::brain::SLOTS], [0u64; live::brain::SLOTS]);
    b.set_late(&missed, &heard, t);
    b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    missed[s] = 500;
    b.set_late(&missed, &heard, t + std::time::Duration::from_secs(1));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.late, v.late_total, v.late_recent), (0, 500, false), "unheard gaps do not warn");
    missed[s] = 503;
    heard[s] = 3;
    b.set_late(&missed, &heard, t + std::time::Duration::from_secs(2));
    let v = b.take_view(&h, &[], 0.0, 0.0, false).expect("a heard gap makes a view");
    assert_eq!((v.late, v.late_total, v.late_recent, v.late_who.as_str()), (3, 503, true, "Stage"));
}

#[test]
fn a_sound_grown_by_browsing_is_restarted_lean_once_it_is_not_playing() {
    let d = tmp("tidy");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Stage".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    let t = Instant::now();
    let secs = |n: u64| t + std::time::Duration::from_secs(n);
    h.rss.insert(s, 600);
    b.tick(&mut h, t); // its lean size
    b.command(Cmd::Program { delta: 1 }, &mut h, &mut o);
    b.command(Cmd::Program { delta: 1 }, &mut h, &mut o);
    h.rss.insert(s, 1300); // the sample cache of every preset browsed
    b.tick(&mut h, secs(30));
    assert!(h.restarts.is_empty(), "never while it plays the current step");
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o); // song 2: song 1 stays warm
    b.tick(&mut h, secs(36));
    assert!(h.restarts.is_empty(), "its tail may still ring");
    b.tick(&mut h, secs(60));
    assert_eq!(h.restarts, vec![s]);
    assert_eq!(h.programs[&s], 2, "back with the preset it had");
    b.tick(&mut h, secs(120));
    assert_eq!(h.restarts.len(), 1, "lean again: left alone");
}

#[test]
fn a_plugin_that_is_simply_big_is_not_restarted_over_and_over() {
    let d = tmp("tidybig");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Stage".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    h.rss.insert(s, 1500);
    let t = Instant::now();
    b.tick(&mut h, t);
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    for n in 1..20 {
        b.tick(&mut h, t + std::time::Duration::from_secs(n * 10));
    }
    assert!(h.restarts.is_empty());
}

/// The whole stage plugin's folder: the devices' shared plugin in `devices_json`.
const WHOLE: &str = "Acme - VST - Stage";

/// The device table of the unit (`rig::devices`): the stage plugin as three single-layer devices
/// and an FX rack, each from its own plugin when installed, else from the whole stage plugin.
fn write_devices(dir: &Path) {
    let def = |name: &str, kind: &str| {
        let panel = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../rig/panels/{kind}.json"));
        serde_json::json!({"name": name, "kind": kind, "folder": format!("{WHOLE} {}", name.trim_start_matches("Stage ")),
            "shared": {"folder": WHOLE, "env": {"PLUGIN_DEVICE": kind}}, "panel": panel})
    };
    let t = serde_json::json!({
        "devices": [def("Stage Piano", "piano"), def("Stage Organ", "organ"), def("Stage Synth", "synth")],
        "rack": def("Stage FX", "fx"),
        "hidden": [WHOLE],
    });
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(rig::devices::DEVICES_FILE), t.to_string()).unwrap();
}

/// A brain whose global layer has three "Stage" devices (and the plugin installed).
fn brain_with_devices(dir: &Path) -> Brain {
    write_devices(dir);
    let plug = dir.join("plugins").join(WHOLE);
    std::fs::create_dir_all(&plug).unwrap();
    std::fs::write(plug.join("stage.so"), b"").unwrap();
    std::fs::create_dir_all(dir.join("sounds")).unwrap();
    // No FX racks unless a test sets them (the default has two).
    if !rig::sounds::Global::path(&dir.join("sounds")).exists() {
        rig::sounds::Global { racks: Vec::new(), ..Default::default() }.save(&dir.join("sounds")).unwrap();
    }
    brain(dir)
}

/// `brain_with_devices` with the default global settings: two FX racks.
fn brain_with_racks(dir: &Path) -> Brain {
    std::fs::create_dir_all(dir.join("sounds")).unwrap();
    if !rig::sounds::Global::path(&dir.join("sounds")).exists() {
        rig::sounds::Global::default().save(&dir.join("sounds")).unwrap();
    }
    brain_with_devices(dir)
}

const PIANO: &str = "Stage Piano";

fn kind(h: &FakeHosts, slot: usize) -> String {
    h.envs[&slot].iter().find(|(k, _)| k == "PLUGIN_DEVICE").map(|(_, v)| v.clone()).unwrap_or_default()
}

#[test]
fn the_show_starts_a_single_layer_piano_organ_and_synth_device() {
    let d = tmp("devicekinds");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 3);
    let mut kinds: Vec<String> = (0..3).map(|s| kind(&h, s)).collect();
    kinds.sort();
    assert_eq!(kinds, ["organ", "piano", "synth"]);
    assert!(h.slots.values().all(|(p, _)| p.ends_with(WHOLE)), "all three are the stage plugin");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    for name in ["Stage Piano", "Stage Organ", "Stage Synth"] {
        assert!(v.plugins.iter().any(|p| p == name), "{name} in {:?}", v.plugins);
    }
    assert!(!v.plugins.iter().any(|p| p == WHOLE), "the whole multi-layer stage plugin is not offered");
}

#[test]
fn devices_start_with_the_show_and_songs_recall_their_presets_on_them() {
    let d = tmp("devices");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    let dev = o.last_current().unwrap().trailing_zeros() as usize;
    assert_eq!(kind(&h, dev), "piano");
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o); // song 2
    b.command(Cmd::SongGapless, &mut h, &mut o); // off: it shares song 1's devices
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(o.last_current().unwrap().trailing_zeros() as usize, dev, "the same device, no new instance");
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 3, "never more than the devices");
    // Back to song 1: the device takes song 1's preset again, in place.
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(h.programs[&dev], 1);
    assert_eq!(h.set_states.last(), Some(&dev));
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.programs[&dev], 2, "song 2 kept its own edit");
    b.save_all(&mut h);
    // After a restart, both songs still have their own presets.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 3);
    assert_eq!(h.programs[&dev], 1, "song 1 is where it starts");
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.programs[&dev], 2);
}

/// Seen 2026-12-09: after a restart a song's synth device played slot A:11 (program 0) instead
/// of its saved program 717. The devices start with an empty sound, and the step's sound was sent
/// while their hosts were still loading, so it never arrived and was not sent again.
#[test]
fn a_device_still_loading_at_the_start_gets_its_sound_once_it_is_in() {
    let d = tmp("devicesslow");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    let dev = o.last_current().unwrap().trailing_zeros() as usize;
    b.save_all(&mut h);
    // Power on: the hosts take seconds to load.
    let (mut h, mut o) = (FakeHosts { slow_start: true, ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    // Since 9 Dec a device starts with the sound it plays first (not an empty one that a Stage
    // 4 loaded in full first), so it holds it while loading already.
    assert_eq!(h.programs[&dev], 2, "started with the step's sound");
    b.poll_hosts(&mut h);
    assert_eq!(h.programs[&dev], 2);
    h.loading.clear(); // in
    b.poll_hosts(&mut h);
    assert_eq!(h.programs[&dev], 2, "the step's sound once the host is in");
    let n = h.set_states.len();
    b.poll_hosts(&mut h);
    assert_eq!(h.set_states.len(), n, "sent once");
}

#[test]
fn a_step_can_play_two_pianos_and_the_second_device_stays_for_later_songs() {
    let d = tmp("devicestwo");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    let mask = o.last_current().unwrap();
    assert_eq!(mask.count_ones(), 2, "two pianos, each its own device");
    assert_eq!(h.slots.len(), 4, "a second piano device was started");
    let pianos: Vec<usize> = (0..64).filter(|s| mask & 1 << s != 0).collect();
    assert!(pianos.iter().all(|&s| kind(&h, s) == "piano"));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 2);
    assert_ne!(v.layers[0].name, v.layers[1].name, "named by their device");
    // Song 2 (Gapless off: it shares its neighbours' devices) uses the second piano too, and
    // nothing new is started.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::SongGapless, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "the second piano device is reused");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    let back: Vec<i32> = pianos.iter().map(|s| h.programs[s]).collect();
    assert_eq!(back, [1, 2], "song 1's two presets come back on the two devices");
    b.save_all(&mut h);
    // A fresh start finds song 1 needs two pianos and starts the second device for it.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    assert_eq!(o.last_current().unwrap().count_ones(), 2);
    assert_eq!(h.slots.len(), 4);
}

/// Seen 12 Dec 2026: after a tour of the set the unit ran 16 hosts (a second Piano and Organ
/// device, five sounds' own chains) where it started with 9, and stayed at about 430 MB free
/// on a song of two synth sounds; the next big song had the kernel kill a Piano host. A device
/// started for a song that wanted one more of its kind goes once no song held needs it; the
/// show's own devices stay.
#[test]
fn a_second_piano_device_goes_once_no_held_song_needs_it() {
    let d = tmp("devicesextra");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "a second piano device for song 1");
    let pianos: Vec<usize> = (0..64).filter(|s| o.last_current().unwrap() & 1 << s != 0).collect();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 3, "song 1 is let go, and the piano only it used goes with it");
    let kinds: std::collections::HashSet<String> = h.slots.keys().map(|&s| kind(&h, s)).collect();
    assert_eq!(kinds.len(), 3, "the show's piano, organ and synth stay");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "back: a second piano starts again");
    let now: Vec<usize> = (0..64).filter(|s| o.last_current().unwrap() & 1 << s != 0).collect();
    assert_eq!(now.len(), 2);
    let mut back: Vec<i32> = now.iter().map(|s| h.programs[s]).collect();
    back.sort();
    assert_eq!(back, [1, 2], "with both of song 1's presets");
    let _ = pianos;
}

/// The same day the memory guard let go of the warm songs and still had the kernel kill a Piano
/// host: what those songs' extra devices held was not given back. Now it is.
#[test]
fn low_memory_gives_back_the_device_a_warm_song_started() {
    let d = tmp("devicesextralow");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "song 1 is the song before: warm, with its second piano");
    h.mem = Some(2100); // 100 MB free
    b.tick(&mut h, Instant::now());
    assert_eq!(h.slots.len(), 3, "song 1 goes, and its second piano with it");
}

/// The same tour: a device sound's own chain (an "Own FX" host) stayed after its song was let
/// go, since the device it belongs to is never let go.
#[test]
fn a_device_sounds_own_chain_goes_with_its_song() {
    let d = tmp("devicesinsert");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "three devices and the piano's own chain");
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 3, "the chain goes with song 1; the devices stay");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "and comes back with it");
    assert_eq!(rack_slots(&o).len(), 2, "routed again when it came back");
}

/// The piano devices playing now, lowest slot first.
fn playing(o: &Rec) -> Vec<usize> {
    let m = o.last_current().unwrap();
    (0..64).filter(|s| m & 1 << s != 0).collect()
}

/// Seen 13 Dec 2026 (Maniac to Fix You): the two songs' device sounds played on one device, so
/// the notes held over the song change took Fix You's sound, and its load cut them briefly.
/// Songs side by side now play a device's sound on two instances: the old one keeps the held
/// notes, the new one has its sound already.
#[test]
fn songs_side_by_side_play_their_stage_sound_on_two_devices() {
    let d = tmp("gaplessdevices");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    let first = playing(&o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    let second = playing(&o);
    assert_eq!(second.len(), 1);
    assert_ne!(first, second, "the song next to it plays on another piano");
    assert_eq!(kind(&h, second[0]), "piano");
    assert_eq!(h.slots.len(), 4, "a second piano device");
    assert_eq!(h.programs[&first[0]], 1, "the first piano kept song 1's sound");
    // Back and forth: each song finds its sound in place, nothing is loaded at the change.
    let n = h.set_states.len();
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.set_states.len(), n, "no sound loaded on a song change");
    // Song 3 is not next to song 1: it may take the first piano again.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(playing(&o), first, "song 3 plays on the piano song 2 does not");
    assert_eq!(h.slots.len(), 4);
}

/// The next song's device has its sound before the song change: none loads on it then.
#[test]
fn the_next_songs_device_sound_is_loaded_ahead() {
    let d = tmp("gaplessahead");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.save_all(&mut h);
    // Power on at song 1: song 2 is loaded next, its piano with its sound.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let here = playing(&o);
    assert_eq!(h.programs[&here[0]], 1);
    let ahead: Vec<usize> = h.slots.keys().copied().filter(|&s| kind(&h, s) == "piano" && !here.contains(&s)).collect();
    assert_eq!(ahead.len(), 1, "a second piano for song 2");
    assert_eq!(h.programs[&ahead[0]], 2, "with song 2's sound already");
    let n = h.set_states.len();
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o); // song 2
    assert_eq!(playing(&o), ahead);
    assert_eq!(h.set_states.len(), n, "nothing loaded at the change");
}

/// Seen 14 Dec 2026: a piano device grew from 243 to 533 MB unshared over a tour of the set
/// (its plugin kept something of every sound it had) until the kernel killed it mid-song. A
/// device out of play that has grown well past its start takes its next sound as a fresh host.
#[test]
fn a_device_that_grew_takes_its_next_sound_afresh() {
    for grown in [false, true] {
        let d = tmp(if grown { "swollen" } else { "notswollen" });
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain_with_devices(&d);
        b.start(&mut h, &mut o);
        for song in 0..3 {
            b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
            b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
            b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
            rest(&mut b, &mut h, &mut o);
        }
        b.save_all(&mut h);
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain_with_devices(&d);
        b.start(&mut h, &mut o);
        let first = playing(&o)[0];
        h.anon.insert(first, 250);
        b.tick(&mut h, Instant::now() + std::time::Duration::from_secs(10)); // measured at its start
        if grown {
            h.anon.insert(first, 520);
        }
        let n = h.restarts.len();
        b.command(Cmd::Next, &mut h, &mut o);
        b.command(Cmd::Next, &mut h, &mut o); // song 2: song 3's piano is readied on the first one
        assert_ne!(playing(&o)[0], first);
        assert_eq!(h.programs[&first], 3, "song 3's sound on it, ahead");
        assert_eq!(h.restarts.len() - n, usize::from(grown), "a fresh host only when it grew");
    }
}

/// Seen 14 Dec 2026: every host had the same kill score, so with memory gone the kernel stopped
/// the biggest, the piano being played, three times in one evening. Songs out of play go first,
/// then the next song; the song playing goes last.
#[test]
fn the_kernel_stops_songs_out_of_play_before_the_one_playing() {
    let d = tmp("killorder");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    for song in 0..3 {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
        b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
        rest(&mut b, &mut h, &mut o);
    }
    b.save_all(&mut h);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o); // song 2
    let here = playing(&o)[0];
    assert_eq!(h.scores.get(&here), Some(&300), "the piano playing goes last");
    let ahead = h.slots.keys().copied().find(|&s| kind(&h, s) == "piano" && s != here && h.programs.get(&s) == Some(&3)).expect("song 3's piano, ready");
    assert_eq!(h.scores.get(&ahead), Some(&600), "the next song's before it");
    b.command(Cmd::Next, &mut h, &mut o); // song 3
    assert_eq!(h.scores.get(&ahead), Some(&300), "playing now");
}

/// Seen 23 Dec 2026: a jam's three synths ran on one core. The hosts are told which sounds play
/// together, of the step playing and of the next, so they go on different cores before a note.
#[test]
fn the_hosts_are_told_which_sounds_play_together() {
    let d = tmp("together");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let bits = |v: Vec<usize>| v.into_iter().fold(0u64, |m, s| m | 1 << s);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    let second = bits(playing(&o));
    assert_eq!(second.count_ones(), 2);
    assert_eq!(h.together.0, second, "the step playing");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + std::time::Duration::from_secs(10));
    assert_eq!(h.together.0, bits(playing(&o)), "the step playing now");
    assert_eq!(h.together.1.count_ones(), 2, "and the next song's two sounds");
}

/// A song set to Gapless off shares the device with its neighbours (no second instance), and
/// a change to or from it ends the notes held first: a clean short silence, no sound changing
/// under the fingers.
#[test]
fn gapless_off_shares_the_device_and_ends_held_notes_at_the_change() {
    let d = tmp("gaplessoff");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    let first = playing(&o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::SongGapless, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    assert_eq!(playing(&o), first, "the same piano");
    assert_eq!(h.slots.len(), 3, "no second one");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.song_gapless_off, "the view says it is off");
    assert_eq!(v.not_gapless, vec![1], "and its tile");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let silenced = o.render[at..].iter().position(|c| *c == ToRender::Silence { slot: first[0] as u8 });
    let current = o.render[at..].iter().position(|c| matches!(c, ToRender::Current(_)));
    assert!(silenced.is_some(), "the held notes end: {:?}", &o.render[at..]);
    assert!(silenced < current, "before the new sound plays");
    assert_eq!(h.programs[&first[0]], 2);
    b.save_all(&mut h);
    let ss = rig::sounds::load(&d.join("sounds"), "s2", "Song s2").unwrap();
    assert!(!ss.gapless, "kept with the song");
}

/// Gapless on again for a song that shared: it gets its own device at once.
#[test]
fn gapless_on_again_gives_the_song_its_own_device() {
    let d = tmp("gaplesson");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let first = playing(&o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::SongGapless, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(playing(&o), first);
    b.command(Cmd::SongGapless, &mut h, &mut o);
    assert_ne!(playing(&o), first, "its own piano now");
    assert_eq!(h.slots.len(), 4);
}

/// Without the memory for a second device the next song shares it, as before.
#[test]
fn without_room_for_a_second_device_the_next_song_shares_it() {
    let d = tmp("gaplessmem");
    let (mut h, mut o) = (FakeHosts { mem: Some(1700), ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let first = playing(&o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(playing(&o), first, "shared: 200 MB free is too little for another");
    assert_eq!(h.slots.len(), 3);
}

/// Seen 16 Dec 2026 (owner: "the sound hangs on but changes"): a gapless song that shares its
/// device with the song beside it for want of memory took the notes held over the change into
/// the new song's sound. A held device the new step takes with another sound ends its notes
/// first, as with Gapless off: a short silence, never a sound changing under the fingers.
#[test]
fn a_device_shared_for_want_of_memory_ends_its_held_notes_at_the_change() {
    let d = tmp("gaplesssharedheld");
    let (mut h, mut o) = (FakeHosts { mem: Some(1700), ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    let first = playing(&o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    assert_eq!(playing(&o), first, "shared: too little memory for another");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::Held(1 << first[0]), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let silenced = o.render[at..].iter().position(|c| *c == ToRender::Silence { slot: first[0] as u8 });
    let current = o.render[at..].iter().position(|c| matches!(c, ToRender::Current(_)));
    assert!(silenced.is_some(), "the held notes end: {:?}", &o.render[at..]);
    assert!(silenced < current, "before the new sound plays");
    assert_eq!(h.programs[&first[0]], 2);
}

/// With a device of its own the held notes ring on, untouched.
#[test]
fn a_device_of_its_own_keeps_its_held_notes_over_the_change() {
    let d = tmp("gaplessownheld");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 1 }, &mut h, &mut o);
    let first = playing(&o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::Held(1 << first[0]), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert!(!o.render[at..].iter().any(|c| matches!(c, ToRender::Silence { .. })), "{:?}", &o.render[at..]);
    assert_eq!(h.programs[&first[0]], 1, "the old piano keeps its sound");
}

/// Seen 16 Dec 2026 (owner): the song after next is readied on a device of the song left
/// (`ready_ahead`), which only waited for it to be quiet by its meter. A device whose keys or
/// pedal are still held keeps its sound until they let go, however soft it plays.
#[test]
fn a_device_still_held_is_not_readied_for_the_song_after_next() {
    let d = tmp("gaplessreadyheld");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    for song in 0..3 {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
        b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
        rest(&mut b, &mut h, &mut o);
    }
    b.save_all(&mut h);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let first = playing(&o)[0];
    b.surface(FromRender::Held(1 << first), &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now());
    assert_eq!(h.programs[&first], 1, "held: it keeps song 1's sound");
    b.surface(FromRender::Held(0), &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(1));
    assert_eq!(h.programs[&first], 3, "let go: song 3's sound, ahead");
}

/// Seen 13 Dec on Domino: its second copies started one after another while the first were
/// still loading, each check seeing memory the ones before had not taken yet, and the OOM killer
/// took a piano. A copy still loading counts with what it will take.
#[test]
fn second_devices_still_loading_count_against_the_room_for_another() {
    let d = tmp("gaplesspending");
    let (mut h, mut o) = (FakeHosts { mem: Some(2900), lazy_mem: true, ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let first = playing(&o);
    h.rss.insert(first[0], 450);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    h.slow_start = true; // what starts now is still loading
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "room for one second piano: 1400 MB free");
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "not a third: the second, still loading, will take 450 of the 1400");
    assert!(playing(&o).contains(&first[0]), "the new layer shares the first piano");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.not_gapless, vec![1], "song 2's change is not gapless: the tile says so");
}

/// A second copy shares the first one's code and read-only sample pages: it costs what the
/// first holds unshared (anonymous memory), not its whole RSS. Seen 13 Dec 2026: three second
/// copies took about 500 MB of free memory where their RSS added up to about 935, so gapless
/// copies were refused that fitted.
#[test]
fn a_second_copy_is_priced_by_the_memory_it_does_not_share() {
    let d = tmp("gaplessanon");
    let (mut h, mut o) = (FakeHosts { mem: Some(2900), lazy_mem: true, ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let first = playing(&o);
    h.rss.insert(first[0], 900);
    h.anon.insert(first[0], 300);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "1400 MB free: 300 + the margin fits, 900 + the margin would not");
    assert_ne!(playing(&o), first, "song 2 has its own piano");
}

/// A second copy still loading maps the first one's shared pages at once, so its RSS looks
/// nearly full; what it still has to take is its unshared memory.
#[test]
fn a_loading_copy_counts_with_the_unshared_memory_it_still_has_to_take() {
    let d = tmp("gaplessanonload");
    let (mut h, mut o) = (FakeHosts { mem: Some(2500), lazy_mem: true, ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let first = playing(&o)[0];
    h.rss.insert(first, 900);
    h.anon.insert(first, 300);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    h.slow_start = true;
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "1000 MB free: a second piano");
    let second = *h.loading.iter().next().unwrap();
    h.rss.insert(second, 600); // the first one's samples, mapped
    h.anon.insert(second, 50);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 4, "not a third: the loading one still takes 250 of the 1000");
}

/// Any plugin, not only a device: sounds started together all count on the same free memory
/// until their hosts have loaded. Each one still loading counts with what it will take.
#[test]
fn sounds_still_loading_count_against_free_memory() {
    let d = tmp("loadingplain");
    let mut h = FakeHosts { mem: Some(1800), lazy_mem: true, ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    let first = *h.slots.keys().next().unwrap();
    h.rss.insert(first, 500);
    assert_eq!(h.mem_free_mb(), Some(1300));
    h.slow_start = true;
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 3, "1300 MB free takes two more Synths of 500");
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 3, "not a third: the two loading will take 1000 of the 1300");
}

/// A plugin seen at 700 MB is priced at 700 the next time it starts with none running, not at
/// the 150 MB guessed for a plugin never seen.
#[test]
fn a_plugin_is_priced_by_what_it_held_last_time() {
    let d = tmp("learned");
    let mut h = FakeHosts { mem: Some(1300), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Sampler".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    h.rss.insert(s, 700);
    b.tick(&mut h, Instant::now());
    b.command(Cmd::RemoveLayer, &mut h, &mut o);
    assert!(h.slots.is_empty());
    h.mem = Some(800);
    b.command(Cmd::AddLayer { plugin: "Sampler".into() }, &mut h, &mut o);
    assert!(h.slots.is_empty(), "800 MB free: 700 + the floor does not fit");
    h.mem = Some(900);
    b.command(Cmd::AddLayer { plugin: "Sampler".into() }, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "900 MB free: it fits");
}

/// A slot stopped for crash-looping (the OOM killer, 13 Dec) is started again once there is the
/// memory for it, not left silent until Live OS restarts.
#[test]
fn a_crash_looped_slot_starts_again_once_memory_is_back() {
    let d = tmp("crashback");
    let (mut h, mut o) = (FakeHosts { mem: Some(1700), ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let dev = playing(&o)[0];
    h.rss.insert(dev, 450);
    h.stopped.insert(dev);
    let t0 = Instant::now();
    b.revive(&mut h, t0 + std::time::Duration::from_secs(1));
    assert!(!h.restarts.contains(&dev), "200 MB free: not yet");
    h.mem = Some(3000);
    b.revive(&mut h, t0 + std::time::Duration::from_secs(120));
    assert!(h.restarts.contains(&dev), "restarted once there is room");
}

#[test]
fn a_device_is_never_restarted_or_let_go_with_a_song() {
    let d = tmp("devicesstay");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let dev = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::RemoveLayer, &mut h, &mut o);
    assert!(h.slots.contains_key(&dev), "removing the layer keeps the device");
    let t = Instant::now();
    h.rss.insert(dev, 400);
    b.tick(&mut h, t);
    h.rss.insert(dev, 1000);
    b.tick(&mut h, t + std::time::Duration::from_secs(60));
    assert!(h.restarts.is_empty());
}

#[test]
fn another_plugin_for_a_device_layer_leaves_the_device_running() {
    let d = tmp("devicesplugin");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::Zone { lo: 40, hi: 60 }, &mut h, &mut o);
    b.command(Cmd::SetPlugin { plugin: "Piano".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 1);
    assert_eq!((v.layers[0].plugin.as_str(), v.layers[0].lo, v.layers[0].hi), ("Piano", 40, 60));
    assert_eq!(h.slots.len(), 4, "three devices and the piano");
}

#[test]
fn a_sound_sends_to_the_fx_units_and_the_delay_follows_the_songs_tempo() {
    let d = tmp("fx");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as u8;
    b.command(Cmd::Send { unit: 0, delta: 0.3 }, &mut h, &mut o);
    b.command(Cmd::Send { unit: 1, delta: 2.0 }, &mut h, &mut o);
    assert_eq!(o.render.iter().rev().find_map(|c| match c { ToRender::Sends { slot, sends } if *slot == s => Some(sends[..2].to_vec()), _ => None }), Some(vec![0.3, 1.0]));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].sends, vec![0.3, 1.0, 0.0, 0.0], "with sends 3 and 4, which every player has");
    // Song 1 has no tempo: 120 BPM, a quarter is 500 ms. Dotted eighth: 375 ms.
    b.command(Cmd::Fx { unit: 1, param: "time".into(), delta: 1.0 }, &mut h, &mut o);
    let fx = o.render.iter().rev().find_map(|c| match c { ToRender::Fx { delay_ms, .. } => Some(*delay_ms), _ => None });
    assert_eq!(fx, Some(375.0));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().delay_note, "1/8.");
    b.command(Cmd::Fx { unit: 0, param: "level".into(), delta: -3.0 }, &mut h, &mut o);
    b.save_all(&mut h);
    // Kept: the sends with the song, the units in the global layer.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].sends, vec![0.3, 1.0, 0.0, 0.0], "with sends 3 and 4, which every player has");
    assert_eq!((v.reverb_db, v.delay_note.as_str()), (-9.0, "1/8."));
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Fx { .. })));
}

fn rack_slots(o: &Rec) -> Vec<(u8, u8)> {
    o.render.iter().filter_map(|c| if let ToRender::Input { slot, bus: Some(b) } = c { Some((*slot, *b)) } else { None }).collect()
}

#[test]
fn the_show_starts_two_fx_racks_that_take_their_own_buses() {
    let d = tmp("racks");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    let racks = rack_slots(&o);
    assert_eq!(racks.len(), 2);
    assert_eq!(racks.iter().map(|r| r.1).collect::<Vec<_>>(), vec![2, 3], "after the reverb's and the delay's buses");
    for &(s, _) in &racks {
        assert!(h.slots[&(s as usize)].0.ends_with(WHOLE));
        assert_eq!(h.envs[&(s as usize)], vec![("PLUGIN_DEVICE".to_string(), "fx".to_string())]);
        assert_eq!(h.light.get(&(s as usize)), Some(&true), "a rack is a light host: off the instruments' cores");
    }
    let instruments: Vec<usize> = h.slots.keys().copied().filter(|s| !racks.iter().any(|&(r, _)| r as usize == *s)).collect();
    assert!(!instruments.is_empty());
    for s in instruments {
        assert_eq!(h.light.get(&s), Some(&false), "a device is an instrument: on the big cores");
    }
    // Moving through the set never lets a rack go.
    for _ in 0..4 {
        b.surface(FromRender::Next, &mut h, &mut o);
    }
    for &(s, _) in &racks {
        assert!(h.slots.contains_key(&(s as usize)), "rack on slot {s} still runs");
    }
}

#[test]
fn a_sound_sends_to_a_rack_and_the_view_shows_it() {
    let d = tmp("rack-send");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as u8;
    b.command(Cmd::Send { unit: 3, delta: 0.5 }, &mut h, &mut o);
    let sends = o.render.iter().rev().find_map(|c| match c { ToRender::Sends { slot, sends } if *slot == s => Some(*sends), _ => None }).unwrap();
    assert_eq!(&sends[..4], &[0.0, 0.0, 0.0, 0.5], "the second rack, bus 3");
    b.command(Cmd::Send { unit: 9, delta: 0.5 }, &mut h, &mut o); // no such rack: nothing
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].sends, vec![0.0, 0.0, 0.0, 0.5]);
    assert_eq!(v.racks.len(), 2);
}

#[test]
fn editing_a_rack_turns_its_knobs_and_saves_it_with_the_step() {
    let d = tmp("rack-edit");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    let rack = rack_slots(&o)[0].0 as usize;
    let before = h.params[&piano].clone();
    b.command(Cmd::EditRack { rack: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.editing_rack, Some(0));
    let was = h.params[&rack][0];
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&piano], before, "the sound is untouched");
    assert!(h.params[&rack][0] > was, "the rack's first parameter moved");
    // Written with the song, as this step's FX.
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let st = saved.steps.values().find(|st| !st.layers.is_empty()).unwrap();
    assert!(st.fx.racks[0].params[0].1 > was, "saved: {:?}", st.fx.racks.first());
    // Selecting the sound goes back to it.
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.editing_rack, None);
}

fn last_fx(o: &Rec) -> (f32, f32) {
    o.render.iter().rev().find_map(|c| match c { ToRender::Fx { reverb_gain, delay_gain, .. } => Some((*reverb_gain, *delay_gain)), _ => None }).unwrap()
}

#[test]
fn a_step_starts_with_its_fx_off_and_keeps_its_own() {
    let d = tmp("step-fx");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    assert_eq!(last_fx(&o), (0.0, 0.0), "a clean start: no reverb, no delay");
    let rack = rack_slots(&o)[0].0 as usize;
    assert_eq!(h.params[&rack].len(), 64, "the units, then their Clocks");
    assert!(h.params[&rack][56..].iter().all(|&c| c == 0.0), "no unit follows the tempo");
    assert!(h.params[&rack].iter().step_by(7).all(|&t| t == 0.0), "every rack unit off");

    // The verse: a piano sending to the reverb switches the reverb on, for this step.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Send { unit: 0, delta: 0.3 }, &mut h, &mut o);
    assert!(last_fx(&o).0 > 0.0, "the send turned the step's reverb on");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.reverb_on && !v.delay_on);
    // And a rack unit on it.
    b.command(Cmd::EditRack { rack: 0 }, &mut h, &mut o);
    h.params.get_mut(&rack).unwrap()[0] = 0.5;
    b.command(Cmd::Knob { knob: 1, delta: 1 }, &mut h, &mut o);
    let verse_rack = h.params[&rack].clone();
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);

    // The chorus with sounds of its own starts clean again.
    b.surface(FromRender::Next, &mut h, &mut o);
    b.command(Cmd::OwnSounds, &mut h, &mut o);
    b.command(Cmd::Fx { unit: 0, param: "on".into(), delta: 0.0 }, &mut h, &mut o);
    b.command(Cmd::Fx { unit: 0, param: "on".into(), delta: 0.0 }, &mut h, &mut o);
    // (its own copy of the verse's sounds took the verse's FX: switched on and off again here)
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.reverb_on, true, "a copy of the verse keeps the verse's FX");
    b.command(Cmd::Fx { unit: 0, param: "on".into(), delta: 0.0 }, &mut h, &mut o);
    assert_eq!(last_fx(&o).0, 0.0, "off on the chorus");

    // Back on the verse: its reverb and rack come back.
    b.surface(FromRender::Prev, &mut h, &mut o);
    assert!(last_fx(&o).0 > 0.0);
    assert_eq!(h.params[&rack], verse_rack);

    // Another song starts clean.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(last_fx(&o), (0.0, 0.0));
    assert!(h.params[&rack].iter().step_by(7).all(|&t| t == 0.0));
}

#[test]
fn a_steps_fx_go_to_every_step_of_the_song() {
    let d = tmp("fx-song");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.surface(FromRender::Next, &mut h, &mut o);
    b.command(Cmd::OwnSounds, &mut h, &mut o);
    b.surface(FromRender::Prev, &mut h, &mut o);
    b.command(Cmd::Fx { unit: 1, param: "level".into(), delta: -3.0 }, &mut h, &mut o);
    assert!(last_fx(&o).1 > 0.0, "setting the delay turns it on");
    b.command(Cmd::FxToSong, &mut h, &mut o);
    b.surface(FromRender::Next, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.delay_on);
    assert_eq!(v.delay_db, -9.0);
}

fn last_gain(o: &Rec, s: usize) -> Option<f32> {
    o.render.iter().rev().find_map(|c| match c { ToRender::Gain { slot, gain } if *slot as usize == s => Some(*gain), _ => None })
}

fn last_sends(o: &Rec, s: usize) -> Option<[f32; live::brain::SENDS]> {
    o.render.iter().rev().find_map(|c| match c { ToRender::Sends { slot, sends } if *slot as usize == s => Some(*sends), _ => None })
}

#[test]
fn a_sound_gets_its_own_chain_and_plays_through_it() {
    let d = tmp("insert");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d); // no shared racks: the insert is the only rack
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Level { delta_db: -6.0 }, &mut h, &mut o);
    b.command(Cmd::Send { unit: 0, delta: 0.5 }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    let (rack, bus) = rack_slots(&o)[0];
    let rack = rack as usize;
    assert_eq!(bus, 8, "after the reverb, the delay and the six rack buses");
    assert_eq!(kind(&h, rack), "fx");
    assert_eq!((h.light[&rack], h.light[&piano]), (true, false), "a sound's own chain is light, the sound is not");
    let g = 10f32.powf(-6.0 / 20.0);
    assert_eq!(last_gain(&o, piano), Some(0.0), "the sound itself goes only into its chain");
    assert!((last_sends(&o, piano).unwrap()[8] - g).abs() < 1e-6);
    assert_eq!(last_gain(&o, rack), Some(1.0));
    assert_eq!(last_sends(&o, rack).unwrap()[0], 0.5, "the chain's output has the sound's reverb send");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.editing_insert);
    assert_eq!(v.layers[0].insert.as_deref(), Some(""));
    // Its knobs turn the chain, and the chain's units are the sound's.
    let before = h.params[&piano].clone();
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&piano], before);
    assert!(h.params[&rack][0] > 0.5);
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let ins = saved.steps.values().flat_map(|s| &s.layers).find_map(|l| l.insert.clone()).expect("the chain is saved with the sound");
    assert!(ins.params[0].1 > 0.5);
    // Without it the sound plays straight to the mix again.
    b.command(Cmd::RemoveInsert, &mut h, &mut o);
    assert!((last_gain(&o, piano).unwrap() - g).abs() < 1e-6);
    assert_eq!(last_sends(&o, piano).unwrap()[8], 0.0);
}

#[test]
fn a_device_takes_each_steps_own_chain() {
    let d = tmp("insert-device");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let dev = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Insert, &mut h, &mut o);
    let rack = rack_slots(&o)[0].0 as usize;
    b.command(Cmd::Knob { knob: 1, delta: 20 }, &mut h, &mut o);
    let song1 = h.params[&rack][0];
    // Song 2 (Gapless off, so on the same device) plays it without a chain.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::SongGapless, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    assert_eq!(o.last_current().unwrap().trailing_zeros() as usize, dev);
    assert_eq!(last_gain(&o, dev), Some(1.0), "straight to the mix");
    // Back in song 1 the device plays through its chain with song 1's units.
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, dev), Some(0.0));
    assert_eq!(h.params[&rack][0], song1);
    assert_eq!(rack_slots(&o).len(), 1, "one chain for the device, not one per song");
}

/// The stage plugin build's separate plugins, each in its own folder as the MPC lists them.
fn install_separate(dir: &Path) {
    write_devices(dir);
    for name in ["Stage Piano", "Stage Organ", "Stage Synth", "Stage FX"] {
        let plug = dir.join("plugins").join(format!("Acme - VST - {name}"));
        std::fs::create_dir_all(&plug).unwrap();
        std::fs::write(plug.join("stage.so"), b"").unwrap();
    }
}

#[test]
fn the_separate_piano_organ_synth_and_fx_plugins_are_used_when_installed() {
    let d = tmp("separate");
    install_separate(&d);
    std::fs::create_dir_all(d.join("sounds")).unwrap();
    rig::sounds::Global::default().save(&d.join("sounds")).unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 5, "three devices and two racks");
    let mut folders: Vec<String> = h.slots.values().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    folders.sort();
    assert_eq!(folders, ["Acme - VST - Stage FX", "Acme - VST - Stage FX", "Acme - VST - Stage Organ", "Acme - VST - Stage Piano", "Acme - VST - Stage Synth"]);
    assert!(h.envs.values().all(|e| e.is_empty()), "a separate plugin needs no variable");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let mut offered = v.plugins.clone();
    offered.sort();
    assert_eq!(offered, ["Stage Organ", "Stage Piano", "Stage Synth"], "the device names, not the folders, and no FX rack");
}

#[test]
fn the_live_os_launcher_is_never_offered_as_a_sound_or_an_effect() {
    let d = tmp("launcher");
    for name in ["Live OS - VST - Live OS Launcher", "Acme - VST - Keys"] {
        let plug = d.join(name);
        std::fs::create_dir_all(&plug).unwrap();
        std::fs::write(plug.join("plugin.so"), b"").unwrap();
    }
    assert_eq!(live::brain::list_plugins(&d), ["Acme - VST - Keys"], "the Launcher installs Live OS; it makes no sound");
    assert!(live::brain::list_effects(&d).is_empty());
}

fn last_zone(o: &Rec, s: u8) -> live::zone::Zone {
    o.render.iter().rev().find_map(|c| match c { ToRender::Zone { slot, zone } if *slot == s => Some(*zone), _ => None }).unwrap()
}

fn last_trim(o: &Rec, s: u8) -> Option<f32> {
    o.render.iter().rev().find_map(|c| match c { ToRender::Trim { slot, gain } if *slot == s => Some(*gain), _ => None })
}

#[test]
fn the_expression_pedal_swells_only_the_sounds_that_follow_it() {
    let d = tmp("expression");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as u8;
    b.command(Cmd::AddLayer { plugin: "Pad".into() }, &mut h, &mut o);
    let pad = (o.last_current().unwrap() & !(1 << piano)).trailing_zeros() as u8;
    assert!(pad < 64 && pad != piano);
    b.command(Cmd::Expression, &mut h, &mut o); // the pad (selected) follows, heel -30 dB
    assert_eq!(last_trim(&o, pad), Some(1.0), "at the toe until the pedal moves");
    let now = std::time::Instant::now();
    b.pedal(FromRender::Pedal([0xB0, 11, 0]), &mut h, &mut o, now);
    let heel = last_trim(&o, pad).unwrap();
    assert!((heel - 10f32.powf(-1.5)).abs() < 1e-4, "{heel}");
    assert_ne!(last_trim(&o, piano), Some(heel), "the piano stays");
    b.pedal(FromRender::Pedal([0xB3, 11, 127]), &mut h, &mut o, now);
    assert_eq!(last_trim(&o, pad), Some(1.0), "any channel");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[1].expression, Some(-30.0));
    assert_eq!(v.expression_cc, 11);
    // Learned to another controller, 11 is a plain controller again.
    b.command(Cmd::LearnExpression, &mut h, &mut o);
    b.pedal(FromRender::Pedal([0xB0, 4, 30]), &mut h, &mut o, now);
    b.pedal(FromRender::Pedal([0xB0, 4, 0]), &mut h, &mut o, now);
    assert!(last_trim(&o, pad).unwrap() < 0.1);
    assert_eq!(rig::sounds::Global::load(&d.join("sounds")).expression_cc, 4, "kept");
}

#[test]
fn sustain_split_fade_and_song_key_reach_the_keys() {
    let d = tmp("touch-more");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as u8;
    b.command(Cmd::Sustain, &mut h, &mut o);
    b.command(Cmd::Fade { delta: 3 }, &mut h, &mut o);
    b.command(Cmd::Fade { delta: 30 }, &mut h, &mut o);
    let z = last_zone(&o, s);
    assert!(!z.sustain);
    assert_eq!(z.fade, rig::sounds::MAX_FADE);
    b.command(Cmd::SongTranspose { delta: -2 }, &mut h, &mut o);
    assert_eq!(last_zone(&o, s).transpose, -2);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.song_transpose, -2);
    assert!(!v.layers[0].sustain);
}

#[test]
fn every_sound_gets_the_songs_tempo() {
    let d = tmp("tempo");
    std::fs::create_dir_all(d.join("plugins")).unwrap();
    let mut set = set();
    if let Entry::Song(s) = &mut set.entries[1] {
        s.tempo = Some(92.0);
    }
    let mut b = Brain::new(Paths { sounds: d.join("sounds"), plugins: d.join("plugins"), set: d.join("setlist.json") }, set, Position::start());
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    assert_eq!(h.tempos.last(), Some(&(s, 120.0)), "a song without a tempo plays at 120");
    let told = h.tempos.len();
    b.command(Cmd::Show { name: "perform".into() }, &mut h, &mut o);
    assert_eq!(h.tempos.len(), told, "told once");
    for _ in 0..2 {
        b.command(Cmd::Next, &mut h, &mut o); // to song 2, whose tempo is 92
    }
    assert!(h.tempos.contains(&(s, 92.0)), "{:?}", h.tempos);
}

#[test]
fn a_morph_sweeps_a_perform_q_link_from_its_start_to_its_end_with_the_wheel() {
    let d = tmp("morph");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::PinKnob { knob: 1 }, &mut h, &mut o);
    let before = h.params[&s].clone();
    b.command(Cmd::MorphSource { knob: 1 }, &mut h, &mut o);
    b.command(Cmd::PerformKnob { knob: 1, delta: 40 }, &mut h, &mut o);
    let param = (0..before.len()).find(|&i| h.params[&s][i] != before[i]).expect("the Q-Link moved a parameter");
    let (start, end) = (before[param], h.params[&s][param]);
    assert!(end > start + 0.1, "{start} {end}");
    b.command(Cmd::MorphEnd { knob: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.perform[0].source, "wheel");
    let now = Instant::now();
    for (wheel, want) in [(0u8, start), (127, end), (0, start)] {
        b.surface(FromRender::Control([0xB0, 1, wheel]), &mut h, &mut o);
        b.tick(&mut h, now);
        assert!((h.params[&s][param] - want).abs() < 1e-4, "wheel {wheel}: {} != {want}", h.params[&s][param]);
    }
    b.surface(FromRender::Control([0xD0, 127, 0]), &mut h, &mut o);
    b.tick(&mut h, now);
    assert!((h.params[&s][param] - start).abs() < 1e-4, "aftertouch is another source");
    for _ in 0..3 {
        b.command(Cmd::MorphSource { knob: 1 }, &mut h, &mut o); // aftertouch, pedal, none
    }
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.perform[0].source, "");
}

/// Moves the wheel (CC 1) to `v` and lets the brain apply it.
fn wheel(b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, v: u8) {
    b.surface(FromRender::Control([0xB0, 1, v]), h, o);
    b.tick(h, Instant::now());
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn learned_morphs_sweep_many_parameters_of_a_sound_each_by_its_own_range() {
    let d = tmp("morph-learn");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "wheel".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 40 }, &mut h, &mut o); // 0.5 -> 0.7
    b.surface(FromRender::Knob { knob: 2, delta: -60 }, &mut h, &mut o); // 0.5 -> 0.2
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.morph_learn, "wheel");
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    assert!(near(h.params[&s][0], 0.5) && near(h.params[&s][1], 0.5), "done: back where the wheel is (at rest)");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.morphs.len(), 2, "{:?}", v.morphs);
    assert_eq!(v.morphs[0].source, "wheel");
    assert_eq!(v.morphs[0].name, "P0");
    assert_eq!(v.layers[0].morphs, "wheel");
    wheel(&mut b, &mut h, &mut o, 127);
    assert!(near(h.params[&s][0], 0.7) && near(h.params[&s][1], 0.2), "{:?}", h.params[&s]);
    wheel(&mut b, &mut h, &mut o, 0);
    assert!(near(h.params[&s][0], 0.5) && near(h.params[&s][1], 0.5));
    // Aftertouch is another source: it leaves the wheel's morphs alone.
    b.surface(FromRender::Control([0xD0, 127, 0]), &mut h, &mut o);
    b.tick(&mut h, Instant::now());
    assert!(near(h.params[&s][0], 0.5));
    // A plain edit moves a morphed parameter's start and end together, as a stage piano's knob does.
    b.surface(FromRender::Knob { knob: 1, delta: -20 }, &mut h, &mut o); // 0.5 -> 0.4
    wheel(&mut b, &mut h, &mut o, 127);
    assert!(near(h.params[&s][0], 0.6), "{}", h.params[&s][0]);
    // Taken away, the parameter rests where the wheel at rest put it.
    b.command(Cmd::MorphRemove { index: 0 }, &mut h, &mut o);
    assert!(near(h.params[&s][0], 0.4));
    wheel(&mut b, &mut h, &mut o, 0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.morphs.len(), 1);
    // Kept in the song's file.
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let song = rig::sounds::load(&d.join("sounds"), "s1", "").unwrap();
    let st = song.steps.values().next().unwrap();
    assert_eq!(st.layers[0].morphs.len(), 1);
    assert_eq!(st.layers[0].morphs[0].source, rig::sounds::MorphSource::Wheel);
}

#[test]
fn a_morphs_start_and_end_are_nudged_without_learning_it_again() {
    let d = tmp("morph-nudge");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "wheel".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 40 }, &mut h, &mut o); // 0.5 -> 0.7
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    // The end a little further: heard at once where the wheel is (at full here).
    wheel(&mut b, &mut h, &mut o, 127);
    b.command(Cmd::MorphEdit { index: 0, field: "to".into(), delta: 0.1 }, &mut h, &mut o);
    assert!(near(h.params[&s][0], 0.8), "{}", h.params[&s][0]);
    // The start a little lower: the wheel at rest goes there.
    b.command(Cmd::MorphEdit { index: 0, field: "from".into(), delta: -0.1 }, &mut h, &mut o);
    wheel(&mut b, &mut h, &mut o, 0);
    assert!(near(h.params[&s][0], 0.4), "{}", h.params[&s][0]);
    // Never past the ends of the parameter.
    b.command(Cmd::MorphEdit { index: 0, field: "to".into(), delta: 5.0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(near(v.morphs[0].from, 0.4) && near(v.morphs[0].to, 1.0), "{:?}", v.morphs);
    // Kept in the song's file.
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let song = rig::sounds::load(&d.join("sounds"), "s1", "").unwrap();
    let m = song.steps.values().next().unwrap().layers[0].morphs[0];
    assert!(near(m.from, 0.4) && near(m.to, 1.0), "{m:?}");
}

#[test]
fn a_morph_is_copied_to_another_source_one_or_all_of_its_sources() {
    let d = tmp("morph-copy");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "wheel".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 40 }, &mut h, &mut o); // P0 0.5 -> 0.7
    b.surface(FromRender::Knob { knob: 2, delta: -30 }, &mut h, &mut o); // P1 0.5 -> 0.35
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    // One: the wheel's P0 morph to the pedal, with its own start and end; the wheel keeps its own.
    b.command(Cmd::MorphCopy { index: 0, source: "pedal".into(), all: false }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.morphs.len(), 3, "{:?}", v.morphs);
    let ped = v.morphs.iter().find(|m| m.source == "pedal").unwrap();
    assert!(ped.name == "P0" && near(ped.from, 0.5) && near(ped.to, 0.7), "{ped:?}");
    // Again: the same morph is not there twice.
    b.command(Cmd::MorphCopy { index: 0, source: "pedal".into(), all: false }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().morphs.len(), 3);
    // All the wheel's morphs to aftertouch, as a stage piano copies a source's morphs.
    b.command(Cmd::MorphCopy { index: 1, source: "aftertouch".into(), all: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.morphs.iter().filter(|m| m.source == "aftertouch").count(), 2, "{:?}", v.morphs);
    // Aftertouch now plays them; with the wheel too they add up.
    b.surface(FromRender::Control([0xD0, 127, 0]), &mut h, &mut o);
    b.tick(&mut h, Instant::now());
    assert!(near(h.params[&s][0], 0.7) && near(h.params[&s][1], 0.35), "{:?}", h.params[&s]);
    wheel(&mut b, &mut h, &mut o, 127);
    assert!(near(h.params[&s][0], 0.9), "{}", h.params[&s][0]);
    // Onto itself: nothing.
    b.command(Cmd::MorphCopy { index: 0, source: "wheel".into(), all: false }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().morphs.len(), 5);
}

#[test]
fn a_morph_is_not_copied_to_a_q_link_that_holds_a_parameter() {
    let d = tmp("morph-copy-pinned");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "wheel".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 2, delta: 40 }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    b.command(Cmd::PinKnob { knob: 1 }, &mut h, &mut o);
    b.command(Cmd::MorphCopy { index: 0, source: "q1".into(), all: false }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().morphs.len(), 1);
    b.command(Cmd::MorphCopy { index: 0, source: "q2".into(), all: false }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().morphs.len(), 2);
}

#[test]
fn the_pedal_crossfades_two_sounds_and_a_free_q_link_turns_its_own_morphs() {
    let d = tmp("morph-pedal");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Pad".into() }, &mut h, &mut o);
    let slots: Vec<usize> = (0..32).filter(|i| o.last_current().unwrap() & (1 << i) != 0).collect();
    assert_eq!(slots.len(), 2);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    // The pedal: the piano's P0 down, the pad's P0 up.
    b.command(Cmd::MorphLearn { source: "pedal".into() }, &mut h, &mut o);
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: -100 }, &mut h, &mut o);
    b.command(Cmd::SelectLayer { layer: 1 }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 100 }, &mut h, &mut o);
    // Q3 on Perform: the pad's P1.
    b.command(Cmd::MorphLearn { source: "q3".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 2, delta: 80 }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    let (piano, pad) = (slots[0].min(slots[1]), slots[0].max(slots[1]));
    let now = Instant::now();
    b.pedal(FromRender::Pedal([0xB0, 11, 0]), &mut h, &mut o, now);
    b.tick(&mut h, now);
    assert!(near(h.params[&piano][0], 0.5) && near(h.params[&pad][0], 0.5), "heel: the starts");
    b.pedal(FromRender::Pedal([0xB0, 11, 127]), &mut h, &mut o, now);
    b.tick(&mut h, now);
    assert!(near(h.params[&piano][0], 0.0) && near(h.params[&pad][0], 1.0), "toe: {} {}", h.params[&piano][0], h.params[&pad][0]);
    b.command(Cmd::Screen { name: "perform".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.perform[2].name, "Morph");
    assert!(near(h.params[&pad][1], 0.5));
    b.surface(FromRender::Knob { knob: 3, delta: 50 }, &mut h, &mut o); // halfway
    assert!(near(h.params[&pad][1], 0.7), "{}", h.params[&pad][1]);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(near(v.perform[2].value, 0.5));
}

#[test]
fn a_step_starts_from_where_the_wheel_is_now() {
    let d = tmp("morph-step");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let organ = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "wheel".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 100 }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o); // two songs on, where the organ does not play
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(o.last_current(), Some(0));
    b.surface(FromRender::Control([0xB0, 1, 127]), &mut h, &mut o); // the wheel up, no sound of it here
    b.command(Cmd::Prev, &mut h, &mut o);
    b.command(Cmd::Prev, &mut h, &mut o);
    assert!(near(h.params[&organ][0], 1.0), "the organ comes back with the wheel up: {}", h.params[&organ][0]);
}

#[test]
fn a_usb_midi_controller_becomes_a_morph_source_when_moved_while_learning() {
    let d = tmp("morph-cc");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "midi".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().morph_learn, "midi", "waiting for a controller");
    b.surface(FromRender::PortCc { port: 2, msg: [0xB3, 74, 90] }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().morph_learn, "cc2.74");
    b.surface(FromRender::Knob { knob: 1, delta: 60 }, &mut h, &mut o); // 0.5 -> 0.8
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    let now = Instant::now();
    for (v, want) in [(0u8, 0.5f32), (127, 0.8)] {
        b.surface(FromRender::PortCc { port: 2, msg: [0xB0, 74, v] }, &mut h, &mut o);
        b.tick(&mut h, now);
        assert!(near(h.params[&s][0], want), "cc {v}: {}", h.params[&s][0]);
    }
    b.surface(FromRender::PortCc { port: 3, msg: [0xB0, 74, 0] }, &mut h, &mut o);
    b.tick(&mut h, now);
    assert!(near(h.params[&s][0], 0.8), "another device's CC 74 is another source");
}

#[test]
fn the_wheel_and_the_pedal_on_one_parameter_add_up_and_an_unmoved_pedal_is_at_rest() {
    let d = tmp("morph-sum");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    for src in ["wheel", "pedal"] {
        b.command(Cmd::MorphLearn { source: src.into() }, &mut h, &mut o);
        b.surface(FromRender::Knob { knob: 1, delta: -40 }, &mut h, &mut o); // 0.5 -> 0.3
        b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    }
    assert!(near(h.params[&s][0], 0.5), "nothing moved yet, the pedal included: {}", h.params[&s][0]);
    let now = Instant::now();
    wheel(&mut b, &mut h, &mut o, 127);
    assert!(near(h.params[&s][0], 0.3));
    b.pedal(FromRender::Pedal([0xB0, 11, 127]), &mut h, &mut o, now);
    b.tick(&mut h, now);
    assert!(near(h.params[&s][0], 0.1), "both at full: twice the distance: {}", h.params[&s][0]);
    wheel(&mut b, &mut h, &mut o, 0);
    assert!(near(h.params[&s][0], 0.3), "the pedal's share stays: {}", h.params[&s][0]);
}

#[test]
fn a_q_link_holding_a_parameter_is_not_a_morph_source() {
    let d = tmp("morph-pinned");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::PinKnob { knob: 1 }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "q1".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.morph_learn, "");
}

#[test]
fn the_rotary_pedal_switches_every_organ_device_between_slow_and_fast() {
    let d = tmp("rotary");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let organ = (0..3).find(|&s| kind(&h, s) == "organ").unwrap();
    let mut names: Vec<String> = (0..6).map(|i| format!("P{i}")).collect();
    names[4] = "Rotary Speed".into();
    h.names.insert(organ, names);
    h.params.get_mut(&organ).unwrap()[4] = 0.0;
    b.command(Cmd::Rotary, &mut h, &mut o);
    let v = h.params[&organ][4];
    assert!((0.34..0.67).contains(&v), "fast: {v}");
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().rotary_fast);
    b.command(Cmd::Rotary, &mut h, &mut o);
    assert!(h.params[&organ][4] < 0.34, "slow again");
    assert_eq!(rig::pedals::Action::parse("rotary"), Some(rig::pedals::Action::Rotary));
}

#[test]
fn the_rotary_switches_a_plugin_organs_leslie_and_a_leslie_effect_too() {
    // Ours (2026-12-16): NOTE REPEAT and the rotary pedal also reach plugins: an organ's
    // "Leslie" knob (Stop, Slow, Fast: the setBfree Organ package) and a Leslie effect's
    // "Motor" (setBfree's Whirl: 0 stop, 1 slow, 2 fast, shown as a number). A "Motor" of any
    // other plugin is left alone.
    const LESLIE: &str = "setBfree - VST - setBfree Leslie";
    let d = tmp("rotary-plugins");
    install_plugin(&d, LESLIE, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    let synth = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let organ = (o.last_current().unwrap() & !(1u64 << synth)).trailing_zeros() as usize;
    b.command(Cmd::AddFx { plugin: LESLIE.into() }, &mut h, &mut o);
    let leslie = fx_inputs(&o)[0].0;
    assert!(h.slots[&leslie].0.ends_with(LESLIE));
    let named = |n: &str, at: usize| -> Vec<String> { (0..6).map(|i| if i == at { n.to_string() } else { format!("P{i}") }).collect() };
    h.names.insert(organ, named("Leslie", 3));
    h.names.insert(leslie, named("Motor", 1));
    h.names.insert(synth, named("Motor", 2));
    h.params.get_mut(&organ).unwrap()[3] = 0.5; // Slow
    h.params.get_mut(&leslie).unwrap()[1] = 0.5;
    h.params.get_mut(&synth).unwrap()[2] = 0.3;

    b.command(Cmd::Rotary, &mut h, &mut o);
    assert!(h.params[&organ][3] >= 0.67, "organ fast: {}", h.params[&organ][3]);
    assert_eq!(h.params[&leslie][1], 1.0, "Leslie motor fast");
    assert_eq!(h.params[&synth][2], 0.3, "another plugin's Motor is no rotary");

    b.command(Cmd::Rotary, &mut h, &mut o);
    assert!((0.34..0.67).contains(&h.params[&organ][3]), "organ slow: {}", h.params[&organ][3]);
    assert_eq!(h.params[&leslie][1], 0.5, "Leslie motor slow");
    assert_eq!(h.params[&synth][2], 0.3);
}

#[test]
fn a_plugin_still_loading_gets_the_rotary_once_it_is_up() {
    let d = tmp("rotary-loading");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let organ = o.last_current().unwrap().trailing_zeros() as usize;
    h.names.insert(organ, (0..6).map(|i| if i == 3 { "Leslie".to_string() } else { format!("P{i}") }).collect());
    h.params.get_mut(&organ).unwrap()[3] = 0.5; // Slow
    h.loading.insert(organ);
    b.command(Cmd::Rotary, &mut h, &mut o); // fast, but the organ can't be asked yet
    h.loading.remove(&organ);
    b.command(Cmd::Rotary, &mut h, &mut o); // slow
    assert!((0.34..0.67).contains(&h.params[&organ][3]), "slow: {}", h.params[&organ][3]);
    b.command(Cmd::Rotary, &mut h, &mut o);
    assert!(h.params[&organ][3] >= 0.67, "asked again once up: {}", h.params[&organ][3]);
}

#[test]
fn note_repeat_is_always_the_rotary_button_and_lights_while_fast() {
    // Ours (2026-12-08): one hardware button always for rotary fast/slow, on any page.
    use engine::controls::Button;
    let d = tmp("rotary-latch");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let organ = (0..3).find(|&s| kind(&h, s) == "organ").unwrap();
    let mut names: Vec<String> = (0..6).map(|i| format!("P{i}")).collect();
    names[4] = "Rotary Speed".into();
    h.names.insert(organ, names);
    h.params.get_mut(&organ).unwrap()[4] = 0.0;
    let lit = |o: &Rec| o.leds.iter().rev().find_map(|l| if let Led::Button { button, value } = l { (*button == Button::NoteRepeat).then_some(*value) } else { None });
    for page in ["perform", "sound"] {
        b.command(Cmd::Screen { name: page.into() }, &mut h, &mut o);
        b.surface(FromRender::Button { button: Button::NoteRepeat, down: true }, &mut h, &mut o);
        b.surface(FromRender::Button { button: Button::NoteRepeat, down: false }, &mut h, &mut o);
        assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().rotary_fast, "fast on {page}");
        assert_eq!(lit(&o), Some(3), "bright while fast");
        b.surface(FromRender::Button { button: Button::NoteRepeat, down: true }, &mut h, &mut o);
        assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().rotary_fast);
        assert_eq!(lit(&o), Some(1), "dim while slow");
    }
}

#[test]
fn a_sound_opens_on_its_quick_page_of_four_chosen_qlinks() {
    let d = tmp("quick");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    // P2 on quick Q3 from page 1, P5 on quick Q2 from page 2.
    b.command(Cmd::QuickKnob { knob: 3 }, &mut h, &mut o);
    b.command(Cmd::Page { delta: 1 }, &mut h, &mut o);
    b.command(Cmd::QuickKnob { knob: 2 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.quick, [false, true, false, false], "this page's Q2 is on the quick page");
    assert_ne!(v.sections[v.section], "Quick", "setting one leaves the page where it was");
    // Picking the sound again opens its quick page.
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.sections[0].as_str(), v.section), ("Quick", 0));
    let names: Vec<&str> = v.knobs.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["", "P5", "P2", ""]);
    assert_eq!(v.quick, [false, true, true, false]);
    // Its Q-Links turn those, and they can be pinned on stage from here.
    let before = h.params[&s][5];
    b.command(Cmd::Knob { knob: 2, delta: 10 }, &mut h, &mut o);
    assert!(h.params[&s][5] > before);
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o); // an empty one does nothing
    b.command(Cmd::PinKnob { knob: 3 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.pinned, [false, false, true, false]);
    assert_eq!(v.perform[2].name, "P2");
    // Saved with the sound.
    b.save_all(&mut h);
    let file = std::fs::read_to_string(std::fs::read_dir(d.join("sounds")).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert!(file.contains("\"quick\""), "{file}");
    // Taking both off leaves no quick page.
    b.command(Cmd::QuickKnob { knob: 2 }, &mut h, &mut o);
    b.command(Cmd::QuickKnob { knob: 3 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.sections.iter().all(|s| s != "Quick"), "{:?}", v.sections);
    assert_eq!(v.section, 0);
}

#[test]
fn the_buttons_do_what_their_labels_say() {
    use engine::controls::Button as B;
    let d = tmp("labels");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let press = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, button: B| {
        b.surface(FromRender::Button { button, down: true }, h, o);
        b.surface(FromRender::Button { button, down: false }, h, o);
    };
    let at = |b: &mut Brain, h: &FakeHosts| {
        let v = b.take_view(h, &[], 0.0, 0.0, true).unwrap();
        (v.song, v.step)
    };
    // + and - step through the song, SHIFT moves songs, PLAY START goes to the song's start.
    press(&mut b, &mut h, &mut o, B::Plus);
    assert_eq!(at(&mut b, &h), (0, 1));
    b.surface(FromRender::Button { button: B::Shift, down: true }, &mut h, &mut o);
    press(&mut b, &mut h, &mut o, B::Plus);
    b.surface(FromRender::Button { button: B::Shift, down: false }, &mut h, &mut o);
    assert_eq!(at(&mut b, &h), (1, 0));
    b.surface(FromRender::Button { button: B::Shift, down: true }, &mut h, &mut o);
    press(&mut b, &mut h, &mut o, B::Minus);
    b.surface(FromRender::Button { button: B::Shift, down: false }, &mut h, &mut o);
    assert_eq!(at(&mut b, &h), (0, 0));
    press(&mut b, &mut h, &mut o, B::Plus);
    press(&mut b, &mut h, &mut o, B::Minus);
    assert_eq!(at(&mut b, &h), (0, 0));
    press(&mut b, &mut h, &mut o, B::Plus);
    press(&mut b, &mut h, &mut o, B::PlayStart);
    assert_eq!(at(&mut b, &h), (0, 0));
    // STOP is the panic.
    press(&mut b, &mut h, &mut o, B::Stop);
    assert!(matches!(o.render.last(), Some(ToRender::Panic)));
    // MIXER brings up the Mixer page, MENU Global, TRACK EDIT the sound's Touch sheet.
    press(&mut b, &mut h, &mut o, B::Mixer);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().screen, "mixer");
    press(&mut b, &mut h, &mut o, B::Menu);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().screen, "global");
    press(&mut b, &mut h, &mut o, B::TrackEdit);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().screen, "touch");
    // FULL LEVEL steps the curve. ERASE is Panic and never removes a sound, however often it is
    // pressed; the engine ran its Panic before it sent the button on, so none goes back to it.
    // Its light stays bright.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    press(&mut b, &mut h, &mut o, B::FullLevel);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].curve, "hard");
    let n = o.render.len();
    press(&mut b, &mut h, &mut o, B::Erase);
    press(&mut b, &mut h, &mut o, B::Erase);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 1, "ERASE never removes a sound");
    assert!(!v.message.contains("ERASE"), "and never asks: {}", v.message);
    assert!(!o.render[n..].contains(&ToRender::Panic), "the engine already ran its Panic");
    let erase_light = o.leds.iter().rev().find_map(|l| if let Led::Button { button, value } = l { (*button == B::Erase).then_some(*value) } else { None });
    assert_eq!(erase_light, Some(3), "ERASE stays lit");
    b.command(Cmd::RemoveLayer, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers.len(), 0);
    // TAP TEMPO: the plugins get the tapped tempo.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    let t0 = Instant::now();
    for i in 0..4u64 {
        b.tap_tempo(t0 + Duration::from_millis(500 * i));
    }
    b.tick(&mut h, t0 + Duration::from_secs(3));
    assert_eq!(h.tempos.last(), Some(&(s, 120.0)));
    for i in 0..4u64 {
        b.tap_tempo(t0 + Duration::from_secs(10) + Duration::from_millis(600 * i));
    }
    b.tick(&mut h, t0 + Duration::from_secs(14));
    assert_eq!(h.tempos.last(), Some(&(s, 100.0)));
    // Every button that does something is lit.
    let lit = |o: &Rec, n: B| o.leds.iter().rev().find_map(|l| if let Led::Button { button, value } = l { (*button == n).then_some(*value) } else { None });
    for button in [B::Plus, B::Minus, B::PlayStart, B::Stop, B::Mixer, B::TrackEdit, B::TapTempo, B::QLink] {
        assert!(lit(&o, button).unwrap_or(0) > 0, "{button:?}");
    }
}

/// A plugin folder with a two-page MPC skin: page 1 a knob on P2 and a slider on P4, page 2 a knob
/// on P5; its Q-Links put P2 and P4 on page 1's first bank, P5 on page 2's.
fn install_skin(plugins: &Path, name: &str) {
    let skins = plugins.join(name).join("Plugin Skins");
    std::fs::create_dir_all(&skins).unwrap();
    let ent = |kind: &str, data: serde_json::Value, bounds: &str, p: i32| serde_json::json!({
        "version": 2, "componentData": {"version": 1, "name": "", "type": kind, "data": data},
        "handle remapping": {"version": 1, "map": [{"key": "Data", "value": format!("Parameter {p}")}]},
        "bounds": {"version": 2, "showWhenDataModelInvalid": "Hide", "whenVisible": "Always", "boundsType": "Absolute", "bounds": bounds}
    });
    let knob = |p| ent("Knob", serde_json::json!({"knobType": "GenericLegacy", "handleName": "Data"}), "100 100 80 80", p);
    let tab = |name: &str, fnkey: u32, items: Vec<serde_json::Value>| serde_json::json!({"version": 1, "tabName": name, "fnKeyIndex": fnkey, "fnKeySubIndex": 0, "componentDefinition": {"version": 2, "componentsData": items}});
    let tui = serde_json::json!({"pageData": {"version": 1, "componentDefinitions": {"localComponentDefinitions": []}, "tabs": [
        tab("ONE", 0, vec![knob(2), ent("Slider", serde_json::json!({"sliderType": "ColourBar", "handleName": "Data"}), "300 100 40 200", 4)]),
        tab("TWO", 1, vec![knob(5)]),
    ]}});
    let ql = |tab: u32, q13: i32, q9: i32| {
        let mut m = serde_json::Map::new();
        for n in 1..=16 {
            m.insert(format!("Q-Link {n}"), serde_json::json!(match n { 13 => q13, 9 => q9, _ => -1 }));
        }
        serde_json::json!({"Tab": tab, "SubTab": 1, "Bank Direction": "Column", "Q-Links": m})
    };
    let qlinks = serde_json::json!({"version": 4, "Screen Mode Q-Links": {"version": 4, "map": [ql(1, 2, 4), ql(2, 5, -1)]}});
    std::fs::write(skins.join("TUI.json"), tui.to_string()).unwrap();
    std::fs::write(skins.join("Q-Links.json"), qlinks.to_string()).unwrap();
}

#[test]
fn touching_a_panel_control_brings_its_bank_to_the_qlinks() {
    // A page with more controls than four Q-Links: P2 in the first bank, P4 in the second.
    let d = tmp("panel-focus");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    install_skin(&d.join("plugins"), "Piano");
    let mut m = serde_json::Map::new();
    for n in 1..=16 {
        m.insert(format!("Q-Link {n}"), serde_json::json!(match n { 13 => 2, 14 => 4, _ => -1 }));
    }
    let ql = serde_json::json!({"version": 4, "Screen Mode Q-Links": {"version": 4, "map": [{"Tab": 1, "SubTab": 1, "Bank Direction": "Column", "Q-Links": m}]}});
    std::fs::write(d.join("plugins/Piano/Plugin Skins/Q-Links.json"), ql.to_string()).unwrap();
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let names = |b: &mut Brain, h: &FakeHosts| b.take_view(h, &[], 0.0, 0.0, true).unwrap().knobs.iter().map(|k| k.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&mut b, &h)[0], "P2");
    b.command(serde_json::from_str(r#"{"cmd":"panel_focus","param":4}"#).unwrap(), &mut h, &mut o);
    assert_eq!(names(&mut b, &h)[0], "P4", "a touch, no change: the Q-Links take its bank");
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().panel.unwrap().bank, 1);
    b.command(Cmd::PanelFocus { param: 2 }, &mut h, &mut o);
    assert_eq!(names(&mut b, &h)[0], "P2");
    b.command(Cmd::PanelFocus { param: 99 }, &mut h, &mut o);
    assert_eq!(names(&mut b, &h)[0], "P2", "a control on no Q-Link leaves them");
}

#[test]
fn a_sound_with_an_mpc_skin_shows_its_own_panel_and_the_qlinks_follow_it() {
    let d = tmp("panel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    install_skin(&d.join("plugins"), "Piano");
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::SelectLayer { layer: 1 }, &mut h, &mut o);
    let s = h.slots.iter().find(|(_, (p, _))| p.ends_with("Piano")).map(|(&s, _)| s).unwrap();
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.iter().map(|l| l.panel).collect::<Vec<_>>(), [false, true], "only the plugin with a skin has a panel");
    assert!(v.panel.is_none());
    assert!(v.plugins_dir.ends_with("plugins"));

    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let p = v.panel.clone().unwrap();
    assert!(p.folder.ends_with("Piano"), "{}", p.folder);
    assert_eq!(p.tab, 0);
    assert_eq!(p.params.iter().map(|p| p.index).collect::<Vec<_>>(), [2, 4], "the values the page shows");
    assert_eq!(v.knobs.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["P2", "P4", "", ""], "the Q-Links turn the page's bank");

    let before = h.params[&s][2];
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert!(h.params[&s][2] > before);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.panel.unwrap().params[0].value, h.params[&s][2], "the panel shows the knob's new value");

    b.command(Cmd::PanelSet { param: 4, value: 0.9 }, &mut h, &mut o);
    assert_eq!(h.params[&s][4], 0.9);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.panel.unwrap().params[1].display, "90 %");

    b.command(Cmd::Panel { tab: Some(1) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.knobs[0].name, "P5");
    assert_eq!(v.panel.unwrap().tab, 1);

    // Picking the sound without a skin closes the panel; its Q-Links are its sections again.
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.panel.is_none());
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().panel.is_none());

    b.command(Cmd::SelectLayer { layer: 1 }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: None }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.panel.is_none());
    assert_eq!(v.knobs[0].name, "P0");
}

#[test]
fn a_device_opens_its_own_panel_with_pianos_by_category() {
    let d = tmp("s4panel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.panel.is_none(), "not the generic skin");
    let p = v.s4.clone().expect("the native panel");
    assert_eq!((p.kind.as_str(), p.layer.as_str()), ("piano", "A"));
    assert_eq!(p.cats.first().map(|c| c.name.as_str()), Some("Grand Piano"));
    assert_eq!(p.cat, 0, "the current piano's category");
    assert!(p.items.iter().any(|i| i.current && i.name == "White Grand"));
    assert_eq!(p.playing, "White Grand · XL 6.3");
    assert!(p.params.iter().any(|q| q.field == "Timbre" && q.index == 53));
    assert_eq!(v.knobs.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["Volume", "Timbre", "KB Touch", "Dyn Comp"]);

    // Another category, then a pick there.
    b.command(Cmd::S4Cat { index: 4 }, &mut h, &mut o);
    let p = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.unwrap();
    assert_eq!((p.cat, p.items[0].name.as_str()), (4, "Clavinet D6"));
    b.command(Cmd::S4Pick { id: p.items[0].id.clone() }, &mut h, &mut o);
    let p = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.unwrap();
    assert_eq!(p.playing, "Clavinet D6 · 6.0");
    assert!(p.items[0].current);

    // A tap on Timbre sets the plugin's parameter.
    let timbre = p.params.iter().find(|q| q.field == "Timbre").unwrap().clone();
    b.command(Cmd::PanelSet { param: timbre.index, value: timbre.value_for(3.0) }, &mut h, &mut o);
    let p = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.unwrap();
    assert_eq!(p.params.iter().find(|q| q.field == "Timbre").unwrap().display, "Bright");

    b.command(Cmd::Panel { tab: None }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.is_none());
}

/// A plugin that is no device but ships `liveos-panel.json` in its folder (Live Piano) gets its
/// own panel too, in the look its file asks for.
#[test]
fn a_plugin_with_a_panel_file_in_its_folder_opens_its_own_panel() {
    let d = tmp("ownpanel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    let plug = d.join("plugins").join("Open Piano");
    std::fs::create_dir_all(&plug).unwrap();
    std::fs::write(plug.join("open.so"), b"").unwrap();
    let mut panel = rig::s4demo::panel("piano");
    panel.look = "os".into();
    std::fs::write(plug.join(rig::panel::PANEL_FILE), serde_json::to_string(&panel).unwrap()).unwrap();
    b.command(Cmd::Rescan, &mut h, &mut o);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Open Piano".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers.iter().any(|l| l.plugin == "Open Piano" && l.panel), "the Sound page offers PANEL");
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let p = v.s4.expect("its own panel");
    assert_eq!(p.panel.look, "os");
    assert!(p.items.iter().any(|i| i.current), "its list, from its answers");
}

/// A plain plugin that answers no panel questions (the setBfree organ: an LV2 in lv2vst) still
/// opens the panel its file draws: Live OS reads its parameters by the names the file gives,
/// the drawbars move in their nine steps, and what it plays is its program.
#[test]
fn a_plain_plugin_opens_its_panel_from_the_panel_file_alone() {
    let d = tmp("plainpanel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    let plug = d.join("plugins").join("setBfree Organ");
    std::fs::create_dir_all(&plug).unwrap();
    std::fs::write(plug.join("lv2vst.so"), b"").unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/lv2/setbfree-organ.liveos-panel.json");
    std::fs::copy(&file, plug.join(rig::panel::PANEL_FILE)).unwrap();
    b.command(Cmd::Rescan, &mut h, &mut o);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "setBfree Organ".into() }, &mut h, &mut o);
    let s = o.last_current().unwrap().trailing_zeros() as usize;
    // Its knobs as the organ package names them (.ccparams): 16' at 8, 8' at 4 of 8, Leslie slow.
    let names = ["Drawbar 16'", "Drawbar 8'", "Leslie", "Percussion", "Volume", "Unnamed"];
    h.names.insert(s, names.iter().map(|n| n.to_string()).collect());
    *h.params.get_mut(&s).unwrap() = vec![1.0, 0.5, 0.5, 0.0, 0.75, 0.3];
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers.iter().any(|l| l.plugin == "setBfree Organ" && l.panel), "the Sound page offers PANEL");
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let p = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.expect("its own panel, with no answers from the plugin");
    assert_eq!((p.kind.as_str(), p.panel.look.as_str()), ("setBfree Organ", "os"));
    assert_eq!(p.playing, "Preset 0", "what it plays: its program");
    let find = |f: &str| p.params.iter().find(|q| q.field == f).cloned();
    let bar = find("Drawbar 8'").expect("a drawbar by its name");
    assert_eq!((bar.kind.as_str(), bar.plain, bar.steps()), ("int", 4.0, Some(8)));
    assert_eq!(find("Leslie").unwrap().plain, 1.0, "Slow, the middle of Stop, Slow, Fast");
    assert!(find("Unnamed").is_none(), "what the file does not describe stays off the panel");
    // The first Q-Link on the drawbars is 16': four ticks of a turn pull it in one step.
    b.command(Cmd::Knob { knob: 1, delta: -4 }, &mut h, &mut o);
    assert_eq!(h.params[&s][0], 7.0 / 8.0, "16' down a step");
}

#[test]
fn a_device_without_a_panel_file_has_no_own_panel_and_a_broken_one_says_so() {
    let d = tmp("s4nopanel");
    let mut b = brain_with_devices(&d);
    let mut t: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join(rig::devices::DEVICES_FILE)).unwrap()).unwrap();
    t["devices"][0].as_object_mut().unwrap().remove("panel");
    t["devices"][1]["panel"] = "panels/missing.json".into();
    std::fs::write(d.join(rig::devices::DEVICES_FILE), t.to_string()).unwrap();
    drop(b);
    let mut b = brain(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.is_none(), "no panel file: no own panel");
    b.command(Cmd::Panel { tab: None }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Stage Organ".into() }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.s4.is_none());
    assert!(v.message.contains("missing.json"), "{}", v.message);
}

#[test]
fn a_synth_devices_panel_lists_only_its_categorys_waves() {
    let d = tmp("s4synth");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Stage Synth".into() }, &mut h, &mut o);
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let p = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.unwrap();
    assert_eq!(p.kind, "synth");
    assert_eq!(p.osc_cats[1].name, "Sub Osc");
    assert_eq!(p.waves, ["Square Saw", "Pulse Saw", "Sine Saw"], "category 1 of Analog");
    assert!(p.cats.is_empty(), "no sample list unless the oscillator plays samples");
    let ty = p.params.iter().find(|q| q.field == "Osc Type").unwrap().clone();
    b.command(Cmd::PanelSet { param: ty.index, value: ty.value_for(4.0) }, &mut h, &mut o);
    let p = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().s4.unwrap();
    assert_eq!(p.cats.first().map(|c| c.name.as_str()), Some("Strings Ensemble"), "samples by the plugin's categories");
}

#[test]
fn an_installed_plugin_shows_up_after_a_rescan() {
    let d = tmp("rescan");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let before = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().plugins;
    let folder = d.join("plugins").join("Maker - VST - New");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("new.so"), b"").unwrap();
    b.command(Cmd::Rescan, &mut h, &mut o);
    let after = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().plugins;
    assert_eq!(after.len(), before.len() + 1);
    assert!(after.iter().any(|p| p == "Maker - VST - New"));
}

#[test]
fn the_mixer_sets_any_sounds_level_and_mute_without_selecting_it() {
    let d = tmp("mixer");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    b.command(Cmd::SelectLayer { layer: 1 }, &mut h, &mut o);
    b.command(Cmd::LayerLevel { layer: 0, delta_db: -4.5 }, &mut h, &mut o);
    b.command(Cmd::LayerMute { layer: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.selected, 1, "the selection stays where it was");
    assert_eq!((v.layers[0].level_db, v.layers[0].mute), (-4.5, true));
    assert_eq!((v.layers[1].level_db, v.layers[1].mute), (0.0, false));
    // Past the last sound nothing happens.
    b.command(Cmd::LayerLevel { layer: 7, delta_db: 3.0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[1].level_db, 0.0);
}

#[test]
fn the_view_carries_the_mixers_meters() {
    let d = tmp("meters");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_meters(live::brain::MixMeters { mix_peak: 1.2, fx_peaks: [0.25, 0.5], spectrum: vec![-30.0; 32] });
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.mix_peak, 1.2);
    assert_eq!(v.fx_peaks, vec![0.25, 0.5]);
    assert_eq!(v.spectrum.len(), 32);
}

#[test]
fn the_text_size_is_a_global_setting_that_survives_a_restart() {
    let d = tmp("text-size");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().text_size, 0, "as designed by default");
    b.command(Cmd::TextSize { size: 2 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().text_size, 2);
    b.command(Cmd::TextSize { size: 9 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().text_size, 2, "no size past the largest");
    b.command(Cmd::TextSize { size: 1 }, &mut h, &mut o);
    let mut again = brain(&d);
    again.start(&mut h, &mut o);
    assert_eq!(again.take_view(&h, &[], 0.0, 0.0, true).unwrap().text_size, 1, "kept with the global settings");
}

#[test]
fn the_light_screen_is_a_global_setting_that_survives_a_restart() {
    let d = tmp("light");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().light, "dark by default");
    b.command(Cmd::Look { light: true }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().light);
    let mut again = brain(&d);
    again.start(&mut h, &mut o);
    assert!(again.take_view(&h, &[], 0.0, 0.0, true).unwrap().light, "kept with the global settings");
}

#[test]
fn a_tapped_value_follows_the_big_wheel_on_any_page() {
    // Ours (2026-12-08): tap a value on the screen, then turn the big knob as well as the Q-Links.
    let d = tmp("wheel-focus");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "perform".into() }, &mut h, &mut o);
    b.command(Cmd::Wheel { run: r#"{"cmd":"layer_level","layer":0,"delta_db":%D}"#.into(), step: 0.5 }, &mut h, &mut o);
    b.surface(FromRender::Wheel(3), &mut h, &mut o);
    b.surface(FromRender::Wheel(-1), &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].level_db, 1.0);
    // Integer commands get whole numbers.
    b.command(Cmd::Wheel { run: r#"{"cmd":"song_transpose","delta":%D}"#.into(), step: 1.0 }, &mut h, &mut o);
    b.surface(FromRender::Wheel(2), &mut h, &mut o);
    // Another page lets go of it: the wheel does what it did before.
    b.command(Cmd::Screen { name: "setlist".into() }, &mut h, &mut o);
    b.surface(FromRender::Wheel(4), &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].level_db, 1.0);
    assert_eq!(v.song_transpose, 2);
}

#[test]
fn the_wheel_scrolls_a_list_on_the_screen_and_leaves_the_page_alone() {
    // Ours (2026-12-13): a sheet with a long list (the plugin pickers) takes the big wheel; each
    // turn comes back as a "scroll:<detents>" screen ask, and the page under it stays the same.
    let d = tmp("wheel-scroll");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "perform".into() }, &mut h, &mut o);
    b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    b.command(Cmd::Wheel { run: r#"{"cmd":"show","name":"scroll:%D"}"#.into(), step: 1.0 }, &mut h, &mut o);
    b.surface(FromRender::Wheel(2), &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.screen, "scroll:2");
    b.surface(FromRender::Wheel(-1), &mut h, &mut o);
    let v2 = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v2.screen, "scroll:-1");
    assert_ne!(v.screen_seq, v2.screen_seq, "each turn is a new ask");
    // Still on Perform: the wheel there does nothing to the sound.
    b.command(Cmd::Wheel { run: String::new(), step: 0.0 }, &mut h, &mut o);
    let before = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].clone();
    b.surface(FromRender::Wheel(3), &mut h, &mut o);
    let after = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].clone();
    assert_eq!(format!("{before:?}"), format!("{after:?}"));
}

#[test]
fn scene_ii_flips_which_sounds_play_and_every_step_starts_on_scene_i() {
    let d = tmp("scene");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::Scenes { on: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.scene, 0, "no scene II yet");
    let slots: Vec<usize> = (0..64).filter(|s| o.last_current().unwrap() & (1 << s) != 0).collect();
    assert_eq!(slots.len(), 2);

    // To scene II (a copy of I), mute the organ there, back to I: the organ plays again.
    b.command(Cmd::Scene, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().scene, 2);
    b.command(Cmd::LayerMute { layer: 1 }, &mut h, &mut o);
    let organ = slots[1];
    assert_eq!(last_gain(&o, organ), Some(0.0));
    // Seen 2026-12-15: a muted sound still got every note and cost a full plugin's CPU into a
    // gain of 0. Muted, it gets no notes; it stays loaded for the scene back.
    assert_eq!(o.last_current().unwrap() & (1 << organ), 0, "a muted sound gets no notes");
    assert_ne!(o.last_current().unwrap() & (1 << slots[0]), 0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[1].mute && !v.layers[0].mute);
    b.surface(FromRender::Button { button: engine::controls::Button::TcOnOff, down: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.scene, 1);
    assert!(!v.layers[1].mute, "scene I keeps its own mutes");
    assert_eq!(last_gain(&o, organ), Some(1.0));
    assert_ne!(o.last_current().unwrap() & (1 << organ), 0, "back on scene I, it plays again");

    // A step change starts on scene I; coming back too.
    b.command(Cmd::Scene, &mut h, &mut o);
    assert_eq!(last_gain(&o, organ), Some(0.0));
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Prev, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().scene, 1);
    assert_eq!(last_gain(&o, organ), Some(1.0));

    // Saved with the song; ForgetScene takes it away.
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let file = std::fs::read_dir(d.join("sounds")).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(&file).unwrap().contains("mute_ii"));
    b.command(Cmd::ForgetScene, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().scene, 0);
}

#[test]
fn tap_tempo_shows_on_screen_and_times_the_delay() {
    // Ours (2026-12-08): tap tempo didn't change the tempo: the plugins got it, the screen and
    // the delay did not.
    use engine::controls::Button;
    let d = tmp("tap-screen");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().tempo_tapped, None);
    let t0 = Instant::now();
    for i in 0..4u64 {
        b.tap_tempo(t0 + Duration::from_millis(600 * i));
    }
    b.surface(FromRender::Button { button: Button::Shift, down: false }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().tempo_tapped, Some(100.0));
    // A quarter at 100 BPM is 600 ms.
    let fx = o.render.iter().rev().find_map(|c| match c { ToRender::Fx { delay_ms, .. } => Some(*delay_ms), _ => None });
    assert_eq!(fx, Some(600.0));
    // The next song has its own tempo again.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().tempo_tapped, None);
}

#[test]
fn scenes_are_a_setting_and_each_sound_joins_scene_ii_from_the_mixer() {
    // Ours (2026-12-08): toggle a sound for scene II only from the mixer, one button per
    // plugin strip; and scenes only when switched on in Settings.
    use engine::controls::Button;
    let d = tmp("scene-mixer");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let organ = (0..64).filter(|s| o.last_current().unwrap() & (1 << s) != 0).nth(1).unwrap();
    // Off (the default): nothing happens, not even from TC ON/OFF.
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.scenes);
    b.command(Cmd::SceneLayer { layer: 1 }, &mut h, &mut o);
    b.surface(FromRender::Button { button: Button::TcOnOff, down: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.scene, 0);
    assert!(v.layers.iter().all(|l| l.in_ii), "no scene II: every sound counts as in it");
    // On: the organ's button goes from I+II to I only; the step has a scene II now, and still
    // plays scene I. Ours (2026-12-08): three ways, I, II or I+II.
    b.command(Cmd::Scenes { on: true }, &mut h, &mut o);
    b.command(Cmd::SceneLayer { layer: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.scenes);
    assert_eq!(v.scene, 1);
    assert!(v.layers[0].in_ii && !v.layers[1].in_ii && v.layers[1].in_i);
    assert!(!v.layers[1].mute, "scene I still plays the organ");
    b.surface(FromRender::Button { button: Button::TcOnOff, down: true }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().scene, 2);
    assert_eq!(last_gain(&o, organ), Some(0.0));
    // Next: II only. It plays here on scene II, and not on scene I.
    b.command(Cmd::SceneLayer { layer: 1 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, organ), Some(1.0));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[1].in_ii && !v.layers[1].in_i);
    b.surface(FromRender::Button { button: Button::TcOnOff, down: true }, &mut h, &mut o);
    assert_eq!(last_gain(&o, organ), Some(0.0), "not on scene I");
    // Next: I+II again.
    b.command(Cmd::SceneLayer { layer: 1 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, organ), Some(1.0));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[1].in_ii && v.layers[1].in_i);
    // The setting is kept with the global settings.
    let h2 = FakeHosts::default();
    let mut b2 = brain(&d);
    assert!(b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap().scenes);
}

#[test]
fn a_solo_plays_only_the_soloed_sounds_until_the_step_changes() {
    // Ours (2026-12-08): solo buttons in the mixer, to test sounds alone. Not saved.
    let d = tmp("solo");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let slots: Vec<usize> = (0..64).filter(|s| o.last_current().unwrap() & (1 << s) != 0).collect();
    let (piano, organ) = (slots[0], slots[1]);
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(0.0));
    assert_eq!(last_gain(&o, organ), Some(1.0));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.layers[0].solo && v.layers[1].solo);
    assert!(!v.layers[0].mute, "a solo is not a mute: nothing saved");
    // Both soloed: both play.
    b.command(Cmd::LayerSolo { layer: 0 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(1.0));
    b.command(Cmd::LayerSolo { layer: 0 }, &mut h, &mut o);
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(1.0), "no solo left: all play");
    // A solo ends with the step.
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers.iter().all(|l| !l.solo));
    assert_eq!(last_gain(&o, piano), Some(1.0));
}

#[test]
fn a_sound_takes_a_midi_channel_for_an_external_keyboard_and_keeps_it() {
    // Ours (2026-12-08): a MIDI input channel per sound, for external keyboards (Aux KB).
    let d = tmp("channel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].channel, 0);
    b.command(Cmd::Channel { delta: 2 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].channel, 2);
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Zone { zone, .. } if zone.channel == 2)), "the render thread was told");
    b.command(Cmd::Channel { delta: -3 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].channel, 16, "round from the MPC's keys to 16");
    b.command(Cmd::Save, &mut h, &mut o);
    let h2 = FakeHosts::default();
    let mut o2 = Rec::default();
    let mut b2 = brain(&d);
    b2.start(&mut FakeHosts::default(), &mut o2);
    assert_eq!(b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap().layers[0].channel, 16);
}

fn clocks(o: &Rec) -> Vec<ToRender> {
    o.render.iter().filter(|c| matches!(c, ToRender::Clock { .. } | ToRender::ClockStop)).copied().collect()
}

#[test]
fn the_midi_clock_starts_with_each_song_follows_a_tapped_tempo_and_can_be_turned_off() {
    let d = tmp("clock");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    // Song 1 has no tempo: Start at 120.
    assert_eq!(clocks(&o), vec![ToRender::Clock { bpm: 120.0, start: true }]);
    // The next step of the same song: no restart.
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(clocks(&o).len(), 1);
    // The next song: Start again.
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(clocks(&o)[1..], [ToRender::Clock { bpm: 120.0, start: true }]);
    // Taps 0.4 s apart: 150 BPM, a new tempo without a restart (sent with the next surface event).
    let t0 = Instant::now();
    for k in 0..4 {
        b.tap_tempo(t0 + Duration::from_millis(400 * k));
    }
    b.surface(FromRender::Wheel(0), &mut h, &mut o);
    assert_eq!(clocks(&o)[2..], [ToRender::Clock { bpm: 150.0, start: false }]);
    // Off: Stop, and kept off for the next run.
    b.set_clock_out(false, &mut o);
    assert_eq!(clocks(&o)[3..], [ToRender::ClockStop]);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(clocks(&o).is_empty());
    b.set_clock_out(true, &mut o);
    assert_eq!(clocks(&o), vec![ToRender::Clock { bpm: 120.0, start: true }]);
}

#[test]
fn a_step_plays_the_same_sounds_as_a_step_set_up_earlier() {
    // Ours (2026-12-08): some steps play the sounds of a step configured earlier.
    let d = tmp("sameas");
    let plugins = d.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let mut s = set();
    s.entries[0] = Entry::Song(song("s1", &[("v", "Verse", 10), ("c", "Chorus", 11), ("v2", "Verse 2", 12), ("c2", "Chorus 2", 13)]));
    let paths = || Paths { sounds: d.join("sounds"), plugins: plugins.clone(), set: d.join("setlist.json") };
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = Brain::new(paths(), s.clone(), Position::start());
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    b.command(Cmd::OwnSounds, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 2 }, &mut h, &mut o);
    b.command(Cmd::OwnSounds, &mut h, &mut o);
    b.command(Cmd::RemoveLayer, &mut h, &mut o);
    // Chorus 2 plays Verse 2's, the nearest earlier; set it to play the chorus's.
    b.command(Cmd::Goto { song: 0, step: 3 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.shared_from.as_deref(), Some("Verse 2"));
    let names: Vec<&str> = v.sound_steps.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(names, ["Verse", "Chorus", "Verse 2"], "the steps with their own sounds");
    b.command(Cmd::SameAs { step: Some(1) }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.shared_from.as_deref(), Some("Chorus"));
    assert!(v.same_as);
    assert_eq!(v.layers.len(), 2);
    // Kept with the song.
    b.command(Cmd::Save, &mut h, &mut o);
    let mut b2 = Brain::new(paths(), s.clone(), Position { song: 0, step: 3 });
    let (mut h2, mut o2) = (FakeHosts::default(), Rec::default());
    b2.start(&mut h2, &mut o2);
    let v = b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.shared_from.as_deref(), Some("Chorus"));
    // Undone: the nearest earlier again.
    b2.command(Cmd::SameAs { step: None }, &mut h2, &mut o2);
    let v = b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.shared_from.as_deref(), Some("Verse 2"));
    assert!(!v.same_as);
}

/// An FX rack plugin's parameter names, as the plugin gives them for `knobs` per unit.
fn rack_names(knobs: &[&[&str]]) -> Vec<String> {
    let mut out = Vec::new();
    for u in 0..8 {
        out.push(format!("Unit {} Type", u + 1));
        let k = knobs.get(u).copied().unwrap_or(&[]);
        for i in 0..6 {
            out.push(k.get(i).map_or(format!("Unit {} Knob {}", u + 1, i + 1), |n| format!("Unit {} {n}", u + 1)));
        }
    }
    out
}

#[test]
fn the_fx_picker_sets_a_units_type_and_its_pedal_bypasses_and_moves_it() {
    use rig::fxunits::{by_name, type_value};
    let d = tmp("fx-picker");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    let rack = rack_slots(&o)[0].0 as usize;
    h.params.insert(rack, vec![0.0; 56]);
    h.names.insert(rack, rack_names(&[&["Drive", "Bass", "Mid", "Treble", "Mid Freq"], &["Rate", "Amount"]]));
    b.command(Cmd::EditRack { rack: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.units.len(), 8, "the rack's units are in the view");
    assert!(v.units.iter().all(|u| u.kind == 0));
    // The Q-Links turn a unit's own knobs, never its Type.
    assert_eq!(v.sections.len(), 8);

    let twin = by_name("Amp Twin Type I").unwrap();
    b.command(Cmd::FxType { unit: 0, kind: twin }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], type_value(twin));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.units[0].kind as usize, v.units[0].on), (twin, true));
    assert_eq!(v.section, 0);
    assert_eq!(v.knobs[0].name, "Drive", "the first knob is the amp's Drive: {:?}", v.knobs);
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], type_value(twin), "turning Q1 leaves the type alone");
    assert!(h.params[&rack][1] > 0.0, "it turns Drive");

    // The wheel on the picker stays in the family.
    b.command(Cmd::FxStep { unit: 0, delta: 1 }, &mut h, &mut o);
    assert_eq!(rig::fxunits::type_of(h.params[&rack][0]), by_name("Amp Twin Type II").unwrap());
    b.command(Cmd::FxType { unit: 0, kind: twin }, &mut h, &mut o);

    // Bypassed: Off in the rack, its type kept, saved with the global settings.
    b.command(Cmd::FxBypass { unit: 0 }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], 0.0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.units[0].kind as usize, v.units[0].on), (twin, false));
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let kept: Vec<Vec<u16>> = saved.steps.values().map(|st| st.fx.rack_kept.clone()).find(|k| !k.is_empty()).unwrap_or_default();
    assert_eq!(kept, vec![vec![twin as u16, 0, 0, 0, 0, 0, 0, 0]], "kept with the step");
    b.command(Cmd::FxBypass { unit: 0 }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], type_value(twin), "on again as it was");

    // A chorus after it, then moved in front of it.
    let chorus = by_name("Mod2 Chorus").unwrap();
    b.command(Cmd::FxType { unit: 1, kind: chorus }, &mut h, &mut o);
    h.params.get_mut(&rack).unwrap()[8] = 0.9; // the chorus's Rate
    // A rack plugin with Clocks after the units: the chorus follows the tempo.
    let clocks = rig::sounds::RACK_CLOCKS;
    h.params.get_mut(&rack).unwrap().resize(clocks + 9, 0.0);
    h.params.get_mut(&rack).unwrap()[clocks + 1] = 1.0;
    b.command(Cmd::FxMove { unit: 1, delta: -1 }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], type_value(chorus));
    assert_eq!(h.params[&rack][1], 0.9, "its knobs came along");
    assert_eq!((h.params[&rack][clocks], h.params[&rack][clocks + 1]), (1.0, 0.0), "and its clock");
    assert_eq!(h.params[&rack][7], type_value(twin));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.section, 0, "the moved unit stays on the Q-Links");
    b.command(Cmd::FxMove { unit: 0, delta: -1 }, &mut h, &mut o); // already first: nothing
    assert_eq!(h.params[&rack][0], type_value(chorus));

    // Removed.
    b.command(Cmd::FxType { unit: 0, kind: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.units[0].kind, 0);
}

#[test]
fn an_own_chains_bypassed_unit_is_kept_with_the_sound() {
    use rig::fxunits::{by_name, type_value};
    let d = tmp("fx-own-bypass");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    let rack = rack_slots(&o)[0].0 as usize;
    h.params.insert(rack, vec![0.0; 56]);
    h.names.insert(rack, rack_names(&[&["Amount"]]));
    let comp = by_name("Comp Normal").unwrap();
    b.command(Cmd::FxType { unit: 0, kind: comp }, &mut h, &mut o);
    b.command(Cmd::FxBypass { unit: 0 }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], 0.0);
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let l = saved.steps.values().flat_map(|s| &s.layers).find(|l| l.insert.is_some()).unwrap();
    assert_eq!(l.insert_kept.first().copied(), Some(comp as u16));
    b.command(Cmd::FxBypass { unit: 0 }, &mut h, &mut o);
    assert_eq!(h.params[&rack][0], type_value(comp));
}

/// A normally-closed footswitch reads the wrong way round: a setting on the Settings page (it
/// was a launch flag), shown, kept, and told to lived, which reads the footswitch, at start and
/// on every change.
#[test]
fn a_reversed_footswitch_is_a_setting_shown_kept_and_told_to_lived() {
    let d = tmp("footswitch-reversed");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(o.footswitch_reversed, Some(false), "told at start");
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().footswitch_reversed);
    b.command(Cmd::FootswitchReversed { on: true }, &mut h, &mut o);
    assert_eq!(o.footswitch_reversed, Some(true));
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().footswitch_reversed);
    let (mut h2, mut o2) = (FakeHosts::default(), Rec::default());
    let mut b2 = brain(&d);
    b2.start(&mut h2, &mut o2);
    assert_eq!(o2.footswitch_reversed, Some(true), "kept, and told again after a restart");
}

#[test]
fn the_clock_to_midi_out_is_a_setting_shown_and_kept() {
    let d = tmp("clockout");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().clock_out, "on unless switched off");
    b.command(Cmd::ClockOut { on: false }, &mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().clock_out);
    let mut b2 = brain(&d);
    assert!(!b2.take_view(&FakeHosts::default(), &[], 0.0, 0.0, true).unwrap().clock_out);
}

fn vocoder_dir(name: &str) -> std::path::PathBuf {
    let d = tmp(name);
    let voc = d.join("plugins").join("Live OS - VST - Voxcoder Keys");
    std::fs::create_dir_all(voc.join("VST")).unwrap();
    std::fs::write(voc.join("plugin.json"), r#"{"kind": "instrument", "numInputs": 2, "file64": "VST/v.so"}"#).unwrap();
    std::fs::write(voc.join("VST").join("v.so"), b"").unwrap();
    std::fs::write(voc.join("v.so"), b"").unwrap();
    d
}

#[test]
fn a_vocoder_sings_with_the_usb_mic_on_auto_while_one_is_plugged_in() {
    let (line, usb) = (Some(engine::LINE_IN_BUS as u8), Some(engine::USB_IN_BUS as u8));
    let d = vocoder_dir("voice-auto");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Live OS - VST - Voxcoder Keys".into() }, &mut h, &mut o);
    let voc = o.last_current().unwrap().trailing_zeros() as u8;
    assert_eq!((last_input(&o, voc), last_line_direct(&o)), (Some(line), Some(false)), "no USB mic: the line in, not heard dry");
    b.set_usb_audio(Some("K670 · 44.1 kHz stereo".into()), &mut h, &mut o);
    assert_eq!((last_input(&o, voc), last_line_direct(&o)), (Some(usb), Some(true)), "plugged in: the USB mic, and the line in back in the mix");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.layers[0].takes_audio, v.layers[0].audio_in.as_str()), (true, ""), "follows the default");
    // This sound on the line in, whatever is plugged in.
    b.command(serde_json::from_str(r#"{"cmd":"audio_in","source":"line"}"#).unwrap(), &mut h, &mut o);
    assert_eq!((last_input(&o, voc), last_line_direct(&o)), (Some(line), Some(false)));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].audio_in, "line");
    b.command(Cmd::AudioIn { source: "default".into() }, &mut h, &mut o);
    assert_eq!(last_input(&o, voc), Some(usb), "back to the default (Auto, mic plugged in)");
    // The default moved to the line in, in Settings, and kept.
    b.command(Cmd::VoiceIn { source: "line".into() }, &mut h, &mut o);
    assert_eq!(last_input(&o, voc), Some(line));
    b.set_usb_audio(None, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message, "USB audio in unplugged");
    let mut b2 = brain(&d);
    assert_eq!(b2.take_view(&FakeHosts::default(), &[], 0.0, 0.0, true).unwrap().voice_in, "line");
    // A plain instrument has no audio in to choose.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AudioIn { source: "usb".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message, "This sound takes no audio");
}

#[test]
fn the_usb_mic_level_shows_once_per_view() {
    let d = tmp("usb-peak");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_usb_audio(Some("Yeti · 48 kHz mono".into()), &mut h, &mut o);
    b.set_usb_peak(0.3);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.usb_audio.as_deref(), v.usb_peak, v.voice_in.as_str()), (Some("Yeti · 48 kHz mono"), 0.3, "auto"));
    assert_eq!(v.message, "USB audio in: Yeti · 48 kHz mono");
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().usb_peak, 0.0);
}

fn last_line_direct(o: &Rec) -> Option<bool> {
    o.render.iter().rev().find_map(|c| if let ToRender::LineDirect(on) = c { Some(*on) } else { None })
}

fn last_input(o: &Rec, slot: u8) -> Option<Option<u8>> {
    o.render.iter().rev().find_map(|c| match c {
        ToRender::Input { slot: s, bus } if *s == slot => Some(*bus),
        _ => None,
    })
}

#[test]
fn a_vocoder_sound_takes_the_line_in_and_the_mic_is_not_heard_dry() {
    let d = tmp("vocoder");
    let voc = d.join("plugins").join("Live OS - VST - Voxcoder Keys");
    std::fs::create_dir_all(voc.join("VST")).unwrap();
    std::fs::write(voc.join("plugin.json"), r#"{"kind": "instrument", "numInputs": 2, "file64": "VST/v.so"}"#).unwrap();
    std::fs::write(voc.join("VST").join("v.so"), b"").unwrap();
    std::fs::write(voc.join("v.so"), b"").unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(last_line_direct(&o), Some(true), "no vocoder: the line in goes to the mix");

    b.command(Cmd::AddLayer { plugin: "Live OS - VST - Voxcoder Keys".into() }, &mut h, &mut o);
    let voc_slot = o.last_current().unwrap().trailing_zeros() as u8;
    assert_eq!(last_input(&o, voc_slot), Some(Some(engine::LINE_IN_BUS as u8)), "the vocoder hears the line in");
    assert_eq!(last_line_direct(&o), Some(false), "and the mic is not heard dry");

    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano_slot = (o.last_current().unwrap() & !(1 << voc_slot)).trailing_zeros() as u8;
    assert_eq!(last_input(&o, piano_slot), Some(None), "a plain instrument takes no audio in");
    assert_eq!(last_input(&o, voc_slot), Some(Some(engine::LINE_IN_BUS as u8)));
}

#[test]
fn the_octave_buttons_move_the_keybed_and_light_while_moved() {
    // Ours (2026-12-08): sounds reach past the 37 keys; the octave buttons move the keybed and
    // light to show it, brighter the further it moved (as the MPC app does), off when not moved. SHIFT + octave moves the selected sound an octave instead.
    use engine::controls::Button;
    let d = tmp("keybed-octave");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Pad".into() }, &mut h, &mut o);
    let lit = |o: &Rec, n: Button| o.leds.iter().rev().find_map(|l| if let Led::Button { button, value } = l { (*button == n).then_some(*value) } else { None });
    let press = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, button: Button| {
        b.surface(FromRender::Button { button, down: true }, h, o);
        b.surface(FromRender::Button { button, down: false }, h, o);
    };
    press(&mut b, &mut h, &mut o, Button::OctUp);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.keybed_octave, v.layers[0].transpose), (1, 0), "the keybed moved, not the sound");
    assert_eq!(o.render.iter().rev().find(|c| matches!(c, ToRender::KeybedOctave(_))), Some(&ToRender::KeybedOctave(1)));
    assert_eq!((lit(&o, Button::OctUp), lit(&o, Button::OctDown)), (Some(1), Some(0)));
    press(&mut b, &mut h, &mut o, Button::OctDown);
    press(&mut b, &mut h, &mut o, Button::OctDown);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().keybed_octave, -1);
    assert_eq!((lit(&o, Button::OctUp), lit(&o, Button::OctDown)), (Some(0), Some(1)));
    press(&mut b, &mut h, &mut o, Button::OctDown);
    assert_eq!(lit(&o, Button::OctDown), Some(2), "two octaves down is brighter");
    for _ in 0..10 {
        press(&mut b, &mut h, &mut o, Button::OctUp);
    }
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().keybed_octave, 3, "C6 + 3 octaves stays under 127");
    assert_eq!((lit(&o, Button::OctUp), lit(&o, Button::OctDown)), (Some(3), Some(0)));
    b.surface(FromRender::Button { button: Button::Shift, down: true }, &mut h, &mut o);
    press(&mut b, &mut h, &mut o, Button::OctUp);
    b.surface(FromRender::Button { button: Button::Shift, down: false }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.keybed_octave, v.layers[0].transpose), (3, 12));
}

/// The kits a test's brain sent, taken back so they are freed.
fn kits(o: &Rec) -> Vec<Box<engine::sampler::Kit>> {
    o.render.iter().filter_map(|c| if let ToRender::Kit(a) = c { Some(unsafe { live::pads::kit_from_addr(*a) }) } else { None }).collect()
}

#[test]
fn slices_sent_to_pads_play_on_stage_and_shift_keeps_steps() {
    use rig::samples::{ChopMode, Dest, SampleOp};
    let d = tmp("pads");
    // A sample in the library: two hits.
    let mut m = vec![0.0f32; 44100];
    for i in 0..2000 {
        m[i] = 0.5;
        m[22050 + i] = 0.5;
    }
    let lib = samples::Library::new(d.join("samples"));
    let id = lib.add("Two hits", "", &samples::Audio::new(44100, vec![m]), None).unwrap();

    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(!o.render.contains(&ToRender::Pads(1)), "no pads yet: they pick steps");

    b.command(Cmd::Screen { name: "chop".into() }, &mut h, &mut o);
    b.command(Cmd::Samples { op: SampleOp::Edit { id: id.clone() } }, &mut h, &mut o);
    assert!(o.render.contains(&ToRender::Pads(2)), "the Chop screen takes the pads");
    b.command(Cmd::Samples { op: SampleOp::Mode { mode: ChopMode::Even } }, &mut h, &mut o);
    b.command(Cmd::Samples { op: SampleOp::Setting { delta: -2 } }, &mut h, &mut o); // 2 parts
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.samples.unwrap().edit.unwrap().slices.len(), 2);
    assert!(v.wave.is_some());

    // A pad hit on Chop, not playing: hear that slice.
    o.render.clear();
    b.surface(FromRender::Tap { pad: 2, velocity: 100, at: None }, &mut h, &mut o);
    assert!(o.render.contains(&ToRender::PadHit { pad: 1, velocity: 100 }));

    b.command(Cmd::Samples { op: SampleOp::Send { dest: Dest::Pads, pad: 0, song: true } }, &mut h, &mut o);
    o.render.clear();
    b.command(Cmd::Screen { name: "perform".into() }, &mut h, &mut o);
    assert!(o.render.contains(&ToRender::Pads(1)), "back on stage the pads play samples");
    let ks = kits(&o);
    let k = ks.last().expect("the song's kit");
    assert!(k.pads[0].buf.is_some() && k.pads[1].buf.is_some() && k.pads[2].buf.is_none());
    assert_eq!(k.pads[0].buf.as_ref().unwrap().frames(), 22050);

    // The pads belong to the song: they still play on the chorus, and are saved.
    o.render.clear();
    b.surface(FromRender::Next, &mut h, &mut o);
    assert!(!o.render.iter().any(|c| matches!(c, ToRender::Pads(0))));
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "").unwrap();
    assert_eq!(saved.pads.len(), 2);
    assert_eq!(saved.pads[1].sample, id);

    // A step change to a song without pads gives the pads back to the steps.
    o.render.clear();
    b.surface(FromRender::Next, &mut h, &mut o);
    assert!(o.render.contains(&ToRender::Pads(0)));
    drop(kits(&o));
}

#[test]
fn q_links_and_the_wheel_edit_slices_on_chop_and_clean() {
    use engine::controls::Button;
    use rig::samples::{ChopMode, SampleOp};
    let d = tmp("qlinks");
    let lib = samples::Library::new(d.join("samples"));
    let id = lib.add("Tone", "", &samples::Audio::new(44100, vec![vec![0.25f32; 44100]]), None).unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Screen { name: "chop".into() }, &mut h, &mut o);
    b.command(Cmd::Samples { op: SampleOp::Edit { id } }, &mut h, &mut o);
    b.command(Cmd::Samples { op: SampleOp::Mode { mode: ChopMode::Even } }, &mut h, &mut o);
    let edit = |b: &mut live::brain::Brain, h: &mut FakeHosts| {
        b.command(Cmd::Hello, h, &mut Rec::default());
        b.take_view(h, &[], 0.0, 0.0, true).unwrap().samples.unwrap().edit.unwrap()
    };
    let parts = edit(&mut b, &mut h).slices.len();
    b.command(Cmd::Samples { op: SampleOp::Select { slice: 1 } }, &mut h, &mut o);
    let start = edit(&mut b, &mut h).slices[1].0;

    // Q3: the mode's setting (parts).
    b.surface(FromRender::Knob { knob: 3, delta: 1 }, &mut h, &mut o);
    assert!(edit(&mut b, &mut h).slices.len() > parts, "more parts");
    b.surface(FromRender::Knob { knob: 3, delta: -1 }, &mut h, &mut o);
    b.command(Cmd::Samples { op: SampleOp::Select { slice: 1 } }, &mut h, &mut o);
    // Q1: the start, 10 ms a detent; the wheel: 1 ms.
    b.surface(FromRender::Knob { knob: 1, delta: 2 }, &mut h, &mut o);
    assert_eq!(edit(&mut b, &mut h).slices[1].0, start + 882);
    b.surface(FromRender::Wheel(-3), &mut h, &mut o);
    assert_eq!(edit(&mut b, &mut h).slices[1].0, start + 882 - 132);
    // Q4: zoom in.
    let w = edit(&mut b, &mut h).window;
    b.surface(FromRender::Knob { knob: 4, delta: 1 }, &mut h, &mut o);
    let w2 = edit(&mut b, &mut h).window;
    assert!(w2.1 - w2.0 < w.1 - w.0, "zoomed in: {w:?} -> {w2:?}");
    // The wheel's push on Chop snaps, it does not save the song.
    b.surface(FromRender::Button { button: Button::WheelPush, down: true }, &mut h, &mut o);

    // Clean: Q1 is gain.
    b.command(Cmd::Screen { name: "clean".into() }, &mut h, &mut o);
    b.command(Cmd::Samples { op: SampleOp::Whole { whole: true } }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 3 }, &mut h, &mut o);
    assert_eq!(edit(&mut b, &mut h).clean.gain_db, 1.5);
    b.surface(FromRender::Knob { knob: 3, delta: 2 }, &mut h, &mut o);
    assert_eq!(edit(&mut b, &mut h).clean.fade_out_ms, 20);
}

#[test]
fn the_q_links_follow_the_device_panels_tab_and_page() {
    let d = tmp("s4qlink");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(
        Cmd::AddLayer {
            plugin: "Stage Synth".into(),
        },
        &mut h,
        &mut o,
    );
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let names = |b: &mut Brain, h: &FakeHosts| -> Vec<String> {
        b.take_view(h, &[], 0.0, 0.0, true)
            .unwrap()
            .knobs
            .iter()
            .map(|k| k.name.clone())
            .collect()
    };
    assert_eq!(names(&mut b, &h), ["Osc Ctrl", "Pitch", "Fine", "Unison"], "the oscillator's section");
    b.command(Cmd::S4Tab { tab: "AMP".into() }, &mut h, &mut o);
    assert_eq!(names(&mut b, &h), ["Amp Attack", "Amp Decay", "Amp Release", "Amp Velocity"]);
    b.command(Cmd::S4Tab { tab: "KEYS".into() }, &mut h, &mut o);
    b.command(Cmd::Page { delta: 1 }, &mut h, &mut o);
    assert_eq!(names(&mut b, &h), ["Octave", "Bend Range", "Voice Mode", "Vibrato"], "page 2 of the keys");
    b.command(Cmd::Page { delta: 0 }, &mut h, &mut o);
    assert_eq!(names(&mut b, &h)[0], "Octave", "a refresh keeps the page");
    b.command(Cmd::S4Tab { tab: "".into() }, &mut h, &mut o);
    assert_eq!(names(&mut b, &h)[0], "Osc Ctrl", "back on the first tab, its first page");
}

#[test]
fn a_q_link_on_an_organ_drawbar_moves_it_one_step_per_few_ticks() {
    let d = tmp("s4bars");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(
        Cmd::AddLayer {
            plugin: "Stage Organ".into(),
        },
        &mut h,
        &mut o,
    );
    b.command(Cmd::Panel { tab: Some(0) }, &mut h, &mut o);
    let bar = |b: &mut Brain, h: &FakeHosts, f: &str| -> f32 {
        let v = b.take_view(h, &[], 0.0, 0.0, true).unwrap();
        v.s4.unwrap()
            .params
            .iter()
            .find(|q| q.field == f)
            .unwrap()
            .plain
    };
    let before = bar(&mut b, &h, "4'");
    b.command(Cmd::Knob { knob: 4, delta: 2 }, &mut h, &mut o);
    assert_eq!(bar(&mut b, &h, "4'"), before, "half a step: not yet");
    b.command(Cmd::Knob { knob: 4, delta: 2 }, &mut h, &mut o);
    assert_eq!(
        bar(&mut b, &h, "4'"),
        before + 1.0,
        "four ticks: one drawbar step"
    );
    b.command(
        Cmd::Knob {
            knob: 4,
            delta: 400,
        },
        &mut h,
        &mut o,
    );
    assert_eq!(bar(&mut b, &h, "4'"), 8.0, "stops at 8");
}

#[test]
fn a_sound_that_cannot_start_keeps_the_others_on_their_own_slots() {
    let d = tmp("nostart");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        for p in ["Piano", "Organ", "Synth"] {
            b.command(Cmd::AddLayer { plugin: p.into() }, &mut h, &mut o);
        }
        b.command(Cmd::Save, &mut h, &mut o);
    }
    // Room for one sound only: the Organ and the Synth cannot start.
    let mut h = FakeHosts { mem: Some(600), ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 1);
    let piano = *h.slots.keys().next().unwrap();
    // A level on the Organ must not reach the Piano's slot.
    b.command(Cmd::SelectLayer { layer: 1 }, &mut h, &mut o);
    o.render.clear();
    b.command(Cmd::Level { delta_db: -6.0 }, &mut h, &mut o);
    assert!(!o.render.iter().any(|c| matches!(c, ToRender::Gain { slot, .. } if *slot as usize == piano)), "{:?}", o.render);
    // Removing the last sound does not panic, and the Piano keeps playing.
    b.command(Cmd::SelectLayer { layer: 2 }, &mut h, &mut o);
    b.command(Cmd::RemoveLayer, &mut h, &mut o);
    b.command(Cmd::Save, &mut h, &mut o);
    assert_eq!(h.slots.len(), 1, "the Piano still runs");
    let saved = std::fs::read_to_string(std::fs::read_dir(d.join("sounds")).unwrap().flatten().find(|e| e.path().extension().is_some_and(|x| x == "json") && !e.file_name().to_string_lossy().starts_with("global")).unwrap().path()).unwrap();
    assert!(saved.contains("Piano") && saved.contains("Organ") && !saved.contains("Synth"), "{saved}");
}

#[test]
fn two_pianos_on_one_step_are_two_instances_so_a_split_works() {
    let d = tmp("split");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Zone { lo: 0, hi: 59 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Zone { lo: 60, hi: 127 }, &mut h, &mut o);
    let m = o.last_current().unwrap();
    assert_eq!(m.count_ones(), 2, "two slots, one zone each");
    let zones: Vec<(u8, Zone)> = o.render.iter().filter_map(|c| if let ToRender::Zone { slot, zone } = c { Some((*slot, *zone)) } else { None }).collect();
    let low = zones.iter().rev().find(|(s, _)| m & (1 << s) != 0 && zones.iter().rev().find(|(t, _)| t == s).unwrap().1.hi == 59);
    assert!(low.is_some(), "the left hand keeps its zone: {zones:?}");
}

#[test]
fn a_level_change_in_a_transposed_song_keeps_the_held_notes() {
    let d = tmp("transposed-level");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::SongTranspose { delta: -2 }, &mut h, &mut o);
    o.render.clear();
    b.command(Cmd::LayerLevel { layer: 0, delta_db: -3.0 }, &mut h, &mut o);
    assert!(!o.render.iter().any(|c| matches!(c, ToRender::Silence { .. })), "{:?}", o.render);
    b.command(Cmd::Zone { lo: 40, hi: 80 }, &mut h, &mut o);
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Silence { .. })), "a new zone still lets go of what is held");
}

#[test]
fn a_set_reload_stays_on_the_same_song_when_one_is_added_above_it() {
    let d = tmp("reload-same-song");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(b.position().song, 1, "on s2");
    let mut s = set();
    s.entries.insert(0, Entry::Song(song("s0", &[("x1", "Intro", 30)])));
    setlist::Cache::new(&d.join("setlist.json")).save(&s).unwrap();
    b.command(Cmd::ReloadSet, &mut h, &mut o);
    assert_eq!(b.position().song, 2, "still on s2, one further down now");
}

#[test]
fn a_song_change_plays_the_new_song_before_writing_the_one_that_leaves() {
    let d = tmp("current-first");
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut h = FakeHosts { log: Some(log.clone()), ..Default::default() };
    let mut o = Rec { log: Some(log.clone()), ..Default::default() };
    let mut s = set();
    s.entries.push(Entry::Song(song("s4", &[("z", "Intro", 40)])));
    let plugins = d.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let mut b = Brain::new(Paths { sounds: d.join("sounds"), plugins, set: d.join("setlist.json") }, s, Position::start());
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 10 }, &mut h, &mut o); // an edit its plugin is asked for
    b.command(Cmd::Next, &mut h, &mut o); // chorus
    b.command(Cmd::Next, &mut h, &mut o); // s2: s1 stays warm
    log.borrow_mut().clear();
    b.command(Cmd::Next, &mut h, &mut o); // s3: s1 leaves, its edit is written
    let log = log.borrow();
    let current = log.iter().position(|e| e.starts_with("current")).expect("a Current");
    let written = log.iter().position(|e| e.starts_with("get state")).expect("s1's sound read back to be written");
    assert!(current < written, "{log:?}");
}

#[test]
fn autosave_writes_an_edit_made_just_before_moving_on() {
    let d = tmp("autosave-moved-on");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o);
    b.command(Cmd::Next, &mut h, &mut o); // s2; s1 is still held, warm
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let written = std::fs::read_dir(d.join("sounds")).map(|r| r.flatten().any(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("\"s1\"")))).unwrap_or(false);
    assert!(written, "s1's new sound is on disk");
}

#[test]
fn a_sounds_file_that_cannot_be_read_is_never_saved_over() {
    let d = tmp("unreadable");
    let sounds = d.join("sounds");
    std::fs::create_dir_all(&sounds).unwrap();
    let f = rig::sounds::path(&sounds, "s1");
    std::fs::write(&f, b"{ \"format\": 1, \"song_id\": \"s1\", half a file").unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(std::fs::read_to_string(&f).unwrap().contains("half a file"), "the damaged file is kept for rescue");
}

#[test]
fn a_global_file_that_cannot_be_read_is_never_saved_over() {
    let d = tmp("global-unreadable");
    let g = rig::sounds::Global::path(&d.join("sounds"));
    std::fs::write(&g, b"{ \"pedals\": [ broken").unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Limiter, &mut h, &mut o);
    assert!(std::fs::read_to_string(&g).unwrap().contains("broken"));
}

#[test]
fn an_empty_set_plays_without_panicking() {
    let d = tmp("empty-set");
    let plugins = d.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let mut b = Brain::new(Paths { sounds: d.join("sounds"), plugins, set: d.join("setlist.json") }, Set::empty("No setlist"), Position::start());
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    b.start(&mut h, &mut o);
    b.say("No setlist: missing");
    for c in [Cmd::Next, Cmd::Prev, Cmd::AddLayer { plugin: "Piano".into() }, Cmd::RemoveLayer, Cmd::Save, Cmd::ReloadSet, Cmd::OwnSounds, Cmd::Panic] {
        b.command(c, &mut h, &mut o);
    }
    b.surface(FromRender::Next, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.message.contains("No setlist") || !v.message.is_empty(), "{}", v.message);
}

#[test]
fn a_sound_heard_only_through_a_rack_plays_dry_when_no_rack_runs() {
    let d = tmp("racks-only-no-rack");
    let sounds = d.join("sounds");
    let mut s = rig::sounds::SongSounds::new("s1", "Song s1");
    let mut l = rig::sounds::Layer::new("Piano");
    l.racks_only = true;
    l.rack_sends = vec![1.0];
    s.steps.entry("v".into()).or_default().layers.push(l);
    rig::sounds::save(&sounds, &s).unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d); // no racks
    b.start(&mut h, &mut o);
    let slot = o.last_current().unwrap().trailing_zeros() as u8;
    let gain = o.render.iter().rev().find_map(|c| match c { ToRender::Gain { slot: s, gain } if *s == slot => Some(*gain), _ => None });
    assert!(gain.is_some_and(|g| g > 0.0), "{gain:?}");
}

#[test]
fn a_sound_heard_only_through_a_send_is_silent_dry_once_the_sends_effect_plugins_play() {
    // Ours (2026-12-13): the send's effect plugins start after the sounds are routed, so the
    // sounds go through `route` again once they run.
    let d = tmp("racks-only-bus-fx");
    install_plugin(&d, CHORUS, "effect");
    let sounds = d.join("sounds");
    let mut s = rig::sounds::SongSounds::new("s1", "Song s1");
    let mut l = rig::sounds::Layer::new("Piano");
    l.racks_only = true;
    l.rack_sends = vec![1.0];
    let st = s.steps.entry("v".into()).or_default();
    st.layers.push(l);
    st.fx.bus_plugins = vec![vec![rig::sounds::FxPlugin { plugin: CHORUS.into(), state: Default::default(), off: false }]];
    rig::sounds::save(&sounds, &s).unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let slot = o.last_current().unwrap().trailing_zeros() as usize;
    assert!(h.slots.values().any(|p| p.0.ends_with(CHORUS)), "the send's chorus runs");
    assert_eq!(last_gain(&o, slot), Some(0.0), "heard only through send 3's chorus");
}

#[test]
fn the_long_lists_go_to_the_screen_only_when_they_change_or_it_says_hello() {
    let d = tmp("lists-once");
    let f = d.join("plugins").join("Maker - VST - Piano");
    std::fs::create_dir_all(&f).unwrap();
    std::fs::write(f.join("p.so"), b"").unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.lists_same && !v.plugins.is_empty());
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.lists_same && v.plugins.is_empty(), "as before: not sent again");
    b.command(Cmd::Hello, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.lists_same && !v.plugins.is_empty(), "a new screen gets them");
}

// --- MIDI layers (rig::midi, docs/midi.md) ---

fn zone_at(o: &Rec, slot: u8) -> Option<Zone> {
    o.render.iter().rev().find_map(|c| match c {
        ToRender::Zone { slot: s, zone } if *s == slot => Some(*zone),
        _ => None,
    })
}

fn last_out(o: &Rec, k: u8) -> Option<Option<live::midiout::OutTarget>> {
    o.render.iter().rev().find_map(|c| match c {
        ToRender::Out { k: x, target } if *x == k => Some(*target),
        _ => None,
    })
}

fn usb_ports() -> Vec<live::ports::PortInfo> {
    let mut t = live::ports::PortTable::new(true, true);
    t.update(&[live::ports::Found { name: "KB".into(), dev: "hw:3,0".into(), input: true, output: false }, live::ports::Found { name: "Synth".into(), dev: "hw:4,0".into(), input: false, output: true }]);
    t.ports
}

const OUT0: usize = live::brain::SLOTS;

#[test]
fn a_midi_out_layer_plays_its_device_and_channel_with_its_program_sent_once() {
    let d = tmp("midiout");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 1);
    assert_eq!(v.layers[0].status, "midi");
    let m = v.layers[0].midi_out.clone().expect("a MIDI out layer");
    assert_eq!((m.device.as_str(), m.channel, m.program), ("MIDI", 1, None));
    assert!(h.slots.is_empty(), "no plugin started for it");
    let t = last_out(&o, 0).flatten().expect("out slot 0 has a target");
    assert_eq!((t.port, t.channel), (live::zone::PORT_DIN, 1));
    assert!(zone_at(&o, OUT0 as u8).is_some(), "its zone");
    assert_eq!(o.last_current().unwrap() & (1 << OUT0), 1 << OUT0, "the keys reach it");
    assert!(!o.din.iter().any(|m| m[0] == 0xC0), "no program until one is set");
    o.din.clear();
    b.command(Cmd::MidiLayer { field: "program".into(), delta: 5 }, &mut h, &mut o);
    assert_eq!(o.din, vec![vec![0xC0, 4]], "program 5 on channel 1");
    b.command(Cmd::MidiLayer { field: "msb".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(o.din[1..], [vec![0xB0, 0, 0], vec![0xC0, 4]], "a bank select goes before its program");
    o.din.clear();
    // The next step plays the same sounds: the same program, so nothing is sent again.
    b.command(Cmd::Next, &mut h, &mut o);
    assert!(!o.din.iter().any(|m| m[0] == 0xC0), "no program again on channel 1: {:?}", o.din);
    // Another channel: the layer moves, and that channel gets the program.
    o.din.clear();
    b.command(Cmd::Prev, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "channel".into(), delta: 1 }, &mut h, &mut o);
    assert!(matches!(o.render.iter().rev().find(|c| matches!(c, ToRender::Out { .. })), Some(ToRender::Out { target: Some(t), .. }) if t.channel == 2));
    assert!(o.din.contains(&vec![0xC1, 4]), "{:?}", o.din);
    // A panic: the next time the step is applied its program goes out again.
    b.command(Cmd::Panic, &mut h, &mut o);
    o.din.clear();
    b.command(Cmd::Next, &mut h, &mut o);
    assert!(o.din.contains(&vec![0xC1, 4]), "{:?}", o.din);
}

#[test]
fn a_midi_out_layer_filters_and_volume_and_survives_a_restart() {
    let d = tmp("midiout-save");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "pass:sustain".into(), delta: 1 }, &mut h, &mut o);
    let t = last_out(&o, 0).flatten().unwrap();
    assert!(!rig::midi::Pass::from_bits(t.pass).sustain);
    b.command(Cmd::MidiLayer { field: "volume".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(o.din.last(), Some(&vec![0xB0, 7, 127]), "its level as volume");
    b.command(Cmd::Level { delta_db: -12.0 }, &mut h, &mut o);
    assert_eq!(o.din.last(), Some(&vec![0xB0, 7, 64]));
    b.command(Cmd::Mute, &mut h, &mut o);
    assert_eq!(o.last_current().unwrap() & (1 << OUT0), 0, "muted: the keys no longer reach it");
    b.command(Cmd::Mute, &mut h, &mut o);
    b.command(Cmd::Save, &mut h, &mut o);
    let (mut h2, mut o2) = (FakeHosts::default(), Rec::default());
    let mut b2 = brain(&d);
    b2.start(&mut h2, &mut o2);
    let v = b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap();
    let m = v.layers[0].midi_out.clone().unwrap();
    assert!(m.volume && !m.pass[1] && m.pass[0]);
    assert_eq!(o2.din.iter().filter(|m| m[..2] == [0xB0, 7]).count(), 1, "its volume when its step plays");
}

#[test]
fn a_midi_out_layer_can_play_a_usb_device_and_shows_its_activity() {
    let d = tmp("midiout-usb");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    let t = last_out(&o, 0).flatten().unwrap();
    assert_eq!(t.port, 3, "the synth just plugged in is the likely one");
    b.command(Cmd::MidiLayer { field: "program".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(o.usb, vec![(3, vec![0xC0, 0])]);
    b.command(Cmd::MidiLayer { field: "device".into(), delta: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].midi_out.as_ref().unwrap().device, "MIDI", "round to MIDI OUT");
    assert_eq!(v.layers[0].name, "MIDI out", "named after its device");
    let mut peaks = vec![0.0; OUT0 + 8];
    peaks[OUT0..].fill(1.0);
    let v = b.take_view(&h, &peaks, 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].peak, 1.0, "its activity light");
    assert!(v.midi_devices.iter().any(|d| d.name == "Synth" && d.output && d.present));
}

#[test]
fn a_sound_listens_to_one_device_and_waits_for_it_to_be_plugged_in() {
    let d = tmp("input");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    assert_eq!(zone_at(&o, 0).unwrap().port, Some(live::zone::PORT_KEYS));
    b.command(Cmd::MidiLayer { field: "input".into(), delta: 1 }, &mut h, &mut o);
    let z = zone_at(&o, 0).unwrap();
    assert_eq!((z.port, z.channel), (Some(live::zone::PORT_DIN), 1), "MIDI IN, on channel 1");
    b.command(Cmd::MidiLayer { field: "input".into(), delta: 1 }, &mut h, &mut o);
    let z = zone_at(&o, 0).unwrap();
    assert_eq!(z.port, None, "round to any input");
    // A keyboard not plugged in yet: nothing plays the sound until it is.
    b.set_ports(usb_ports(), &mut o);
    b.command(Cmd::MidiLayer { field: "input".into(), delta: 2 }, &mut h, &mut o);
    assert_eq!(zone_at(&o, 0).unwrap().port, Some(2), "KB");
    b.set_ports(live::ports::PortTable::new(true, true).ports, &mut o);
    assert_eq!(zone_at(&o, 0).unwrap().port, Some(live::zone::PORT_NONE), "KB gone from the list");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].played_by, "KB ch 1");
}

#[test]
fn an_aux_sound_can_be_played_by_the_mpc_keys_on_its_own() {
    let d = tmp("aux");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "aux".into(), delta: 1 }, &mut h, &mut o);
    let (keys, aux) = (zone_at(&o, 0).unwrap(), zone_at(&o, 1).unwrap());
    assert_eq!(keys.port, Some(live::zone::PORT_KEYS));
    assert_eq!((aux.port, aux.channel), (Some(live::zone::PORT_DIN), 1), "the aux keyboard: MIDI IN channel 1");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.has_aux && !v.keys_as_aux && v.layers[1].aux && v.layers[1].played_by == "Aux");
    // Keys → Aux on this sound only (per layer, not per step): the keys play it, and
    // their own sound keeps playing.
    b.command(Cmd::MidiLayer { field: "aux_keys".into(), delta: 1 }, &mut h, &mut o);
    let (keys, aux) = (zone_at(&o, 0).unwrap(), zone_at(&o, 1).unwrap());
    assert_eq!(keys.port, Some(live::zone::PORT_KEYS), "the keys' own sound still plays");
    assert_eq!((aux.port, aux.channel), (Some(live::zone::PORT_KEYS), 0), "the MPC keys play the aux sound");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.keys_as_aux && v.layers[1].aux_keys && v.layers[1].played_by == "Keys → Aux");
    // Saved with the sound: it is still there after a restart.
    b.command(Cmd::Save, &mut h, &mut o);
    let mut b2 = brain(&d);
    let mut o2 = Rec::default();
    b2.start(&mut FakeHosts::default(), &mut o2);
    assert!(b2.take_view(&FakeHosts::default(), &[], 0.0, 0.0, true).unwrap().layers[1].aux_keys);
    // Turning Aux off takes Keys → Aux with it.
    b.command(Cmd::MidiLayer { field: "aux".into(), delta: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.layers[1].aux && !v.layers[1].aux_keys);
    // The aux keyboard is a global setting, saved.
    b.command(Cmd::AuxKeyboard { field: "channel".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(rig::sounds::Global::load(&d.join("sounds")).aux_channel, 2);
}

#[test]
fn a_sound_carries_the_range_of_the_keyboard_that_plays_it() {
    let d = tmp("kb-range");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "aux".into(), delta: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.layers[0].keyboard, v.layers[1].keyboard), (None, None), "no sizes set");
    // The aux keyboard (MIDI IN by default) is a 73: the aux sound shows E1 to E7.
    let aux = v.aux_device.clone();
    b.command(Cmd::DeviceShape { device: aux.clone(), field: "keys_set".into(), delta: 5 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[1].keyboard, Some((28, 100)));
    assert_eq!(v.midi_devices.iter().find(|m| m.name == aux).unwrap().shape.keys, 73);
    // A big USB keyboard plays the main sounds: the main sound shows its 88 keys.
    b.command(Cmd::MidiRole { device: "KB".into(), role: "keys".into() }, &mut h, &mut o);
    b.command(Cmd::DeviceShape { device: "KB".into(), field: "keys_set".into(), delta: 7 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].keyboard, Some((21, 108)));
    // Its transpose moves the range; saved with the device.
    b.command(Cmd::DeviceShape { device: "KB".into(), field: "transpose".into(), delta: 12 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].keyboard, Some((33, 120)));
    assert_eq!(rig::sounds::Global::load(&d.join("sounds")).midi_roles.iter().find(|r| r.name == "KB").unwrap().shape.keys, 88);
    // With the KEYS keyboard plugged in the MPC's keys play the aux sound too: still the aux
    // keyboard's range (the MPC's keys a bracket on it).
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.keybed_aux);
    assert_eq!(v.layers[1].keyboard, Some((28, 100)));
    // Keys → Aux with the keys on main: the MPC's keys play it instead, no range.
    b.command(Cmd::KeybedAux, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "aux_keys".into(), delta: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.keybed_aux && v.layers[1].aux_keys);
    assert_eq!(v.layers[1].keyboard, None);
}

fn keybed_as(o: &Rec) -> Option<Option<(u8, u8)>> {
    o.render.iter().rev().find_map(|c| if let ToRender::KeybedAs(k) = c { Some(*k) } else { None })
}

fn levels16_lit(o: &Rec) -> bool {
    let n = engine::controls::Button::Levels16;
    o.leds.iter().rev().find_map(|l| if let Led::Button { button, value } = l { (*button == n).then_some(*value == 3) } else { None }).unwrap_or(false)
}

#[test]
fn the_mpc_keys_swap_between_the_main_and_the_aux_sounds() {
    use live::zone::{PORT_DIN, PORT_KEYBED_AUX, PORT_KEYS};
    let d = tmp("keybed-aux");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "aux".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(keybed_as(&o), Some(None), "the keys start on main");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.keybed_aux && !v.keybed_auto);
    // 16 LEVELS: the keys stand in for the aux keyboard (MIDI IN, channel 1, the default).
    b.surface(FromRender::Button { button: engine::controls::Button::Levels16, down: true }, &mut h, &mut o);
    assert_eq!(keybed_as(&o), Some(Some((PORT_DIN, 1))), "the keys come as the aux keyboard");
    let (main, aux) = (zone_at(&o, 0).unwrap(), zone_at(&o, 1).unwrap());
    assert_eq!(main.port, Some(PORT_KEYS), "the main sound stays on the keys' input, which they no longer send on");
    assert_eq!((aux.port, aux.channel), (Some(PORT_DIN), 1), "the aux sound hears the aux keyboard, and so the keys");
    assert!(levels16_lit(&o), "16 LEVELS lit on aux");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.keybed_aux && v.midi_missing.is_empty());
    // Alone, the pick is kept: a restart starts on aux.
    assert!(rig::sounds::Global::load(&d.join("sounds")).keybed_aux);
    let mut o2 = Rec::default();
    let mut b2 = brain(&d);
    b2.start(&mut FakeHosts::default(), &mut o2);
    assert_eq!(keybed_as(&o2), Some(Some((PORT_DIN, 1))));
    // Per-sound Keys → Aux has nothing to add while the keys are on aux.
    b.command(Cmd::MidiLayer { field: "aux_keys".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(zone_at(&o, 1).unwrap().port, Some(PORT_DIN));
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().keys_as_aux);
    b.command(Cmd::MidiLayer { field: "aux_keys".into(), delta: 1 }, &mut h, &mut o);
    // An aux keyboard on any input: the keys get an input of their own.
    while b.take_view(&h, &[], 0.0, 0.0, true).unwrap().aux_device != "" {
        b.command(Cmd::AuxKeyboard { field: "device".into(), delta: 1 }, &mut h, &mut o);
    }
    assert_eq!(keybed_as(&o), Some(Some((PORT_KEYBED_AUX, 1))));
    assert_eq!(zone_at(&o, 1).unwrap().port, None, "any input, the keys' own included");
    // Back to main by hand.
    b.command(Cmd::KeybedAux, &mut h, &mut o);
    assert_eq!(keybed_as(&o), Some(None));
    assert!(!levels16_lit(&o) && !rig::sounds::Global::load(&d.join("sounds")).keybed_aux);
}

#[test]
fn a_keys_keyboard_plugged_in_sends_the_mpc_keys_to_aux() {
    use live::zone::{PORT_DIN, PORT_KEYS};
    let d = tmp("keybed-auto");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "aux".into(), delta: 1 }, &mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    assert_eq!(keybed_as(&o), Some(None), "KB is a controller, not KEYS: the MPC stays main");
    b.command(Cmd::MidiRole { device: "KB".into(), role: "keys".into() }, &mut h, &mut o);
    assert_eq!(keybed_as(&o), Some(Some((PORT_DIN, 1))), "a KEYS keyboard: the MPC's keys go to aux");
    assert_eq!(zone_at(&o, 0).unwrap().port, Some(PORT_KEYS), "KB plays the main sound (its notes count as the keys')");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.keybed_aux && v.keybed_auto);
    assert!(!rig::sounds::Global::load(&d.join("sounds")).keybed_aux, "an automatic swap is not the player's pick");
    // A swap while KB stays holds, and is not saved.
    b.command(Cmd::KeybedAux, &mut h, &mut o);
    assert_eq!(keybed_as(&o), Some(None));
    assert!(!rig::sounds::Global::load(&d.join("sounds")).keybed_aux);
    // Unplugged: back to the player's pick (main); plugged in again: aux again.
    let mut t = live::ports::PortTable::new(true, true);
    t.update(&[live::ports::Found { name: "KB".into(), dev: "hw:3,0".into(), input: true, output: false }]);
    t.update(&[]);
    b.set_ports(t.ports.clone(), &mut o);
    assert_eq!(keybed_as(&o), Some(None));
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().keybed_auto);
    b.set_ports(usb_ports(), &mut o);
    assert_eq!(keybed_as(&o), Some(Some((PORT_DIN, 1))), "the swap was forgotten when KB went");
}

fn roles_of(o: &Rec, port: u8) -> Option<(bool, bool, bool, bool)> {
    o.render.iter().rev().find_map(|c| match c {
        ToRender::PortRoles { port: p, keys, pedals, controller, clock, .. } if *p == port => Some((*keys, *pedals, *controller, *clock)),
        _ => None,
    })
}

fn shape_of(o: &Rec, port: u8) -> Option<(rig::midi::Shape, bool)> {
    o.render.iter().rev().find_map(|c| match c {
        ToRender::PortRoles { port: p, shape, mapped, .. } if *p == port => Some((*shape, *mapped)),
        _ => None,
    })
}

#[test]
fn a_device_profile_shapes_its_keys_pedal_and_clock_and_is_saved_with_its_roles() {
    let d = tmp("profile");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    b.command(Cmd::MidiRole { device: "KB".into(), role: "keys".into() }, &mut h, &mut o);
    // An 88-key keyboard an octave down, with a fixed touch and a reversed switch pedal.
    b.command(Cmd::DeviceShape { device: "KB".into(), field: "transpose".into(), delta: -12 }, &mut h, &mut o);
    b.command(Cmd::DeviceShape { device: "KB".into(), field: "touch_set".into(), delta: 3 }, &mut h, &mut o);
    b.command(Cmd::DeviceShape { device: "KB".into(), field: "sustain_invert".into(), delta: 0 }, &mut h, &mut o);
    b.command(Cmd::DeviceShape { device: "KB".into(), field: "half_damper".into(), delta: 0 }, &mut h, &mut o);
    let (sh, mapped) = shape_of(&o, kb).unwrap();
    assert_eq!(sh, rig::midi::Shape { transpose: -12, touch: rig::midi::Touch::Fixed, sustain_invert: true, half_damper: false, transport: true, keys: 0 });
    assert!(!mapped);
    assert_eq!(roles_of(&o, kb), Some((true, false, true, false)), "the roles stay");
    // A drum machine on DIN gets the clock without start and stop.
    b.command(Cmd::DeviceShape { device: "MIDI".into(), field: "transport".into(), delta: 0 }, &mut h, &mut o);
    assert!(!shape_of(&o, live::zone::PORT_DIN).unwrap().0.transport);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.midi_devices.iter().find(|x| x.name == "KB").unwrap().shape.transpose, -12);
    // Saved by name, with the roles.
    let g = rig::sounds::Global::load(&d.join("sounds"));
    let k = g.midi_roles.iter().find(|r| r.name == "KB").unwrap();
    assert!(k.roles.contains(&rig::midi::Role::Keys) && k.shape.transpose == -12);
    // Splits learned from the big keyboard: its keys arrive as the keybed's do.
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    b.command(Cmd::LearnZone, &mut h, &mut o);
    b.surface(FromRender::Key(40), &mut h, &mut o);
    b.surface(FromRender::Key(70), &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.layers[0].lo, v.layers[0].hi), (40, 70));
}

#[test]
fn a_learned_control_moves_the_set_and_rides_a_level() {
    let d = tmp("controls");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    // Tap NEXT STEP, press a pad: learned, by its press.
    b.command(Cmd::MapLearn { device: "KB".into(), target: "next_step".into() }, &mut h, &mut o);
    assert!(shape_of(&o, kb).unwrap().1, "the device's notes go up while it learns");
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().midi_devices.iter().find(|x| x.name == "KB").unwrap().learning, "next_step");
    let start = b.position();
    b.surface(FromRender::PortCc { port: kb, msg: [0x99, 36, 100] }, &mut h, &mut o);
    assert_eq!(b.position(), start, "learning does not also move");
    b.surface(FromRender::PortCc { port: kb, msg: [0x89, 36, 0] }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let k = v.midi_devices.iter().find(|x| x.name == "KB").unwrap();
    assert!(k.learning.is_empty());
    assert_eq!((k.maps[0].control.as_str(), k.maps[0].target.as_str()), ("Note 36 · ch 10", "Next step"));
    assert!(shape_of(&o, kb).unwrap().1);
    // Each press moves once; the release and another pad do nothing.
    b.surface(FromRender::PortCc { port: kb, msg: [0x99, 36, 90] }, &mut h, &mut o);
    let one = b.position();
    assert_ne!(one, start);
    b.surface(FromRender::PortCc { port: kb, msg: [0x89, 36, 0] }, &mut h, &mut o);
    b.surface(FromRender::PortCc { port: kb, msg: [0x99, 37, 90] }, &mut h, &mut o);
    assert_eq!(b.position(), one);
    // A fader on sound 1's level: 100 is 0 dB, the bottom -40 dB.
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    b.command(Cmd::MapLearn { device: "KB".into(), target: "level1".into() }, &mut h, &mut o);
    b.surface(FromRender::PortCc { port: kb, msg: [0xB0, 7, 50] }, &mut h, &mut o);
    b.surface(FromRender::PortCc { port: kb, msg: [0xB0, 7, 100] }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].level_db, 0.0);
    b.surface(FromRender::PortCc { port: kb, msg: [0xB0, 7, 0] }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].level_db, -40.0);
    // Saved by device name; forgotten one by one.
    let g = rig::sounds::Global::load(&d.join("sounds"));
    assert_eq!(g.midi_roles.iter().find(|r| r.name == "KB").unwrap().maps.len(), 2);
    b.command(Cmd::MapRemove { device: "KB".into(), row: 0 }, &mut h, &mut o);
    b.command(Cmd::MapRemove { device: "KB".into(), row: 0 }, &mut h, &mut o);
    assert!(!shape_of(&o, kb).unwrap().1, "nothing learned: its notes stay in the render thread");
}

#[test]
fn devices_get_roles_saved_by_name_and_the_aux_keyboard_is_one_of_them() {
    let d = tmp("roles");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    assert_eq!(roles_of(&o, kb), Some((false, false, true, false)), "a USB keyboard starts as a controller");
    assert_eq!(roles_of(&o, live::zone::PORT_DIN), Some((false, false, false, true)), "DIN gets the clock");
    let dev = |v: &rig::proto::View, n: &str| v.midi_devices.iter().find(|x| x.name == n).unwrap().roles.clone();
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(dev(&v, "MIDI"), vec!["aux", "sound", "clock"]);
    assert_eq!(dev(&v, "Synth"), vec!["sound"]);
    // The keyboard plays what the MPC keys play; a pedal box is never both.
    b.command(Cmd::MidiRole { device: "KB".into(), role: "keys".into() }, &mut h, &mut o);
    assert_eq!(roles_of(&o, kb), Some((true, false, true, false)));
    b.command(Cmd::MidiRole { device: "KB".into(), role: "pedals".into() }, &mut h, &mut o);
    assert_eq!(roles_of(&o, kb), Some((false, true, true, false)));
    // Aux moves the aux keyboard to that device.
    b.command(Cmd::MidiRole { device: "KB".into(), role: "aux".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(dev(&v, "KB"), vec!["aux", "pedals", "controller"]);
    assert_eq!(dev(&v, "MIDI"), vec!["sound", "clock"]);
    assert_eq!(v.aux_device, "KB");
    // Saved: a new start knows them before the device is seen again.
    let g = rig::sounds::Global::load(&d.join("sounds"));
    assert_eq!(g.aux_device, "KB");
    assert!(g.midi_roles.iter().any(|r| r.name == "KB" && r.roles.contains(&rig::midi::Role::Pedals)));
    // An output role on a device with only an input does nothing.
    b.command(Cmd::MidiRole { device: "KB".into(), role: "clock".into() }, &mut h, &mut o);
    assert_eq!(roles_of(&o, kb).unwrap().3, false);
}

#[test]
fn the_rig_shows_activity_and_what_a_step_misses_and_a_device_can_be_silenced() {
    let d = tmp("rigpage");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id as usize;
    let mut rx = [0u32; live::midiout::MAX_PORTS];
    rx[kb] = (0xB0 << 16 | 64 << 8 | 127) + 1;
    b.set_port_activity(&rx, &[false; live::midiout::MAX_PORTS]);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let k = v.midi_devices.iter().find(|x| x.name == "KB").unwrap();
    assert!(k.rx && !k.tx && k.last == "CC 64 = 127 · ch 1");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let k = v.midi_devices.iter().find(|x| x.name == "KB").unwrap();
    assert!(!k.rx && k.last == "CC 64 = 127 · ch 1", "the lamp goes out, the last message stays");
    // A sound on a device that is not plugged in shows on the status bar.
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().midi_missing.is_empty(), "added on Synth, which is plugged in");
    b.set_ports(live::ports::PortTable::new(true, true).ports, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().midi_missing, vec!["Synth".to_string()]);
    b.set_ports(usb_ports(), &mut o);
    // Panic on one device: notes off on its 16 channels, nowhere else.
    o.usb.clear();
    b.command(Cmd::MidiPanic { device: "Synth".into() }, &mut h, &mut o);
    let synth = usb_ports().iter().find(|p| p.name == "Synth").unwrap().id;
    assert_eq!(o.usb.len(), 48);
    assert!(o.usb.iter().all(|(p, m)| *p == synth && m[0] & 0xF0 == 0xB0));
}

#[test]
fn qlink_ticks_follow_the_speed_of_the_turn() {
    let d = tmp("accel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    // The first tick after a rest is a careful one: a fine step, to land on an exact value.
    b.surface(FromRender::Knob { knob: 1, delta: 1 }, &mut h, &mut o);
    assert!((h.params[&s][0] - 0.50075).abs() < 1e-5, "{}", h.params[&s][0]);
    // A quick run of ticks picks up speed: more than a whole step each by the end.
    for _ in 0..15 {
        b.surface(FromRender::Knob { knob: 1, delta: 1 }, &mut h, &mut o);
    }
    let after_run = h.params[&s][0];
    assert!(after_run > 0.50075 + 10.0 * 0.005, "{after_run}");
    // The surface's own fast counts: a whole step a tick, as before.
    for _ in 0..10 {
        b.surface(FromRender::Knob { knob: 1, delta: 3 }, &mut h, &mut o);
    }
    assert!((h.params[&s][0] - after_run - 30.0 * 0.005).abs() < 1e-4, "{}", h.params[&s][0]);
    // SHIFT: a twentieth of a step, however fast.
    b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: true }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 2, delta: 4 }, &mut h, &mut o);
    b.surface(FromRender::Button { button: engine::controls::Button::Shift, down: false }, &mut h, &mut o);
    assert!((h.params[&s][1] - 0.501).abs() < 1e-5, "{}", h.params[&s][1]);
    // A turn from the screen is not timed: a whole step a tick.
    b.command(Cmd::Knob { knob: 3, delta: 1 }, &mut h, &mut o);
    assert!((h.params[&s][2] - 0.505).abs() < 1e-5, "{}", h.params[&s][2]);
}

#[test]
fn a_stepped_parameter_moves_up_as_well_as_down() {
    // Seen 2026-12-10 on OB-Xd's Patch (128 values): a tick is less than one of its steps, so
    // each nudge up rounded back to where it was, and only turns down moved.
    let d = tmp("stepped");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    h.stepped.insert(1, 127.0);
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    h.params.get_mut(&s).unwrap()[1] = 20.0 / 127.0;
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    let at = |h: &FakeHosts| (h.params[&s][1] * 127.0).round() as i32;
    let slow = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, d: i8, n: usize| {
        for _ in 0..n {
            b.surface(FromRender::Knob { knob: 2, delta: d }, h, o);
            std::thread::sleep(std::time::Duration::from_millis(90));
        }
    };
    // A careful turn up: the first value takes a few ticks (its step is not known yet)...
    let mut n = 0;
    while at(&h) == 20 && n < 10 {
        slow(&mut b, &mut h, &mut o, 1, 1);
        n += 1;
    }
    assert_eq!(at(&h), 21, "it moved up, after {n} ticks");
    // ...then one value every three ticks.
    slow(&mut b, &mut h, &mut o, 1, 6);
    assert_eq!(at(&h), 23);
    // Back down, as carefully: three ticks a value too, not one value a tick.
    slow(&mut b, &mut h, &mut o, -1, 3);
    assert_eq!(at(&h), 22);
    // A fast spin (counts of 3) moves a value a message.
    for _ in 0..20 {
        b.surface(FromRender::Knob { knob: 2, delta: 3 }, &mut h, &mut o);
    }
    assert_eq!(at(&h), 42);
}

#[test]
fn a_double_tap_brings_a_centred_parameter_back() {
    let d = tmp("reset");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "A".into() }, &mut h, &mut o);
    let s = *h.slots.keys().next().unwrap();
    let mut names: Vec<String> = (0..6).map(|i| format!("P{i}")).collect();
    names[0] = "Pan".into();
    names[1] = "Cutoff".into();
    h.names.insert(s, names);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 60 }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 2, delta: 60 }, &mut h, &mut o);
    assert!((h.params[&s][0] - 0.8).abs() < 1e-4);
    // Q1's dial tapped twice: the pan is in the middle again.
    b.command(Cmd::ResetKnob { knob: 1 }, &mut h, &mut o);
    assert_eq!(h.params[&s][0], 0.5);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.message, "Pan back to centre");
    // A cutoff has no middle to go back to: it stays, and says so.
    b.command(Cmd::ResetKnob { knob: 2 }, &mut h, &mut o);
    assert!((h.params[&s][1] - 0.8).abs() < 1e-4);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.message, "Cutoff has no centre to go back to");
    // By its index, as a panel's knob sends it.
    b.surface(FromRender::Knob { knob: 1, delta: -40 }, &mut h, &mut o);
    b.command(Cmd::ResetParam { param: 0 }, &mut h, &mut o);
    assert_eq!(h.params[&s][0], 0.5);
    // A tap on a Q-Link that has nothing: nothing happens.
    b.command(Cmd::ResetKnob { knob: 9 }, &mut h, &mut o);
}

#[test]
fn arp_tap_adds_an_arp_hold_turns_its_rate_and_the_screen_edits_it() {
    use engine::controls::Button;
    let d = tmp("arp");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let last_arp = |o: &Rec| o.render.iter().rev().find_map(|c| if let ToRender::Arp { arp, .. } = c { Some(*arp) } else { None });
    assert!(last_arp(&o).flatten().is_none(), "no arp until asked");
    // A tap: the selected sound gets an arp, on.
    b.surface(FromRender::Button { button: Button::Arp, down: true }, &mut h, &mut o);
    b.surface(FromRender::Button { button: Button::Arp, down: false }, &mut h, &mut o);
    let s = last_arp(&o).flatten().expect("arp sent to the render thread");
    assert!(s.on);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].arp.as_ref().map(|a| a.rate), Some(rig::arp::Rate::Sixteenth));
    // Held, Q1 is the rate; letting go after a turn leaves it on.
    b.surface(FromRender::Button { button: Button::Arp, down: true }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().arp_held);
    b.surface(FromRender::Knob { knob: 1, delta: -3 }, &mut h, &mut o);
    b.surface(FromRender::Button { button: Button::Arp, down: false }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let a = v.layers[0].arp.clone().unwrap();
    assert!(a.on && !v.arp_held);
    assert_eq!(a.rate, rig::arp::Rate::EighthT);
    // The screen: mode, a lane step, then gone again.
    b.command(Cmd::ArpEdit { field: "mode".into(), delta: 1 }, &mut h, &mut o);
    b.command(Cmd::ArpEdit { field: "step:2:kind".into(), delta: 1 }, &mut h, &mut o);
    let a = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].arp.clone().unwrap();
    assert_eq!((a.mode, a.lane[2].kind), (rig::arp::Mode::Down, rig::arp::Kind::Rest));
    b.command(Cmd::ArpEdit { field: "remove".into(), delta: 1 }, &mut h, &mut o);
    assert!(last_arp(&o).flatten().is_none());
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].arp.is_none());
}

#[test]
fn an_arp_pattern_and_a_midi_figure_fill_the_lane() {
    let d = tmp("arp-lib");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    // A pattern on a sound without an arp gives it one.
    let gate = rig::arp_lib::PATTERNS.iter().position(|p| p.name == "Trance gate").unwrap();
    b.command(Cmd::ArpEdit { field: "pattern".into(), delta: gate as i32 }, &mut h, &mut o);
    let a = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].arp.clone().unwrap();
    assert_eq!(a.mode, rig::arp::Mode::Chord);
    // A MIDI file in the midi folder: drums on one track, a 1-3-2-4 figure on the other.
    let midi = d.join("sounds").parent().unwrap().join("midi");
    std::fs::create_dir_all(&midi).unwrap();
    let note = |track, key, start| rig::smf::Note { track, channel: 0, key, vel: 100, start, len: 12 };
    let mut notes: Vec<_> = [60u8, 67, 64, 72].iter().enumerate().map(|(i, &k)| note(0, k, i as u32 * 24)).collect();
    notes.sort_by_key(|n| n.start);
    std::fs::write(midi.join("figure.mid"), rig::smf::write(96, 125.0, &notes)).unwrap();
    b.command(Cmd::ArpEdit { field: "midi_list".into(), delta: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.arp_midi.files, vec!["figure.mid".to_string()]);
    // One track: picking the file makes the lane at once.
    b.command(Cmd::ArpEdit { field: "midi_file".into(), delta: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let a = v.layers[0].arp.clone().unwrap();
    assert_eq!(a.rate, rig::arp::Rate::Sixteenth);
    assert_eq!(a.lane.len(), 16);
    assert_eq!(a.lane[1].pick, rig::arp::Pick::Held(3));
    assert_eq!(a.lane[3].octave, 1);
    assert_eq!(v.arp_midi.file, Some(0));
}

/// The render messages of the sequencer since `from`.
fn seq_msgs(o: &Rec, from: usize) -> Vec<ToRender> {
    o.render[from..].iter().copied().filter(|c| matches!(c, ToRender::Parts { .. } | ToRender::PartSlots(_) | ToRender::PartsCue(_) | ToRender::PartsPlay { .. } | ToRender::PartsStop { .. } | ToRender::PartMute { .. })).collect()
}

/// A MIDI file in the midi folder with a section for each of s1's steps.
fn verse_chorus_file(d: &Path) {
    let midi = d.join("midi");
    std::fs::create_dir_all(&midi).unwrap();
    let note = |key, start| rig::smf::Note { track: 0, channel: 0, key, vel: 100, start, len: 240 };
    let bar = 4 * 480;
    let notes = [note(40, 0), note(40, 480), note(45, bar), note(45, bar + 480)];
    std::fs::write(midi.join("song.mid"), rig::smf::write_with_markers(480, 120.0, &notes, &[(0, "Verse"), (bar, "Chorus")])).unwrap();
}

#[test]
fn the_sequencer_stays_out_of_the_way_until_it_is_on() {
    use engine::controls::Button;
    let d = tmp("seq-off");
    verse_chorus_file(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.parts.is_none() && !v.sequencer, "no PARTS tab by default");
    let n = o.render.len();
    b.surface(FromRender::Button { button: Button::Play, down: true }, &mut h, &mut o);
    b.surface(FromRender::Button { button: Button::Stop, down: true }, &mut h, &mut o);
    assert!(seq_msgs(&o, n).is_empty(), "PLAY and STOP do what they did");
    assert!(o.render[n..].contains(&ToRender::Panic), "STOP is still Panic");
}

#[test]
fn imported_parts_follow_the_steps_and_play_stop_and_mute() {
    use engine::controls::Button;
    let d = tmp("seq-on");
    verse_chorus_file(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let slot = o.last_current().unwrap().trailing_zeros() as u8;
    b.command(Cmd::Sequencer { on: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let pv = v.parts.expect("the PARTS tab, empty");
    assert!(pv.lanes.is_empty());

    // Import: one part, a clip per step from the markers, into the step's only layer.
    b.command(Cmd::PartsFiles, &mut h, &mut o);
    let pv = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().parts.unwrap();
    assert_eq!(pv.files, vec!["song.mid".to_string()]);
    let n = o.render.len();
    b.command(Cmd::PartsImport { file: 0 }, &mut h, &mut o);
    let msgs = seq_msgs(&o, n);
    let addr = msgs.iter().find_map(|m| if let ToRender::Parts { addr, .. } = m { Some(*addr) } else { None }).expect("parts sent");
    assert_ne!(addr, 0);
    // SAFETY: the test plays the render loop: it takes the box back once.
    let parts = unsafe { live::parts::from_addr(addr) };
    assert_eq!(parts.list.len(), 1);
    assert_eq!(parts.list[0].clips.len(), 2, "Verse and Chorus");
    let mut want = [live::parts::NO_SLOT; 8];
    want[0] = slot;
    assert!(msgs.contains(&ToRender::PartSlots(want)), "{msgs:?}");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.message.contains("sections for Verse, Chorus"), "{}", v.message);
    let lane = &v.parts.unwrap().lanes[0];
    assert_eq!((lane.target.as_str(), lane.state.as_str(), lane.clips), (v.layers[0].name.as_str(), "stopped", 2));

    // PLAY in a Free song: from bar 1 now, with the verse's clip.
    let n = o.render.len();
    b.surface(FromRender::Button { button: Button::Play, down: true }, &mut h, &mut o);
    let mut clips = [-2i16; 8];
    clips[0] = 0;
    assert!(seq_msgs(&o, n).contains(&ToRender::PartsPlay { clips, count_in: 0 }));

    // The next step cues the chorus clip (the render thread lands it on the bar).
    let n = o.render.len();
    b.surface(FromRender::Next, &mut h, &mut o);
    let mut cue = [-1i16; 8];
    cue[0] = 1;
    assert!(seq_msgs(&o, n).contains(&ToRender::PartsCue(cue)), "{:?}", seq_msgs(&o, n));

    // A mute from the tab.
    let n = o.render.len();
    b.command(Cmd::PartMute { part: 0 }, &mut h, &mut o);
    assert_eq!(seq_msgs(&o, n), vec![ToRender::PartMute { part: 0, mute: true }]);

    // STOP: at the bar, and again: now. Not a panic.
    let n = o.render.len();
    b.surface(FromRender::Button { button: Button::Stop, down: true }, &mut h, &mut o);
    b.surface(FromRender::Button { button: Button::Stop, down: true }, &mut h, &mut o);
    assert_eq!(seq_msgs(&o, n), vec![ToRender::PartsStop { now: false }, ToRender::PartsStop { now: true }]);
    assert!(!o.render[n..].contains(&ToRender::Panic));

    // A Grid song: PLAY START counts in a bar first (the song's count-in).
    b.command(Cmd::ArpEdit { field: "timing".into(), delta: 1 }, &mut h, &mut o);
    let n = o.render.len();
    b.surface(FromRender::Button { button: Button::PlayStart, down: true }, &mut h, &mut o);
    assert!(seq_msgs(&o, n).contains(&ToRender::PartsPlay { clips, count_in: 1 }), "{:?}", seq_msgs(&o, n));

    // Another song: the parts stop and go.
    let n = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let msgs = seq_msgs(&o, n);
    assert!(msgs.contains(&ToRender::PartsStop { now: true }) && msgs.contains(&ToRender::Parts { addr: 0, transpose: 0 }), "{msgs:?}");

    // The parts are saved with the song.
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.command(Cmd::Save, &mut h, &mut o);
    let back = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    assert_eq!(back.parts.list.len(), 1);
}

#[test]
fn follow_pc_learns_a_program_per_step_and_then_moves_the_set_to_it() {
    let d = tmp("follow-pc");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let here = b.position();
    b.command(Cmd::PatchAdd, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().patches[0].learning);
    // Bank 1 then program 5 on channel 2 from the keyboard: learned with its bank.
    b.surface(FromRender::PortProgram { port: kb, msg: [0xB1, 0, 1] }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC1, 4, 0] }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.patches.len(), 1);
    assert!(!v.patches[0].learning && v.patches[0].here);
    assert_eq!(v.patches[0].label, "PC 5 · bank 1/– · KB ch 2");
    // Off: a program changes nothing. On: it moves the set there.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC1, 4, 0] }, &mut h, &mut o);
    assert_ne!(b.position(), here);
    b.command(Cmd::FollowPc { on: true }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC1, 4, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), here, "the bank sent earlier still counts");
    // Another bank, channel or device does not answer it.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xB1, 0, 2] }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC1, 4, 0] }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: live::zone::PORT_DIN, msg: [0xC1, 4, 0] }, &mut h, &mut o);
    assert_ne!(b.position(), here);
    // Saved with the rig; a second add on the same step learns its row again.
    let g = rig::sounds::Global::load(&d.join("sounds"));
    assert!(g.follow_pc && g.patches.len() == 1 && g.patches[0].program == Some(4));
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    b.command(Cmd::PatchAdd, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().patches.len(), 1);
    b.command(Cmd::PatchRemove { row: 0 }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().patches.is_empty());
}

#[test]
fn while_help_is_open_controls_explain_themselves_and_the_keys_still_play() {
    use engine::controls::Button;
    let d = tmp("help");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.surface(FromRender::Next, &mut h, &mut o);
    let here = Position { song: 0, step: 1 };
    assert_eq!(b.position(), here);
    b.command(Cmd::Help { on: true }, &mut h, &mut o);
    // − explains itself instead of going back; so does a pad.
    b.surface(FromRender::Button { button: Button::Minus, down: true }, &mut h, &mut o);
    assert_eq!(b.position(), here);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.screen, "help:Minus");
    let seq = v.screen_seq;
    b.surface(FromRender::Pad { pad: 1, velocity: 90 }, &mut h, &mut o);
    assert_eq!(b.position(), here);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.screen, "help:pad:1");
    assert_ne!(v.screen_seq, seq);
    // The wheel steps through the help; a Q-Link touch is explained.
    b.surface(FromRender::Wheel(-3), &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().screen, "help:wheel:-1");
    b.surface(FromRender::KnobTouch { knob: 2, down: true }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().screen, "help:qlink:2");
    // + and the footswitch (both arrive as Next) still move the set: help never takes the
    // stage away.
    b.surface(FromRender::Next, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 1, step: 0 });
    // Closed, − acts again.
    b.command(Cmd::Help { on: false }, &mut h, &mut o);
    b.surface(FromRender::Button { button: Button::Minus, down: true }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 0 });
    // A screen that reconnects has no help open.
    b.command(Cmd::Help { on: true }, &mut h, &mut o);
    b.command(Cmd::Hello, &mut h, &mut o);
    b.surface(FromRender::Pad { pad: 2, velocity: 90 }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 1 });
}

#[test]
fn track_mute_held_makes_the_pads_parts_pads_and_next_seq_held_vamps() {
    use engine::controls::Button;
    let d = tmp("seq-pads");
    verse_chorus_file(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Sequencer { on: true }, &mut h, &mut o);
    b.command(Cmd::PartsFiles, &mut h, &mut o);
    b.command(Cmd::PartsImport { file: 0 }, &mut h, &mut o);
    let btn = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, button, down| b.surface(FromRender::Button { button, down }, h, o);
    let pad = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, pad, velocity| b.surface(FromRender::Pad { pad, velocity }, h, o);
    btn(&mut b, &mut h, &mut o, Button::Play, true);
    let pos = b.position();

    // Held: pad 1 mutes part 1 (not a step jump), SHIFT + pad 9 keeps that as variation A.
    btn(&mut b, &mut h, &mut o, Button::TrackMute, true);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().parts.unwrap().held);
    let n = o.render.len();
    pad(&mut b, &mut h, &mut o, 1, 100);
    assert_eq!(seq_msgs(&o, n), vec![ToRender::PartMute { part: 0, mute: true }]);
    assert_eq!(b.position(), pos, "not a step pad while TRACK MUTE is held");
    btn(&mut b, &mut h, &mut o, Button::Shift, true);
    pad(&mut b, &mut h, &mut o, 9, 100);
    btn(&mut b, &mut h, &mut o, Button::Shift, false);
    // Unmute, then variation A brings the mute back.
    pad(&mut b, &mut h, &mut o, 1, 100);
    let n = o.render.len();
    pad(&mut b, &mut h, &mut o, 9, 100);
    assert_eq!(seq_msgs(&o, n), vec![ToRender::PartMute { part: 0, mute: true }]);
    let pv = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().parts.unwrap();
    assert_eq!((pv.variations[0], pv.variation), (1, 0));
    // Fill while pad 13 is down.
    pad(&mut b, &mut h, &mut o, 13, 100);
    assert!(o.render.contains(&ToRender::PartsFill(true)));
    pad(&mut b, &mut h, &mut o, 13, 0);
    assert_eq!(o.render.iter().rev().find(|m| matches!(m, ToRender::PartsFill(_))), Some(&ToRender::PartsFill(false)));
    // Pads were used: letting go is not TRACK MUTE's mute.
    let mutes_before = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].mute;
    btn(&mut b, &mut h, &mut o, Button::TrackMute, false);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].mute, mutes_before);
    assert!(!v.parts.unwrap().held);
    // A pad now is a step pad again.
    pad(&mut b, &mut h, &mut o, 2, 100);
    assert_eq!(b.position().step, 1);

    // NEXT SEQ held while the parts play: vamp, not the setlist.
    btn(&mut b, &mut h, &mut o, Button::NextSeq, true);
    assert!(o.render.contains(&ToRender::PartsVamp(true)));
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().parts.unwrap().vamp);
    btn(&mut b, &mut h, &mut o, Button::NextSeq, false);
    assert_eq!(o.render.iter().rev().find(|m| matches!(m, ToRender::PartsVamp(_))), Some(&ToRender::PartsVamp(false)));
}

#[test]
fn the_help_key_shows_by_default_and_hiding_it_is_kept() {
    let d = tmp("help-key");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().hide_help);
    b.command(Cmd::HelpKey { on: false }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().hide_help);
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().hide_help, "kept with the global settings");
}

// ---------------------------------------------------------------- simple mode's Play page

fn press(b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, button: engine::controls::Button) {
    b.surface(FromRender::Button { button, down: true }, h, o);
    b.surface(FromRender::Button { button, down: false }, h, o);
}

#[test]
fn simple_mode_and_the_notes_view_per_song_are_kept() {
    let d = tmp("simple-kept");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::Simple { on: true }, &mut h, &mut o);
        b.command(Cmd::Notes { on: true }, &mut h, &mut o);
        let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
        assert!(v.simple && v.notes);
        b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
        let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
        assert!(!v.notes, "another song keeps its own view");
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.simple, "simple mode is a saved setting");
    assert!(v.notes, "song 1 opens on its chords again");
}

#[test]
fn main_on_play_swaps_sounds_and_chords() {
    let d = tmp("simple-main");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Screen { name: "play".into() }, &mut h, &mut o);
    press(&mut b, &mut h, &mut o, engine::controls::Button::Main);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().notes);
    press(&mut b, &mut h, &mut o, engine::controls::Button::Main);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().notes);
}

#[test]
fn on_play_pads_pick_and_switch_sounds_and_q4_is_the_level() {
    let d = tmp("simple-pads");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "play".into() }, &mut h, &mut o);

    b.surface(FromRender::Pad { pad: 1, velocity: 100 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.selected, 0, "pad 1 picks the first sound");
    assert_eq!((v.section, v.page), (0, 0), "its first page on Q1-Q3");

    b.surface(FromRender::Pad { pad: 10, velocity: 100 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[1].mute, "pad 10 switches the second sound off");
    assert_eq!(v.selected, 0, "without picking it");
    let pad = |o: &Rec, i: u8| o.leds.iter().rev().find_map(|l| if let Led::Pad { index, rgb } = l { (*index == i).then_some(*rgb) } else { None }).unwrap();
    assert_eq!(pad(&o, 9), [12, 0, 0], "its on/off pad shows it off");
    assert_eq!(pad(&o, 8), rig::proto::LAYER_RGB[0], "the first sound's lit: it plays");

    let before = v.layers[0].level_db;
    b.surface(FromRender::Knob { knob: 4, delta: -4 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[0].level_db < before - 1.0, "Q4 turns the picked sound's level down: {}", v.layers[0].level_db);

    let slot = o.last_current().unwrap().trailing_zeros() as usize;
    let p0 = h.params[&slot][0];
    b.surface(FromRender::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    let moved = h.params.values().any(|p| (p[0] - p0).abs() > 1e-4);
    assert!(moved, "Q1 turns the first parameter of the page");
}

#[test]
fn the_play_wheel_browses_and_a_push_loads() {
    let d = tmp("simple-wheel");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "play".into() }, &mut h, &mut o);
    let slot = o.last_current().unwrap().trailing_zeros() as usize;
    let was = h.programs[&slot];

    b.surface(FromRender::Wheel(1), &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(h.programs[&slot], was, "a turn alone loads nothing: a nudge on stage changes nothing");
    assert_eq!(v.browse.as_deref(), Some("B"), "the preset turned to, by name");

    press(&mut b, &mut h, &mut o, engine::controls::Button::WheelPush);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(h.programs[&slot], (was + 1) % 3, "the push loads it");
    assert!(v.browse.is_none());
}

#[test]
fn a_dragged_sound_moves_with_its_slot_and_the_selection_follows() {
    let d = tmp("move-layer");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    for p in ["Piano", "Organ", "Synth"] {
        b.command(Cmd::AddLayer { plugin: p.into() }, &mut h, &mut o);
    }
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 3);
    let hosts = h.programs.len();

    b.command(Cmd::MoveLayer { from: 0, to: 2 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let names: Vec<&str> = v.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Organ", "Synth", "Piano"]);
    assert_eq!(v.selected, 2, "the picked sound stays picked");
    assert_eq!(h.programs.len(), hosts, "the sounds keep playing on their slots: nothing new starts");

    b.command(Cmd::RenameLayer { layer: 2, name: "  Ballad keys ".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[2].name, "Ballad keys");
    b.command(Cmd::RenameLayer { layer: 2, name: "".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[2].name, "Piano", "an empty name is the plugin's again");

    // Kept: the song reads back in the new order.
    b.command(Cmd::Save, &mut h, &mut o);
    let mut b2 = brain(&d);
    let (mut h2, mut o2) = (FakeHosts::default(), Rec::default());
    b2.start(&mut h2, &mut o2);
    let v = b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap();
    let names: Vec<&str> = v.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Organ", "Synth", "Piano"]);
}

#[test]
fn the_play_fx_row_moves_the_lit_sounds_sends_together() {
    let d = tmp("play-fx");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    b.command(Cmd::LayerMute { layer: 2 }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "play".into() }, &mut h, &mut o);
    b.command(Cmd::PlayFx { on: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.play_fx);
    let names: Vec<&str> = v.knobs.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["Reverb", "Delay", "Decay", "Time"]);
    assert_eq!(v.knobs[0].display, "Off", "a clean step has its reverb off");

    b.surface(FromRender::Knob { knob: 1, delta: 20 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[0].sends[0] > 0.1 && (v.layers[0].sends[0] - v.layers[1].sends[0]).abs() < 1e-4, "both lit sounds move together: {:?}", v.layers.iter().map(|l| l.sends.clone()).collect::<Vec<_>>());
    assert_eq!(v.layers[2].sends[0], 0.0, "the sound that's off stays out of it");
    assert!(v.reverb_on, "sending to the reverb switched it on");
    assert_ne!(v.knobs[0].display, "Off");

    b.surface(FromRender::Knob { knob: 1, delta: -100 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.reverb_on, "all the way down: off again");

    b.surface(FromRender::Pad { pad: 1, velocity: 100 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.play_fx, "picking a sound closes the FX row");
}

#[test]
fn on_play_a_device_sound_turns_its_panels_hero_knobs() {
    let d = tmp("play-hero");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Stage Synth".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "play".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let names: Vec<String> = v.knobs.iter().take(3).map(|k| k.name.clone()).collect();
    assert_eq!(names, ["Cutoff", "Resonance", "Osc Ctrl"]);

    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.s4.is_none(), "the Sound page doesn't open on Play's hero knobs");
}

/// Seen 2026-12-10: on Domino and Shallow (no sounds of their own) a white noise swept, because
/// the next song's sounds, loaded ahead, sat in the mix at full level before their step played.
#[test]
fn a_sound_loaded_ahead_for_the_next_song_is_not_heard_until_its_step_plays() {
    let d = tmp("ahead-quiet");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
        b.save_all(&mut h);
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o); // song 0, nothing of its own; song 1's piano is loaded ahead
    let ahead = *h.slots.keys().next().expect("the next song's piano is loaded");
    assert_eq!(o.last_current(), Some(0));
    assert_eq!(last_gain(&o, ahead), Some(0.0), "{:?}", o.render);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, ahead), Some(1.0), "heard once its step plays");
}

#[test]
fn a_sound_the_set_moved_away_from_rings_out_then_goes_quiet() {
    let d = tmp("left-quiet");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(1.0), "its tail rings out");
    b.quiet_idle(&mut o, Instant::now() + Duration::from_secs(2));
    assert_eq!(last_gain(&o, piano), Some(1.0), "still ringing");
    b.quiet_idle(&mut o, Instant::now() + live::brain::TIDY_QUIET + Duration::from_secs(1));
    assert_eq!(last_gain(&o, piano), Some(0.0), "{:?}", o.render.iter().rev().take(6).collect::<Vec<_>>());
}

/// Ours (review 2026-12-13): a chord held over a song change (keys or the sustain pedal) rings
/// on the old sound for as long as it is held; only after it is let go does `TIDY_QUIET` start.
#[test]
fn a_sound_still_held_after_a_song_change_stays_in_the_mix() {
    let d = tmp("left-held");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.surface(FromRender::Held(1 << piano), &mut h, &mut o);
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    let t0 = Instant::now();
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 3);
    assert_eq!(last_gain(&o, piano), Some(1.0), "held for long: still heard");
    b.surface(FromRender::Held(0), &mut h, &mut o);
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 3 + Duration::from_secs(2));
    assert_eq!(last_gain(&o, piano), Some(1.0), "let go: its tail rings out");
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 4 + Duration::from_secs(2));
    assert_eq!(last_gain(&o, piano), Some(0.0), "then it goes quiet");
}

/// Seen 2026-12-13 (owner): You Give Love A Bad Name's JE-8086 arp kept running into the next
/// songs and PANIC did not stop it: the plugin's own latched arp ignores all notes off and all
/// sound off, and a sound the set left rings out for `TIDY_QUIET`. PANIC now also takes every
/// sound the step does not play off the mix at once; it comes back when a step plays it.
#[test]
fn panic_silences_at_once_a_sound_the_set_moved_away_from() {
    let d = tmp("panic-left");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let organ = o.last_current().unwrap().trailing_zeros() as usize;
    assert_eq!(last_gain(&o, piano), Some(1.0), "its tail rings out");
    b.command(Cmd::Panic, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(0.0), "panic takes it off the mix");
    assert_ne!(last_gain(&o, organ), Some(0.0), "the step's own sound keeps its level");
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(1.0), "heard again once its step plays");
}

/// Ours (review 2026-12-13): ERASE is PANIC on the hardware, so it also takes the sounds the
/// step does not play off the mix at once, as the screen's PANIC does.
#[test]
fn erase_silences_at_once_a_sound_the_set_moved_away_from() {
    let d = tmp("erase-left");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    let organ = o.last_current().unwrap().trailing_zeros() as usize;
    assert_eq!(last_gain(&o, piano), Some(1.0), "its tail rings out");
    b.surface(FromRender::Button { button: engine::controls::Button::Erase, down: true }, &mut h, &mut o);
    b.surface(FromRender::Button { button: engine::controls::Button::Erase, down: false }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(0.0), "ERASE takes it off the mix");
    assert_ne!(last_gain(&o, organ), Some(0.0), "the step's own sound keeps its level");
}

/// Seen 2026-12-10 (owner): the Mixer's meters stayed dark on some strips. The engine measured a
/// slot after its level, and a sound with its own chain plays at level 0 into that chain. Peaks
/// handed to the view are now taken before the level: a strip shows its sound at its level, and
/// a sound with its own chain shows the chain's output.
#[test]
fn every_mixer_strip_meters_its_sound_own_chain_or_not() {
    let d = tmp("strip-meters");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Level { delta_db: -6.0 }, &mut h, &mut o);
    let mut peaks = vec![0.0f32; 64];
    peaks[piano] = 1.0; // before its level
    let v = b.take_view(&h, &peaks, 0.0, 0.0, true).unwrap();
    assert!((v.layers[0].peak - 10f32.powf(-6.0 / 20.0)).abs() < 1e-4, "{}", v.layers[0].peak);
    b.command(Cmd::Insert, &mut h, &mut o);
    let rack = rack_slots(&o)[0].0 as usize;
    peaks[piano] = 0.9;
    peaks[rack] = 0.3; // the chain's output, the sound's level already in it
    let v = b.take_view(&h, &peaks, 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].peak, 0.3);
    b.command(Cmd::Mute, &mut h, &mut o);
    peaks[rack] = 0.0;
    let v = b.take_view(&h, &peaks, 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].peak, 0.0, "a muted sound sends nothing into its chain");
}

fn raw_stats(period_us: u32, slots: &[(usize, u32, u32, u64)], core_us: &[(usize, u32)]) -> live::brain::RawStats {
    let mut r = live::brain::RawStats { block: 64, period_us, slots: vec![Default::default(); live::brain::SLOTS], core_us: vec![0; 8], cpu_ticks: Vec::new(), mem: Some((880, 33)) };
    for &(s, cpu, peak, faults) in slots {
        r.slots[s] = live::brain::RawSlot { cpu: Some(cpu), peak_us: peak, p99_us: peak / 2, faults: Some(faults), rss_mb: Some(480), woke: None };
    }
    for &(c, us) in core_us {
        r.core_us[c] = us;
    }
    r
}

#[test]
fn the_engine_stats_sheet_shows_each_host_against_the_period_while_it_is_open() {
    let d = tmp("engine-stats");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let t0 = Instant::now();
    h.stats = Some(raw_stats(1451, &[(0, 4, 2902, 10)], &[(4, 2902)]));
    b.stats_tick(&h, t0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.engine_stats.is_none(), "nothing while the sheet is closed");

    b.command(Cmd::EngineStats { open: true }, &mut h, &mut o);
    b.stats_tick(&h, t0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let st = v.engine_stats.expect("the sheet is open");
    assert_eq!((st.block, st.period_us, st.mem_available_mb), (64, 1451, Some(880)));
    let host = &st.hosts[0];
    assert_eq!((host.slot, host.cpu, host.playing), (0, Some(4), true));
    assert_eq!((host.peak_pct, host.p99_pct, host.worst_minute_pct), (200, 100, 200), "twice the period: that block was missed");
    assert_eq!(st.cores.len(), 1);
    assert_eq!((st.cores[0].cpu, st.cores[0].hosts, st.cores[0].playing, st.cores[0].busiest_pct), (4, 1, 1, 200));

    // A second later the host is calm and has missed blocks; the minute keeps the worst.
    let mut missed = [0u64; live::brain::SLOTS];
    missed[0] = 7;
    b.set_late(&missed, &missed, t0 + Duration::from_secs(1));
    h.stats = Some(raw_stats(1451, &[(0, 4, 300, 25)], &[(4, 300)]));
    b.stats_tick(&h, t0 + Duration::from_millis(500));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.engine_stats.unwrap().hosts[0].peak_pct, 200, "not rebuilt before a second has passed");
    b.stats_tick(&h, t0 + Duration::from_secs(1));
    let st = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().engine_stats.unwrap();
    let host = &st.hosts[0];
    assert_eq!((host.peak_pct, host.worst_minute_pct), (21, 200));
    assert_eq!((host.late, host.late_minute, host.faults_minute), (7, 7, 15));
    assert_eq!(st.cores[0].worst_minute_pct, 200);

    // Past the minute the old look is gone.
    b.stats_tick(&h, t0 + Duration::from_secs(62));
    let st = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().engine_stats.unwrap();
    assert_eq!((st.hosts[0].worst_minute_pct, st.hosts[0].late_minute), (21, 0));

    b.command(Cmd::EngineStats { open: false }, &mut h, &mut o);
    b.stats_tick(&h, t0 + Duration::from_secs(63));
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().engine_stats.is_none());
}

/// Seen 2026-12-10 on the unit: the stats sheet named the device plugins "Slot 1", "Slot 2".
#[test]
fn the_engine_stats_sheet_names_a_device_by_its_plugin() {
    let d = tmp("engine-stats-devices");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let slots: Vec<usize> = h.slots.keys().copied().collect();
    assert!(!slots.is_empty(), "the devices start with the show");
    let raw: Vec<(usize, u32, u32, u64)> = slots.iter().map(|&s| (s, 4, 100, 0)).collect();
    h.stats = Some(raw_stats(1451, &raw, &[]));
    b.command(Cmd::EngineStats { open: true }, &mut h, &mut o);
    b.stats_tick(&h, Instant::now());
    let st = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().engine_stats.unwrap();
    assert_eq!(st.hosts.len(), slots.len());
    for host in &st.hosts {
        assert!(!host.name.starts_with("Slot"), "{:?}", st.hosts.iter().map(|x| &x.name).collect::<Vec<_>>());
    }
}

/// A brain on a set whose first song is in E minor.
fn brain_in_key(dir: &Path, key: Option<&str>) -> Brain {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let mut s = set();
    if let Entry::Song(song) = &mut s.entries[0] {
        song.key = key.map(Into::into);
    }
    Brain::new(Paths { sounds: dir.join("sounds"), plugins, set: dir.join("setlist.json") }, s, Position::start())
}

fn any_last_zone(o: &Rec) -> Option<Zone> {
    o.render.iter().rev().find_map(|c| if let ToRender::Zone { zone, .. } = c { Some(*zone) } else { None })
}

#[test]
fn a_scale_lock_follows_the_songs_key_and_comes_off_again() {
    let d = tmp("scalelock");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_in_key(&d, Some("Em"));
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    assert!(!any_last_zone(&o).unwrap().snap.is_on(), "a new sound plays every key");
    b.command(Cmd::ScaleEdit { field: "add".into(), delta: 1 }, &mut h, &mut o);
    let z = any_last_zone(&o).unwrap();
    assert_eq!(z.snap.allowed, rig::harmony::Scale::Minor.mask(4), "E natural minor");
    assert_eq!(z.apply([0x90, 63, 100]).map(|m| m[1]), Some(64), "D# plays E");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].lock, "E minor");
    b.command(Cmd::ScaleEdit { field: "white_keys".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(any_last_zone(&o).unwrap().apply([0x90, 60, 100]).map(|m| m[1]), Some(64), "C plays the tonic E");
    b.command(Cmd::ScaleEdit { field: "remove".into(), delta: 1 }, &mut h, &mut o);
    assert!(!any_last_zone(&o).unwrap().snap.is_on());
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].scale.is_none());
}

#[test]
fn a_song_without_a_key_locks_to_a_key_of_its_own() {
    let d = tmp("scalelock-nokey");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_in_key(&d, None);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::ScaleEdit { field: "add".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(any_last_zone(&o).unwrap().snap.allowed, rig::harmony::Scale::Major.mask(0), "C major");
    b.command(Cmd::ScaleEdit { field: "tonic".into(), delta: 2 }, &mut h, &mut o);
    b.command(Cmd::ScaleEdit { field: "minor".into(), delta: 1 }, &mut h, &mut o);
    assert_eq!(any_last_zone(&o).unwrap().snap.allowed, rig::harmony::Scale::Minor.mask(2), "D minor");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].lock, "D minor");
}

#[test]
fn detection_names_the_chord_held_and_the_key_heard() {
    let d = tmp("chords");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_in_key(&d, None);
    b.start(&mut h, &mut o);
    let mut k = live::zone::KeysDown::default();
    for n in [57, 60, 64] {
        k.note([0x90, n, 100]);
    }
    b.set_keys_down(k.bits());
    b.harmony_tick(&mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().chord, "", "detection is off by default");
    b.command(Cmd::ChordDetect { on: true }, &mut h, &mut o);
    b.harmony_tick(&mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().chord, "Am");
    // The keys go up: the chord stays on the screen.
    b.set_keys_down([0, 0]);
    b.harmony_tick(&mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().chord, "Am");
    // Notes played in G: I IV V I, a few times.
    for _ in 0..4 {
        for chord in [[43, 59, 62, 67], [48, 60, 64, 67], [50, 57, 62, 66], [43, 59, 62, 67]] {
            for n in chord {
                b.surface(FromRender::Key(n), &mut h, &mut o);
            }
        }
    }
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().heard_key, "G");
}

#[test]
fn a_chord_locked_lead_plays_the_chord_the_left_hand_holds() {
    let d = tmp("chordlock");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_in_key(&d, Some("C"));
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Lead".into() }, &mut h, &mut o);
    b.command(Cmd::ScaleEdit { field: "add".into(), delta: 1 }, &mut h, &mut o);
    b.command(Cmd::ScaleEdit { field: "mode".into(), delta: 1 }, &mut h, &mut o);
    // The lead takes keys 60 and up (set as a file would have it).
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].scale.unwrap().mode, rig::harmony::LockMode::Chord);
    assert_eq!(any_last_zone(&o).unwrap().snap.allowed, rig::harmony::Scale::Major.mask(0), "no chord held yet: the scale");
    // A minor held: the whole keyboard is the lead, so its own keys make no chord.
    let mut k = live::zone::KeysDown::default();
    for n in [57, 60, 64] {
        k.note([0x90, n, 100]);
    }
    b.set_keys_down(k.bits());
    b.harmony_tick(&mut o);
    assert_eq!(any_last_zone(&o).unwrap().snap.allowed, rig::harmony::Scale::Major.mask(0), "the lead's own keys");
    // The lead from C4 up: the left hand's A minor below it is the chord.
    b.command(Cmd::Zone { lo: 60, hi: 127 }, &mut h, &mut o);
    let mut k = live::zone::KeysDown::default();
    for n in [45, 48, 52] {
        k.note([0x90, n, 100]);
    }
    k.note([0x90, 72, 100]);
    b.set_keys_down(k.bits());
    b.harmony_tick(&mut o);
    let z = any_last_zone(&o).unwrap();
    assert_eq!(z.snap.allowed, 1 << 9 | 1 | 1 << 4, "A C E");
    assert_eq!(z.apply([0x90, 74, 100]).map(|m| m[1]), Some(76), "D is between C and E: up, with no note played before");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].lock, "Am chord");
}

fn last_transport_bpm(o: &Rec) -> Option<f64> {
    o.render.iter().rev().find_map(|c| if let ToRender::Transport { bpm, .. } = c { Some(*bpm) } else { None })
}

#[test]
fn a_step_follows_midi_clock_in_and_holds_when_it_stops() {
    // Ours (2026-12-11): tempo per step; MIDI clock in is one of the sources.
    use live::brain::FollowInput;
    let d = tmp("follow-clock");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let s = h.tempos.last().unwrap().0;
    let t0 = Instant::now();
    let tick = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, clock: Option<f64>, ms: u64| b.follow_tick(FollowInput { clock, ..Default::default() }, h, o, t0 + Duration::from_millis(ms));
    tick(&mut b, &mut h, &mut o, Some(128.0), 0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.step_tempo.as_str(), v.follow.as_str()), ("song", ""), "a step plays the song's tempo until set");
    assert!(!b.listening());

    b.command(Cmd::TempoSource { source: "midi_clock".into() }, &mut h, &mut o);
    b.command(Cmd::StepTempo { mode: "follow".into() }, &mut h, &mut o);
    assert!(!b.listening(), "MIDI clock needs no line in");
    tick(&mut b, &mut h, &mut o, Some(128.0), 8);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.step_tempo.as_str(), v.follow.as_str(), v.tempo_followed), ("follow", "lock", 128.0));
    assert_eq!(last_transport_bpm(&o), Some(128.0), "the transport (arps, parts) plays it");
    assert_eq!(h.tempos.last(), Some(&(s, 128.0)), "and the plugins' delays");

    // The clock stops: the tempo goes on.
    tick(&mut b, &mut h, &mut o, None, 16);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.follow.as_str(), v.tempo_followed), ("hold", 128.0));

    // The next step inherits it; set back to Song, the song's tempo (120) again.
    b.command(Cmd::Next, &mut h, &mut o);
    tick(&mut b, &mut h, &mut o, Some(130.0), 24);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().tempo_followed, 130.0);
    b.command(Cmd::StepTempo { mode: "song".into() }, &mut h, &mut o);
    tick(&mut b, &mut h, &mut o, Some(130.0), 32);
    b.command(Cmd::Prev, &mut h, &mut o);
    tick(&mut b, &mut h, &mut o, Some(130.0), 40);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().step_tempo, "follow", "the verse still follows");

    // Saved with the song; the source with the settings.
    b.tick(&mut h, Instant::now() + Duration::from_secs(3));
    let file = std::fs::read_dir(d.join("sounds")).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("\"follow\""))).expect("the song's file keeps the step tempo");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"c\": \"song\"") || text.contains("\"c\":\"song\""), "{text}");
    let mut b2 = brain(&d);
    b2.start(&mut h, &mut o);
    assert_eq!(b2.take_view(&h, &[], 0.0, 0.0, true).map(|v| v.tempo_source), Some("midi_clock".into()));
}

#[test]
fn a_step_follows_the_drummer_on_the_line_in_and_moves_onto_the_beat() {
    // Ours (2026-12-11): the drummer on the line in, the song's tempo (120) as the prior.
    use live::brain::FollowInput;
    let d = tmp("follow-line");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::StepTempo { mode: "follow".into() }, &mut h, &mut o);
    assert!(b.listening());
    // A click track at 126 BPM, decimated (11 025 Hz), on the left only.
    let fs = 44_100.0 / live::beat::DECIMATE as f64;
    let spb = fs * 60.0 / 126.0;
    let mut seed = 1u32;
    let audio: Vec<f32> = (0..(fs * 12.0) as usize)
        .map(|i| {
            let into = (i as f64 % spb) / fs;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            if into < 0.03 { n * (1.0 - into as f32 / 0.03) } else { 0.0 }
        })
        .collect();
    b.command(Cmd::TempoSource { source: "line_right".into() }, &mut h, &mut o);
    let t0 = Instant::now();
    let (mut count, mut sent) = (0u64, 0usize);
    let mut feed = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, from: usize, to: usize, beat: Option<f64>| {
        for chunk in audio[from..to].chunks(88) {
            let line: Vec<f32> = chunk.iter().flat_map(|&x| [x, 0.0]).collect();
            count += chunk.len() as u64;
            sent += 1;
            b.follow_tick(FollowInput { line: &line, count, beat, clock: None }, h, o, t0 + Duration::from_millis(sent as u64 * 8));
        }
    };
    let half = audio.len() / 2;
    feed(&mut b, &mut h, &mut o, 0, half, None);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().follow, "search", "the right channel is silent");
    b.command(Cmd::TempoSource { source: "line_left".into() }, &mut h, &mut o);
    feed(&mut b, &mut h, &mut o, 0, audio.len(), None);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.follow, "lock");
    assert!((v.tempo_followed - 126.0).abs() < 0.6, "{}", v.tempo_followed);
    assert!(last_transport_bpm(&o).is_some_and(|t| (t - 126.0).abs() < 0.6));
    // The transport a quarter beat off the drummer: nudged towards the beat, a little at a time.
    o.render.clear();
    feed(&mut b, &mut h, &mut o, audio.len() - (fs * 1.0) as usize, audio.len(), Some(1000.25));
    let nudges: Vec<f64> = o.render.iter().filter_map(|c| if let ToRender::TransportNudge { beats } = c { Some(*beats) } else { None }).collect();
    assert!(!nudges.is_empty() && nudges.iter().all(|n| n.abs() <= 0.02 + 1e-9), "{nudges:?}");

    // TAP TEMPO while following: the taps are the tempo now.
    for i in 0..4u64 {
        b.tap_tempo(t0 + Duration::from_millis(600 * i));
    }
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().tempo_followed, 100.0);
}

#[test]
fn a_song_added_during_the_gig_starts_with_the_sounds_playing() {
    let d = tmp("extra-seed");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let playing = o.last_current().unwrap();
    // A Jam goes in after s1, as the screen puts it there.
    let cache = setlist::Cache::new(d.join("setlist.json"));
    let mut s = set();
    let i = setlist::add_extra(&cache, &mut s, true, Some(0), Song::jam("Jam", "t1"), "x").unwrap();
    assert_eq!(i, 1);
    b.command(Cmd::ReloadSet, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(b.position().song, 1);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 1, "the Jam plays the piano that was playing");
    assert_eq!(o.last_current(), Some(playing), "on the same instance: nothing loads, no gap");

    // A planned song with no sounds stays empty, as before.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers.is_empty(), "s2 has no sounds of its own");
}

#[test]
fn brain_start_explicitly_syncs_keybed_octave_and_pad_role() {
    let d = tmp("start-sync");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert!(o.render.contains(&ToRender::KeybedOctave(0)), "start must sync KeybedOctave: {:?}", o.render);
    assert!(o.render.contains(&ToRender::Pads(0)), "start must sync PadRole: {:?}", o.render);
}

#[test]
fn built_in_delay_tracks_followed_tempo_and_nudges_recover_after_count_jump() {
    use live::brain::FollowInput;
    let d = tmp("follow-delay-sync");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::StepTempo { mode: "follow".into() }, &mut h, &mut o);
    b.command(Cmd::TempoSource { source: "midi_clock".into() }, &mut h, &mut o);
    // Turn delay on (default quarter note at song tempo 120 = 500 ms).
    b.command(Cmd::Fx { unit: 1, param: "on".into(), delta: 1.0 }, &mut h, &mut o);
    let last_delay_ms = |o: &Rec| {
        o.render.iter().rev().find_map(|c| match c {
            ToRender::Fx { delay_ms, .. } => Some(*delay_ms),
            _ => None,
        })
    };
    let d120 = last_delay_ms(&o).unwrap();
    o.render.clear();
    let t0 = Instant::now();
    // Follow MIDI clock at 150 BPM -> delay_ms should shorten proportionally (120 / 150 = 0.8x).
    b.follow_tick(FollowInput { clock: Some(150.0), ..Default::default() }, &mut h, &mut o, t0);
    let d150 = last_delay_ms(&o).expect("render_fx runs on followed tempo update");
    assert!((d150 - d120 * (120.0 / 150.0)).abs() < 1.0, "expected ~{}, got {d150}", d120 * 0.8);

    // Line-in beat nudging recovers cleanly after a count jump (e.g. brain restart / caught panic).
    b.command(Cmd::TempoSource { source: "line_left".into() }, &mut h, &mut o);
    let fs = 44_100.0 / live::beat::DECIMATE as f64;
    let spb = fs * 60.0 / 126.0;
    let mut seed = 1u32;
    let audio: Vec<f32> = (0..(fs * 10.0) as usize)
        .map(|i| {
            let into = (i as f64 % spb) / fs;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
            if into < 0.03 { n * (1.0 - into as f32 / 0.03) } else { 0.0 }
        })
        .collect();
    // Simulate engine already at dec_count = 50_000 when a new brain starts (no sync_follow called).
    let mut count = 50_000u64;
    let mut sent = 0usize;
    for chunk in audio.chunks(88) {
        let line: Vec<f32> = chunk.iter().flat_map(|&x| [x, 0.0]).collect();
        count += chunk.len() as u64;
        sent += 1;
        b.follow_tick(FollowInput { line: &line, count, beat: Some(1000.25), clock: None }, &mut h, &mut o, t0 + Duration::from_millis(sent as u64 * 8));
    }
    let nudges: Vec<f64> = o.render.iter().filter_map(|c| if let ToRender::TransportNudge { beats } = c { Some(*beats) } else { None }).collect();
    assert!(!nudges.is_empty(), "beat nudging must recover after a count jump");
}

#[test]
fn give_racks_retries_set_state_when_host_call_fails() {
    let d = tmp("rack-retry");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    let rack_slot = rack_slots(&o)[0].0 as usize;
    // Edit rack 0 on song 0 so song 0 and song 1 hold different rack states.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::EditRack { rack: 0 }, &mut h, &mut o);
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    // Move to song 1 (which has clean rack state).
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);

    // Move back to song 0 while the rack host is unreachable (loading): SetState fails.
    h.loading.insert(rack_slot);
    h.set_states.clear();
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert!(!h.set_states.contains(&rack_slot), "SetState could not succeed while loading");

    // Once the rack host is reachable again, re-applying song 0 must retry SetState!
    h.loading.remove(&rack_slot);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert!(h.set_states.contains(&rack_slot), "give_racks must retry SetState after earlier failure");
}

/// A rack host that was still loading when its step was applied (Live OS just started, or the
/// host restarted) gets the step's rack as soon as it is up, not only at the next step change.
#[test]
fn a_rack_still_loading_gets_its_steps_units_once_it_is_up() {
    let d = tmp("rack-up");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    let rack_slot = rack_slots(&o)[0].0 as usize;
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::EditRack { rack: 0 }, &mut h, &mut o);
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    let song0_rack = h.params[&rack_slot].clone();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_ne!(h.params[&rack_slot], song0_rack, "song 1's rack is clean");

    // Back to song 0 while the rack host is still loading: the hand-over fails.
    h.loading.insert(rack_slot);
    h.set_states.clear();
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert!(!h.set_states.contains(&rack_slot));

    // The host comes up; no step change follows.
    h.loading.remove(&rack_slot);
    b.poll_hosts(&mut h);
    assert!(h.set_states.contains(&rack_slot), "the rack gets its step's units once its host is up");
    assert_eq!(h.params[&rack_slot], song0_rack);
}

/// A rack host that is up but refuses its step's units is not asked again on every pass of the
/// loop: it waits for the next step change.
#[test]
fn a_rack_that_refuses_its_units_is_not_asked_on_every_poll() {
    let d = tmp("rack-refuses");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    let rack_slot = rack_slots(&o)[0].0 as usize;
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::EditRack { rack: 0 }, &mut h, &mut o);
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);

    // Loading at the move, then up but refusing: one more try when it is up, not one a poll.
    h.loading.insert(rack_slot);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    h.loading.remove(&rack_slot);
    h.refuse_state.insert(rack_slot);
    h.set_states.clear();
    for _ in 0..5 {
        b.poll_hosts(&mut h);
    }
    assert_eq!(h.set_states.iter().filter(|&&s| s == rack_slot).count(), 1, "one try once it is up");
}

/// An Open MPC package's folder: `plugin.json` with its kind, and a library.
fn install_plugin(dir: &Path, folder: &str, kind: &str) {
    let plug = dir.join("plugins").join(folder);
    std::fs::create_dir_all(&plug).unwrap();
    std::fs::write(plug.join("plugin.json"), format!(r#"{{"name": "{folder}", "kind": "{kind}", "numInputs": 2}}"#)).unwrap();
    std::fs::write(plug.join("p.so"), b"").unwrap();
}

const CHORUS: &str = "Acme - VST - Chorus";
const DRIVE: &str = "Acme - VST - Drive";

/// The slots that take a bus as their audio in, by the order they were started, with the bus.
fn fx_inputs(o: &Rec) -> Vec<(usize, usize)> {
    let mut v: Vec<(usize, usize)> = Vec::new();
    for (s, b) in rack_slots(o) {
        if !v.iter().any(|&(x, _)| x == s as usize) {
            v.push((s as usize, b as usize));
        }
    }
    v
}

#[test]
fn effect_plugins_are_offered_as_fx_not_as_instruments() {
    let d = tmp("fx-offer");
    install_plugin(&d, CHORUS, "effect");
    install_plugin(&d, "Acme - VST - Synth", "instrument");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.plugins, vec!["Acme - VST - Synth".to_string()], "an effect is no instrument");
    assert_eq!(v.effects, vec![CHORUS.to_string()]);
    assert!(!v.has_rack_plugin);
}

#[test]
fn a_sound_plays_through_its_fx_plugins_in_order_and_saves_them() {
    let d = tmp("fx-chain");
    install_plugin(&d, CHORUS, "effect");
    install_plugin(&d, DRIVE, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Level { delta_db: -6.0 }, &mut h, &mut o);
    b.command(Cmd::Send { unit: 0, delta: 0.5 }, &mut h, &mut o);
    let g = 10f32.powf(-6.0 / 20.0);

    b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    b.command(Cmd::AddFx { plugin: DRIVE.into() }, &mut h, &mut o);
    let hosts = fx_inputs(&o);
    assert_eq!(hosts.len(), 2, "one host per effect");
    let ((chorus, b1), (drive, b2)) = (hosts[0], hosts[1]);
    assert!(h.slots[&chorus].0.ends_with(CHORUS));
    assert_eq!((h.light[&chorus], h.light[&drive], h.light[&piano]), (true, true, false), "effects are light hosts, the piano is not");
    assert!(b1 >= 8 && b2 >= 8 && b1 != b2, "the chain buses, after the units' and the racks'");
    // Piano -> Chorus -> Drive -> the mix and the sends.
    assert_eq!(last_gain(&o, piano), Some(0.0));
    assert!((last_sends(&o, piano).unwrap()[b1] - g).abs() < 1e-6, "the first effect gets the sound at its level");
    assert_eq!(last_gain(&o, chorus), Some(0.0));
    assert_eq!(last_sends(&o, chorus).unwrap()[b2], 1.0);
    assert_eq!(last_gain(&o, drive), Some(1.0));
    assert_eq!(last_sends(&o, drive).unwrap()[0], 0.5, "the last effect has the sound's reverb send");
    let strips = o.render.iter().rev().find_map(|c| if let ToRender::UsbStrips(s) = c { Some(*s) } else { None }).unwrap();
    assert_eq!(strips[0] as usize, drive, "the sound's mixer strip is what comes out of its last effect");

    // The Sound page edits the effect just added: its knobs turn it, not the piano.
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.editing_fx, Some(1));
    assert_eq!(v.layers[0].fx_plugins.iter().map(|p| p.plugin.as_str()).collect::<Vec<_>>(), vec![CHORUS, DRIVE]);
    let before = h.params[&piano].clone();
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&piano], before);
    assert!(h.params[&drive][0] > 0.5);
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let fx = saved.steps.values().flat_map(|s| &s.layers).map(|l| l.fx_plugins.clone()).find(|f| !f.is_empty()).expect("saved with the sound");
    assert_eq!(fx.len(), 2);
    assert!(fx[1].state.params[0].1 > 0.5, "the effect's settings are the sound's");

    // Bypassed, the sound goes around the chorus straight into the drive.
    b.command(Cmd::BypassFx { index: 0 }, &mut h, &mut o);
    assert!((last_sends(&o, piano).unwrap()[b2] - g).abs() < 1e-6);
    assert_eq!(last_sends(&o, piano).unwrap()[b1], 0.0);
    assert_eq!(last_gain(&o, chorus), Some(0.0));
    assert_eq!(last_sends(&o, chorus).unwrap(), [0.0; live::brain::SENDS]);
    assert!(h.slots.contains_key(&chorus), "still loaded, so it is back at once");
    b.command(Cmd::BypassFx { index: 0 }, &mut h, &mut o);

    // Moved, the same hosts play in the other order: nothing reloads.
    let started = fx_inputs(&o).len();
    b.command(Cmd::MoveFx { index: 1, delta: -1 }, &mut h, &mut o);
    assert_eq!(fx_inputs(&o).len(), started);
    assert!((last_sends(&o, piano).unwrap()[b2] - g).abs() < 1e-6, "drive first now");
    assert_eq!(last_sends(&o, drive).unwrap()[b1], 1.0);
    assert_eq!(last_gain(&o, chorus), Some(1.0));

    // Without them it plays straight to the mix again and the hosts stop.
    b.command(Cmd::RemoveFx { index: 0 }, &mut h, &mut o);
    b.command(Cmd::RemoveFx { index: 0 }, &mut h, &mut o);
    assert!((last_gain(&o, piano).unwrap() - g).abs() < 1e-6);
    assert!((last_sends(&o, piano).unwrap()[0] - 0.5 * g).abs() < 1e-6, "its reverb send after its level again");
    assert!(!h.slots.contains_key(&chorus) && !h.slots.contains_key(&drive));
}

#[test]
fn a_sound_takes_three_fx_plugins_at_most_and_only_installed_effects() {
    let d = tmp("fx-limits");
    install_plugin(&d, CHORUS, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddFx { plugin: "Piano".into() }, &mut h, &mut o);
    assert!(fx_inputs(&o).is_empty(), "an instrument is not an effect");
    for _ in 0..4 {
        b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    }
    assert_eq!(fx_inputs(&o).len(), rig::sounds::MAX_FX_PLUGINS);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].fx_plugins.len(), rig::sounds::MAX_FX_PLUGINS);
    assert!(v.message.contains("at most"), "{}", v.message);
}

#[test]
fn a_shared_sound_keeps_its_fx_plugins_on_every_step_that_has_them() {
    let d = tmp("fx-steps");
    install_plugin(&d, CHORUS, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    let (chorus, bus) = fx_inputs(&o)[0];
    // The chorus step plays the same sound (no sounds of its own): through the same chorus.
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    assert_eq!(last_gain(&o, piano), Some(0.0));
    assert!(last_sends(&o, piano).unwrap()[bus] > 0.0);
    assert_eq!(last_gain(&o, chorus), Some(1.0));
    assert_eq!(fx_inputs(&o).len(), 1, "no second chorus");
    // A song far away lets it go; coming back starts it again with its settings.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert!(!h.slots.contains_key(&piano));
    assert!(!h.slots.contains_key(&chorus), "the effect goes with its sound");
}

#[test]
fn an_effects_preset_its_place_and_a_swap_keep_what_the_player_set() {
    let d = tmp("fx-keep");
    install_plugin(&d, CHORUS, "effect");
    install_plugin(&d, DRIVE, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let _ = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    // A later view still has the effects to pick from (the UI keeps the lists it had).
    b.command(Cmd::Level { delta_db: -1.0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, false).unwrap();
    assert!(v.lists_same || v.effects == vec![CHORUS.to_string(), DRIVE.to_string()]);
    install_plugin(&d, "Acme - VST - Echo", "effect");
    b.command(Cmd::Rescan, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, false).unwrap();
    assert!(!v.lists_same && v.effects.len() == 3, "a new effect is sent: {:?}", v.effects);

    b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    b.command(Cmd::AddFx { plugin: DRIVE.into() }, &mut h, &mut o);
    let (chorus, drive) = (fx_inputs(&o)[0].0, fx_inputs(&o)[1].0);
    // A preset picked on the wheel for the drive is the drive's settings in the song.
    b.command(Cmd::SetProgram { index: 2 }, &mut h, &mut o);
    b.rest_tick(&mut h, &mut o, std::time::Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(h.programs.get(&drive), Some(&2));
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let fx = saved.steps.values().flat_map(|s| &s.layers).map(|l| l.fx_plugins.clone()).find(|f| !f.is_empty()).unwrap();
    assert_eq!(fx[1].state.program, 2, "the preset is saved with the sound");

    // Editing the drive (place 1) while the chorus moves after it: the page stays on the drive.
    b.command(Cmd::MoveFx { index: 0, delta: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.editing_fx, Some(0));
    assert_eq!(v.layers[0].fx_plugins[0].plugin, DRIVE);
    let before = h.params[&chorus].clone();
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&chorus], before, "the chorus is not the one edited");

    // Another instrument for the sound keeps its effects.
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    b.command(Cmd::SetPlugin { plugin: "Organ".into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers[0].plugin, "Organ");
    assert_eq!(v.layers[0].fx_plugins.len(), 2, "SWAP keeps the sound's effects");
}

#[test]
fn on_an_mpc_without_keys_a_usb_keyboard_plays_the_sounds_at_once() {
    let d = tmp("keyless");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.set_keyless(true);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    assert_eq!(roles_of(&o, kb), Some((true, false, true, false)), "KEYS and a controller, nothing to set first");
    assert_eq!(roles_of(&o, live::zone::PORT_DIN), Some((false, false, false, true)), "DIN as on the Key 37");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.keybed_aux && !v.keybed_auto, "no MPC keys to send to aux");
    // The player's own pick still wins.
    b.command(Cmd::MidiRole { device: "KB".into(), role: "keys".into() }, &mut h, &mut o);
    assert_eq!(roles_of(&o, kb), Some((false, false, true, false)));
}

fn pad_role(o: &Rec) -> Option<u8> {
    o.render.iter().rev().find_map(|c| if let ToRender::Pads(r) = c { Some(*r) } else { None })
}

fn pad_rgb(o: &Rec, index: u8) -> Option<[u8; 3]> {
    o.leds.iter().rev().find_map(|l| if let Led::Pad { index: i, rgb } = l { (*i == index).then_some(*rgb) } else { None })
}

fn pad_layout(o: &Rec) -> Option<live::pads::PadLayout> {
    o.render.iter().rev().find_map(|c| if let ToRender::PadLayout(l) = c { Some(*l) } else { None })
}

#[test]
fn shift_16_levels_makes_the_pads_play_notes_as_mpc_os() {
    use engine::controls::Button;
    use live::pads::PadKind;
    let d = tmp("pads-notes");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let press = |b: &mut Brain, button, h: &mut FakeHosts, o: &mut Rec| {
        b.surface(FromRender::Button { button, down: true }, h, o);
        b.surface(FromRender::Button { button, down: false }, h, o);
    };
    let shift_16 = |b: &mut Brain, h: &mut FakeHosts, o: &mut Rec| {
        b.surface(FromRender::Button { button: Button::Shift, down: true }, h, o);
        b.surface(FromRender::Button { button: Button::Levels16, down: true }, h, o);
        b.surface(FromRender::Button { button: Button::Levels16, down: false }, h, o);
        b.surface(FromRender::Button { button: Button::Shift, down: false }, h, o);
    };
    assert_eq!(pad_role(&o), Some(0), "the pads start on steps on the Key 37");
    // SHIFT + 16 LEVELS (the Key 37's Notes): Chromatic, the PADS window opens, the keys stay.
    shift_16(&mut b, &mut h, &mut o);
    assert_eq!(pad_role(&o), Some(3), "the pads play notes");
    assert_eq!(pad_layout(&o).map(|l| l.kind), Some(PadKind::Chromatic));
    assert!(!levels16_lit(&o), "the keys did not swap to aux");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.screen, "pads", "the PADS window opens");
    assert!(v.message.contains("bank C"), "{}", v.message);
    assert!(v.pads.on && v.pads.kind == "Chromatic" && v.pads.root == "Song");
    assert_eq!(v.pads.names[4], live::brain::note_name(60), "pad 5 of bank C: middle C");
    // Bank C on C: pad 5 is middle C (60), lit in the sound's colour; pad 6 (C#) nearly dark.
    assert_eq!(pad_rgb(&o, 4), Some(rig::proto::LAYER_RGB[0]));
    assert_eq!(pad_rgb(&o, 5), Some([2, 2, 2]));
    // A pad held lights white, and goes back on its release.
    b.surface(FromRender::NotePad { pad: 6, down: true }, &mut h, &mut o);
    assert_eq!(pad_rgb(&o, 5), Some([127, 127, 127]));
    b.surface(FromRender::NotePad { pad: 6, down: false }, &mut h, &mut o);
    assert_eq!(pad_rgb(&o, 5), Some([2, 2, 2]));
    // BANK A: notes 24-39, the C on pad 1.
    press(&mut b, Button::BankA, &mut h, &mut o);
    assert_eq!(pad_rgb(&o, 0), Some(rig::proto::LAYER_RGB[0]));
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("bank A"));
    assert_eq!(pad_layout(&o).map(|l| l.bank), Some(0), "the bank goes to the render loop with the layout");
    // The Sound page keeps its pads and banks (sounds, sections); back on stage, notes again.
    press(&mut b, Button::Sounds, &mut h, &mut o);
    assert_eq!(pad_role(&o), Some(0));
    press(&mut b, Button::Main, &mut h, &mut o);
    assert_eq!(pad_role(&o), Some(3));
    // The PADS window: Chords 1-3-5-7 in D dorian, an octave up.
    let edit = |b: &mut Brain, field: &str, delta: i32, h: &mut FakeHosts, o: &mut Rec| b.command(Cmd::PadPerform { field: field.into(), delta }, h, o);
    edit(&mut b, "kind", 2, &mut h, &mut o);
    edit(&mut b, "chord", 1, &mut h, &mut o);
    edit(&mut b, "root", 3, &mut h, &mut o);
    while b.take_view(&h, &[], 0.0, 0.0, true).unwrap().pads.scale != "Dorian" {
        edit(&mut b, "scale", 1, &mut h, &mut o);
    }
    edit(&mut b, "octave", 1, &mut h, &mut o);
    let l = pad_layout(&o).unwrap();
    assert_eq!((l.kind, l.tonic, l.octave), (PadKind::Chords, 2, 1));
    assert_eq!(l.notes(0, 1).as_slice(), &[38, 41, 45, 48], "Dm7 on pad 1 of bank A");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.pads.chord.as_str(), v.pads.names[0].as_str()), ("1-3-5-7", "Dm7"));
    // Saved: a restart keeps the pads on notes, as set.
    let g = rig::sounds::Global::load(&d.join("sounds"));
    assert_eq!((g.pads_on, g.pads.kind, g.pads.root, g.pads.octave), (Some(true), PadKind::Chords, Some(2), 1));
    let mut o2 = Rec::default();
    brain(&d).start(&mut FakeHosts::default(), &mut o2);
    assert_eq!(pad_role(&o2), Some(3));
    assert_eq!(pad_layout(&o2).map(|l| l.kind), Some(PadKind::Chords));
    // SHIFT + 16 LEVELS again: back to steps, the window closes.
    shift_16(&mut b, &mut h, &mut o);
    assert_eq!(pad_role(&o), Some(0));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().screen, "pads-off");
    assert_eq!(rig::sounds::Global::load(&d.join("sounds")).pads_on, Some(false));
}

#[test]
fn note_pads_follow_the_songs_key() {
    use live::pads::PadKind;
    let d = tmp("pads-key");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_in_key(&d, Some("Em"));
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::PadPerform { field: "on".into(), delta: 1 }, &mut h, &mut o);
    b.command(Cmd::PadPerform { field: "kind".into(), delta: 1 }, &mut h, &mut o);
    let l = pad_layout(&o).unwrap();
    assert_eq!((l.kind, l.tonic), (PadKind::Notes, 4), "Notes in E minor");
    assert_eq!(l.notes(0, 1).first(), Some(28), "pad 1 of bank A: E0");
    assert_eq!(l.notes(0, 3).first(), Some(31), "the minor third");
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().message.contains("Notes in E minor"));
}

#[test]
fn an_mpc_without_keys_starts_with_the_pads_on_notes() {
    use live::pads::PadKind;
    let d = tmp("pads-keyless");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.set_pads_keyless(true);
    b.start(&mut h, &mut o);
    assert_eq!(pad_role(&o), Some(3));
    assert_eq!(pad_layout(&o).map(|l| l.kind), Some(PadKind::Chromatic));
    assert_eq!(rig::sounds::Global::load(&d.join("sounds")).pads_on, None, "nothing picked, nothing saved");
}

/// 2026-12-13: a step whose instruments need more than the three big cores can give, even spread
/// at best, shows a steady warning (a sound would miss blocks). Effects do not count: they run
/// beside the engine.
#[test]
fn a_step_whose_instruments_need_more_than_the_big_cores_warns_until_it_is_edited() {
    let d = tmp("too-heavy");
    install_plugin(&d, CHORUS, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    for _ in 0..4 {
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    }
    let sounds: Vec<usize> = (0..64).filter(|s| o.last_current().unwrap() >> s & 1 == 1).collect();
    assert_eq!(sounds.len(), 4);
    let t0 = Instant::now();
    // Each ~half a block: four of them on three cores put two on one core, ~97%.
    let half = |s: usize| (s, 4, 1400, 0);
    h.stats = Some(raw_stats(1451, &sounds.iter().map(|&s| half(s)).collect::<Vec<_>>(), &[]));
    b.stats_tick(&h, t0);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.step_heavy_pct >= 90, "too heavy: {}", v.step_heavy_pct);
    // Steady: the sounds going quiet does not take it away.
    h.stats = Some(raw_stats(1451, &[], &[]));
    for n in 1..30 {
        b.stats_tick(&h, t0 + Duration::from_secs(n));
    }
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().step_heavy_pct >= 90, "still shown");
    // An edit to the step takes it away until it is measured again.
    b.command(Cmd::Level { delta_db: -1.0 }, &mut h, &mut o);
    b.stats_tick(&h, t0 + Duration::from_secs(31));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().step_heavy_pct, 0);

    // A heavy effect does not make the step too heavy.
    b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    let fx = fx_inputs(&o)[0].0;
    let mut slots: Vec<(usize, u32, u32, u64)> = sounds.iter().take(2).map(|&s| (s, 4, 1400, 0)).collect();
    slots.push((fx, 7, 6000, 0));
    h.stats = Some(raw_stats(1451, &slots, &[]));
    b.stats_tick(&h, t0 + Duration::from_secs(40));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().step_heavy_pct, 0, "two half-block sounds fit; the effect is light");
}

#[test]
fn a_shared_send_plays_through_effect_plugins_without_a_rack_plugin() {
    let d = tmp("bus-fx");
    install_plugin(&d, CHORUS, "effect");
    install_plugin(&d, DRIVE, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    // Sends 3 and 4 are there for every player: the sound sends to send 3 (bus 2).
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.has_rack_plugin);
    assert_eq!(v.buses.len(), rig::sounds::BUSES);
    assert_eq!(v.layers[0].sends.len(), 2 + rig::sounds::BUSES);
    b.command(Cmd::Send { unit: 2, delta: 0.5 }, &mut h, &mut o);
    assert_eq!(last_sends(&o, piano).unwrap()[2], 0.5);

    // Send 3's board takes a chorus, then a drive: the chorus takes the send itself.
    b.command(Cmd::EditBus { bus: 0 }, &mut h, &mut o);
    b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    b.command(Cmd::AddFx { plugin: DRIVE.into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.board_bus, Some(0));
    assert_eq!(v.fx_pedals.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["Chorus", "Drive"]);
    assert!(v.fx_pedals[1].selected && v.fx_pedals[1].plugin == 1, "the one just added is edited");
    assert_eq!(v.buses[0].pedals.len(), 2);
    assert!(v.layers[0].fx_plugins.is_empty(), "the sound's own chain is untouched");
    let chorus = h.slots.iter().find(|(_, p)| p.0.ends_with(CHORUS)).map(|(s, _)| *s).unwrap();
    let drive = h.slots.iter().find(|(_, p)| p.0.ends_with(DRIVE)).map(|(s, _)| *s).unwrap();
    assert_eq!((h.light[&chorus], h.light[&drive]), (true, true), "a send's effects are light hosts");
    assert_eq!(last_input(&o, chorus as u8), Some(Some(2)), "the first effect listens to send 3");
    let into = last_sends(&o, chorus).unwrap();
    let drive_bus = into.iter().position(|&g| g == 1.0).expect("chorus into the drive");
    assert!(drive_bus >= 8);
    assert_eq!(last_input(&o, drive as u8), Some(Some(drive_bus as u8)));
    assert_eq!(last_gain(&o, chorus), Some(0.0));
    assert_eq!(last_gain(&o, drive), Some(1.0), "the last one into the mix");

    // Its knobs turn the drive, and its settings are the step's.
    let before = h.params[&piano].clone();
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!(h.params[&piano], before);
    assert!(h.params[&drive][0] > 0.5);
    // The return level is the last stage's gain.
    b.command(Cmd::BusReturn { bus: 0, delta_db: -6.0 }, &mut h, &mut o);
    assert!((last_gain(&o, drive).unwrap() - 10f32.powf(-6.0 / 20.0)).abs() < 1e-6);
    // The Mixer's meter for it: the last stage's peak at the return level.
    let mut peaks = vec![0.0; 64];
    peaks[drive] = 0.5;
    let v = b.take_view(&h, &peaks, 0.0, 0.0, true).unwrap();
    assert!((v.buses[0].peak - 0.5 * 10f32.powf(-6.0 / 20.0)).abs() < 1e-6, "{}", v.buses[0].peak);
    b.save_all(&mut h);
    let saved = rig::sounds::load(&d.join("sounds"), "s1", "Song s1").unwrap();
    let fx = saved.steps.values().map(|s| s.fx.clone()).find(|f| !f.bus_plugins.is_empty()).expect("saved with the step");
    assert_eq!(fx.bus_plugins[0].len(), 2);
    assert!(fx.bus_plugins[0][1].state.params[0].1 > 0.5);
    assert_eq!(fx.bus_db, vec![-6.0]);

    // The board alone: the Q-Links turn nothing (not the sound behind it).
    b.command(Cmd::BoardOverview, &mut h, &mut o);
    let (piano_before, drive_before) = (h.params[&piano].clone(), h.params[&drive].clone());
    b.command(Cmd::Knob { knob: 1, delta: 10 }, &mut h, &mut o);
    assert_eq!((&h.params[&piano], &h.params[&drive]), (&piano_before, &drive_before));
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().board_bus, Some(0));
    b.command(Cmd::EditFx { index: 1 }, &mut h, &mut o);

    // Bypassed, the send goes straight into the drive.
    b.command(Cmd::BypassFx { index: 0 }, &mut h, &mut o);
    assert_eq!(last_input(&o, drive as u8), Some(Some(2)));
    assert_eq!(last_gain(&o, chorus), Some(0.0));
    assert_eq!(last_sends(&o, chorus).unwrap(), [0.0; live::brain::SENDS]);
    b.command(Cmd::BypassFx { index: 0 }, &mut h, &mut o);

    // Another step without them: the hosts ring out their tails (BUS_TAIL); back again, they play.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert!(h.slots.contains_key(&chorus) && h.slots.contains_key(&drive), "still ringing out");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.values().filter(|p| p.0.ends_with(CHORUS) || p.0.ends_with(DRIVE)).count(), 2);

    // Selecting a sound shows its own board again.
    b.command(Cmd::EditBus { bus: 0 }, &mut h, &mut o);
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.board_bus, None);
    assert!(v.fx_pedals.is_empty());
}

#[test]
fn a_sounds_board_shows_its_units_then_its_effect_plugins() {
    let d = tmp("board");
    install_plugin(&d, CHORUS, "effect");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    // A unit picked on the board adds the sound's own chain.
    b.command(Cmd::EditUnit { unit: 0 }, &mut h, &mut o);
    b.command(Cmd::FxType { unit: 0, kind: 5 }, &mut h, &mut o);
    b.command(Cmd::AddFx { plugin: CHORUS.into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.fx_pedals.len(), 2, "{:?}", v.fx_pedals);
    assert_eq!((v.fx_pedals[0].unit, v.fx_pedals[0].plugin, v.fx_pedals[0].kind), (0, -1, 5));
    assert_eq!((v.fx_pedals[1].unit, v.fx_pedals[1].plugin), (-1, 0));
    assert!(v.fx_pedals[1].selected && !v.fx_pedals[0].selected);
    // Picking the unit again puts its knobs back on the Q-Links.
    b.command(Cmd::EditUnit { unit: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.editing_insert && v.editing_fx.is_none());
    assert!(v.fx_pedals[0].selected && !v.fx_pedals[1].selected);
    b.command(Cmd::BoardOverview, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.editing_insert && v.editing_fx.is_none() && v.fx_pedals.iter().all(|p| !p.selected));
    assert_eq!(v.fx_pedals.len(), 2, "the board stays");
}

#[test]
fn back_to_sound_leaves_a_shared_sends_board_on_a_step_without_sounds() {
    let d = tmp("bus-empty-step");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::EditBus { bus: 0 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().board_bus, Some(0));
    b.command(Cmd::SelectLayer { layer: 0 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().board_bus, None);
}

#[test]
fn a_saved_sounds_own_chain_shows_on_its_board_once_loaded() {
    let d = tmp("board-loaded");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::EditUnit { unit: 0 }, &mut h, &mut o);
    b.command(Cmd::FxType { unit: 0, kind: 5 }, &mut h, &mut o);
    b.save_all(&mut h);
    // Loaded again, its chain's units are on its board without touching them.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.poll_hosts(&mut h);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.fx_pedals.iter().map(|p| (p.unit, p.kind)).collect::<Vec<_>>(), vec![(0, 5)], "{:?}", v.fx_pedals);
}

fn silenced(o: &Rec, s: usize) -> bool {
    o.render.iter().any(|c| matches!(c, ToRender::Silence { slot } if *slot as usize == s))
}

/// Two songs whose pianos play only through rack 1 (a stage keyboard's imported reverb), each
/// with its own units there.
fn two_songs_through_rack_one(d: &Path) {
    let sounds = d.join("sounds");
    for (g, v) in [("s1", 0.1), ("s2", 0.9)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.racks_only = true;
        l.rack_sends = vec![1.0];
        l.state = PluginState { program: if g == "s1" { 1 } else { 2 }, ..Default::default() };
        let st = s.steps.entry(if g == "s1" { "v" } else { "x" }.into()).or_default();
        st.layers.push(l);
        st.fx.racks = vec![PluginState { params: vec![(0, v)], ..Default::default() }];
        rig::sounds::save(&sounds, &s).unwrap();
    }
}

/// Seen 16 Dec 2026 (owner: "the sound hangs on but changes, as if with other FX"): a piano
/// held over a song change kept sending into rack 1, which took the new song's units at once.
/// The rack the next song changes has a spare with those units ahead; at the change the spare
/// becomes the rack and the old host rings out with the held piano on a bus of its own, then
/// becomes the spare again.
#[test]
fn a_rack_rings_out_with_the_notes_held_over_a_song_change() {
    let d = tmp("racktail");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    two_songs_through_rack_one(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o); // s1's chorus plays its verse's sounds
    let piano = playing(&o)[0];
    let rack = rack_slots(&o).into_iter().find(|&(_, bus)| bus == 2).unwrap().0 as usize;
    b.tick(&mut h, Instant::now());
    assert!(!h.slots.iter().any(|(s, p)| *s != rack && p.1.params.first() == Some(&(0, 0.9))), "no spare while the move settles");
    b.tick(&mut h, Instant::now() + Duration::from_secs(5)); // once the move has settled
    let spare = *h.slots.iter().find(|(s, p)| **s != rack && p.1.params.first() == Some(&(0, 0.9))).expect("a spare rack with song 2's units").0;
    b.surface(FromRender::Held(1 << piano), &mut h, &mut o);
    let n = h.set_states.iter().filter(|&&s| s == rack).count();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.set_states.iter().filter(|&&s| s == rack).count(), n, "the old rack keeps its units");
    assert_eq!(last_input(&o, spare as u8), Some(Some(2)), "the spare plays send 3 now");
    let tail = last_input(&o, rack as u8).unwrap().expect("the old rack takes a bus of its own");
    assert_ne!(tail, 2);
    let sends = last_sends(&o, piano).unwrap();
    assert_eq!((sends[2], sends[tail as usize]), (0.0, 1.0), "the held piano sends into it");
    assert_eq!(last_gain(&o, rack), Some(1.0), "the tail returns straight into the mix");
    assert_eq!(last_sends(&o, rack), Some([0.0; live::brain::SENDS]), "into no other effect");
    b.quiet_idle(&mut o, Instant::now());
    assert_ne!(last_gain(&o, rack), Some(0.0), "not muted while it rings");
    // Let go: quiet for BUS_TAIL, then it is the spare again, off every bus.
    b.surface(FromRender::Held(0), &mut h, &mut o);
    let t0 = Instant::now();
    b.end_tails(&mut h, &mut o, t0);
    assert_eq!(last_input(&o, rack as u8), Some(Some(tail)), "still ringing out");
    b.end_tails(&mut h, &mut o, t0 + live::brain::BUS_TAIL + Duration::from_secs(1));
    assert_eq!(last_input(&o, rack as u8), Some(None), "done: no input");
    assert!(h.slots.contains_key(&rack), "kept as the spare");
    assert_eq!(last_sends(&o, piano), Some([0.0; live::brain::SENDS]), "the piano sends there no more");
    // Back to song 1 with a key held: the rack swaps again, nothing loads on the one playing.
    b.surface(FromRender::Held(1 << playing(&o)[0]), &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(5)); // once the move has settled
    let n = h.set_states.iter().filter(|&&s| s == spare).count();
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    assert_eq!(h.set_states.iter().filter(|&&s| s == spare).count(), n, "song 2's rack rings out as it is");
    assert_eq!(last_input(&o, rack as u8), Some(Some(2)), "the first host is rack 1 again");
}

/// Two songs whose pianos send to the step's reverb, each step with its own reverb.
fn two_songs_with_their_own_reverb(d: &Path) {
    let sounds = d.join("sounds");
    for (g, decay) in [("s1", 0.2), ("s2", 0.9)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new("Piano");
        l.sends = [0.5, 0.0];
        l.state = PluginState { program: if g == "s1" { 1 } else { 2 }, ..Default::default() }; // not one shared slot
        let st = s.steps.entry(if g == "s1" { "v" } else { "x" }.into()).or_default();
        st.layers.push(l);
        st.fx.reverb = true;
        st.fx.units.reverb_decay = decay;
        rig::sounds::save(&sounds, &s).unwrap();
    }
}

/// Seen 16 Dec 2026 (owner: "the reverb and delay have to be fixed too"): a sound held over a
/// change went on through the new step's reverb. The reverb playing rings out as it was, with
/// the held sound sent to it on a bus of its own; a spare one takes the new step.
#[test]
fn the_reverb_rings_out_with_the_notes_held_over_a_change() {
    let d = tmp("fxtail");
    two_songs_with_their_own_reverb(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.surface(FromRender::Held(1 << piano), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let after = &o.render[at..];
    let tail = after.iter().position(|c| matches!(c, ToRender::FxTail { swap: true, .. })).expect("the reverb rings out");
    let fx = after.iter().position(|c| matches!(c, ToRender::Fx { .. })).unwrap();
    assert!(tail < fx, "before the new step's reverb is set");
    let Some(ToRender::FxTail { reverb_bus: Some(bus), delay_bus: None, .. }) = after.get(tail).cloned() else { panic!("{:?}", after[tail]) };
    let sends = last_sends(&o, piano).unwrap();
    assert_eq!((sends[0], sends[bus as usize]), (0.0, 0.5), "the held piano sends to the old reverb only");
    // An own chain added while it rings takes another bus.
    let at = o.render.len();
    b.command(Cmd::Insert, &mut h, &mut o);
    let chain = o.render[at..].iter().find_map(|c| match c { ToRender::Input { bus: Some(x), .. } if *x as usize >= 4 => Some(*x), _ => None });
    assert!(chain.is_some_and(|c| c != bus), "{chain:?} vs {bus}");
    // Let go, quiet for BUS_TAIL: the tail is off and the piano sends nowhere.
    b.surface(FromRender::Held(0), &mut h, &mut o);
    let t0 = Instant::now();
    b.end_tails(&mut h, &mut o, t0);
    b.end_tails(&mut h, &mut o, t0 + live::brain::BUS_TAIL + Duration::from_secs(1));
    assert!(o.render.contains(&ToRender::FxTail { swap: false, reverb_bus: None, delay_bus: None }), "the tail ends");
    assert_eq!(last_sends(&o, piano), Some([0.0; live::brain::SENDS]));
}

/// Nothing held: the reverb still rings out as it was (its tail keeps its decay); no sound
/// is sent to it.
#[test]
fn the_reverb_left_rings_out_as_it_was_with_nothing_held() {
    let d = tmp("fxtailfree");
    two_songs_with_their_own_reverb(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert!(o.render[at..].contains(&ToRender::FxTail { swap: true, reverb_bus: None, delay_bus: None }), "{:?}", &o.render[at..]);
    // The same reverb on both sides: nothing to swap.
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert!(!o.render[at..].iter().any(|c| matches!(c, ToRender::FxTail { .. })));
}

/// Nothing held or ringing over the change: the rack takes the new units in place as before.
#[test]
fn a_rack_with_nothing_ringing_into_it_takes_the_new_units_in_place() {
    let d = tmp("racktailnone");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    two_songs_through_rack_one(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let rack = rack_slots(&o).into_iter().find(|&(_, bus)| bus == 2).unwrap().0 as usize;
    b.tick(&mut h, Instant::now());
    o.render.clear();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert!(h.set_states.contains(&rack), "given song 2's units");
    assert_eq!(last_input(&o, rack as u8), None, "still on send 3");
}

#[test]
fn a_send_effect_plugin_the_next_step_does_not_use_rings_out_its_tail() {
    // Ours (2026-12-14): send 3/4's effect plugins are not cut at a step change. One the
    // next step does not use keeps its last routing without new input for BUS_TAIL, then stops;
    // a step that wants it back within that time takes it as it is.
    let d = tmp("bus-tail");
    install_plugin(&d, CHORUS, "effect");
    let sounds = d.join("sounds");
    let mut s = rig::sounds::SongSounds::new("s1", "Song s1");
    let mut l = rig::sounds::Layer::new("Piano");
    l.rack_sends = vec![0.5];
    let st = s.steps.entry("v".into()).or_default();
    st.layers.push(l.clone());
    st.fx.bus_plugins = vec![vec![rig::sounds::FxPlugin { plugin: CHORUS.into(), state: Default::default(), off: false }]];
    s.steps.entry("c".into()).or_default().layers.push(l);
    rig::sounds::save(&sounds, &s).unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let chorus = *h.slots.iter().find(|(_, p)| p.0.ends_with(CHORUS)).unwrap().0;
    let ret = last_gain(&o, chorus).unwrap();
    assert!(ret > 0.0, "the chorus returns into the mix");
    o.render.clear();
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 1 });
    assert!(h.slots.contains_key(&chorus), "the chorus host still runs");
    assert!(!silenced(&o, chorus), "its tail is not cut");
    assert_eq!(last_gain(&o, chorus), None, "its return is left as it was");
    assert!(o.render.iter().any(|c| matches!(c, ToRender::Input { slot, bus: Some(_) } if *slot as usize == chorus)), "its input is moved off the send");
    let now = Instant::now();
    b.quiet_idle(&mut o, now);
    assert_eq!(last_gain(&o, chorus), None, "not muted while it rings out");
    // Back within the hold: the same host, not a new one.
    b.command(Cmd::Prev, &mut h, &mut o);
    let choruses: Vec<usize> = h.slots.iter().filter(|(_, p)| p.0.ends_with(CHORUS)).map(|(s, _)| *s).collect();
    assert_eq!(choruses, vec![chorus], "taken back as it is, no second host");
    assert_eq!(last_gain(&o, chorus), Some(ret));
    // On again, then past the hold: stopped.
    b.command(Cmd::Next, &mut h, &mut o);
    o.render.clear();
    b.end_tails(&mut h, &mut o, now + Duration::from_secs(5));
    assert!(h.slots.contains_key(&chorus), "still ringing out");
    b.end_tails(&mut h, &mut o, Instant::now() + live::brain::BUS_TAIL + Duration::from_secs(1));
    assert!(!h.slots.contains_key(&chorus), "stopped after its tail");
    assert!(silenced(&o, chorus));
}

#[test]
fn a_save_writes_only_the_sounds_that_were_edited_not_one_still_loading() {
    // Seen 2026-12-14: a song saved while one of its sounds was still loading stored what the
    // plugin answered then (its default sound, not the saved one). A sound not edited since it
    // was loaded is written as it was loaded, without asking its plugin.
    let d = tmp("save-untouched");
    {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
        b.save_all(&mut h);
    }
    let organ_params = |h: &FakeHosts| h.slots.values().find(|(p, _)| p.to_string_lossy().contains("Organ")).map(|(_, st)| st.params.clone()).unwrap();
    let saved = {
        let (mut h, mut o) = (FakeHosts::default(), Rec::default());
        let mut b = brain(&d);
        b.start(&mut h, &mut o);
        let saved = organ_params(&h);
        let organ = *h.slots.iter().find(|(_, (p, _))| p.to_string_lossy().contains("Organ")).unwrap().0;
        // The organ's plugin answers with another sound (as one still loading its own does).
        for v in h.params.get_mut(&organ).unwrap() {
            *v = 0.9;
        }
        b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
        b.surface(FromRender::Knob { knob: 1, delta: 10 }, &mut h, &mut o); // edits the piano
        b.save_all(&mut h);
        saved
    };
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(organ_params(&h), saved, "the organ not edited keeps its saved sound");
    let piano = h.slots.values().find(|(p, _)| p.to_string_lossy().contains("Piano")).unwrap();
    assert!((piano.1.params[0].1 - 0.55).abs() < 1e-4, "the piano's edit is saved: {:?}", piano.1.params);
}

// ---- The load queue and the step-based window (Phase 2 of the engine memory review, 2026-12-14).

fn brain_of(dir: &Path, set: Set) -> Brain {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    Brain::new(Paths { sounds: dir.join("sounds"), plugins, set: dir.join("setlist.json") }, set, Position::start())
}

/// Songs a (one step), b (two steps), c (one step).
fn set_abc() -> Set {
    Set {
        entries: vec![
            Entry::Song(song("a", &[("a1", "Intro", 1)])),
            Entry::Song(song("b", &[("b1", "Verse", 2), ("b2", "Chorus", 3)])),
            Entry::Song(song("c", &[("c1", "Intro", 4)])),
        ],
        ..set()
    }
}

/// The programs the running hosts play, sorted: which sounds are loaded, whatever their slots.
fn progs(h: &FakeHosts) -> Vec<i32> {
    let mut v: Vec<i32> = h.slots.keys().map(|s| h.programs[s]).collect();
    v.sort();
    v
}

/// Saves sounds: for each (song, step), Synth layers with these programs.
fn save_layers(d: &Path, set: Set, layers: &[(usize, usize, &[i32])]) {
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_of(d, set);
    b.start(&mut h, &mut o);
    for &(song, step, programs) in layers {
        b.command(Cmd::Goto { song, step }, &mut h, &mut o);
        if step > 0 {
            // Its own sounds, not the step before's.
            b.command(Cmd::OwnSounds, &mut h, &mut o);
            while b.take_view(&h, &[], 0.0, 0.0, true).is_some_and(|v| !v.layers.is_empty()) {
                b.command(Cmd::RemoveLayer, &mut h, &mut o);
            }
        }
        for &p in programs {
            b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
            b.command(Cmd::SetProgram { index: p }, &mut h, &mut o);
        }
    }
    rest(&mut b, &mut h, &mut o);
    b.save_all(&mut h);
}

/// Hosts load two at a time; the others wait their turn instead of all starting together.
#[test]
fn hosts_load_two_at_a_time() {
    let d = tmp("queue-two");
    save_layers(&d, set(), &[(1, 0, &[11, 12, 13, 14])]);
    let mut h = FakeHosts { slow_start: true, ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 2, "two of the next song's four sounds load; two wait");
    h.loading.clear(); // those two are in
    b.tick(&mut h, Instant::now());
    assert_eq!(progs(&h), vec![11, 12, 13, 14], "then the other two");
}

/// A jump to a song not held loads that song first, before the songs around it.
#[test]
fn the_song_jumped_to_loads_before_the_songs_around_it() {
    let d = tmp("queue-first");
    save_layers(&d, set(), &[(0, 0, &[1, 2]), (2, 0, &[31, 32])]);
    let mut h = FakeHosts { slow_start: true, ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    h.loading.clear();
    b.tick(&mut h, Instant::now());
    let before = h.assigned;
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert!(progs(&h).contains(&31) && progs(&h).contains(&32), "song 3's own sounds load first: {:?}", progs(&h));
    assert_eq!(h.assigned - before, 2);
}

/// Jumping on before what was queued has started: what the new place does not need never starts.
#[test]
fn a_jump_cancels_loads_no_longer_wanted() {
    let d = tmp("queue-cancel");
    save_layers(&d, set(), &[(1, 0, &[21, 22, 23, 24])]);
    let mut h = FakeHosts { slow_start: true, ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain_of(&d, Set { entries: { let mut e = set().entries; e.push(Entry::Song(song("s4", &[("z", "Intro", 40)]))); e }, ..set() });
    b.start(&mut h, &mut o);
    assert_eq!(h.slots.len(), 2, "two of song 2's four sounds load, two wait");
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o); // song 2 leaves the window
    h.loading.clear();
    b.tick(&mut h, Instant::now());
    b.tick(&mut h, Instant::now());
    assert!(!progs(&h).iter().any(|p| (21..=24).contains(p)), "nothing of song 2 runs: {:?}", progs(&h));
    assert_eq!(h.assigned, 2, "the two waiting never started");
}

/// The next song is held with its first step's sounds only; the rest load once it plays.
#[test]
fn the_next_song_holds_its_first_step_until_it_plays() {
    let d = tmp("window-step");
    save_layers(&d, set_abc(), &[(1, 0, &[21]), (1, 1, &[22])]);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_of(&d, set_abc());
    b.start(&mut h, &mut o);
    assert_eq!(progs(&h), vec![21], "song b's first step only");
    b.command(Cmd::Next, &mut h, &mut o);
    assert_eq!(progs(&h), vec![21, 22], "b plays: its chorus loads");
    let m = o.last_current().unwrap();
    assert_eq!(m.count_ones(), 1);
    b.command(Cmd::Next, &mut h, &mut o);
    assert_ne!(o.last_current().unwrap(), m, "the chorus plays its own sound");
}

/// A new brain taking over a playing engine asks for every host at once: one left waiting in
/// the queue when the takeover ends would be let go, cutting a sound that was playing.
#[test]
fn a_brain_taking_over_asks_for_every_host_at_once() {
    let d = tmp("queue-adopt");
    save_layers(&d, set(), &[(1, 0, &[11, 12, 13, 14])]);
    let mut h = FakeHosts { slow_start: true, adopting: true, ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(progs(&h), vec![11, 12, 13, 14]);
}

/// A jump straight to a later step of the next song, held with its first step only: that step
/// is placed before it plays, not left silent.
#[test]
fn a_jump_to_a_later_step_of_the_next_song_plays_it() {
    let d = tmp("window-jump");
    save_layers(&d, set_abc(), &[(1, 0, &[21]), (1, 1, &[22])]);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_of(&d, set_abc());
    b.start(&mut h, &mut o);
    assert_eq!(progs(&h), vec![21]);
    b.command(Cmd::Goto { song: 1, step: 1 }, &mut h, &mut o);
    let m = o.last_current().unwrap();
    assert_eq!(m.count_ones(), 1, "the chorus plays");
    let s = m.trailing_zeros() as usize;
    assert_eq!(h.programs[&s], 22, "with its own sound");
}

/// An edit to a sound whose host waits in the load queue would be lost: it is refused with a
/// word until the host is in.
#[test]
fn an_edit_waits_for_a_queued_sound() {
    let d = tmp("queue-edit");
    let mut h = FakeHosts { slow_start: true, ..Default::default() };
    let mut o = Rec::default();
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    for _ in 0..3 {
        b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    }
    assert_eq!(h.slots.len(), 2, "the third waits");
    b.command(Cmd::SetProgram { index: 7 }, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o); // the pick lands
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.message.contains("waiting to load"), "{}", v.message);
    h.loading.clear();
    b.tick(&mut h, Instant::now());
    assert_eq!(h.slots.len(), 3);
}

/// A song that shared a device for want of memory is marked CUT while it is held; once it is let
/// go the mark goes with it, instead of piling up over the set (seen 14 Dec 2026 on a tour).
#[test]
fn a_cut_mark_goes_when_its_song_is_let_go() {
    let d = tmp("cutmark");
    let four = || Set { entries: { let mut e = set().entries; e.push(Entry::Song(song("s4", &[("z", "Intro", 40)]))); e }, ..set() };
    let (mut h, mut o) = (FakeHosts { mem: Some(1700), ..Default::default() }, Rec::default());
    write_devices(&d);
    let plug = d.join("plugins").join(WHOLE);
    std::fs::create_dir_all(&plug).unwrap();
    std::fs::write(plug.join("stage.so"), b"").unwrap();
    std::fs::create_dir_all(d.join("sounds")).unwrap();
    rig::sounds::Global { racks: Vec::new(), ..Default::default() }.save(&d.join("sounds")).unwrap();
    let mut b = brain_of(&d, four());
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.not_gapless.contains(&1), "song 2 shares the piano: {:?}", v.not_gapless);
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o); // songs 1 and 2 are let go
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.not_gapless.contains(&1), "no mark left on a song let go: {:?}", v.not_gapless);
}

/// Seen 16 Dec 2026: with Maniac playing, Fix You's organs (loaded ahead, no notes) ran at 7 to
/// 10% CPU instead of 1%. A slot keeps the audio input the engine was last told; one that was a
/// sound's own chain and then took a sound loaded ahead still took that chain's bus, so the
/// audio of a chain playing now woke a host that should idle. A slot taking a new sound starts
/// with no audio in until its routing says otherwise.
#[test]
fn a_chain_slot_taken_by_a_sound_loaded_ahead_hears_no_chain() {
    let d = tmp("staleinput");
    let four = || Set { entries: { let mut e = set().entries; e.push(Entry::Song(song("s4", &[("z", "Intro", 40)]))); e }, ..set() };
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    write_devices(&d);
    let plug = d.join("plugins").join(WHOLE);
    std::fs::create_dir_all(&plug).unwrap();
    std::fs::write(plug.join("stage.so"), b"").unwrap();
    std::fs::create_dir_all(d.join("sounds")).unwrap();
    rig::sounds::Global { racks: Vec::new(), ..Default::default() }.save(&d.join("sounds")).unwrap();
    let mut b = brain_of(&d, four());
    b.start(&mut h, &mut o);
    // Song 4 first: two sounds, saved, let go once the set is back at song 1.
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    // Song 1: a sound with its own chain.
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    let chains: Vec<(u8, u8)> = rack_slots(&o);
    assert_eq!(chains.len(), 1, "one chain: {chains:?}");
    let (r, _) = chains[0];
    // Song 3: song 1 is let go (its chain's slot is free), song 4 is loaded ahead.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now());
    b.quiet_idle(&mut o, Instant::now());
    let ahead: Vec<usize> = h.slots.iter().filter(|(_, (p, _))| p.ends_with("Organ") || p.ends_with("Synth")).map(|(&s, _)| s).collect();
    assert_eq!(ahead.len(), 2, "song 4 loaded ahead: {:?}", h.slots.keys());
    assert!(ahead.contains(&(r as usize)), "the chain's slot went to a sound of song 4 (slots {ahead:?}, chain {r})");
    for s in ahead {
        assert_eq!(last_input(&o, s as u8).flatten(), None, "slot {s}, loaded ahead, takes no bus");
    }
}

/// Seen 16 Dec 2026 (Domino to Insomnia, three times): Insomnia's own chains came up on slots
/// that had just been second pianos, and stayed without units: no name on the screen and no
/// sound through them for over a minute. A chain whose units are not what it was given is read
/// again, and given its sound again after `CHAIN_RECHECK`.
#[test]
fn a_chain_that_comes_up_without_its_units_is_given_them_again() {
    let d = tmp("chainwatch");
    let sounds = d.join("sounds");
    let mut s = rig::sounds::SongSounds::new("s1", "Song s1");
    let mut l = rig::sounds::Layer::new("Piano");
    let mut chain = rig::fxunits::clean_state();
    chain.params[0].1 = rig::fxunits::type_value(rig::fxunits::by_name("Mod2 Phaser Type I").unwrap());
    l.insert = Some(chain);
    s.steps.entry("v".into()).or_default().layers.push(l);
    rig::sounds::save(&sounds, &s).unwrap();
    let (mut h, mut o) = (FakeHosts { slow_start: true, ..Default::default() }, Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let (r, _) = rack_slots(&o)[0];
    let r = r as usize;
    // The chain's host comes up, but plays none of its units.
    h.loading.clear();
    h.params.get_mut(&r).unwrap().iter_mut().step_by(rig::sounds::RACK_PER_UNIT).for_each(|v| *v = 0.0);
    let t0 = Instant::now();
    b.poll_hosts_at(&mut h, t0);
    assert!(!h.set_states.contains(&r), "not given again at once: it may still be loading");
    b.poll_hosts_at(&mut h, t0 + Duration::from_secs(6));
    assert!(h.set_states.contains(&r), "given its units again");
    assert!(h.params[&r][0] > 0.0, "it plays the Phaser now");
    b.poll_hosts_at(&mut h, t0 + Duration::from_secs(7));
    let n = h.set_states.len();
    b.poll_hosts_at(&mut h, t0 + Duration::from_secs(20));
    assert_eq!(h.set_states.len(), n, "once it plays them, left alone");
}

/// What keeps a host from idling, on the stats sheet: the bus it takes in, and the blocks of the
/// last minute it ran for MIDI and for audio in alone (16 Dec 2026, the organs loaded ahead).
#[test]
fn the_engine_stats_sheet_shows_each_hosts_input_and_what_woke_it() {
    let d = tmp("engine-stats-woke");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    let (r, bus) = rack_slots(&o)[0];
    let r = r as usize;
    b.command(Cmd::EngineStats { open: true }, &mut h, &mut o);
    let t0 = Instant::now();
    let mut raw = raw_stats(1451, &[(r, 0, 100, 0)], &[]);
    raw.slots[r].woke = Some((10, 100));
    h.stats = Some(raw.clone());
    b.stats_tick(&h, t0);
    raw.slots[r].woke = Some((10, 400));
    h.stats = Some(raw);
    b.stats_tick(&h, t0 + Duration::from_secs(2));
    let st = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().engine_stats.unwrap();
    let x = st.hosts.iter().find(|x| x.slot as usize == r).expect("the chain's host");
    assert_eq!(x.input, Some(bus), "it takes its chain's bus");
    assert_eq!((x.woke_midi_minute, x.woke_input_minute), (0, 300), "woken by audio in alone");
}

/// Seen 16 Dec 2026 (owner, Fix You to the next song, keys held without the pedal): the notes
/// stopped at the change. The synth plays through its own chain, and only the sound's own slot
/// counted as held: the chain left the step unheard, so the next `quiet_idle` muted it, and the
/// held notes with it. A chain (and FX plugins) after a held or ringing sound stays in the mix.
#[test]
fn a_held_sound_keeps_its_own_chain_over_a_song_change() {
    let d = tmp("left-held-chain");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    let synth = o.last_current().unwrap().trailing_zeros() as usize;
    b.command(Cmd::Insert, &mut h, &mut o);
    let chains = rack_slots(&o);
    assert_eq!(chains.len(), 1, "one chain: {chains:?}");
    let chain = chains[0].0;
    assert_eq!(last_gain(&o, chain as usize), Some(1.0), "the chain is heard");
    b.surface(FromRender::Held(1 << synth), &mut h, &mut o);
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    let t0 = Instant::now();
    b.quiet_idle(&mut o, t0);
    assert_eq!(last_gain(&o, chain as usize), Some(1.0), "held: its chain is heard");
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 3);
    assert_eq!(last_gain(&o, chain as usize), Some(1.0), "held for long: still heard");
    b.surface(FromRender::Held(0), &mut h, &mut o);
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 3 + Duration::from_secs(2));
    assert_eq!(last_gain(&o, chain as usize), Some(1.0), "let go: its tail rings out through the chain");
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 4 + Duration::from_secs(3));
    assert_eq!(last_gain(&o, chain as usize), Some(0.0), "then it goes quiet");
}

/// The same with nothing held: a sound left at a change rings out through its chain for
/// `TIDY_QUIET`, like a sound without one.
#[test]
fn a_sound_left_rings_out_through_its_own_chain() {
    let d = tmp("left-chain");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
    b.command(Cmd::Insert, &mut h, &mut o);
    let chain = rack_slots(&o)[0].0 as usize;
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.quiet_idle(&mut o, Instant::now() + Duration::from_secs(2));
    assert_eq!(last_gain(&o, chain), Some(1.0), "its tail rings out through the chain");
}

/// The same on a device (Fix You's synths are devices with chains of their own).
#[test]
fn a_held_device_keeps_its_own_chain_over_a_song_change() {
    let d = tmp("left-held-device-chain");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    let piano = playing(&o)[0];
    b.command(Cmd::Insert, &mut h, &mut o);
    let chain = *rack_slots(&o).last().unwrap();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::Held(1 << piano), &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now());
    b.quiet_idle(&mut o, Instant::now() + live::brain::TIDY_QUIET * 2);
    assert!(h.slots.contains_key(&(chain.0 as usize)), "the chain still runs");
    assert_eq!(last_gain(&o, chain.0 as usize), Some(1.0), "held: its chain is heard");
    assert_eq!(last_input(&o, chain.0).flatten(), Some(chain.1), "and still takes the piano's bus");
}

/// Level match: 20 s of hops at `lufs` played on the current song, measured after a change has
/// settled.
fn play_at(b: &mut Brain, lufs: f32) {
    let ms = engine::loudness::mean_square(lufs) as f32;
    let hops = vec![engine::loudness::Hop { ms, peak: 0.1 }; 200];
    // What is measured settles first: the hops of the first second after it changed don't count.
    let t = Instant::now();
    b.loudness(&[engine::loudness::Hop::default()], t);
    b.loudness(&hops, t + Duration::from_secs(2));
}

fn last_song_level(o: &Rec) -> Option<f32> {
    o.render.iter().rev().find_map(|c| if let ToRender::SongLevel(db) = c { Some(*db) } else { None })
}

#[test]
fn level_match_levels_whole_songs_toward_the_middle_and_keeps_them_once_saved() {
    let d = tmp("levels");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(last_song_level(&o), Some(0.0), "the song's level is told from the start");
    for (song, lufs) in [(0, -20.0), (1, -30.0), (2, -26.0)] {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
        // Right after a change nothing counts: the step before still rings.
        if song > 0 {
            b.loudness(&[engine::loudness::Hop { ms: 1.0, peak: 1.0 }; 50], Instant::now());
        }
        play_at(&mut b, lufs);
    }
    b.command(Cmd::Levels { open: true }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.levels_measured, 3);
    let lv = v.levels.unwrap();
    assert!((lv.target.unwrap() + 26.0).abs() < 0.2, "the middle song: {:?}", lv.target);
    assert!((lv.songs[0].loudness.unwrap() + 20.0).abs() < 0.2, "{:?}", lv.songs[0]);
    assert!(lv.songs[2].current);

    b.command(Cmd::LevelsMatch, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.levels_pending);
    let p: Vec<Option<f32>> = v.levels.unwrap().songs.iter().map(|r| r.proposed_db).collect();
    assert_eq!(p, vec![Some(-6.0), Some(4.0), None], "the middle song stays");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(last_song_level(&o), Some(-6.0), "proposals play at once");
    b.command(Cmd::LevelsRevert, &mut h, &mut o);
    assert_eq!(last_song_level(&o), Some(0.0));
    assert!(!d.join("levels.json").exists() || !std::fs::read_to_string(d.join("levels.json")).unwrap().contains("level_db"));

    b.command(Cmd::LevelsMatch, &mut h, &mut o);
    b.command(Cmd::LevelsNudge { row: 0, db: 1.0 }, &mut h, &mut o);
    assert_eq!(last_song_level(&o), Some(-5.0));
    b.command(Cmd::LevelsSave, &mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().levels_pending);

    // Kept: a new start plays them, and the measurements came along.
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    assert_eq!(last_song_level(&o), Some(-5.0));
    b.command(Cmd::Levels { open: true }, &mut h, &mut o);
    let lv = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().levels.unwrap();
    assert_eq!(lv.songs.iter().map(|r| r.level_db).collect::<Vec<_>>(), vec![-5.0, 4.0, 0.0]);
    assert!((lv.songs[0].heard.unwrap() + 25.0).abs() < 0.2, "heard with its level");

    // Forget: measured again from now on; its level stays.
    b.command(Cmd::LevelsForget { row: 1 }, &mut h, &mut o);
    let lv = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().levels.unwrap();
    assert_eq!((lv.songs[1].loudness, lv.songs[1].level_db), (None, 4.0));
}

#[test]
fn level_match_measures_nothing_while_soloing_or_with_the_volume_down() {
    let d = tmp("levels-quiet");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    // The render loop spoils hops with MAIN VOLUME under -40 dB: they come as NaN.
    b.loudness(&vec![engine::loudness::Hop::default(); 200], Instant::now() + Duration::from_secs(2));
    b.command(Cmd::LayerSolo { layer: 0 }, &mut h, &mut o);
    play_at(&mut b, -20.0);
    b.command(Cmd::LayerSolo { layer: 0 }, &mut h, &mut o);
    b.command(Cmd::Levels { open: true }, &mut h, &mut o);
    let lv = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().levels.unwrap();
    assert_eq!(lv.songs[0].seconds, 0.0, "{:?}", lv.songs[0]);
    assert!(lv.target.is_none());
    b.command(Cmd::LevelsMatch, &mut h, &mut o);
    assert!(!b.take_view(&h, &[], 0.0, 0.0, true).unwrap().levels_pending, "nothing to match yet");
}

/// Owner, 16 Dec 2026: "the MD shouts we're not playing that song": notes held as the
/// transition while the set jumps past the next song. The song left is let go (it is no longer
/// beside the one playing), but its sound held keeps running until the keys let go and its
/// tail has rung out; only then is its host stopped.
#[test]
fn a_sound_held_over_a_jump_past_the_next_song_rings_on() {
    let d = tmp("jump-held");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    for song in 0..3 {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
        b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
        b.command(Cmd::Insert, &mut h, &mut o);
    }
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    let s = playing(&o)[0];
    let chain = *rack_slots(&o).last().unwrap();
    let synth = h.slots[&s].clone();
    b.surface(FromRender::Held(1 << s), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert!(!o.render[at..].iter().any(|c| matches!(c, ToRender::Silence { slot } if *slot as usize == s)), "{:?}", &o.render[at..]);
    assert_eq!(h.slots.get(&s).map(|x| &x.0), Some(&synth.0), "the held sound still runs");
    assert!(!playing(&o).contains(&s), "and is not the new song's");
    let t0 = Instant::now();
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 2);
    b.end_tails(&mut h, &mut o, t0 + live::brain::TIDY_QUIET * 2);
    assert!(h.slots.contains_key(&s), "held for long: still runs");
    assert!(h.slots.contains_key(&(chain.0 as usize)), "with its own chain");
    assert_eq!(last_gain(&o, chain.0 as usize), Some(1.0), "heard");
    b.surface(FromRender::Held(0), &mut h, &mut o);
    b.quiet_idle(&mut o, t0 + live::brain::TIDY_QUIET * 2 + Duration::from_secs(1));
    b.end_tails(&mut h, &mut o, t0 + live::brain::TIDY_QUIET * 2 + Duration::from_secs(1));
    assert!(h.slots.contains_key(&s), "let go: its tail rings out");
    b.end_tails(&mut h, &mut o, t0 + live::brain::TIDY_QUIET * 4);
    assert!(!h.slots.contains_key(&s), "then it stops");
    assert!(!h.slots.contains_key(&(chain.0 as usize)), "its chain too");
}

/// The same with nothing held: the song left past the next one stops at once, as before.
#[test]
fn a_jump_past_the_next_song_with_nothing_held_lets_its_sounds_go() {
    let d = tmp("jump-free");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    for song in 0..3 {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o);
        b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
    }
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    let s = playing(&o)[0];
    let at = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert!(o.render[at..].iter().any(|c| matches!(c, ToRender::Silence { slot } if *slot as usize == s)), "{:?}", &o.render[at..]);
}

/// A device held over such a jump keeps its sound: the song jumped to takes another instance
/// when there is the room.
#[test]
fn a_device_held_over_a_jump_past_the_next_song_keeps_its_sound() {
    let d = tmp("jump-held-device");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    for song in 0..3 {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
        b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
        rest(&mut b, &mut h, &mut o);
    }
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    let s = playing(&o)[0];
    b.surface(FromRender::Held(1 << s), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now());
    assert!(!o.render[at..].iter().any(|c| matches!(c, ToRender::Silence { slot } if *slot as usize == s)), "{:?}", &o.render[at..]);
    assert_eq!(h.programs[&s], 1, "the held piano keeps song 1's sound");
    assert!(!playing(&o).contains(&s), "song 3 plays on another piano");
}

/// Gapless off on the song left: held notes end at the jump, so the song jumped to takes the
/// device they held instead of starting another instance.
#[test]
fn a_jump_from_a_song_with_gapless_off_ends_the_held_notes_first() {
    let d = tmp("jump-held-cut");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    for song in 0..3 {
        b.command(Cmd::Goto { song, step: 0 }, &mut h, &mut o);
        b.command(Cmd::AddLayer { plugin: PIANO.into() }, &mut h, &mut o);
        b.command(Cmd::SetProgram { index: song as i32 + 1 }, &mut h, &mut o);
        rest(&mut b, &mut h, &mut o);
    }
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.command(Cmd::SongGapless, &mut h, &mut o);
    rest(&mut b, &mut h, &mut o);
    let hosts = h.slots.len();
    let s = playing(&o)[0];
    b.surface(FromRender::Held(1 << s), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert!(o.render[at..].iter().any(|c| matches!(c, ToRender::Silence { slot } if *slot as usize == s)), "the held notes end");
    assert!(h.slots.len() <= hosts, "no extra instance: {} hosts, were {hosts}", h.slots.len());
}

#[test]
fn layer_controller_filters_and_wheel_morph_auto_suppress_raw_midi() {
    let d = tmp("zone-filters");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let slot = playing(&o)[0] as u8;
    let last_zone = |o: &Rec| {
        o.render.iter().rev().find_map(|c| match c {
            ToRender::Zone { slot: s, zone } if *s == slot => Some(*zone),
            _ => None,
        })
    };
    let z = last_zone(&o).unwrap();
    assert!(z.sustain && z.bend && z.modwheel && z.aftertouch);

    // Toggle Bend, Modwheel, Aftertouch off via Cmd.
    b.command(Cmd::Bend, &mut h, &mut o);
    b.command(Cmd::Modwheel, &mut h, &mut o);
    b.command(Cmd::Aftertouch, &mut h, &mut o);
    let z = last_zone(&o).unwrap();
    assert!(!z.bend && !z.modwheel && !z.aftertouch);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(!v.layers[0].bend && !v.layers[0].modwheel && !v.layers[0].aftertouch);

    // Re-enable Modwheel, then add a Wheel morph: raw CC 1 is auto-suppressed on the zone while
    // `layer.modwheel` stays true and `modwheel_morph` flags it on screen.
    b.command(Cmd::Modwheel, &mut h, &mut o);
    assert!(last_zone(&o).unwrap().modwheel);
    b.command(Cmd::Screen { name: "sound".into() }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: "wheel".into() }, &mut h, &mut o);
    b.surface(FromRender::Knob { knob: 1, delta: 40 }, &mut h, &mut o);
    b.command(Cmd::MorphLearn { source: String::new() }, &mut h, &mut o);
    assert!(!last_zone(&o).unwrap().modwheel, "wheel morph auto-suppresses raw CC 1 to plugin");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[0].modwheel && v.layers[0].modwheel_morph);

    // Removing the Wheel morph restores raw CC 1 automatically.
    b.command(Cmd::MorphRemove { index: 0 }, &mut h, &mut o);
    assert!(last_zone(&o).unwrap().modwheel, "removing wheel morph restores raw CC 1");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[0].modwheel && !v.layers[0].modwheel_morph);
}

#[test]
fn master_hpf_mono_and_keybed_octave_reset_work_and_persist() {
    let d = tmp("master-hpf-mono");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.hpf_hz, v.mono.as_str(), v.keybed_octave), (0, "off", 0));

    // Step HPF: 0 -> 40 -> 60 -> 80 Hz.
    for _ in 0..3 {
        b.command(Cmd::Hpf { delta: 1 }, &mut h, &mut o);
    }
    assert!(o.render.iter().rev().any(|c| matches!(c, ToRender::Hpf(hz) if (*hz - 80.0).abs() < 0.1)));
    // Cycle Mono: off -> sum -> left.
    b.command(Cmd::Mono, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().mono, "sum");
    b.command(Cmd::Mono, &mut h, &mut o);
    assert!(o.render.iter().rev().any(|c| matches!(c, ToRender::Mono(m) if *m == engine::eq::Mono::LEFT)));
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v.hpf_hz, v.mono.as_str()), (80, "left"));

    // Keybed octave badge tap sends negative delta to reset straight to 0.
    b.command(Cmd::KeybedOctave { delta: -2 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().keybed_octave, -2);
    b.command(Cmd::KeybedOctave { delta: 2 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().keybed_octave, 0);

    // HPF and Mono survive a restart via global.json.
    let (mut h2, mut o2) = (FakeHosts::default(), Rec::default());
    let mut b2 = brain(&d);
    b2.start(&mut h2, &mut o2);
    let v2 = b2.take_view(&h2, &[], 0.0, 0.0, true).unwrap();
    assert_eq!((v2.hpf_hz, v2.mono.as_str()), (80, "left"));
    assert!(o2.render.iter().any(|c| matches!(c, ToRender::Hpf(hz) if (*hz - 80.0).abs() < 0.1)));
    assert!(o2.render.iter().any(|c| matches!(c, ToRender::Mono(m) if *m == engine::eq::Mono::LEFT)));
}

#[test]
fn second_transition_within_bus_tail_still_swaps_rack_and_emits_atomic_move_send() {
    let d = tmp("racktail-double");
    let sounds = d.join("sounds");
    for (g, step, prog, rv) in [("s1", "v", 1, 0.1), ("s2", "x", 2, 0.5), ("s3", "y", 3, 0.9)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.racks_only = true;
        l.rack_sends = vec![1.0];
        l.state = PluginState { program: prog, ..Default::default() };
        let st = s.steps.entry(step.into()).or_default();
        st.layers.push(l);
        st.fx.racks = vec![PluginState { params: vec![(0, rv)], ..Default::default() }];
        rig::sounds::save(&sounds, &s).unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let p1 = playing(&o)[0];
    let rack1 = rack_slots(&o).into_iter().find(|&(_, bus)| bus == 2).unwrap().0 as usize;
    let t0 = Instant::now();
    // Spare readies after the move settles (well under the old 4 s wait).
    b.tick(&mut h, t0 + Duration::from_secs(1));
    // Transition 1: s1 -> s2 while holding s1's piano.
    b.surface(FromRender::Held(1 << p1), &mut h, &mut o);
    let at1 = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert!(
        o.render[at1..].iter().any(|c| matches!(c, ToRender::MoveSend { slot, from: 2, to } if *slot as usize == p1 && *to != 2)),
        "rack swap emits atomic MoveSend to avoid 50 ms dip/splash: {:?}",
        &o.render[at1..]
    );
    let p2 = playing(&o)[0];
    let rack2 = last_input(&o, rack1 as u8).and_then(|x| x).expect("rack1 moved to tail bus");
    assert_ne!(rack2, 2);
    let active_rack = o
        .render
        .iter()
        .rev()
        .find_map(|c| match c {
            ToRender::Input { slot, bus: Some(2) } => Some(*slot as usize),
            _ => None,
        })
        .expect("spare became active rack 1");
    assert_ne!(active_rack, rack1);
    // Still inside BUS_TAIL (only 2 s later, while rack1 tail is still ringing!): a fresh spare
    // must be readied for s3 so transition 2 does NOT mutate active_rack in-place.
    b.tick(&mut h, t0 + Duration::from_secs(2));
    b.surface(FromRender::Held(1 << p2), &mut h, &mut o);
    let n_set = h.set_states.iter().filter(|&&s| s == active_rack).count();
    let at2 = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert_eq!(
        h.set_states.iter().filter(|&&s| s == active_rack).count(),
        n_set,
        "2nd transition within BUS_TAIL swapped a spare instead of calling SetState on the live rack"
    );
    assert!(
        o.render[at2..].iter().any(|c| matches!(c, ToRender::MoveSend { slot, from: 2, to } if *slot as usize == p2 && *to != 2)),
        "2nd transition also emitted atomic MoveSend"
    );
}

#[test]
fn three_step_transition_moves_still_held_song_a_sound_when_rack_changes_on_step_two() {
    let d = tmp("racktail-3step");
    let sounds = d.join("sounds");
    // s1 and s2 share identical rack 1 units (0.2), s3 changes rack 1 units to 0.9.
    for (g, step, prog, rv) in [("s1", "v", 1, 0.2), ("s2", "x", 2, 0.2), ("s3", "y", 3, 0.9)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.racks_only = true;
        l.rack_sends = vec![1.0];
        l.state = PluginState { program: prog, ..Default::default() };
        let st = s.steps.entry(step.into()).or_default();
        st.layers.push(l);
        st.fx.racks = vec![PluginState { params: vec![(0, rv)], ..Default::default() }];
        rig::sounds::save(&sounds, &s).unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let p1 = playing(&o)[0];
    // Hold p1 across s1 -> s2 (rack unchanged) AND across s2 -> s3 (rack changes).
    b.surface(FromRender::Held(1 << p1), &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.tick(&mut h, Instant::now() + Duration::from_secs(2));
    let at = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    assert!(
        o.render[at..].iter().any(|c| matches!(c, ToRender::MoveSend { slot, from: 2, to } if *slot as usize == p1 && *to != 2)),
        "still-held song A piano moved to rack 1's tail bus on B -> C: {:?}",
        &o.render[at..]
    );
    let sends = last_sends(&o, p1).unwrap();
    assert_eq!(sends[2], 0.0, "song A piano no longer sends into song C's new rack 1");
}

#[test]
fn scene_switch_keeps_held_notes_audible_until_released_and_quiet() {
    let d = tmp("scene-hold");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::Scenes { on: true }, &mut h, &mut o);
    let slots = playing(&o);
    let (piano, organ) = (slots[0], slots[1]);
    // Organ plays on Scene I only (muted on Scene II).
    b.command(Cmd::SceneLayer { layer: 1 }, &mut h, &mut o);
    // Hold a chord on both while on Scene I, then switch to Scene II.
    b.surface(FromRender::Held((1 << piano) | (1 << organ)), &mut h, &mut o);
    b.command(Cmd::Scene, &mut h, &mut o);
    assert_eq!(o.last_current().unwrap() & (1 << organ), 0, "organ gets no new notes on Scene II");
    assert_eq!(last_gain(&o, organ), Some(1.0), "held organ notes stay audible on Scene II");
    let t0 = Instant::now();
    b.quiet_idle(&mut o, t0 + Duration::from_secs(10));
    assert_eq!(last_gain(&o, organ), Some(1.0), "still audible for as long as keys/pedal hold it");
    // Release keys: once silent past the short tail, organ mutes cleanly.
    b.surface(FromRender::Held(0), &mut h, &mut o);
    b.quiet_idle(&mut o, t0 + Duration::from_secs(12));
    assert_eq!(last_gain(&o, organ), Some(0.0), "muted once released and quiet");
}

#[test]
fn multi_step_song_alternates_devices_and_rapid_abc_avoids_held_device() {
    let d = tmp("multistep-and-abc");
    let sounds = d.join("sounds");
    // Song s1 has two distinct steps ("v" and "c") with different Piano programs (like Van God Los).
    let mut s1 = rig::sounds::SongSounds::new("s1", "Song s1");
    for (step, prog) in [("v", 1), ("c", 2)] {
        let mut l = rig::sounds::Layer::new(PIANO);
        l.state = PluginState { program: prog, ..Default::default() };
        s1.steps.entry(step.into()).or_default().layers.push(l);
    }
    rig::sounds::save(&sounds, &s1).unwrap();
    for (g, step, prog) in [("s2", "x", 3), ("s3", "y", 4)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.state = PluginState { program: prog, ..Default::default() };
        s.steps.entry(step.into()).or_default().layers.push(l);
        rig::sounds::save(&sounds, &s).unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let p_v = playing(&o)[0];
    // Step 0 ("v") -> Step 1 ("c") inside s1 must use a DIFFERENT Piano device (and be readied ahead).
    let before_sets = h.set_states.len();
    b.command(Cmd::Next, &mut h, &mut o);
    let p_c = playing(&o)[0];
    assert_ne!(p_v, p_c, "adjacent steps in a multi-step song use alternating device instances");
    assert!(
        !h.set_states[before_sets..].contains(&p_c),
        "next step inside the same song was already readied ahead (no SetState on p_c at transition)"
    );
    // Now hold s1's chorus piano (p_c), move to s2 (s1 stays loaded as B-1!), then move to s3:
    // s3 must avoid p_c while p_c is still held instead of cutting it.
    b.surface(FromRender::Held(1 << p_c), &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let p_s2 = playing(&o)[0];
    assert_ne!(p_s2, p_c);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    let p_s3 = playing(&o)[0];
    assert_ne!(p_s3, p_c, "rapid A -> B -> C while holding A avoids A's still-loaded held device");
    assert!(!o.render[at..].iter().any(|c| matches!(c, ToRender::Silence { slot } if *slot as usize == p_c)), "held A was not silenced");
}

#[test]
fn next_songs_own_fx_insert_is_preloaded_ahead_and_ringing_insert_retires_to_tail() {
    let d = tmp("insert-preload-tail");
    let sounds = d.join("sounds");
    for (g, step, prog, kind_idx) in [("s1", "v", 1, 5), ("s2", "x", 2, 9)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.state = PluginState { program: prog, ..Default::default() };
        let mut ins = rig::fxunits::clean_state();
        ins.params[0].1 = rig::fxunits::type_value(kind_idx);
        l.insert = Some(ins);
        s.steps.entry(step.into()).or_default().layers.push(l);
        rig::sounds::save(&sounds, &s).unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    // Song 2's Own FX insert is already spawned while Song 1 plays (no spawn on transition).
    let fx_before: Vec<usize> = h.slots.keys().copied().filter(|&s| kind(&h, s) == "fx").collect();
    assert_eq!(fx_before.len(), 2, "both song 1 and preloaded song 2 inserts are already running: {fx_before:?}");
    let slots_before = h.slots.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    assert_eq!(h.slots.len(), slots_before, "stepping onto song 2 spawned no new insert host");
    // Now test retiring a ringing insert on a shared device (gapless off) instead of in-place SetState.
    b.command(Cmd::SongGapless, &mut h, &mut o); // s2 now shares device with s1
    let shared_dev = playing(&o)[0];
    let old_ins = rack_slots(&o).into_iter().last().unwrap().0 as usize;
    b.surface(FromRender::Held(1 << shared_dev), &mut h, &mut o);
    let n_set = h.set_states.iter().filter(|&&s| s == old_ins).count();
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    // old_ins was ringing when s1's different insert state arrived -> retired to tail, not SetState'd.
    assert_eq!(h.set_states.iter().filter(|&&s| s == old_ins).count(), n_set, "ringing Own FX insert retired instead of in-place SetState");
}

#[test]
fn apply_sets_racks_and_fx_before_switching_current() {
    let d = tmp("apply-order");
    two_songs_with_their_own_reverb(&d);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let piano = o.last_current().unwrap().trailing_zeros() as usize;
    b.surface(FromRender::Held(1 << piano), &mut h, &mut o);
    let at = o.render.len();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let after = &o.render[at..];
    let tail = after.iter().position(|c| matches!(c, ToRender::FxTail { swap: true, .. })).unwrap();
    let fx = after.iter().position(|c| matches!(c, ToRender::Fx { .. })).unwrap();
    let cur = after.iter().position(|c| matches!(c, ToRender::Current(_))).unwrap();
    assert!(tail < fx && fx < cur, "FxTail ({tail}) and Fx ({fx}) must precede Current ({cur}): {after:?}");
}

#[test]
fn rack_tail_waits_for_its_own_output_and_settle_before_spare_set_state() {
    let d = tmp("rack-tail-own-output");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_racks(&d);
    two_songs_through_rack_one(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    let rack = rack_slots(&o).into_iter().find(|&(_, bus)| bus == 2).unwrap().0 as usize;
    let piano = playing(&o)[0];
    b.tick(&mut h, Instant::now() + Duration::from_secs(5)); // spawns spare with song 2's units
    b.surface(FromRender::Held(1 << piano), &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    // Old rack is now a RackTail; release keys, feeders go quiet, BUT the reverb tail itself
    // (on slot `rack`) is still sounding above HEARD_LEVEL.
    b.surface(FromRender::Held(0), &mut h, &mut o);
    let t_start = Instant::now() - live::brain::BUS_TAIL - Duration::from_secs(2);
    b.end_tails(&mut h, &mut o, t_start); // feeders quiet since t_start (> BUS_TAIL ago)
    let mut peaks = vec![0.0f32; live::brain::SLOTS];
    peaks[rack] = 0.05;
    b.hold_meters(&peaks, 0.05, 0.0); // reverb tail itself is still sounding right now
    let t1 = Instant::now();
    b.end_tails(&mut h, &mut o, t1);
    assert_ne!(last_input(&o, rack as u8), Some(None), "rack tail still sounding is not recycled early");

    // Once its own output drops silent (>500 ms after last heard), end_tails recycles it into
    // rack_spare, and ready_racks waits for the 50 ms gain ramp to settle before calling SetState.
    let t2 = t1 + Duration::from_secs(2);
    b.end_tails(&mut h, &mut o, t2);
    assert_eq!(last_input(&o, rack as u8), Some(None), "quiet tail recycled into spare");
    let sets_before = h.set_states.iter().filter(|&&s| s == rack).count();
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    // 10 ms after recycling: still within the settle window -> SetState must NOT fire yet.
    b.tick(&mut h, t2 + Duration::from_millis(10));
    assert_eq!(
        h.set_states.iter().filter(|&&s| s == rack).count(),
        sets_before,
        "ready_racks waits for recycled spare's ramp-down before SetState"
    );
    // After the settle window (>100 ms): ready_racks updates the spare cleanly.
    b.tick(&mut h, t2 + Duration::from_millis(200));
    assert!(
        h.set_states.iter().filter(|&&s| s == rack).count() > sets_before,
        "ready_racks updates recycled spare once settled"
    );
}

#[test]
fn ready_ahead_mutes_and_settles_recently_played_device_before_set_state() {
    let d = tmp("ready-ahead-mute-settle");
    let sounds = d.join("sounds");
    for (g, step, prog) in [("s1", "v", 1), ("s2", "x", 2), ("s3", "y", 3)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.state = PluginState { program: prog, ..Default::default() };
        s.steps.entry(step.into()).or_default().layers.push(l);
        rig::sounds::save(&sounds, &s).unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let p_s1 = playing(&o)[0];
    // Simulate p_s1 actually having sounded on song 1, then dropping quiet (>500 ms ago).
    let mut peaks = vec![0.0f32; live::brain::SLOTS];
    peaks[p_s1] = 0.2;
    b.hold_meters(&peaks, 0.2, 0.0);
    // Move to s2 while s1's piano p_s1 is still unmuted (within TIDY_QUIET = 12 s).
    let sets_before = h.set_states.iter().filter(|&&s| s == p_s1).count();
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    // Past the 500 ms sounding window: ready_ahead sees p_s1 is idle & recently heard -> queues
    // pending_mute instead of calling SetState on the still-unmuted slot.
    let t0 = Instant::now() + Duration::from_secs(1);
    b.tick(&mut h, t0);
    assert_eq!(
        h.set_states.iter().filter(|&&s| s == p_s1).count(),
        sets_before,
        "ready_ahead must not call SetState on an unmuted recently-played device immediately"
    );
    b.quiet_idle(&mut o, t0);
    assert_eq!(last_gain(&o, p_s1), Some(0.0), "quiet_idle drains pending_mute and mutes p_s1");
    b.tick(&mut h, t0 + Duration::from_millis(20));
    assert_eq!(
        h.set_states.iter().filter(|&&s| s == p_s1).count(),
        sets_before,
        "still settling (20 ms < 100 ms)"
    );
    b.tick(&mut h, t0 + Duration::from_millis(150));
    assert!(
        h.set_states.iter().filter(|&&s| s == p_s1).count() > sets_before,
        "SetState runs once p_s1 is muted and settled"
    );
}

#[test]
fn freshly_spawned_device_does_not_receive_duplicate_set_state() {
    let d = tmp("no-dup-device-set-state");
    let sounds = d.join("sounds");
    for (g, step, prog) in [("s1", "v", 11), ("s2", "x", 22), ("s3", "y", 33)] {
        let mut s = rig::sounds::SongSounds::new(g, &format!("Song {g}"));
        let mut l = rig::sounds::Layer::new(PIANO);
        l.state = PluginState { program: prog, ..Default::default() };
        s.steps.entry(step.into()).or_default().layers.push(l);
        rig::sounds::save(&sounds, &s).unwrap();
    }
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain_with_devices(&d);
    b.start(&mut h, &mut o);
    let p_s1 = playing(&o)[0];
    // Both s1's device (started in start_devices with prog 11) and s2's gapless spare device
    // (spawned by free_device with prog 22) were already booted with their song's exact state:
    // neither should receive a redundant SetState right after spawn.
    assert!(
        h.set_states.is_empty(),
        "freshly spawned devices already loaded their startup spec state: {:?}",
        h.set_states
    );
    // Moving to s2 also needs no SetState on s2's freshly spawned device (already started with
    // prog 22); meanwhile s1's idle device (p_s1) IS reused for s3's different program (33).
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let p_s2 = playing(&o)[0];
    assert_ne!(p_s1, p_s2, "s2 plays on its own gapless device");
    assert!(
        !h.set_states.contains(&p_s2),
        "entering s2 must not send duplicate SetState to s2's freshly spawned device {p_s2}: {:?}",
        h.set_states
    );
    assert!(
        h.set_states.contains(&p_s1),
        "reusing s1's device {p_s1} for s3's different state still sends SetState: {:?}",
        h.set_states
    );
}
