//! Review tests for saving (autosave, saving by hand), without hardware. The fixture is the one of `brain.rs`.
#![allow(dead_code, unused_imports)]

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
    restarts: Vec<usize>,
    /// Slots told to take another sound in place (a device recalling a step's preset).
    set_states: Vec<usize>,
    /// The environment each slot's host was last started with.
    envs: HashMap<usize, Vec<(String, String)>>,
    /// Tempos told to each slot, in order.
    tempos: Vec<(usize, f64)>,
    /// Parameter names per slot where a test needs real ones ("P0"... otherwise).
    names: HashMap<usize, Vec<String>>,
    /// Device plugins' query answers (`rig::s4demo`), by slot.
    demos: HashMap<usize, rig::s4demo::Demo>,
    /// Where a test wants the order of host calls and renders: shared with `Rec::log`.
    log: Option<Rc<RefCell<Vec<String>>>>,
    /// Hosts start as a real one does, still loading (unreachable) until a test lets them in.
    slow_start: bool,
    loading: std::collections::HashSet<usize>,
}

impl Hosts for FakeHosts {
    fn assign_with(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)]) {
        self.envs.insert(slot, env.to_vec());
        if let Some((_, k)) = env.iter().find(|(k, _)| k == "PLUGIN_DEVICE").filter(|(_, k)| k != "fx") {
            self.demos.insert(slot, rig::s4demo::Demo::new(k, "A"));
        }
        self.assign(slot, plugin, state);
    }
    fn assign(&mut self, slot: usize, plugin: &Path, state: &PluginState) {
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
        if self.loading.contains(&slot) {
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
            let display = if name == "Rotary Speed" { ["Slow", "Fast", "Stop"][((v * 3.0) as usize).min(2)].to_string() } else { format!("{:.0}", v * 100.0) };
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
}

impl Out for Rec {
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

/// A song with its step definitions and the order they are walked in (a step may come back).
fn song(id: &str, steps: &[(&str, &str, u8)], order: &[&str]) -> Song {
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
        step_sequence: order.iter().map(|i| i.to_string()).collect(),
        program: None,
        chords: None,
        section_marker: None,
        group: None,
        medley_override: None,
    }
}

/// Song s1 walks Verse, Chorus, Verse, Chorus, Bridge, Chorus: three steps, six places.
const ORDER: [&str; 6] = ["v", "c", "v", "c", "b", "c"];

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
            Entry::Song(song("s1", &[("v", "Verse", 10), ("c", "Chorus", 11), ("b", "Bridge", 12)], &ORDER)),
            Entry::Song(song("s2", &[("x", "Intro", 20)], &["x"])),
            Entry::Song(song("s3", &[("y", "Intro", 21)], &["y"])),
            Entry::Song(song("s4", &[("z", "Intro", 22)], &["z"])),
        ],
    }
}

fn brain(dir: &Path) -> Brain {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    Brain::new(Paths { sounds: dir.join("sounds"), plugins, set: dir.join("setlist.json") }, set(), Position::start())
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("live-review-saving-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_save_that_fails_keeps_the_edits_of_a_song_that_was_let_go() {
    let d = tmp("failsave");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Manual }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    // Three songs on, the first is let go: saving by hand, its edits wait in memory for Save.
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    let unsaved = |b: &mut Brain, h: &FakeHosts| b.take_view(h, &[], 0.0, 0.0, true).unwrap().unsaved;
    assert_eq!(unsaved(&mut b, &h), vec!["Song s1".to_string()]);
    // The song's file cannot be written: a folder sits where it goes.
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    b.command(Cmd::Save, &mut h, &mut o);
    assert_eq!(unsaved(&mut b, &h), vec!["Song s1".to_string()], "a Save that failed keeps the edits for the next one");
    // Writable again: the next Save writes them.
    std::fs::remove_dir_all(&file).unwrap();
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(unsaved(&mut b, &h).is_empty());
    assert!(std::fs::read_to_string(&file).unwrap().contains("Piano"));
}

