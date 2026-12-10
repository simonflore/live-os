// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI devices by name: the MPC's own keys, MIDI IN and OUT on the back, and USB MIDI devices
//! (a class-compliant keyboard or synth on the USB-C port), found as they are plugged in.
//!
//! Ours (2026-12-09): a layer keeps its device's name, and lived gives every name it meets a
//! small port number for the run, so the render thread deals in numbers only. Reported (the
//! kernel's rawmidi proc file): `/proc/asound/cardN/midiD` starts with the device's name, then
//! one "Output n" / "Input n" section per subdevice. Not yet seen with a USB device on the unit.

use std::path::Path;

use crate::midiout::MAX_PORTS;
use crate::zone::{PORT_DIN, PORT_KEYS};

/// The name the MPC's own keys go by.
pub const KEYS: &str = "MPC keys";

/// A rawmidi device found in `/proc/asound`.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub name: String,
    /// "hw:3,0".
    pub dev: String,
    pub input: bool,
    pub output: bool,
}

/// The rawmidi devices of every card except `skip` (the surface and DIN, which lived opens by
/// their own flags), in card order. Two devices with one name are told apart as "Name 2".
/// `prev` is the last scan: a device still on the same card keeps the name it had, so when the
/// first of two same-named devices is unplugged the second stays "Name 2" (its port, roles and
/// layers) instead of taking the first's. A card keeps its number while it stays plugged in.
pub fn scan(asound: &Path, skip: &[u32], prev: &[Found]) -> Vec<Found> {
    let mut cards: Vec<u32> = std::fs::read_dir(asound)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix("card")?.parse().ok())
        .filter(|c| !skip.contains(c))
        .collect();
    cards.sort_unstable();
    // Each device with its base name and, when it was there last time, the name it had.
    let mut seen: Vec<(String, Found)> = Vec::new();
    for c in cards {
        let mut devs: Vec<u32> = std::fs::read_dir(asound.join(format!("card{c}")))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("midi")?.parse().ok())
            .collect();
        devs.sort_unstable();
        for d in devs {
            let Ok(text) = std::fs::read_to_string(asound.join(format!("card{c}/midi{d}"))) else { continue };
            let Some(base) = text.lines().map(str::trim).find(|l| !l.is_empty()) else { continue };
            let input = text.lines().any(|l| l.starts_with("Input "));
            let output = text.lines().any(|l| l.starts_with("Output "));
            let dev = format!("hw:{c},{d}");
            let kept = prev.iter().find(|f| f.dev == dev && is_named(&f.name, base)).map(|f| f.name.clone()).unwrap_or_default();
            seen.push((base.to_string(), Found { name: kept, dev, input, output }));
        }
    }
    let taken: Vec<String> = seen.iter().map(|(_, f)| f.name.clone()).filter(|n| !n.is_empty()).collect();
    let mut out: Vec<Found> = Vec::new();
    for (base, mut f) in seen {
        if f.name.is_empty() {
            let mut name = base.clone();
            let mut n = 1;
            while name == KEYS || name == rig::midi::DIN || taken.contains(&name) || out.iter().any(|o| o.name == name) {
                n += 1;
                name = format!("{base} {n}");
            }
            f.name = name;
        }
        out.push(f);
    }
    out
}

/// `name` is what `scan` calls a device named `base`: the base itself or "base N".
fn is_named(name: &str, base: &str) -> bool {
    name == base || name.strip_prefix(base).and_then(|r| r.strip_prefix(' ')).is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n >= 2))
}

/// The card of an ALSA device name ("hw:1,0,2" -> 1).
pub fn card_of(dev: &str) -> Option<u32> {
    card_in(dev, &std::fs::read_to_string("/proc/asound/cards").unwrap_or_default())
}

