// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI layers, the brain's side (`rig::midi`, `docs/midi.md`): where each layer takes its notes
//! from (the devices plugged in, the aux keyboard, Keys → Aux), and the step's MIDI out layers:
//! which of the render thread's out slots each plays on, their programs and volumes.

use super::*;
use crate::midiout::{OutTarget, MAX_OUT};
use crate::ports::PortInfo;
use crate::zone::{PORT_DIN, PORT_KEYBED_AUX, PORT_KEYS, PORT_NONE};
use rig::midi::{ControlMap, DeviceRoles, MidiOut, Role, Shape, Target, PASS_NAMES};
use rig::proto::{MapView, MidiDeviceView, MidiOutView};

/// How long after a MIDI out layer sent a program the same program coming back from that device
/// is taken for its echo (MIDI thru or a local echo answers within milliseconds).
const ECHO_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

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
    /// Per out slot: when it last played (`plays` then), so a slot is taken over from the
    /// layer played longest ago, whose notes are the least likely to be still held.
    pub played: [u64; MAX_OUT],
    pub plays: u64,
    /// Per (port, channel): the bank and program last sent, and the volume.
    pub programs: HashMap<(u8, u8), Vec<[u8; 3]>>,
    /// Per (device name, channel): the program a MIDI out layer last sent there and when. An
    /// instrument that is also an input may send it back; Follow PC ignores that echo for
    /// [`ECHO_WINDOW`] (ours, review 10 Dec).
    pub echoes: HashMap<(String, u8), (u8, Instant)>,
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
    /// The device and target waiting for a control to move (`Cmd::MapLearn`).
    pub map_learning: Option<(String, Target)>,
    /// Per (port, channel, note, number): a learned button is down, so a press fires once.
    pub map_down: HashMap<(u8, u8, bool, u8), bool>,
    /// The MPC's keys play the aux sounds while no KEYS keyboard is plugged in (saved,
    /// `Global::keybed_aux`); and the swap made while one is (until it comes or goes).
    pub keybed_aux: bool,
    pub keybed_held: Option<bool>,
    /// A KEYS keyboard was plugged in when last looked.
    pub had_main: bool,
    /// An MPC without keys (a profile without `keys`, `common::device::Profile`): USB keyboards default to KEYS.
    pub keyless: bool,
}

impl MidiState {
    pub fn new(g: &rig::sounds::Global) -> MidiState {
        MidiState {
            ports: crate::ports::PortTable::new(true, true).ports,
            aux_device: g.aux_device.clone(),
            aux_channel: g.aux_channel.clamp(1, 16),
            slots: Default::default(),
            mask: 0,
            played: [0; MAX_OUT],
            plays: 0,
            programs: HashMap::new(),
            echoes: HashMap::new(),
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
            map_learning: None,
            map_down: HashMap::new(),
            keybed_aux: g.keybed_aux,
            keybed_held: None,
            had_main: false,
            keyless: false,
        }
    }

    /// Device `name`'s profile as set, if any.
    pub fn profile(&self, name: &str) -> Option<&DeviceRoles> {
        self.roles.iter().find(|d| d.name == name)
    }

    pub fn shape_of(&self, name: &str) -> Shape {
        self.profile(name).map_or_else(Shape::default, |d| d.shape)
    }

    /// Device `name`'s profile to change, made with the roles it has now when it has none.
    fn profile_mut(&mut self, name: &str) -> &mut DeviceRoles {
        if self.profile(name).is_none() {
            let (input, output) = self.port_of(name).map_or((true, true), |p| (p.input, p.output));
            let roles = self.roles_of(name, input, output).into_iter().filter(|r| *r != Role::Aux).collect();
            self.roles.push(DeviceRoles { name: name.to_string(), roles, ..DeviceRoles::default() });
        }
        self.roles.iter_mut().find(|d| d.name == name).expect("just made")
    }

    /// Device `name`'s roles: those set, else its defaults, with Aux when it is the aux keyboard.
    pub fn roles_of(&self, name: &str, input: bool, output: bool) -> Vec<Role> {
        let mut v = match self.roles.iter().find(|d| d.name == name) {
            Some(d) => d.roles.iter().copied().filter(|r| *r != Role::Aux).collect(),
            None => rig::midi::default_roles_for(name, input, output, self.keyless),
        };
        if input && name == self.aux_device {
            v.push(Role::Aux);
        }
        v.retain(|r| if r.is_input() { input } else { output });
        v.sort_by_key(|r| rig::midi::ROLES.iter().position(|x| x == r));
        v
    }