#[test]
fn a_sounds_file_that_could_not_be_read_is_still_kept_when_its_song_comes_back() {
    let d = tmp("unreadable");
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"{ half a fil").unwrap();
    std::fs::write(rig::sounds::backup(&file), b"also bad").unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Manual }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    // Let go with its edits waiting, then back: the file is still one that could not be read.
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.command(Cmd::Save, &mut h, &mut o);
    assert_eq!(std::fs::read(&file).unwrap(), b"{ half a fil", "the file that could not be read is kept as it is");
}

#[test]
fn autosave_that_cannot_write_a_song_being_let_go_keeps_its_edits_for_when_it_comes_back() {
    let d = tmp("autofail");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Auto }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    // The song's file cannot be written (a folder sits where it goes) when the song is let go.
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    std::fs::remove_dir_all(&file).unwrap();
    // Back on the song: the sound added is still there, and is written now.
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers.len(), 1, "the edit a failed autosave could not write is kept");
    b.command(Cmd::Save, &mut h, &mut o);
    assert!(std::fs::read_to_string(&file).unwrap().contains("Piano"));
}

#[test]
fn a_sound_added_after_a_soloed_one_was_removed_does_not_start_soloed() {
    let d = tmp("solo");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Organ".into() }, &mut h, &mut o);
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    b.command(Cmd::RemoveLayer, &mut h, &mut o); // the Organ: selected since it was added
    b.command(Cmd::AddLayer { plugin: "Synth".into() }, &mut h, &mut o); // takes the slot the Organ left
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.layers.len(), 2);
    assert!(v.layers.iter().all(|l| !l.solo), "nothing is soloed: the soloed sound is gone");
}

/// Writes song `id`'s sounds file with `n` parts (named P1..), as a hand edit could.
fn parts_file(d: &Path, id: &str, n: usize, variation_a: Option<u8>) {
    let mut s = rig::sounds::SongSounds::new(id, &format!("Song {id}"));
    s.parts.list = (0..n).map(|i| rig::parts::Part { name: format!("P{}", i + 1), ..Default::default() }).collect();
    if let Some(bits) = variation_a {
        s.parts.set_variation(0, bits);
    }
    rig::sounds::save(&d.join("sounds"), &s).unwrap();
}

#[test]
fn a_mute_of_a_ninth_part_in_a_hand_edited_song_does_nothing() {
    let d = tmp("nine-parts");
    parts_file(&d, "s1", 9, None);
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Sequencer { on: true }, &mut h, &mut o);
    b.command(Cmd::PartMute { part: 8 }, &mut h, &mut o);
    b.command(Cmd::PartMute { part: 0 }, &mut h, &mut o);
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().parts.is_some());
}

#[test]
fn a_new_song_starts_with_no_mutes_past_its_parts() {
    let d = tmp("stale-mutes");
    parts_file(&d, "s1", 2, None);
    parts_file(&d, "s2", 1, Some(0));
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::Sequencer { on: true }, &mut h, &mut o);
    b.command(Cmd::PartMute { part: 1 }, &mut h, &mut o); // the second part of song 1
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    let pv = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().parts.unwrap();
    assert_eq!(pv.variation, 0, "song 2's variation A (nothing muted) is the one playing");
    assert!(o.render.iter().rev().find_map(|m| if let ToRender::PartMute { part: 1, mute } = m { Some(*mute) } else { None }) == Some(false), "the render thread's mute of a second part is lifted too");
}

#[test]
fn a_new_meter_for_the_song_playing_is_told_to_the_engine() {
    let d = tmp("meter");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    // The set synced again: the song playing is now in 3/4.
    let mut s = set();
    if let Some(Entry::Song(song)) = s.entries.first_mut() {
        song.meter = Some(setlist::Meter { beats: 3, unit: 4 });
    }
    setlist::Cache::new(d.join("setlist.json")).save(&s).unwrap();
    b.command(Cmd::ReloadSet, &mut h, &mut o);
    let told = o.render.iter().rev().find_map(|m| if let ToRender::Transport { beats, unit, .. } = m { Some((*beats, *unit)) } else { None });
    assert_eq!(told, Some((3, 4)));
}

