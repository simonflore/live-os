// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI layers, the brain's side (`rig::midi`, `docs/midi.md`): where each layer takes its notes
//! from (the devices plugged in, the aux keyboard, Keys → Aux), and the step's MIDI out layers:
//! which of the render thread's out slots each plays on, their programs and volumes.

use super::*;
use crate::midiout::{OutTarget, MAX_OUT};
use crate::ports::PortInfo;
use crate::zone::{PORT_DIN, PORT_KEYS, PORT_NONE};
use rig::midi::{DeviceRoles, MidiOut, Role, PASS_NAMES};
use rig::proto::{MidiDeviceView, MidiOutView};

/// The brain's MIDI state.
pub(super) struct MidiState {
    /// The devices lived knows (`crate::ports::PortTable`), as last told.
    pub ports: Vec<PortInfo>,
    pub aux_device: String,
    pub aux_channel: u8,
    /// Per out slot: the device and channel it plays. A slot keeps its target for as long as it
    /// can, so a note held into the next step ends where it started.
    pub slots: [Option<(String, u8)>; MAX_OUT],
    /// The out slots the step plays (bits `SLOTS + k`).
    pub mask: u64,
    /// Per (port, channel): the bank and program last sent, and the volume.
    pub programs: HashMap<(u8, u8), Vec<[u8; 3]>>,
    pub volumes: HashMap<(u8, u8), u8>,
    /// Q-Link ticks not yet a whole step, per Q-Link (a MIDI out layer's settings are stepped).
    pub knob_ticks: [i32; 4],
    /// Per (port, channel): the settings (`MidiOut::send`) last sent.
    pub sent: HashMap<(u8, u8), Vec<[u8; 3]>>,
    /// The roles the player set, by device name (`Global::midi_roles`).
    pub roles: Vec<DeviceRoles>,
    /// Per port: MIDI in and out since the last view, and the last message in.
    pub rx: [bool; crate::midiout::MAX_PORTS],
    pub tx: [bool; crate::midiout::MAX_PORTS],
    pub last: [Option<[u8; 3]>; crate::midiout::MAX_PORTS],
    /// The render thread's port roles as last sent, so they go again only when they change.
    pub told: Vec<ToRender>,
    /// Follow PC and its table (`Global::follow_pc`, `Global::patches`).
    pub follow_pc: bool,
    pub patches: Vec<rig::midi::Patch>,
    /// Per (port, channel 1-16): the bank select last sent (MSB, LSB).
    pub bank: HashMap<(u8, u8), (Option<u8>, Option<u8>)>,
    /// The row waiting for a program to come in.
    pub pc_learning: Option<usize>,
}

impl MidiState {
    pub fn new(g: &rig::sounds::Global) -> MidiState {
        MidiState {
            ports: crate::ports::PortTable::new(true, true).ports,
            aux_device: g.aux_device.clone(),
            aux_channel: g.aux_channel.clamp(1, 16),
            slots: Default::default(),
            mask: 0,
            programs: HashMap::new(),
            volumes: HashMap::new(),
            knob_ticks: [0; 4],
            sent: HashMap::new(),
            roles: g.midi_roles.clone(),
            rx: [false; crate::midiout::MAX_PORTS],
            tx: [false; crate::midiout::MAX_PORTS],
            last: [None; crate::midiout::MAX_PORTS],
            told: Vec::new(),
            follow_pc: g.follow_pc,
            patches: g.patches.clone(),
            bank: HashMap::new(),
            pc_learning: None,
        }
    }

    /// Device `name`'s roles: those set, else its defaults, with Aux when it is the aux keyboard.
    pub fn roles_of(&self, name: &str, input: bool, output: bool) -> Vec<Role> {
        let mut v = match self.roles.iter().find(|d| d.name == name) {
            Some(d) => d.roles.iter().copied().filter(|r| *r != Role::Aux).collect(),
            None => rig::midi::default_roles(name, input, output),
        };
        if input && name == self.aux_device {
            v.push(Role::Aux);
        }
        v.retain(|r| if r.is_input() { input } else { output });
        v.sort_by_key(|r| rig::midi::ROLES.iter().position(|x| x == r));
        v
    }