    /// A keyboard with the KEYS role is plugged in: it plays the main sounds.
    pub fn main_keyboard(&self) -> bool {
        self.ports.iter().any(|p| p.present && p.input && p.id != PORT_KEYS && self.has(p, Role::Keys))
    }

    /// The MPC's keys play the aux sounds now: by themselves while a KEYS keyboard is plugged
    /// in (unless swapped back), else as the player last left them.
    pub fn keybed_aux(&self) -> bool {
        if self.main_keyboard() {
            self.keybed_held.unwrap_or(true)
        } else {
            self.keybed_aux
        }
    }

    /// Where the keys' messages come from while they play the aux sounds (`ToRender::KeybedAs`):
    /// the aux keyboard's input when it is plugged in, else an input of their own.
    pub fn keybed_as(&self) -> Option<(u8, u8)> {
        if !self.keybed_aux() {
            return None;
        }
        let port = self.port_of(&self.aux_device).filter(|p| p.present && !self.aux_device.is_empty()).map_or(PORT_KEYBED_AUX, |p| p.id);
        Some((port, self.aux_channel.clamp(1, 16)))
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
    pub(super) fn outputs(&self) -> Vec<String> {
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
    /// The notes of the keyboard that plays layer `l` (`rig::proto::LayerView::keyboard`): the
    /// aux keyboard for an aux sound, the KEYS keyboards plugged in (the widest) for a sound
    /// on the keys, its own device for one on a channel. None where only the MPC's keys play
    /// it or the keyboard's size is not set.
    pub(super) fn keyboard_of(&self, l: &Layer) -> Option<(u8, u8)> {
        let m = &self.midi;
        let range = |name: &str| m.profile(name).and_then(|p| p.shape.key_range());
        if l.aux {
            // With the MPC's keys on aux both play it: the aux keyboard's range, the MPC's
            // keys a bracket on it. Keys → Aux: the MPC's keys instead.
            if l.aux_keys && !m.keybed_aux() {
                None
            } else {
                range(&m.aux_device)
            }
        } else if l.channel == 0 {
            m.ports.iter().filter(|p| p.present && p.input && m.has(p, Role::Keys)).filter_map(|p| range(&p.name)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        } else {
            range(&l.input)
        }
    }

    pub(super) fn zone_of(&self, l: &Layer) -> Zone {
        let m = &self.midi;
        let mut z = Zone::of_in(l, self.song_transpose());
        let named = |name: &str| if name.is_empty() { None } else { Some(m.port_of(name).map_or(PORT_NONE, |p| p.id)) };
        if l.aux && m.keybed_aux() {
            // The keys stand in for the aux keyboard (`MidiState::keybed_as`).
            let port = if m.aux_device.is_empty() { None } else { Some(m.keybed_as().map_or(PORT_KEYBED_AUX, |k| k.0)) };
            (z.port, z.channel) = (port, m.aux_channel);
        } else if l.aux {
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
        z.snap = self.snap_of(l);
        // Morph suppression: a layer with a Wheel or Aftertouch morph consumes that source for
        // the Brain's morph engine so raw CC 1 / AT does not double-modulate the plugin underneath.
        z.modwheel = l.modwheel && !l.has_morph_source(sounds::MorphSource::Wheel);
        z.aftertouch = l.aftertouch && !l.has_morph_source(sounds::MorphSource::Aftertouch);
        z
    }

    /// Sends the step's MIDI out layers to the render thread (their out slots, zones and
    /// targets), with each one's program and volume where they changed. Their slots' mask.
    pub(super) fn apply_midi(&mut self, o: &mut dyn Out) -> u64 {
        let on_ii = self.on_ii();
        let soloing = self.soloing();
        let outs: Vec<(Layer, MidiOut)> = self
            .cur_layers()
            .map(|(ls, _)| {
                ls.iter()
                    .enumerate()
                    .filter(|&(i, l)| !l.muted(on_ii) && (!soloing || self.solo.contains(&solo_key(i, l, NO_SLOT))))
                    .filter_map(|(_, l)| Some((l.clone(), l.out.clone()?)))
                    .collect()
            })
            .unwrap_or_default();
        let want: Vec<(String, u8)> = outs.iter().map(|(_, m)| (m.device.clone(), m.channel.clamp(1, 16))).collect();
        let mut mask = 0u64;
        let mut taken = [false; MAX_OUT];
        for (i, (l, m)) in outs.iter().enumerate() {
            let key = &want[i];
            // Its slot: the one that plays this device and channel already, else a free one,
            // else the one played longest ago of those that play nothing the step wants. The
            // render thread ends what that slot still holds before it moves (`Outs::set`).
            let k = (0..MAX_OUT)
                .find(|&k| !taken[k] && self.midi.slots[k].as_ref() == Some(key))
                .or_else(|| (0..MAX_OUT).find(|&k| !taken[k] && self.midi.slots[k].is_none()))
                .or_else(|| (0..MAX_OUT).filter(|&k| !taken[k] && !self.midi.slots[k].as_ref().is_some_and(|s| want.contains(s))).min_by_key(|&k| self.midi.played[k]));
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
                if let Some(pc) = bytes.last().filter(|b| b[0] & 0xF0 == 0xC0).map(|b| b[1]) {
                    self.midi.echoes.insert((m.device.clone(), key.1), (pc, Instant::now()));
                }
                self.midi.programs.insert((port, key.1), bytes);
                fresh = true;
            }
            let sent = self.midi.sent.entry((port, key.1)).or_default();
            if fresh {
                sent.clear();
            }
            for c in m.send.iter().filter(|c| rig::midi::is_channel_message(**c)) {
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
        self.midi.plays += 1;
        for k in (0..MAX_OUT).filter(|k| mask & 1 << (SLOTS + k) != 0) {
            self.midi.played[k] = self.midi.plays;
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
        o.render(ToRender::Current(self.keyed(self.current_mask) | m));
        self.changed = true;
    }

    /// The devices lived knows changed (one was plugged in or out).
    pub fn set_ports(&mut self, ports: Vec<PortInfo>, o: &mut dyn Out) {
        if ports != self.midi.ports {
            // A device that went away or came back (unplugged, or switched off and on) is at
            // its own program and settings again: what it was sent is forgotten, so the step
            // sends its program, settings and volume once more when it is there.
            let flipped: Vec<u8> = ports.iter().filter(|p| self.midi.ports.iter().find(|q| q.id == p.id).is_none_or(|q| q.present != p.present)).map(|p| p.id).collect();
            self.midi.programs.retain(|k, _| !flipped.contains(&k.0));
            self.midi.volumes.retain(|k, _| !flipped.contains(&k.0));
            self.midi.sent.retain(|k, _| !flipped.contains(&k.0));
            self.midi.ports = ports;
            self.keybed_follow();
            self.tell_port_roles(o);
            self.refresh_midi(o);
            self.button_lights(o);
        }
    }

    /// What the render thread does with each device's MIDI (`ToRender::PortRoles`), sent when
    /// it changed.
    pub(super) fn tell_port_roles(&mut self, o: &mut dyn Out) {
        let m = &self.midi;
        let mut want: Vec<ToRender> = m
            .ports
            .iter()
            .filter(|p| p.id != PORT_KEYS)
            .map(|p| ToRender::PortRoles {
                port: p.id,
                keys: m.has(p, Role::Keys),
                pedals: m.has(p, Role::Pedals),
                controller: m.has(p, Role::Controller),
                clock: m.has(p, Role::Clock),
                shape: m.shape_of(&p.name),
                mapped: m.profile(&p.name).is_some_and(|d| !d.maps.is_empty()) || m.map_learning.as_ref().is_some_and(|(d, _)| *d == p.name),
            })
            .collect();
        want.push(ToRender::KeybedAs(m.keybed_as()));
        for t in &want {
            if !self.midi.told.contains(t) {
                o.render(t.clone());
            }
        }
        self.midi.told = want;
    }

    /// The render thread's MIDI activity since the last call: per port the last message in
    /// (packed `status << 16 | d1 << 8 | d2`, plus 1; 0 for none) and whether any went out.
    /// The keys held now (`crate::zone::KeysDown::bits`): a change goes to the screen.
    pub fn set_keys_down(&mut self, bits: [u64; 2]) {
        if bits != self.keys_down {
            self.keys_down = bits;
            self.changed = true;
        }
    }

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
            self.midi.profile_mut(device).roles = now;
        }
        self.keybed_follow();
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
            if row < self.midi.patches.len() {
                // One program moves the set to one place, as one control does one thing: a row
                // that answers the same program loses it (it shows "PC –" until learned again).
                let others: Vec<usize> = (0..self.midi.patches.len()).filter(|&i| i != row && self.midi.patches[i].matches(&device, ch, msb, lsb, program)).collect();
                let view = if others.is_empty() { Vec::new() } else { self.patches_view() };
                let names: Vec<String> = others.iter().map(|&i| view[i].target.clone()).collect();
                for &i in &others {
                    self.midi.patches[i].program = None;
                }
                let p = &mut self.midi.patches[row];
                (p.device, p.channel, p.msb, p.lsb, p.program) = (device, ch, msb, lsb, Some(program));
                self.message = format!("Learned {}", p.label());
                if !names.is_empty() {
                    self.message += &format!(" (taken off {})", names.join(", "));
                }
                self.save_global();
            }
            self.changed = true;
            return;
        }
        if !self.midi.follow_pc {
            return;
        }
        if self.midi.echoes.get(&(device.clone(), ch)).is_some_and(|&(pc, at)| pc == program && at.elapsed() < ECHO_WINDOW) {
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

    /// Where row `p` points in this set: the first place in the song's step order that plays
    /// its step. A position counts places in the order (`Song::step_sequence`), which may use
    /// a step more than once, not the song's list of steps.
    fn patch_position(&self, p: &rig::midi::Patch) -> Option<Position> {
        let (song, s) = self.set.songs().enumerate().find(|(_, s)| s.song_id == p.song_id)?;
        let step = if p.step_id.is_empty() { 0 } else { s.step_sequence.iter().position(|id| *id == p.step_id)? };
        Some(Position { song, step })
    }

    /// A row for the current step, learning (`Cmd::PatchAdd`). The step's own row when it has one.
    pub(super) fn patch_add(&mut self) {
        let Some(song) = self.set.song(self.pos.song) else { return };
        // The step at this place of the order; empty for a song without steps (its first step).
        let step_id = song.step_sequence.get(self.pos.step).cloned().unwrap_or_default();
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
                        let step = s.step_at(pos.step).and_then(|st| st.name.clone()).unwrap_or_else(|| format!("Step {}", pos.step + 1));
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
            } else if l.aux && !l.aux_keys && !self.midi.keybed_aux() {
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
        self.tell_port_roles(o);
        self.refresh_midi(o);
    }

    /// A KEYS keyboard came or went: the keys go to aux with it, back to the player's pick
    /// without it, and a swap made meanwhile is forgotten.
    fn keybed_follow(&mut self) {
        let now = self.midi.main_keyboard();
        if now != self.midi.had_main {
            self.midi.had_main = now;
            self.midi.keybed_held = None;
        }
    }

    /// 16 LEVELS or the KEYS key (`Cmd::KeybedAux`): the keys swap between the main sounds and
    /// the aux sounds. Alone the pick is saved; with a KEYS keyboard it holds while it stays.
    pub(super) fn keybed_swap(&mut self, o: &mut dyn Out) {
        self.keybed_follow();
        let aux = !self.midi.keybed_aux();
        if self.midi.main_keyboard() {
            self.midi.keybed_held = Some(aux);
        } else {
            self.midi.keybed_aux = aux;
            self.save_global();
        }
        self.say(if aux { "KEYS: AUX (the MPC's keys play the aux sounds)" } else { "KEYS: MAIN (the MPC's keys play the main sounds)" });
        self.tell_port_roles(o);
        self.refresh_midi(o);
        self.button_lights(o);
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
                    shape: m.shape_of(&p.name),
                    maps: m.profile(&p.name).map_or_else(Vec::new, |d| d.maps.iter().map(|c| MapView { control: c.control_label(), target: c.target.label() }).collect()),
                    learning: m.map_learning.as_ref().filter(|(d, _)| *d == p.name).map(|(_, t)| t.name()).unwrap_or_default(),
                }
            })
            .collect()
    }

    /// Changes a device's profile (`Cmd::DeviceShape`), saved.
    pub(super) fn device_shape(&mut self, device: &str, field: &str, delta: i32, o: &mut dyn Out) {
        let sh = &mut self.midi.profile_mut(device).shape;
        match field {
            "transpose" => sh.transpose = (sh.transpose as i32 + delta).clamp(-36, 36) as i8,
            "touch" => {
                let i = rig::midi::TOUCHES.iter().position(|t| *t == sh.touch).unwrap_or(1);
                sh.touch = rig::midi::TOUCHES[(i + 1) % rig::midi::TOUCHES.len()];
            }
            "touch_set" => sh.touch = rig::midi::TOUCHES[delta.clamp(0, 3) as usize],
            "sustain_invert" => sh.sustain_invert = !sh.sustain_invert,
            "half_damper" => sh.half_damper = !sh.half_damper,
            "transport" => sh.transport = !sh.transport,
            "keys_set" => sh.keys = rig::midi::KEY_SIZES[delta.clamp(0, rig::midi::KEY_SIZES.len() as i32 - 1) as usize],
            _ => return,
        }
        let sh = *sh;
        self.message = match field {
            "transpose" => format!("{device}: notes {}{} semitones", if sh.transpose > 0 { "+" } else { "" }, sh.transpose),
            "touch" | "touch_set" => format!("{device}: {} touch", sh.touch.name()),
            "sustain_invert" if sh.sustain_invert => format!("{device}: sustain pedal reversed"),
            "sustain_invert" => format!("{device}: sustain pedal as it comes"),
            "half_damper" if sh.half_damper => format!("{device}: sustain pedal half-damper"),
            "half_damper" => format!("{device}: sustain pedal down or up"),
            "keys_set" if sh.keys == 0 => format!("{device}: size not set"),
            "keys_set" => format!("{device}: {} keys", sh.keys),
            _ if sh.transport => format!("{device}: clock with start and stop"),
            _ => format!("{device}: clock only, never started or stopped"),
        };
        self.save_global();
        self.tell_port_roles(o);
        self.changed = true;
    }

    /// The next control moved on `device` does `target` (`Cmd::MapLearn`); asked again, stops.
    pub(super) fn map_learn(&mut self, device: &str, target: &str, o: &mut dyn Out) {
        let Some(t) = Target::parse(target) else { return };
        if self.midi.map_learning.as_ref() == Some(&(device.to_string(), t)) {
            self.midi.map_learning = None;
            self.message = "Learning stopped".into();
        } else {
            self.midi.map_learning = Some((device.to_string(), t));
            self.message = format!("Move a control on {device}: it will do {}", t.label());
        }
        self.tell_port_roles(o);
        self.changed = true;
    }

    pub(super) fn map_remove(&mut self, device: &str, row: usize, o: &mut dyn Out) {
        let d = self.midi.profile_mut(device);
        if row < d.maps.len() {
            let c = d.maps.remove(row);
            self.message = format!("{}: {} forgotten", device, c.control_label());
            self.save_global();
            self.tell_port_roles(o);
            self.changed = true;
        }
    }

    /// A message as `port`'s device sent it, for its learned controls (`rig::midi::ControlMap`):
    /// learned when one is waiting, else what it is mapped to happens. True when it was taken.
    pub(super) fn device_control(&mut self, port: u8, m: [u8; 3], h: &mut dyn Hosts, o: &mut dyn Out) -> bool {
        let Some(name) = self.midi.ports.iter().find(|p| p.id == port).map(|p| p.name.clone()) else { return false };
        let Some((ch, note, num)) = ControlMap::control_of(m) else { return false };
        if let Some((dev, t)) = self.midi.map_learning.clone().filter(|(d, _)| *d == name) {
            if note && (m[0] & 0xF0 == 0x80 || m[2] == 0) {
                return true; // a key or pad is learned by its press
            }
            let d = self.midi.profile_mut(&dev);
            d.maps.retain(|c| (c.channel, c.note, c.num) != (ch, note, num));
            let c = ControlMap { channel: ch, note, num, target: t };
            self.message = format!("{}: {} = {}", dev, c.control_label(), t.label());
            d.maps.push(c);
            self.midi.map_learning = None;
            self.midi.map_down.insert((port, ch, note, num), true);
            self.save_global();
            self.tell_port_roles(o);
            self.changed = true;
            return true;
        }
        let hits: Vec<(Target, u8)> = self.midi.profile(&name).map_or_else(Vec::new, |d| d.maps.iter().filter_map(|c| c.value(m).map(|v| (c.target, v))).collect());
        if hits.is_empty() {
            return false;
        }
        for (t, v) in hits {
            if t.is_press() {
                let down = if note { v > 0 } else { v >= 64 };
                let was = self.midi.map_down.insert((port, ch, note, num), down).unwrap_or(false);
                if down && !was {
                    match t {
                        Target::Action(a) => self.pedal_action(a, h, o),
                        _ => {
                            self.midi_panic();
                            o.render(ToRender::Panic);
                            self.message = "Panic: all notes off".into();
                        }
                    }
                }
                continue;
            }
            match t {
                Target::Perform(k) => self.perform_set(k, v as f32 / 127.0, h),
                Target::Level(l) => self.edit_layer_at(l as usize - 1, o, |x| x.level_db = rig::midi::fader_db(v)),
                _ => {}
            }
        }
        self.changed = true;
        true
    }

    /// A sound of the step is an aux sound on the MPC's keys.
    pub(super) fn keys_as_aux(&self) -> bool {
        !self.midi.keybed_aux() && self.cur_layers().is_some_and(|(ls, _)| ls.iter().any(|l| l.aux && l.aux_keys))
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
