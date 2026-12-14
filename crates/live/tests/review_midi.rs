//! Review tests for the MIDI area (Follow PC), without hardware. The fixture is the one of `brain.rs`.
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
            Entry::Song(song("s3", &[], &[])), // a song without steps: it plays as one
        ],
    }
}

fn brain(dir: &Path) -> Brain {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    Brain::new(Paths { sounds: dir.join("sounds"), plugins, set: dir.join("setlist.json") }, set(), Position::start())
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("live-review-midi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn usb_ports() -> Vec<live::ports::PortInfo> {
    let mut t = live::ports::PortTable::new(true, true);
    t.update(&[live::ports::Found { name: "KB".into(), dev: "hw:3,0".into(), input: true, output: false }]);
    t.ports
}

/// A row learned at place `at` of song s1 with program `pc`; returns what the Rig page shows for it.
fn learn_at(b: &mut Brain, h: &mut FakeHosts, o: &mut Rec, kb: u8, at: usize, pc: u8) -> String {
    b.command(Cmd::Goto { song: 0, step: at }, h, o);
    assert_eq!(b.position(), Position { song: 0, step: at });
    b.command(Cmd::PatchAdd, h, o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, pc, 0] }, h, o);
    b.take_view(h, &[], 0.0, 0.0, true).unwrap().patches.last().unwrap().target.clone()
}

#[test]
fn follow_pc_in_a_song_that_repeats_a_step_goes_to_the_step_its_row_shows() {
    let d = tmp("follow-pc-repeat");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    // The Bridge is the song's third step and the fifth place of its order.
    assert_eq!(learn_at(&mut b, &mut h, &mut o, kb, 4, 7), "Song s1 · Bridge");
    // The second Verse is the third place of the order: its row is the Verse's, not the Bridge's.
    assert_eq!(learn_at(&mut b, &mut h, &mut o, kb, 2, 8), "Song s1 · Verse");
    b.command(Cmd::FollowPc { on: true }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 7, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 4 }, "program 8 goes to the Bridge, the only place that plays it");
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 8, 0] }, &mut h, &mut o);
    let at = b.position();
    assert_eq!((at.song, ORDER[at.step]), (0, "v"), "program 9 goes to a Verse");
    // What was saved names the steps by their ids.
    let g = rig::sounds::Global::load(&d.join("sounds"));
    assert_eq!(g.patches.iter().map(|p| p.step_id.as_str()).collect::<Vec<_>>(), ["b", "v"]);
}

#[test]
fn a_step_played_twice_has_one_row_and_a_song_without_steps_has_its_own() {
    let d = tmp("follow-pc-rows");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    // The Verse at its first place, then learned again at its second: the same row, no second one.
    assert_eq!(learn_at(&mut b, &mut h, &mut o, kb, 0, 8), "Song s1 · Verse");
    assert_eq!(learn_at(&mut b, &mut h, &mut o, kb, 2, 9), "Song s1 · Verse");
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.patches.len(), 1, "one row for the Verse: {:?}", v.patches.iter().map(|p| &p.label).collect::<Vec<_>>());
    assert!(v.patches[0].label.starts_with("PC 10"), "it answers the program learned last: {}", v.patches[0].label);
    // A song without steps: its row is the song's, and a program goes there.
    b.command(Cmd::Goto { song: 2, step: 0 }, &mut h, &mut o);
    b.command(Cmd::PatchAdd, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 30, 0] }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert_eq!(v.patches.len(), 2);
    assert!(v.patches[1].here && v.patches[1].target.starts_with("Song s3"), "{}", v.patches[1].target);
    b.command(Cmd::FollowPc { on: true }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 0, step: 4 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 30, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 2, step: 0 });
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 9, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 0 }, "the Verse's row goes to the first place that plays it");
}

