// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! "First setup": on the first start after a fresh install, a window that gets what a stage
//! keyboard needs before the first song: join Wi-Fi, pick packs, install, play. Ours (2026-12-22).
//!
//! It installs nothing itself. A pack is a list of catalog plugins (Get plugins, `store.rs`) and
//! sample kits (Get sounds, `sounds.rs`); Install puts what is missing in those two queues, so the
//! same checks, retries and Remove hold, and it goes on with this window closed.
//!
//! `live/welcome.json` keeps whether it is still to be shown. The installer writes it on a fresh
//! install only (tools/release/install.sh), so an update never brings the window up; Settings >
//! System > FIRST SETUP opens it at any time.

use crate::sounds::{self, Sounds};
use crate::store::{self, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Room that must stay free on the drive after an install: a kit is packed beside its downloads.
const SPARE: u64 = 500_000_000;

pub struct Pack {
    pub id: &'static str,
    pub name: &'static str,
    pub what: &'static str,
    /// Catalog ids (`rig::catalog::RECOMMENDED`, each in one pack).
    pub plugins: &'static [&'static str],
    /// Kit keys in the sound catalog.
    pub kits: &'static [&'static str],
}

pub const PACKS: [Pack; 4] = [
    Pack {
        id: "keys",
        name: "Pianos and organ",
        what: "Electric piano, a set of pianos and keys, a drawbar organ and its Leslie.",
        plugins: &["frodhes", "sonix", "setbfree-organ", "setbfree-leslie"],
        kits: &[],
    },
    Pack {
        id: "synths",
        name: "Classic synths",
        what: "A warm analog polysynth and an FM synth, beside the Live Synth you have.",
        plugins: &["obxdmpc", "dexed-dx7"],
        kits: &[],
    },
    Pack {
        id: "effects",
        name: "Effects",
        what: "Reverbs, delay, chorus, phaser, tremolo, drive, amp, compressor and EQ.",
        plugins: &[
            "dragonfly-hall",
            "dragonfly-plate",
            "poli-delay",
            "triphase-chorus",
            "phs-103",
            "wobblez",
            "rodent-drive",
            "liminal-amp",
            "segeda-fet-compressor",
            "eq-artist",
        ],
        kits: &[],
    },
    // Every kit a factory preset plays (tests/factory_presets.rs holds the list to them): without
    // its kit such a preset has a silent layer. The most used first, then small to large.
    Pack {
        id: "kits",
        name: "Factory preset samples",
        what: "Piano, strings, brass, winds and more: some factory presets stay silent without them.",
        plugins: &[],
        kits: &[
            "vsco2/strings-violin-section-susvib",
            "vcsl/electrophones-tx81z-clavisynth",
            "vsco2/strings-violin-section-spic",
            "vcsl/aerophones-reed-aerophones-tenor-saxophone-vibrato",
            "vsco2/strings-cello-section-susvib",
            "vcsl/chordophones-zithers-upright-piano-yamaha-sustains",
            "vsco2/strings-violin-section-pizz",
            "vcsl/idiophones-friction-idiophones-wine-glasses-sustains-slow",
            "vsco2/woodwinds-flute-susvib",
            "vsco2/strings-cello-section-spic",
            "vsco2/woodwinds-flute-expvib",
            "vcsl/idiophones-struck-idiophones-marimba",
            "vsco2/strings-cello-section-pizzt",
            "vsco2/brass-trumpet-sus",
            "vcsl/aerophones-edge-blown-aerophones-pipe-organ-loud",
            "vsco2/brass-f-horn-sus",
            "vcsl/idiophones-struck-idiophones-tubular-bells-1",
            "vcsl/electrophones-tx81z-fm-piano",
            "vsco2/strings-viola-section-susvib",
            "vcsl/chordophones-zithers-harpsichord-french-sustains",
        ],
    },
];

/// Where the window is in its four steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Fetching the plugin list.
    Looking = 0,
    /// It did not come: join Wi-Fi.
    Offline = 1,
    Pick = 2,
    Installing = 3,
    /// Everything asked for is here, or was tried (`View::failed`).
    Done = 4,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackView {
    pub name: &'static str,
    pub what: &'static str,
    pub on: bool,
    /// All of it is here.
    pub here: bool,
    /// "4 to get · 146 MB", "2 of 4 here", "All here".
    pub detail: String,
    /// 0..1 of its parts here.
    pub progress: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub phase: Phase,
    pub packs: Vec<PackView>,
    /// One line about now: what is to get, what is coming, what did not come.
    pub status: String,
    /// The Install key: "Install  ·  1.2 GB".
    pub install: String,
    pub can_install: bool,
    pub failed: usize,
}