    fn has(&self, p: &PortInfo, r: Role) -> bool {
        self.roles_of(&p.name, p.input, p.output).contains(&r)
    }

    pub(super) fn port_of(&self, name: &str) -> Option<&PortInfo> {
        self.ports.iter().find(|p| p.name == name)
    }

    /// The devices a layer's channel can come from, in turn: any input, then each input.
    fn inputs(&self) -> Vec<String> {
        std::iter::once(String::new()).chain(self.ports.iter().filter(|p| p.input && p.id != PORT_KEYS).map(|p| p.name.clone())).collect()
    }

    /// The devices a MIDI out layer can play: the instruments (Sound) first.
    fn outputs(&self) -> Vec<String> {
        let mut outs: Vec<&PortInfo> = self.ports.iter().filter(|p| p.output).collect();
        outs.sort_by_key(|p| !self.has(p, Role::Sound));
        let mut v: Vec<String> = outs.iter().map(|p| p.name.clone()).collect();
        if v.is_empty() {
            v.push(rig::midi::DIN.into());
        }
        v
    }
}

/// Q-Link ticks per step of a MIDI out layer's setting.
const MIDI_KNOB_TICKS: i32 = 4;

/// `list` moved on by `delta` from `cur` (the first when `cur` is not in it).
fn cycle(list: &[String], cur: &str, delta: i32) -> String {
    if list.is_empty() {
        return cur.into();
    }
    let i = list.iter().position(|x| x == cur).map_or(0, |i| (i as i32 + delta).rem_euclid(list.len() as i32) as usize);
    list[i].clone()
}

/// An optional 0..=max moved by `delta`, with None below 0.
fn step_opt(v: Option<u8>, delta: i32, max: i32) -> Option<u8> {
    let n = v.map_or(-1, |v| v as i32) + delta;
    (n >= 0).then(|| n.min(max) as u8)
}

impl Brain {
    /// The zone the render thread gives `l` now: its keys, with the input it takes resolved
    /// against the devices plugged in, the aux keyboard and Keys → Aux.
    pub(super) fn zone_of(&self, l: &Layer) -> Zone {
        let m = &self.midi;
        let mut z = Zone::of_in(l, self.song_transpose());
        let named = |name: &str| if name.is_empty() { None } else { Some(m.port_of(name).map_or(PORT_NONE, |p| p.id)) };
        if l.aux {
            if l.aux_keys {
                (z.port, z.channel) = (Some(PORT_KEYS), 0);
            } else {
                (z.port, z.channel) = (named(&m.aux_device), m.aux_channel);
            }
        } else if l.channel == 0 {
            z.port = Some(PORT_KEYS);
        } else {
            z.port = named(&l.input);
        }
        z
    }