#[test]
fn another_device_plugged_in_sends_nothing_again_to_an_instrument_that_stayed() {
    let d = tmp("third-device");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(ports_with_synth(true), &mut o);
    let synth = ports_with_synth(true).iter().find(|p| p.name == "Synth").unwrap().id;
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    for _ in 0..4 {
        let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
        if v.layers[0].midi_out.as_ref().unwrap().device == "Synth" {
            break;
        }
        b.command(Cmd::MidiLayer { field: "device".into(), delta: 1 }, &mut h, &mut o);
    }
    b.command(Cmd::MidiLayer { field: "program".into(), delta: 5 }, &mut h, &mut o);
    assert!(o.usb.contains(&(synth, vec![0xC0, 4])), "program 5 goes to the synth: {:?}", o.usb);
    o.usb.clear();
    let mut t = live::ports::PortTable { ports: ports_with_synth(true), gen: 1 };
    t.update(&[
        live::ports::Found { name: "KB".into(), dev: "hw:3,0".into(), input: true, output: false },
        live::ports::Found { name: "Synth".into(), dev: "hw:4,0".into(), input: false, output: true },
        live::ports::Found { name: "Pad".into(), dev: "hw:5,0".into(), input: true, output: true },
    ]);
    assert_eq!(t.ports.len(), 5, "the pad controller is a fifth port");
    b.set_ports(t.ports, &mut o);
    assert!(!o.usb.iter().any(|(p, _)| *p == synth), "nothing goes to the synth again: {:?}", o.usb);
}

/// The keyboard and a synth on USB; `synth`: the synth is plugged in now (it keeps its port).
fn ports_with_synth(synth: bool) -> Vec<live::ports::PortInfo> {
    let kb = live::ports::Found { name: "KB".into(), dev: "hw:3,0".into(), input: true, output: false };
    let sy = live::ports::Found { name: "Synth".into(), dev: "hw:4,0".into(), input: false, output: true };
    let mut t = live::ports::PortTable::new(true, true);
    t.update(&[kb.clone(), sy]);
    if !synth {
        t.update(&[kb]);
    }
    t.ports
}

#[test]
fn an_instrument_that_was_unplugged_gets_its_program_again_when_it_is_back() {
    let d = tmp("replug");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(ports_with_synth(true), &mut o);
    let synth = ports_with_synth(true).iter().find(|p| p.name == "Synth").unwrap().id;
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    for _ in 0..4 {
        let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
        if v.layers[0].midi_out.as_ref().unwrap().device == "Synth" {
            break;
        }
        b.command(Cmd::MidiLayer { field: "device".into(), delta: 1 }, &mut h, &mut o);
    }
    b.command(Cmd::MidiLayer { field: "program".into(), delta: 5 }, &mut h, &mut o);
    assert!(o.usb.contains(&(synth, vec![0xC0, 4])), "program 5 goes to the synth: {:?}", o.usb);
    // Its cable is pulled and put back (or it was switched off and on): it is at its own
    // program again, so the step's program goes out once more.
    b.set_ports(ports_with_synth(false), &mut o);
    o.usb.clear();
    b.set_ports(ports_with_synth(true), &mut o);
    assert!(o.usb.contains(&(synth, vec![0xC0, 4])), "the program again once it is back: {:?}", o.usb);
}

fn out_target(port: u8, channel: u8, pass: rig::midi::Pass) -> Option<live::midiout::OutTarget> {
    Some(live::midiout::OutTarget { port, channel, pass: pass.bits() })
}