/// The card of `dev` ("hw:1,0,2", or by the card's id as ALSA takes it, "hw:M37,0,2") in a
/// /proc/asound/cards text. By id since 9 Dec: after a reboot a USB keyboard came up as card 1 and the
/// MPC's own ports as card 2, and Live OS (asking for hw:1) fell back to the stock app.
pub fn card_in(dev: &str, cards: &str) -> Option<u32> {
    let card = dev.strip_prefix("hw:")?.split(',').next()?;
    if let Ok(n) = card.parse() {
        return Some(n);
    }
    cards.lines().find_map(|l| {
        let (n, rest) = l.trim_start().split_once(' ')?;
        let id = rest.trim_start().strip_prefix('[')?.split(']').next()?.trim();
        (id == card).then(|| n.parse().ok()).flatten()
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct PortInfo {
    pub id: u8,
    pub name: String,
    pub input: bool,
    pub output: bool,
    /// Plugged in and open now.
    pub present: bool,
}

/// Every device met this run, by port number: 0 the MPC's keys, 1 DIN, USB devices after.
/// A device unplugged keeps its number, so it gets it back when it returns.
#[derive(Debug, Clone, PartialEq)]
pub struct PortTable {
    pub ports: Vec<PortInfo>,
    /// Counts changes, so readers know when to look again.
    pub gen: u64,
}

impl PortTable {
    /// The MPC's keys, and DIN as present or not (`din`: lived opened MIDI IN or OUT).
    pub fn new(din_in: bool, din_out: bool) -> PortTable {
        PortTable {
            ports: vec![
                PortInfo { id: PORT_KEYS, name: KEYS.into(), input: true, output: false, present: true },
                PortInfo { id: PORT_DIN, name: rig::midi::DIN.into(), input: din_in, output: din_out, present: din_in || din_out },
            ],
            gen: 1,
        }
    }

    pub fn id_of(&self, name: &str) -> Option<u8> {
        self.ports.iter().find(|p| p.name == name).map(|p| p.id)
    }

    pub fn get(&self, id: u8) -> Option<&PortInfo> {
        self.ports.iter().find(|p| p.id == id)
    }

    /// Takes in what a scan found (USB devices): the port numbers of devices that are new or
    /// back, to be opened. A device past `MAX_PORTS` is left out. Devices no longer found are
    /// marked gone.
    pub fn update(&mut self, found: &[Found]) -> Vec<(u8, Found)> {
        let mut open = Vec::new();
        let mut changed = false;
        for f in found {
            let at = self.ports.iter().position(|p| p.name == f.name);
            match at {
                Some(i) if self.ports[i].present => {}
                Some(i) => {
                    let p = &mut self.ports[i];
                    (p.present, p.input, p.output) = (true, f.input, f.output);
                    open.push((p.id, f.clone()));
                    changed = true;
                }
                None if self.ports.len() < MAX_PORTS => {
                    let id = self.ports.len() as u8;
                    self.ports.push(PortInfo { id, name: f.name.clone(), input: f.input, output: f.output, present: true });
                    open.push((id, f.clone()));
                    changed = true;
                }
                None => {}
            }
        }
        for p in self.ports.iter_mut().filter(|p| p.id > PORT_DIN && p.present) {
            if !found.iter().any(|f| f.name == p.name) {
                p.present = false;
                changed = true;
            }
        }
        if changed {
            self.gen += 1;
        }
        open
    }

    /// A port whose reader or writer failed: gone until a scan finds it again.
    pub fn lost(&mut self, id: u8) {
        if let Some(p) = self.ports.iter_mut().find(|p| p.id == id && p.id > PORT_DIN && p.present) {
            p.present = false;
            self.gen += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(root: &Path, c: u32, d: u32, text: &str) {
        let dir = root.join(format!("card{c}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("midi{d}")), text).unwrap();
    }

    #[test]
    fn usb_devices_are_found_by_name_and_the_surface_is_skipped() {
        let root = std::env::temp_dir().join(format!("ports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        card(&root, 1, 0, "MPC Key 37\n\nOutput 0\n  Tx bytes     : 0\nInput 0\n  Rx bytes     : 0\n");
        card(&root, 3, 0, "MPK mini 3\n\nOutput 0\n  Tx bytes     : 0\nInput 0\n  Rx bytes     : 0\n");
        card(&root, 4, 0, "MPK mini 3\n\nInput 0\n  Rx bytes     : 0\n");
        card(&root, 10, 0, "Synth\n\nOutput 0\n  Tx bytes     : 0\n");
        std::fs::create_dir_all(root.join("card2")).unwrap();
        let f = scan(&root, &[1], &[]);
        assert_eq!(
            f,
            vec![
                Found { name: "MPK mini 3".into(), dev: "hw:3,0".into(), input: true, output: true },
                Found { name: "MPK mini 3 2".into(), dev: "hw:4,0".into(), input: true, output: false },
                Found { name: "Synth".into(), dev: "hw:10,0".into(), input: false, output: true },
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
        assert!(scan(&root, &[], &[]).is_empty(), "no /proc/asound (the Mac)");
        assert_eq!(card_of("hw:1,0,2"), Some(1));
        let cards = " 0 [ACVR2          ]: simple-card - ACVR2\n                      ACVR2\n 1 [N4             ]: USB-Audio - Stage Keyboard\n 2 [M37            ]: USB-Audio - MPC Key 37\n";
        assert_eq!(card_in("hw:M37,0,1", cards), Some(2));
        assert_eq!(card_in("hw:N4,0", cards), Some(1));
        assert_eq!(card_in("hw:Nope,0", cards), None);
    }

    #[test]
    fn a_device_keeps_its_number_when_it_comes_back() {
        let mut t = PortTable::new(true, true);
        let kb = Found { name: "KB".into(), dev: "hw:3,0".into(), input: true, output: false };
        assert_eq!(t.update(&[kb.clone()]), vec![(2, kb.clone())]);
        assert_eq!(t.update(&[kb.clone()]), vec![], "already open");
        let g = t.gen;
        t.update(&[]);
        assert!(!t.get(2).unwrap().present && t.gen > g);
        let back = Found { dev: "hw:5,0".into(), ..kb };
        assert_eq!(t.update(&[back.clone()]), vec![(2, back)]);
        assert_eq!(t.id_of("KB"), Some(2));
        assert_eq!(t.id_of(rig::midi::DIN), Some(PORT_DIN));
        t.lost(2);
        assert!(!t.get(2).unwrap().present);
        t.lost(PORT_DIN);
        assert!(t.get(PORT_DIN).unwrap().present, "DIN is lived's own to reopen");
    }

    #[test]
    fn past_the_last_port_a_device_is_left_out() {
        let mut t = PortTable::new(false, false);
        let found: Vec<Found> = (0..10).map(|i| Found { name: format!("D{i}"), dev: format!("hw:{},0", i + 3), input: true, output: true }).collect();
        assert_eq!(t.update(&found).len(), MAX_PORTS - 2);
        assert_eq!(t.ports.len(), MAX_PORTS);
    }
}