    /// Sends the step's MIDI out layers to the render thread (their out slots, zones and
    /// targets), with each one's program and volume where they changed. Their slots' mask.
    pub(super) fn apply_midi(&mut self, o: &mut dyn Out) -> u64 {
        let on_ii = self.on_ii();
        let soloing = self.soloing();
        let outs: Vec<(Layer, MidiOut)> = self
            .cur_layers()
            .map(|(ls, _)| ls.iter().filter_map(|l| Some((l.clone(), l.out.clone()?))).filter(|(l, _)| !l.muted(on_ii) && !soloing).collect())
            .unwrap_or_default();
        let want: Vec<(String, u8)> = outs.iter().map(|(_, m)| (m.device.clone(), m.channel.clamp(1, 16))).collect();
        let mut mask = 0u64;
        let mut taken = [false; MAX_OUT];
        for (i, (l, m)) in outs.iter().enumerate() {
            let key = &want[i];
            // Its slot: the one that plays this device and channel already, else one that plays
            // nothing the step wants.
            let k = (0..MAX_OUT)
                .find(|&k| !taken[k] && self.midi.slots[k].as_ref() == Some(key))
                .or_else(|| (0..MAX_OUT).find(|&k| !taken[k] && self.midi.slots[k].is_none()))
                .or_else(|| (0..MAX_OUT).find(|&k| !taken[k] && !self.midi.slots[k].as_ref().is_some_and(|s| want.contains(s))));
            let Some(k) = k else {
                self.message = format!("More than {MAX_OUT} MIDI out layers on one step: {} is left out", l.name);
                continue;
            };
            let Some(port) = self.midi.port_of(&m.device).map(|p| p.id) else { continue };
            taken[k] = true;
            self.midi.slots[k] = Some(key.clone());
            let slot = SLOTS + k;
            o.render(ToRender::Zone { slot: slot as u8, zone: self.zone_of(l) });
            o.render(ToRender::Arp { slot: slot as u8, arp: l.arp.as_ref().map(|a| a.settings()) });
            o.render(ToRender::Out { k: k as u8, target: Some(OutTarget { port, channel: key.1, pass: m.pass.bits() }) });
            mask |= 1 << slot;
            // Its program when it changed for this device and channel; then the settings it
            // sends that changed (all of them after a program change: the instrument reset them).
            let bytes = m.program_bytes();
            let mut fresh = false;
            if !bytes.is_empty() && self.midi.programs.get(&(port, key.1)) != Some(&bytes) {
                for b in &bytes {
                    o.midi(port, &b[..rig::midi::msg_len(b[0]) as usize]);
                }
                self.midi.programs.insert((port, key.1), bytes);
                fresh = true;
            }
            let sent = self.midi.sent.entry((port, key.1)).or_default();
            if fresh {
                sent.clear();
            }
            for c in m.send.iter().filter(|c| (0x80..0xF0).contains(&c[0])) {
                if !sent.contains(c) {
                    o.midi(port, &c[..rig::midi::msg_len(c[0]) as usize]);
                    sent.retain(|x| x[..2] != c[..2]);
                    sent.push(*c);
                }
            }
            if m.volume {
                let v = rig::midi::volume_cc(l.level_db);
                if self.midi.volumes.get(&(port, key.1)) != Some(&v) {
                    o.midi(port, &[0xB0 | (key.1 - 1), 7, v]);
                    self.midi.volumes.insert((port, key.1), v);
                }
            }
        }
        self.midi.mask = mask;
        mask
    }

    /// The MIDI out layers and every sound's input again, after an edit or a device change.
    pub(super) fn refresh_midi(&mut self, o: &mut dyn Out) {
        let zones: Vec<(usize, Zone)> =
            self.cur_layers().map(|(ls, ss)| ls.iter().zip(ss).filter(|(l, &s)| s != NO_SLOT && !l.is_midi_out()).map(|(l, &s)| (s, self.zone_of(l))).collect()).unwrap_or_default();
        for (s, zone) in zones {
            o.render(ToRender::Zone { slot: s as u8, zone });
        }
        let m = self.apply_midi(o);
        o.render(ToRender::Current(self.current_mask | m));
        self.changed = true;
    }

    /// The devices lived knows changed (one was plugged in or out).
    pub fn set_ports(&mut self, ports: Vec<PortInfo>, o: &mut dyn Out) {
        if ports != self.midi.ports {
            self.midi.ports = ports;
            self.tell_port_roles(o);
            self.refresh_midi(o);
        }
    }

    /// What the render thread does with each device's MIDI (`ToRender::PortRoles`), sent when
    /// it changed.
    pub(super) fn tell_port_roles(&mut self, o: &mut dyn Out) {
        let m = &self.midi;
        let want: Vec<ToRender> = m
            .ports
            .iter()
            .filter(|p| p.id != PORT_KEYS)
            .map(|p| ToRender::PortRoles { port: p.id, keys: m.has(p, Role::Keys), pedals: m.has(p, Role::Pedals), controller: m.has(p, Role::Controller), clock: m.has(p, Role::Clock) })
            .collect();
        for t in &want {
            if !self.midi.told.contains(t) {
                o.render(t.clone());
            }
        }
        self.midi.told = want;
    }