#[test]
fn a_bend_mod_wheel_and_aftertouch_held_over_a_step_change_return_to_rest() {
    use rig::midi::Pass;
    let mut o = live::midiout::Outs::default();
    o.set(0, out_target(1, 2, Pass::default()), &mut |_, _, _| {});
    assert!(o.map(0, [0xE0, 0, 100]).is_some());
    assert!(o.map(0, [0xB0, 1, 90]).is_some());
    assert!(o.map(0, [0xD0, 70, 0]).is_some());
    // The next step's layer plays the same device and channel, without bend, mod wheel or aftertouch.
    let narrow = Pass { bend: false, modwheel: false, aftertouch: false, ..Pass::default() };
    let mut got = Vec::new();
    o.set(0, out_target(1, 2, narrow), &mut |p, m, n| got.push((p, m, n)));
    assert!(got.contains(&(1, [0xE1, 0, 64], 3)), "the bend back to its centre: {got:?}");
    assert!(got.contains(&(1, [0xB1, 1, 0], 3)), "the mod wheel back to 0: {got:?}");
    assert!(got.contains(&(1, [0xD1, 0, 0], 2)), "aftertouch back to 0: {got:?}");
    got.clear();
    o.set(0, out_target(1, 2, Pass::default()), &mut |p, m, n| got.push((p, m, n)));
    o.set(0, out_target(1, 2, narrow), &mut |p, m, n| got.push((p, m, n)));
    assert!(got.is_empty(), "nothing when they were at rest already: {got:?}");
    // A layer that leaves (or moves to another device) puts what it moved back too.
    o.set(0, out_target(1, 2, Pass::default()), &mut |_, _, _| {});
    o.map(0, [0xE0, 0, 30]);
    o.map(0, [0xE0, 0, 64]);
    o.map(0, [0xB0, 1, 20]);
    o.set(0, None, &mut |p, m, n| got.push((p, m, n)));
    assert!(got.contains(&(1, [0xB1, 1, 0], 3)), "{got:?}");
    assert!(!got.iter().any(|(_, m, _)| m[0] & 0xF0 == 0xE0), "the bend was back at its centre: {got:?}");
}

#[test]
fn a_row_learned_with_a_bank_still_answers_its_program_after_a_restart() {
    let d = tmp("pc-bank-restart");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    b.command(Cmd::Goto { song: 0, step: 4 }, &mut h, &mut o);
    b.command(Cmd::PatchAdd, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xB0, 0, 2] }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 7, 0] }, &mut h, &mut o);
    b.command(Cmd::FollowPc { on: true }, &mut h, &mut o);
    // lived restarts; the controller sends the program alone (its bank was sent before).
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 7, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 4 }, "no bank heard yet: the row's program answers");
    // Once a bank is heard it counts: bank 3's program 8 is not this row.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xB0, 0, 3] }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 7, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 1, step: 0 }, "bank 3 is not the row's bank 2");
}

#[test]
fn a_program_learned_on_a_second_row_is_taken_off_the_first() {
    let d = tmp("pc-twice");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(usb_ports(), &mut o);
    let kb = usb_ports().iter().find(|p| p.name == "KB").unwrap().id;
    learn_at(&mut b, &mut h, &mut o, kb, 4, 7);
    learn_at(&mut b, &mut h, &mut o, kb, 0, 7);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    let labels: Vec<_> = v.patches.iter().map(|p| (p.target.clone(), p.label.clone())).collect();
    assert!(labels[0].1.starts_with("PC –"), "the Bridge's row lost program 8: {labels:?}");
    assert!(labels[1].1.starts_with("PC 8"), "{labels:?}");
    assert!(v.message.contains("Bridge"), "the learn says which row it was taken off: {}", v.message);
    b.command(Cmd::FollowPc { on: true }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: kb, msg: [0xC0, 7, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 0 }, "program 8 goes where it was learned last");
}

#[test]
fn a_role_from_a_later_version_is_left_out_and_the_rest_of_the_rig_loads() {
    let d = tmp("unknown-role");
    let sounds = d.join("sounds");
    std::fs::create_dir_all(&sounds).unwrap();
    let mut g = rig::sounds::Global::default();
    g.follow_pc = true;
    g.midi_roles = vec![rig::midi::DeviceRoles { name: "FCB".into(), roles: vec![rig::midi::Role::Pedals], ..Default::default() }];
    let mut j: serde_json::Value = serde_json::to_value(&g).unwrap();
    j["midi_roles"][0]["roles"] = serde_json::json!(["looper", "pedals"]);
    std::fs::write(rig::sounds::Global::path(&sounds), serde_json::to_string(&j).unwrap()).unwrap();
    let back = rig::sounds::Global::load(&sounds);
    assert!(back.follow_pc, "the rig's other settings load");
    assert_eq!(back.midi_roles[0].roles, vec![rig::midi::Role::Pedals]);
}