#[test]
fn a_pad_numbered_0_on_play_does_nothing() {
    let d = tmp("pad0");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Screen { name: "play".into() }, &mut h, &mut o);
    b.surface(FromRender::Pad { pad: 0, velocity: 100 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers.len(), 1);
}

#[test]
fn save_keeps_and_names_the_edits_of_a_song_let_go_whose_file_could_not_be_read() {
    let d = tmp("unreadable-kept");
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"{ half a fil").unwrap();
    std::fs::write(rig::sounds::backup(&file), b"also bad").unwrap();
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Manual }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    b.command(Cmd::Save, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.unsaved, vec!["Song s1".to_string()], "not written, so still not saved");
    assert!(v.message.contains("could not be read"), "Save says why: {}", v.message);
    assert_eq!(std::fs::read(&file).unwrap(), b"{ half a fil");
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers.len(), 1, "the edits are still there");
}

#[test]
fn another_plugin_keeps_the_sends_channel_fade_and_a_name_the_player_gave() {
    let d = tmp("plugin");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    b.command(Cmd::SetSend { unit: 0, value: 0.4 }, &mut h, &mut o);
    b.command(Cmd::Channel { delta: 3 }, &mut h, &mut o);
    b.command(Cmd::Fade { delta: 4 }, &mut h, &mut o);
    b.command(Cmd::RenameLayer { layer: 0, name: "Left hand".into() }, &mut h, &mut o);
    let before = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].clone();
    b.command(Cmd::SetPlugin { plugin: "Organ".into() }, &mut h, &mut o);
    let l = b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].clone();
    assert_eq!(l.plugin, "Organ");
    assert_eq!((l.sends.clone(), l.channel, l.fade), (before.sends.clone(), before.channel, before.fade), "where and how it plays stays");
    assert!(before.sends[0] > 0.3 && before.channel == 3 && before.fade == 4, "the edits took: {before:?}");
    assert_eq!(l.name, "Left hand", "the name the player gave stays");
    // A name that was only the plugin's follows the new plugin.
    b.command(Cmd::RenameLayer { layer: 0, name: String::new() }, &mut h, &mut o);
    b.command(Cmd::SetPlugin { plugin: "Synth".into() }, &mut h, &mut o);
    assert_eq!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().layers[0].name, "Synth");
}

#[test]
fn an_autosave_that_failed_is_tried_again_without_a_new_edit() {
    let d = tmp("retry");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Auto }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    let t0 = Instant::now();
    b.tick(&mut h, t0 + Duration::from_secs(3));
    assert!(file.is_dir(), "not written: a folder is in the way");
    std::fs::remove_dir_all(&file).unwrap();
    // No new edit: the autosave tries again by itself, after a wait.
    b.tick(&mut h, t0 + Duration::from_secs(120));
    assert!(std::fs::read_to_string(&file).unwrap().contains("Piano"), "the failed autosave is tried again");
}

#[test]
fn autosave_writes_a_song_whose_write_failed_when_it_was_let_go_without_going_back_to_it() {
    let d = tmp("keptauto");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Auto }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.unsaved, vec!["Song s1".to_string()], "the screen names the song whose autosave failed");
    std::fs::remove_dir_all(&file).unwrap();
    b.tick(&mut h, Instant::now() + Duration::from_secs(120));
    assert!(std::fs::read_to_string(&file).unwrap().contains("Piano"), "the autosave tick writes it");
    assert!(b.take_view(&h, &[], 0.0, 0.0, true).unwrap().unsaved.is_empty());
}

#[test]
fn shutdown_with_autosave_writes_a_song_whose_write_failed_when_it_was_let_go() {
    let d = tmp("keptstop");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::SaveMode { mode: rig::sounds::SaveMode::Auto }, &mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let file = rig::sounds::path(&d.join("sounds"), "s1");
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    b.command(Cmd::Goto { song: 3, step: 0 }, &mut h, &mut o);
    std::fs::remove_dir_all(&file).unwrap();
    b.save_all(&mut h);
    assert!(std::fs::read_to_string(&file).unwrap().contains("Piano"), "the stop writes it");
}