    /// The render thread's MIDI activity since the last call: per port the last message in
    /// (packed `status << 16 | d1 << 8 | d2`, plus 1; 0 for none) and whether any went out.
    pub fn set_port_activity(&mut self, rx: &[u32], tx: &[bool]) {
        for (i, &r) in rx.iter().enumerate().take(crate::midiout::MAX_PORTS) {
            if r != 0 {
                let r = r - 1;
                self.midi.rx[i] = true;
                self.midi.last[i] = Some([(r >> 16) as u8, (r >> 8) as u8, r as u8]);
            }
        }
        for (i, &t) in tx.iter().enumerate().take(crate::midiout::MAX_PORTS) {
            self.midi.tx[i] |= t;
        }
    }

    /// Turns a role on or off for a device (`Cmd::MidiRole`), saved. Aux is one device at a time.
    pub(super) fn midi_role(&mut self, device: &str, role: &str, o: &mut dyn Out) {
        let Some(r) = Role::from_name(role) else { return };
        let (input, output) = self.midi.port_of(device).map_or((true, true), |p| (p.input, p.output));
        if r == Role::Aux {
            self.midi.aux_device = if self.midi.aux_device == device { String::new() } else { device.to_string() };
        } else {
            let mut now = self.midi.roles_of(device, input, output);
            now.retain(|x| *x != Role::Aux);
            if let Some(i) = now.iter().position(|x| *x == r) {
                now.remove(i);
            } else {
                now.push(r);
            }
            if r == Role::Keys && now.contains(&Role::Keys) {
                now.retain(|x| *x != Role::Pedals);
            }
            if r == Role::Pedals && now.contains(&Role::Pedals) {
                now.retain(|x| *x != Role::Keys);
            }
            self.midi.roles.retain(|d| d.name != device);
            self.midi.roles.push(DeviceRoles { name: device.to_string(), roles: now });
        }
        self.save_global();
        self.tell_port_roles(o);
        self.refresh_midi(o);
    }

    /// Silences everything on one device's output (`Cmd::MidiPanic`).
    pub(super) fn midi_device_panic(&mut self, device: &str, o: &mut dyn Out) {
        let Some(p) = self.midi.port_of(device).filter(|p| p.output).map(|p| p.id) else { return };
        for ch in 0..16u8 {
            for cc in [64u8, 123, 120] {
                o.midi(p, &[0xB0 | ch, cc, 0]);
            }
        }
        self.midi.programs.retain(|k, _| k.0 != p);
        self.midi.volumes.retain(|k, _| k.0 != p);
        self.midi.sent.retain(|k, _| k.0 != p);
        self.message = format!("{device}: all notes off");
        self.changed = true;
    }

    /// A program change or bank select from input `port` (Follow PC): learned into the row
    /// waiting for one, else, with Follow PC on, the set moves to the first row that answers it.
    pub(super) fn port_program(&mut self, port: u8, msg: [u8; 3], h: &mut dyn Hosts, o: &mut dyn Out) {
        let ch = (msg[0] & 0x0F) + 1;
        let bank = self.midi.bank.entry((port, ch)).or_default();
        match (msg[0] & 0xF0, msg[1]) {
            (0xB0, 0) => return bank.0 = Some(msg[2]),
            (0xB0, 32) => return bank.1 = Some(msg[2]),
            (0xC0, _) => {}
            _ => return,
        }
        let (msb, lsb) = *bank;
        let program = msg[1];
        let device = self.midi.ports.iter().find(|p| p.id == port).map_or(String::new(), |p| p.name.clone());
        if let Some(row) = self.midi.pc_learning.take() {
            if let Some(p) = self.midi.patches.get_mut(row) {
                (p.device, p.channel, p.msb, p.lsb, p.program) = (device, ch, msb, lsb, Some(program));
                self.message = format!("Learned {}", p.label());
                self.save_global();
            }
            self.changed = true;
            return;
        }
        if !self.midi.follow_pc {
            return;
        }
        let Some(p) = self.midi.patches.iter().find(|p| p.matches(&device, ch, msb, lsb, program)).cloned() else { return };
        match self.patch_position(&p) {
            Some(pos) => {
                self.changed = true;
                self.go(pos, h, o);
            }
            None => {
                self.message = format!("{}: that song is not in this set", p.label());
                self.changed = true;
            }
        }
    }