#[test]
fn settings_with_data_bytes_over_127_are_dropped_when_a_layer_is_read() {
    let m: rig::midi::MidiOut = serde_json::from_str(r#"{"device":"MIDI","channel":1,"send":[[176,74,64],[176,200,1],[176,71,255],[16,1,1],[176,7,300],[192,5,0]]}"#).unwrap();
    assert_eq!(m.send, vec![[0xB0, 74, 64], [0xC0, 5, 0]], "only whole channel messages stay");
}

#[test]
fn two_devices_with_one_name_keep_their_names_when_the_first_is_unplugged() {
    let root = tmp("same-name");
    let card = |c: u32| {
        std::fs::create_dir_all(root.join(format!("card{c}"))).unwrap();
        std::fs::write(root.join(format!("card{c}/midi0")), "KB\n\nOutput 0\n  Tx bytes     : 0\n").unwrap();
    };
    card(3);
    card(4);
    let first = live::ports::scan(&root, &[], &[]);
    assert_eq!(first.iter().map(|f| (f.name.as_str(), f.dev.as_str())).collect::<Vec<_>>(), [("KB", "hw:3,0"), ("KB 2", "hw:4,0")]);
    std::fs::remove_dir_all(root.join("card3")).unwrap();
    let then = live::ports::scan(&root, &[], &first);
    assert_eq!(then.iter().map(|f| (f.name.as_str(), f.dev.as_str())).collect::<Vec<_>>(), [("KB 2", "hw:4,0")], "the second keeps its name, port and roles");
    // The first comes back on another card: it gets its own name again.
    card(5);
    let back = live::ports::scan(&root, &[], &then);
    assert_eq!(back.iter().map(|f| (f.name.as_str(), f.dev.as_str())).collect::<Vec<_>>(), [("KB 2", "hw:4,0"), ("KB", "hw:5,0")]);
}

fn last_gain(o: &Rec, s: usize) -> Option<f32> {
    o.render.iter().rev().find_map(|c| match c { ToRender::Gain { slot, gain } if *slot as usize == s => Some(*gain), _ => None })
}

#[test]
fn solo_works_on_a_midi_out_layer_as_on_any_sound() {
    let d = tmp("solo-out");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.command(Cmd::AddLayer { plugin: "Piano".into() }, &mut h, &mut o);
    let piano = (0..live::brain::SLOTS).find(|s| o.last_current().unwrap() & (1 << s) != 0).unwrap();
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    let out_bits = |o: &Rec| o.last_current().unwrap() >> live::brain::SLOTS;
    assert_ne!(out_bits(&o), 0, "the MIDI out layer plays");
    // Soloing the MIDI out layer: it plays, the piano does not.
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
    assert!(v.layers[1].solo, "the MIDI out layer shows soloed");
    assert_ne!(out_bits(&o), 0, "the soloed MIDI out layer still plays");
    assert_eq!(last_gain(&o, piano), Some(0.0), "the piano is quiet");
    // Soloing the piano instead: the MIDI out layer is quiet; a solo on both plays both.
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    b.command(Cmd::LayerSolo { layer: 0 }, &mut h, &mut o);
    assert_eq!(out_bits(&o), 0, "a MIDI out layer not soloed is quiet");
    b.command(Cmd::LayerSolo { layer: 1 }, &mut h, &mut o);
    assert_ne!(out_bits(&o), 0);
    assert_eq!(last_gain(&o, piano), Some(1.0));
}

#[test]
fn a_normally_closed_footswitch_set_as_reversed_taps_on_and_never_reads_as_held() {
    use live::footswitch::{Action, Footswitch};
    // As the plain switch reads it: at rest it sends 127, pressed 0. A rest reads as a hold.
    let mut plain = Footswitch::new(69, 100);
    plain.on_msg([0xB0, 69, 127], 0);
    assert_eq!(plain.poll(200), Some(Action::Prev), "the plain switch takes the rest for a hold");
    let mut f = Footswitch::new(69, 100).reversed(true);
    assert_eq!(f.on_msg([0xB0, 69, 127], 0), None, "at rest");
    assert_eq!(f.poll(200), None, "rest is no hold");
    assert_eq!(f.on_msg([0xB0, 69, 0], 300), None, "pressed");
    assert_eq!(f.on_msg([0xB0, 69, 127], 310), Some(Action::Next), "a tap");
    f.on_msg([0xB0, 69, 0], 400);
    assert_eq!(f.poll(500), Some(Action::Prev), "a hold");
}

/// The out slot the last `ToRender::Out` for `channel` went to.
fn out_slot_for(o: &Rec, channel: u8) -> Option<u8> {
    o.render.iter().rev().find_map(|c| match c { ToRender::Out { k, target: Some(t) } if t.channel == channel => Some(*k), _ => None })
}

#[test]
fn with_every_out_slot_used_a_new_target_takes_the_one_played_longest_ago() {
    let d = tmp("out-steal");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    // The Verse plays MIDI OUT channel 1, the Chorus channels 2-8: all eight out slots used.
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    let verse = out_slot_for(&o, 1).unwrap();
    b.command(Cmd::Goto { song: 0, step: 1 }, &mut h, &mut o);
    for ch in 2..=8 {
        b.command(Cmd::AddMidiOut, &mut h, &mut o);
        b.command(Cmd::MidiLayer { field: "channel".into(), delta: ch - 1 }, &mut h, &mut o);
    }
    // Back to the Verse (a key held there now), then the next song, whose layer plays channel 1
    // as the Verse did and is moved to channel 9.
    b.command(Cmd::Goto { song: 0, step: 0 }, &mut h, &mut o);
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    b.command(Cmd::MidiLayer { field: "channel".into(), delta: 8 }, &mut h, &mut o);
    let k = out_slot_for(&o, 9).unwrap();
    assert_ne!(k, verse, "the slot just played (its note may still be held) is not taken while the Chorus's are older");
}

#[test]
fn follow_pc_ignores_the_echo_of_the_program_a_step_just_sent() {
    // An instrument that is both a MIDI out layer's target and an input sends back the program it
    // was just given. That echo is not the player choosing a song (ours, review 10 Dec).
    let synth_io = || {
        let mut t = live::ports::PortTable::new(true, true);
        t.update(&[live::ports::Found { name: "Synth".into(), dev: "hw:4,0".into(), input: true, output: true }]);
        t.ports
    };
    let d = tmp("follow-pc-echo");
    let (mut h, mut o) = (FakeHosts::default(), Rec::default());
    let mut b = brain(&d);
    b.start(&mut h, &mut o);
    b.set_ports(synth_io(), &mut o);
    let synth = synth_io().iter().find(|p| p.name == "Synth").unwrap().id;
    // A row: the synth's program 5 goes to the Bridge.
    assert_eq!(learn_at(&mut b, &mut h, &mut o, synth, 4, 4), "Song s1 · Bridge");
    b.command(Cmd::FollowPc { on: true }, &mut h, &mut o);
    // Song s2's step plays the synth on program 5.
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.command(Cmd::AddMidiOut, &mut h, &mut o);
    for _ in 0..4 {
        let v = b.take_view(&h, &[], 0.0, 0.0, true).unwrap();
        if v.layers[0].midi_out.as_ref().unwrap().device == "Synth" {
            break;
        }
        b.command(Cmd::MidiLayer { field: "device".into(), delta: 1 }, &mut h, &mut o);
    }
    o.usb.clear();
    b.command(Cmd::MidiLayer { field: "program".into(), delta: 5 }, &mut h, &mut o);
    assert!(o.usb.contains(&(synth, vec![0xC0, 4])), "program 5 goes to the synth: {:?}", o.usb);
    // The synth echoes it: the set stays.
    b.surface(FromRender::PortProgram { port: synth, msg: [0xC0, 4, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 1, step: 0 }, "the echo does not move the set");
    // Another program from the synth is the player's: it is followed as before.
    assert_eq!(learn_at(&mut b, &mut h, &mut o, synth, 0, 9), "Song s1 · Verse");
    b.command(Cmd::Goto { song: 1, step: 0 }, &mut h, &mut o);
    b.surface(FromRender::PortProgram { port: synth, msg: [0xC0, 9, 0] }, &mut h, &mut o);
    assert_eq!(b.position(), Position { song: 0, step: 0 });
}