/// What the packs picked still miss: plugin ids and kit keys, to put in the two queues.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Missing {
    pub plugins: Vec<String>,
    pub kits: Vec<String>,
    pub bytes: u64,
}

impl Missing {
    pub fn len(&self) -> usize {
        self.plugins.len() + self.kits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Welcome {
    pub on: [bool; PACKS.len()],
    /// Install was pressed, and not everything has been tried yet or the result is still shown.
    pub started: bool,
}

impl Default for Welcome {
    fn default() -> Self {
        Welcome { on: [true; PACKS.len()], started: false }
    }
}

/// "850 MB", "1.2 GB".
fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { store::mb_text(bytes) }
}

/// How many of `p` the catalogs offer, and which of those are not installed. A plugin a catalog no longer
/// lists is left out, so it can't hold the setup open.
fn count(p: &Pack, st: &Store, so: &Sounds) -> (usize, Missing) {
    let mut total = 0;
    let mut m = Missing::default();
    for e in p.plugins.iter().filter_map(|id| st.entry(id)) {
        total += 1;
        if !st.installed.contains_key(&e.id) {
            m.bytes += e.size;
            m.plugins.push(e.id.clone());
        }
    }
    for k in p.kits.iter().filter_map(|id| so.kit(id)) {
        total += 1;
        if so.installed_of(k).is_none() {
            m.bytes += (k.mb * 1e6) as u64;
            m.kits.push(k.key().to_string());
        }
    }
    (total, m)
}

/// Whether `id` is being installed now or waits its turn.
fn plugin_coming(st: &Store, id: &str) -> bool {
    st.busy.as_ref().is_some_and(|(b, j)| b == id && *j == store::Job::Install) || st.queue.iter().any(|q| q == id)
}

fn kit_coming(so: &Sounds, id: &str) -> bool {
    matches!(so.state(id, false), sounds::State::Getting | sounds::State::Queued)
}

impl Welcome {
    pub fn toggle(&mut self, i: usize) {
        if let Some(on) = self.on.get_mut(i) {
            *on = !*on;
        }
    }

    /// What the packs picked miss.
    pub fn missing(&self, st: &Store, so: &Sounds) -> Missing {
        let mut out = Missing::default();
        for (_, p) in PACKS.iter().enumerate().filter(|(i, _)| self.on[*i]) {
            let (_, m) = count(p, st, so);
            out.plugins.extend(m.plugins);
            out.kits.extend(m.kits);
            out.bytes += m.bytes;
        }
        out
    }

    /// Install was pressed and nothing picked is being got or waits any more.
    pub fn finished(&self, st: &Store, so: &Sounds) -> bool {
        self.started && self.coming(&self.missing(st, so), st, so) == 0
    }

    fn coming(&self, m: &Missing, st: &Store, so: &Sounds) -> usize {
        m.plugins.iter().filter(|id| plugin_coming(st, id)).count() + m.kits.iter().filter(|id| kit_coming(so, id)).count()
    }