    /// Where row `p` points in this set.
    fn patch_position(&self, p: &rig::midi::Patch) -> Option<Position> {
        let (song, s) = self.set.songs().enumerate().find(|(_, s)| s.song_id == p.song_id)?;
        let step = if p.step_id.is_empty() { 0 } else { s.steps.iter().position(|st| st.step_id == p.step_id)? };
        Some(Position { song, step })
    }

    /// A row for the current step, learning (`Cmd::PatchAdd`). The step's own row when it has one.
    pub(super) fn patch_add(&mut self) {
        let Some(song) = self.set.song(self.pos.song) else { return };
        let step_id = song.steps.get(self.pos.step).map_or(String::new(), |s| s.step_id.clone());
        let row = rig::midi::Patch { song_id: song.song_id.clone(), step_id, ..Default::default() };
        let at = self.midi.patches.iter().position(|p| p.song_id == row.song_id && p.step_id == row.step_id);
        let i = at.unwrap_or_else(|| {
            self.midi.patches.push(row);
            self.midi.patches.len() - 1
        });
        self.midi.pc_learning = Some(i);
        self.message = "Send the program for this step from your controller".into();
        self.save_global();
        self.changed = true;
    }

    pub(super) fn patch_learn(&mut self, row: usize) {
        if row >= self.midi.patches.len() {
            return;
        }
        self.midi.pc_learning = if self.midi.pc_learning == Some(row) { None } else { Some(row) };
        self.changed = true;
    }

    pub(super) fn patch_remove(&mut self, row: usize) {
        if row >= self.midi.patches.len() {
            return;
        }
        self.midi.patches.remove(row);
        self.midi.pc_learning = match self.midi.pc_learning {
            Some(r) if r == row => None,
            Some(r) if r > row => Some(r - 1),
            r => r,
        };
        self.save_global();
        self.changed = true;
    }

    /// The table for the Rig page.
    pub(super) fn patches_view(&self) -> Vec<rig::proto::PatchView> {
        self.midi
            .patches
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let at = self.patch_position(p);
                let target = match at.and_then(|pos| self.set.song(pos.song).map(|s| (s, pos))) {
                    Some((s, pos)) => {
                        let step = s.steps.get(pos.step).and_then(|st| st.name.clone()).unwrap_or_else(|| format!("Step {}", pos.step + 1));
                        format!("{} · {}", s.title, step)
                    }
                    None => "Not in this set".into(),
                };
                rig::proto::PatchView { label: p.label(), target, here: at.is_some(), learning: self.midi.pc_learning == Some(i) }
            })
            .collect()
    }

    /// Devices the step's sounds need that are not plugged in.
    pub(super) fn midi_missing(&self) -> Vec<String> {
        let on_ii = self.on_ii();
        let mut v: Vec<String> = Vec::new();
        let Some((ls, _)) = self.cur_layers() else { return v };
        for l in ls.iter().filter(|l| !l.muted(on_ii)) {
            let need = if let Some(m) = &l.out {
                Some(m.device.clone())
            } else if l.aux && !l.aux_keys {
                Some(self.midi.aux_device.clone())
            } else if l.channel > 0 {
                Some(l.input.clone())
            } else {
                None
            };
            if let Some(n) = need.filter(|n| !n.is_empty()) {
                if !self.midi.port_of(&n).is_some_and(|p| p.present) && !v.contains(&n) {
                    v.push(n);
                }
            }
        }
        v
    }

    /// A panic: programs and volumes are sent again on the next step, in case an instrument
    /// was reset by hand.
    pub(super) fn midi_panic(&mut self) {
        self.midi.programs.clear();
        self.midi.volumes.clear();
        self.midi.sent.clear();
    }

    pub(super) fn add_midi_out(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        // The first device plugged in that is not MIDI OUT (an instrument just connected is
        // the likely one), else MIDI OUT.
        let present: Vec<&PortInfo> = self.midi.ports.iter().filter(|p| p.output && p.present).collect();
        let device = present
            .iter()
            .find(|p| p.id != PORT_DIN && self.midi.has(p, Role::Sound))
            .or_else(|| present.iter().find(|p| p.id != PORT_DIN))
            .map_or(rig::midi::DIN.to_string(), |p| p.name.clone());
        let layer = Layer::midi_out(MidiOut { device, ..MidiOut::default() });
        self.add_layer_as(layer, true, h, o);
        self.message = "MIDI out layer added".into();
    }

    pub(super) fn midi_layer(&mut self, field: &str, delta: i32, o: &mut dyn Out) {
        let inputs = self.midi.inputs();
        let outputs = self.midi.outputs();
        let Some(l) = self.sel_layer_mut() else { return };
        let out = l.out.is_some();
        match field {
            "input" => {
                l.input = cycle(&inputs, &l.input, delta);
                if l.channel == 0 && !l.input.is_empty() {
                    l.channel = 1; // a device plays it on a channel
                }
            }
            "aux" => {
                l.aux = !l.aux;
                l.aux_keys &= l.aux;
            }
            "aux_keys" => {
                l.aux_keys = !l.aux_keys;
                l.aux |= l.aux_keys;
            }
            _ if !out => return,
            _ => {}
        }
        let Some(m) = l.out.as_mut() else { return self.after_midi_edit(o) };
        match field {
            "device" => m.device = cycle(&outputs, &m.device, delta),
            "channel" => m.channel = ((m.channel.clamp(1, 16) as i32 - 1 + delta).rem_euclid(16) + 1) as u8,
            "program" => m.program = step_opt(m.program, delta, 127),
            "msb" => m.msb = step_opt(m.msb, delta, 127),
            "lsb" => m.lsb = step_opt(m.lsb, delta, 127),
            "volume" => m.volume = !m.volume,
            f => {
                if let Some(name) = f.strip_prefix("pass:") {
                    let on = m.pass.get(name).unwrap_or(true);
                    m.pass.set(name, !on);
                }
            }
        }
        if field == "device" && l.name.ends_with(" out") {
            l.name = format!("{} out", l.out.as_ref().map_or("", |m| m.device.as_str()));
        }
        self.after_midi_edit(o);
    }

    fn after_midi_edit(&mut self, o: &mut dyn Out) {
        self.refresh_midi(o);
        self.edited();
    }

    /// The Q-Links on a MIDI out layer: Q1 its channel, Q2 its program, Q3 and Q4 its bank
    /// (MSB, LSB). A step every four ticks, as the native device panels' stepped settings.
    pub(super) fn midi_knob(&mut self, knob: u8, ticks: i32, o: &mut dyn Out) {
        let k = (knob as usize - 1).min(3);
        self.midi.knob_ticks[k] += ticks;
        let steps = self.midi.knob_ticks[k] / MIDI_KNOB_TICKS;
        if steps == 0 {
            return;
        }
        self.midi.knob_ticks[k] -= steps * MIDI_KNOB_TICKS;
        self.touched = knob;
        self.midi_layer(["channel", "program", "msb", "lsb"][k], steps, o);
    }

    pub(super) fn aux_keyboard(&mut self, field: &str, delta: i32, o: &mut dyn Out) {
        match field {
            "device" => {
                let inputs = self.midi.inputs();
                self.midi.aux_device = cycle(&inputs, &self.midi.aux_device, delta);
            }
            "channel" => self.midi.aux_channel = ((self.midi.aux_channel.clamp(1, 16) as i32 - 1 + delta).rem_euclid(16) + 1) as u8,
            _ => return,
        }
        self.save_global();
        self.refresh_midi(o);
    }

    pub(super) fn toggle_learn_cc(&mut self) {
        let out = self.sel_layer().and_then(|l| l.out.as_ref()).map(|m| m.send.len());
        match (self.learning_cc, out) {
            (false, None) => self.message = "Pick a MIDI out layer to learn its instrument's knobs".into(),
            (false, Some(_)) => {
                self.learning_cc = true;
                self.message = "Move the instrument's knobs: this layer keeps where they end".into();
            }
            (true, n) => {
                self.learning_cc = false;
                self.message = format!("This layer sends {} settings with its step", n.unwrap_or(0));
            }
        }
        self.changed = true;
    }

    /// Keeps controller `m` from MIDI IN in the selected MIDI out layer: the latest value per
    /// channel and number. Bank select and the channel-mode messages are left out.
    pub(super) fn learn_cc(&mut self, m: [u8; 3], o: &mut dyn Out) {
        if m[0] & 0xF0 != 0xB0 || m[1] == 0 || m[1] == 32 || m[1] > 119 {
            return;
        }
        let Some(out) = self.sel_layer_mut().and_then(|l| l.out.as_mut()) else { return };
        match out.send.iter_mut().find(|c| c[0] == m[0] && c[1] == m[1]) {
            Some(c) => c[2] = m[2],
            None => {
                out.send.push(m);
                out.send.sort();
            }
        }
        self.after_midi_edit(o);
    }

    pub(super) fn forget_cc(&mut self, o: &mut dyn Out) {
        let Some(out) = self.sel_layer_mut().and_then(|l| l.out.as_mut()) else { return };
        out.send.clear();
        self.message = "This layer sends only its program".into();
        self.after_midi_edit(o);
    }

    /// The out slot layer `l` plays on now, by its device and channel.
    pub(super) fn out_slot_of(&self, l: &Layer) -> Option<usize> {
        let m = l.out.as_ref()?;
        let key = (m.device.clone(), m.channel.clamp(1, 16));
        (0..MAX_OUT).find(|&k| self.midi.slots[k].as_ref() == Some(&key) && self.midi.mask & (1 << (SLOTS + k)) != 0)
    }

    pub(super) fn midi_out_view(&self, m: &MidiOut) -> MidiOutView {
        MidiOutView {
            device: m.device.clone(),
            present: self.midi.port_of(&m.device).is_some_and(|p| p.present),
            channel: m.channel,
            program: m.program.map(|p| p as u16 + 1),
            msb: m.msb,
            lsb: m.lsb,
            volume: m.volume,
            pass: PASS_NAMES.iter().map(|n| m.pass.get(n).unwrap_or(true)).collect(),
            send: m.send.len(),
        }
    }

    /// The devices for the Rig page, with the activity seen since the last view.
    pub(super) fn midi_devices_view(&self) -> Vec<MidiDeviceView> {
        let m = &self.midi;
        m
            .ports
            .iter()
            .filter(|p| p.id != PORT_KEYS)
            .map(|p| {
                let i = p.id as usize;
                MidiDeviceView {
                    name: p.name.clone(),
                    input: p.input,
                    output: p.output,
                    present: p.present,
                    roles: m.roles_of(&p.name, p.input, p.output).iter().map(|r| r.name().to_string()).collect(),
                    rx: m.rx.get(i).copied().unwrap_or(false),
                    tx: m.tx.get(i).copied().unwrap_or(false),
                    last: m.last.get(i).copied().flatten().map(rig::midi::describe).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// A sound of the step is an aux sound on the MPC's keys.
    pub(super) fn keys_as_aux(&self) -> bool {
        self.cur_layers().is_some_and(|(ls, _)| ls.iter().any(|l| l.aux && l.aux_keys))
    }

    pub(super) fn aux_present(&self) -> bool {
        self.midi.port_of(&self.midi.aux_device).is_some_and(|p| p.present)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_wraps_and_optional_values_go_to_none_below_zero() {
        let l = vec!["".to_string(), "MIDI".into(), "KB".into()];
        assert_eq!(cycle(&l, "", 1), "MIDI");
        assert_eq!(cycle(&l, "", -1), "KB");
        assert_eq!(cycle(&l, "gone", 1), "");
        assert_eq!(step_opt(None, 1, 127), Some(0));
        assert_eq!(step_opt(Some(0), -1, 127), None);
        assert_eq!(step_opt(Some(126), 5, 127), Some(127));
    }
}