    pub fn view(&self, st: &Store, so: &Sounds) -> View {
        let missing = self.missing(st, so);
        let coming = self.coming(&missing, st, so);
        let counts: Vec<(usize, Missing)> = PACKS.iter().map(|p| count(p, st, so)).collect();
        let phase = if st.entries.is_empty() {
            if st.loading { Phase::Looking } else { Phase::Offline }
        } else if self.started && coming > 0 {
            Phase::Installing
        } else if self.started || counts.iter().all(|(_, m)| m.is_empty()) {
            Phase::Done
        } else {
            Phase::Pick
        };
        let packs = PACKS
            .iter()
            .zip(&counts)
            .zip(self.on)
            .map(|((p, (total, m)), on)| {
                let got = total - m.len();
                let here = *total > 0 && m.is_empty();
                PackView {
                    name: p.name,
                    what: p.what,
                    on,
                    here,
                    detail: match () {
                        _ if *total == 0 => "Not in the catalog now".into(),
                        _ if here => "All here".into(),
                        _ if phase == Phase::Installing || phase == Phase::Done => format!("{got} of {total} here"),
                        _ => format!("{} to get  ·  {}", m.len(), size_text(m.bytes)),
                    },
                    progress: if *total == 0 { 0.0 } else { got as f32 / *total as f32 },
                }
            })
            .collect();
        // Plugins and kits can be on two drives; each is held to its own room.
        let kit_bytes: u64 = missing.kits.iter().filter_map(|id| so.kit(id)).map(|k| (k.mb * 1e6) as u64).sum();
        let room = |need: u64, free: Option<u64>| need == 0 || free.is_none_or(|f| f >= need + SPARE);
        let fits = room(missing.bytes, st.free) && room(kit_bytes, so.free);
        let failed = if phase == Phase::Done { missing.len() } else { 0 };
        let status = match phase {
            Phase::Looking => "Looking for the plugin list…".into(),
            Phase::Offline => "Live OS gets these over Wi-Fi. Join a network to go on.".into(),
            Phase::Pick if missing.is_empty() => "Pick at least one pack, or skip this for now.".into(),
            Phase::Pick if !fits => "Not enough room on the drive for all of these: leave a pack out.".into(),
            Phase::Pick => match st.free {
                Some(f) => format!("{} of {}", size_text(missing.bytes), store::free_text(f)),
                None => size_text(missing.bytes),
            },
            Phase::Installing => {
                let plugin = st.busy.as_ref().and_then(|(id, _)| st.entry(id)).map(|e| e.name.clone());
                let kit = so.busy.as_ref().and_then(|(id, p)| so.kit(id).map(|k| format!("{} {:.0}%", k.name, p * 100.0)));
                let now: Vec<String> = [plugin, kit].into_iter().flatten().collect();
                format!("{coming} to go  ·  {}", now.join("  ·  "))
            }
            Phase::Done if failed > 0 => format!("{failed} did not come. Check the Wi-Fi and try again."),
            Phase::Done => "Everything you picked is here.".into(),
        };
        View {
            phase,
            packs,
            status,
            install: if missing.is_empty() { "Install".into() } else { format!("Install  ·  {}", size_text(missing.bytes)) },
            can_install: phase == Phase::Pick && !missing.is_empty() && fits,
            failed,
        }
    }
}

fn path(root: &Path) -> PathBuf {
    root.join("live/welcome.json")
}

/// The setup still to be shown at a start: new, or begun and cut short (its picks are kept).
/// None: answered, or this Live OS was not a fresh install.
pub fn pending(root: &Path) -> Option<Welcome> {
    let v: Value = serde_json::from_slice(&std::fs::read(path(root)).ok()?).ok()?;
    match v.get("state").and_then(Value::as_str)? {
        "new" => Some(Welcome::default()),
        "started" => {
            let picked: Vec<&str> = v.get("packs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            Some(Welcome { on: std::array::from_fn(|i| picked.contains(&PACKS[i].id)), started: false })
        }
        _ => None,
    }
}

/// Install pressed: a restart before it is done brings the window back with the same picks.
pub fn mark_started(root: &Path, w: &Welcome) -> std::io::Result<()> {
    let packs: Vec<&str> = PACKS.iter().zip(w.on).filter(|(_, on)| *on).map(|(p, _)| p.id).collect();
    write(root, &json!({ "state": "started", "packs": packs }))
}

/// Answered: it does not come up by itself again.
pub fn mark_done(root: &Path) -> std::io::Result<()> {
    write(root, &json!({ "state": "done" }))
}

fn write(root: &Path, v: &Value) -> std::io::Result<()> {
    setlist::write_atomic(&path(root), v.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Job;
    use live_kit::library::Installed;
    use rig::catalog::{Entry, RECOMMENDED};
    use std::collections::HashMap;

    fn both() -> (Store, Sounds) {
        let entries = RECOMMENDED.iter().map(|id| Entry { id: (*id).into(), name: id.to_uppercase(), size: 10_000_000, version: "1.0".into(), ..Default::default() }).collect();
        let kits = live_kit::catalog::Catalog::parse(live_kit::library::BUILT_IN).unwrap().kits;
        (Store { entries, ..Default::default() }, Sounds { kits, ..Default::default() })
    }

    fn install_kit(so: &mut Sounds, id: &str) {
        let name = live_kit::catalog::file_name(&so.kit(id).unwrap().name);
        so.installed.push(Installed { name, kind: "sampler".into(), category: String::new(), credit: String::new(), path: Default::default(), bytes: 1 });
    }

    #[test]
    fn the_packs_hold_every_recommended_plugin_once_and_kits_the_catalog_has() {
        let mut ids: Vec<&str> = PACKS.iter().flat_map(|p| p.plugins).copied().collect();
        let mut want = RECOMMENDED.to_vec();
        ids.sort();
        want.sort();
        assert_eq!(ids, want);
        let (_, so) = both();
        for k in PACKS.iter().flat_map(|p| p.kits) {
            assert!(so.kit(k).is_some(), "{k} is not in the built-in catalog");
        }
    }

    #[test]
    fn it_goes_from_wifi_to_picking_to_installing_to_done() {
        let (full, mut so) = both();
        let mut st = Store { loading: true, ..Default::default() };
        let mut w = Welcome::default();
        assert_eq!(w.view(&st, &so).phase, Phase::Looking);
        st.loading = false;
        assert_eq!(w.view(&st, &so).phase, Phase::Offline);
        st.entries = full.entries;
        let v = w.view(&st, &so);
        assert_eq!((v.phase, v.can_install), (Phase::Pick, true));
        assert_eq!(v.packs[0].detail, "4 to get  ·  40 MB");
        // Only the synths.
        for i in [0, 2, 3] {
            w.toggle(i);
        }
        let m = w.missing(&st, &so);
        assert_eq!((m.plugins.as_slice(), m.kits.len()), (["obxdmpc".to_string(), "dexed-dx7".to_string()].as_slice(), 0));
        assert_eq!(w.view(&st, &so).install, "Install  ·  20 MB");

        w.started = true;
        st.busy = Some(("obxdmpc".into(), Job::Install));
        st.queue = vec!["dexed-dx7".into()];
        let v = w.view(&st, &so);
        assert_eq!((v.phase, v.status.as_str()), (Phase::Installing, "2 to go  ·  OBXDMPC"));
        assert!(!w.finished(&st, &so));
        // Between two plugins nothing is busy, but one waits: still installing.
        st.busy = None;
        st.installed.insert("obxdmpc".into(), "1.0".into());
        assert_eq!(w.view(&st, &so).phase, Phase::Installing);
        st.queue.clear();
        st.installed.insert("dexed-dx7".into(), "1.0".into());
        let v = w.view(&st, &so);
        assert_eq!((v.phase, v.failed, v.packs[1].here), (Phase::Done, 0, true));
        assert!(w.finished(&st, &so));

        // A kit someone else asked for does not hold this setup open.
        so.busy = Some(("vcsl/idiophones-struck-idiophones-glockenspiel".into(), 0.5));
        assert!(w.finished(&st, &so));
    }

    #[test]
    fn what_did_not_come_is_counted_and_can_be_asked_for_again() {
        let (mut st, mut so) = both();
        let w = Welcome { on: [false, false, false, true], started: true };
        st.installed = HashMap::new();
        let kits = PACKS[3].kits;
        for k in &kits[1..] {
            install_kit(&mut so, k);
        }
        so.failed.insert(kits[0].into(), "no connection".into());
        let v = w.view(&st, &so);
        assert_eq!((v.phase, v.failed), (Phase::Done, 1));
        assert_eq!(v.packs[3].detail, "19 of 20 here");
        assert_eq!(w.missing(&st, &so).kits, [kits[0]]);
    }

    #[test]
    fn a_plugin_gone_from_the_catalog_does_not_hold_it_open() {
        let (mut st, so) = both();
        st.entries.retain(|e| e.id != "sonix");
        st.installed = PACKS[0].plugins.iter().filter(|i| **i != "sonix").map(|i| (i.to_string(), "1.0".to_string())).collect();
        assert!(Welcome::default().view(&st, &so).packs[0].here);
    }

    #[test]
    fn a_drive_too_full_says_so() {
        let (mut st, mut so) = both();
        st.free = Some(900_000_000);
        so.free = Some(900_000_000);
        let mut w = Welcome::default();
        let v = w.view(&st, &so);
        assert!(!v.can_install && v.status.starts_with("Not enough room"), "{}", v.status);
        w.toggle(3);
        assert!(w.view(&st, &so).can_install, "without the samples it fits");
    }

    #[test]
    fn it_is_shown_after_a_fresh_install_until_answered_and_never_after_an_update() {
        let root = std::env::temp_dir().join(format!("welcome-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("live")).unwrap();
        assert_eq!(pending(&root), None, "no file: an update, not a fresh install");
        std::fs::write(root.join("live/welcome.json"), "{\"state\":\"new\"}\n").unwrap();
        assert_eq!(pending(&root), Some(Welcome::default()));
        let w = Welcome { on: [false, true, false, true], started: true };
        mark_started(&root, &w).unwrap();
        assert_eq!(pending(&root), Some(Welcome { started: false, ..w }), "cut short: the same picks again");
        mark_done(&root).unwrap();
        assert_eq!(pending(&root), None);
        std::fs::write(root.join("live/welcome.json"), "not json").unwrap();
        assert_eq!(pending(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
