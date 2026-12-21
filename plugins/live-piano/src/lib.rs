// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Piano: the sampled piano that ships with Live OS (prototype, 2026-12-17).
pub use live_kit::{codec, pack, sfz};
pub mod params;
pub mod engine;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use engine::{Engine, Readahead};
use live_plugin::{export, lock, plugin_folder, Block, Handover, Host, Info, Params, Plugin, Step};
use pack::Pack;
use params::{KIT, PARAMS, SPECS};

/// Blocks the helper thread keeps read ahead of each voice (8 blocks = 340 ms at 48 kHz).
const AHEAD: usize = 8;

/// The kits: `*.lpk` in `LIVE_PIANO_CONTENT` (else the plugin folder's `Content/`), then the
/// pianos in Live OS's sound library (`live_kit::library`, `piano/`); a name already seen is left
/// out. By name.
pub fn kits() -> Vec<PathBuf> {
    let dir = std::env::var_os("LIVE_PIANO_CONTENT").map(PathBuf::from).or_else(|| plugin_folder().map(|d| d.join("Content")));
    let lib = live_kit::library::kind_dir(&live_kit::library::root(), "piano");
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dir.into_iter().chain(std::iter::once(lib)) {
        // The first folder's kit wins a name both hold.
        for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "lpk")) {
            if !out.iter().any(|o| kit_name(o) == kit_name(&p)) {
                out.push(p);
            }
        }
    }
    out.sort_by_key(|p| kit_name(p));
    out
}

fn kit_name(p: &std::path::Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn kit_index(v: f32, n: usize) -> usize {
    params::step(v, n)
}

/// A kit in the panel's list: its file's name, its category and size.
#[derive(Clone)]
struct KitInfo {
    name: String,
    category: String,
    mb: f64,
    credit: String,
}

fn kit_info(p: &std::path::Path) -> KitInfo {
    let m = Pack::peek(p).ok();
    KitInfo {
        name: kit_name(p),
        category: m.as_ref().map(|m| m.category.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "Piano".into()),
        mb: std::fs::metadata(p).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0),
        credit: m.map(|m| m.credit).unwrap_or_default(),
    }
}

/// Shared between the plugin and its helper thread.
struct Shared {
    readahead: Arc<Readahead>,
    /// The pack the playing engine reads, for the helper thread.
    pack: Mutex<Option<Arc<Pack>>>,
    /// A new engine for the audio thread, or the one it gave back.
    handover: Handover<Engine>,
    stop: AtomicBool,
}

impl Shared {
    fn helper(self: Arc<Self>) {
        while !self.stop.load(Ordering::Relaxed) {
            let pack = lock(&self.pack).clone();
            if let Some(p) = pack {
                self.readahead.run_once(&p, AHEAD);
            }
            self.handover.reap();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub struct LivePiano {
    params: Params<PARAMS>,
    /// For engines built for a new kit; the audio thread follows the host's rate itself.
    sample_rate: AtomicU32,
    shared: Arc<Shared>,
    helper: Option<std::thread::JoinHandle<()>>,
    /// Read again when the panel opens its kit list (`rescan`): kits got meanwhile show.
    kits: Mutex<Vec<PathBuf>>,
    /// The kit loaded or loading (index in `kits`), usize::MAX for none.
    kit: AtomicUsize,
    /// Serializes kit loads.
    control: Mutex<()>,
    /// The kits' names and categories, read when the panel first asks.
    infos: Mutex<Option<Vec<KitInfo>>>,
}

impl Drop for LivePiano {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.helper.take() {
            let _ = h.join();
        }
    }
}

impl LivePiano {
    fn kit_list(&self) -> MutexGuard<'_, Vec<PathBuf>> {
        lock(&self.kits)
    }

    fn kit_names(&self) -> Vec<String> {
        self.kit_list().iter().map(|p| kit_name(p)).collect()
    }

    /// Reads the kit folders again. The kit playing keeps playing, under its new number.
    fn rescan(&self) {
        let new = kits();
        let _g = lock(&self.control);
        let mut list = self.kit_list();
        if *list == new {
            return;
        }
        let playing = list.get(self.kit.load(Ordering::Relaxed)).cloned();
        let mut new = new;
        // The kit playing stays listed while it plays, even when its file was removed: the sound
        // keeps its kit by name.
        if let Some(p) = playing.as_ref().filter(|p| !new.contains(p)) {
            new.push(p.clone());
        }
        *list = new;
        let at = playing.and_then(|p| list.iter().position(|q| *q == p));
        self.kit.store(at.unwrap_or(usize::MAX), Ordering::Relaxed);
        if let Some(i) = at {
            self.params.set(KIT, params::value_of(i, list.len()));
        }
        // Locks are taken infos, then kits (`infos`): the kit list is let go first.
        drop(list);
        *lock(&self.infos) = None;
    }

    fn store_param(&self, i: usize, v: f32) {
        self.params.set(i, v);
        if i == KIT {
            let n = self.kit_list().len();
            self.select_kit(kit_index(v, n));
        }
    }

    /// Loads kit `i` (on the caller's thread) and hands the audio thread a new engine for it.
    fn select_kit(&self, i: usize) {
        let _g = lock(&self.control);
        let Some(path) = self.kit_list().get(i).cloned() else { return };
        if self.kit.load(Ordering::Relaxed) == i {
            return;
        }
        let pack = match Pack::open(&path) {
            Ok(p) => Arc::new(p),
            Err(e) => {
                eprintln!("live-piano: {}: {e}", path.display());
                return;
            }
        };
        let sr = f32::from_bits(self.sample_rate.load(Ordering::Relaxed));
        let mut engine = Box::new(Engine::new(Arc::clone(&pack), sr));
        engine.set_readahead(Arc::clone(&self.shared.readahead));
        self.shared.handover.offer(engine);
        *lock(&self.shared.pack) = Some(pack);
        self.kit.store(i, Ordering::Relaxed);
    }

    fn apply_state(&self, text: &str) {
        let mut kit = None;
        for line in text.lines() {
            if let Some(k) = line.strip_prefix("kit=") {
                kit = self.kit_list().iter().position(|p| kit_name(p) == k);
            } else if let Some(ps) = line.strip_prefix("params=") {
                self.params.set_text(ps, |i| i == KIT);
            }
        }
        // The kit by name: its number moves when kits are added.
        if let Some(i) = kit {
            self.params.set(KIT, params::value_of(i, self.kit_list().len()));
            self.select_kit(i);
        }
    }

    fn infos(&self) -> Vec<KitInfo> {
        let mut g = lock(&self.infos);
        if g.is_none() {
            let list = self.kit_list().clone();
            *g = Some(list.iter().map(|p| kit_info(p)).collect());
        }
        g.clone().unwrap_or_default()
    }

    /// The categories in the order their first kit comes.
    fn categories(&self) -> Vec<String> {
        let mut cats: Vec<String> = Vec::new();
        for k in self.infos() {
            if !cats.contains(&k.category) {
                cats.push(k.category.clone());
            }
        }
        cats
    }

    /// The answer to one Live OS panel question (docs/EXTENSIONS.md, "Device panels"). The
    /// piano has one layer and calls it "": its panel's title is the plugin's name alone.
    fn answer(&self, q: &str) -> serde_json::Value {
        use serde_json::json;
        let q: serde_json::Value = serde_json::from_str(q).unwrap_or_default();
        let current = || {
            let i = self.kit.load(Ordering::Relaxed);
            let cur = match self.infos().get(i) {
                Some(k) => json!({"name": k.name, "category": k.category, "id": k.name, "variant": "", "status": ""}),
                None => json!({"name": "No kit", "category": "", "id": "", "variant": "", "status": "No kits installed"}),
            };
            json!({ "": cur })
        };
        match q["q"].as_str().unwrap_or("") {
            "hello" => json!({"ok": true, "version": 1, "plugin": "Live Piano", "device": "Live Piano", "device_layer": "", "catalogue": true}),
            "params" => {
                let prefix = q["prefix"].as_str().unwrap_or("");
                let names = self.kit_names();
                // The kit is picked from the list, not turned: it is not among the settings.
                let list: Vec<serde_json::Value> =
                    (0..PARAMS).filter(|&i| i != KIT && SPECS[i].name.starts_with(prefix)).map(|i| params::describe(i, self.params.get(i), &names)).collect();
                json!({"ok": true, "params": list})
            }
            "catalog" => {
                // The list opening: kits got since (Get sounds) show.
                if q["category"].is_null() {
                    self.rescan();
                }
                let infos = self.infos();
                match q["category"].as_str() {
                    None => {
                        let cats: Vec<serde_json::Value> = self
                            .categories()
                            .iter()
                            .map(|c| {
                                let n = infos.iter().filter(|k| &k.category == c).count();
                                json!({"name": c, "items": n, "installed": n})
                            })
                            .collect();
                        json!({"ok": true, "kind": "kit", "categories": cats, "current": current()})
                    }
                    Some(cat) => {
                        let items: Vec<serde_json::Value> = infos
                            .iter()
                            .filter(|k| k.category == cat)
                            .map(|k| {
                                let label = format!("{:.0} MB{}", k.mb, if k.credit.is_empty() { String::new() } else { format!(" · {}", k.credit) });
                                json!({"name": k.name, "installed": true, "pick": k.name,
                                    "variants": [{"id": k.name, "label": label, "installed": true, "mb": k.mb}]})
                            })
                            .collect();
                        json!({"ok": true, "kind": "kit", "category": cat, "current": current(), "items": items})
                    }
                }
            }
            "pick" => {
                let id = q["id"].as_str().unwrap_or("");
                let (at, n) = {
                    let list = self.kit_list();
                    (list.iter().position(|p| kit_name(p) == id), list.len())
                };
                match at {
                    Some(i) => {
                        self.store_param(KIT, params::value_of(i, n));
                        json!({"ok": true, "layer": "", "id": id})
                    }
                    None => json!({"ok": false, "error": format!("No kit called {id}")}),
                }
            }
            other => json!({"ok": false, "error": format!("unknown question {other}")}),
        }
    }
}

impl Plugin for LivePiano {
    const INFO: Info = Info { name: "Live Piano", id: *b"LvPn", params: PARAMS, ..Info::INSTRUMENT };
    /// The engine playing.
    type Audio = Option<Box<Engine>>;

    fn new(_host: Host) -> (Self, Self::Audio) {
        let shared = Arc::new(Shared { readahead: Arc::new(Readahead::default()), pack: Mutex::new(None), handover: Handover::default(), stop: AtomicBool::new(false) });
        let s = Arc::clone(&shared);
        let helper = std::thread::Builder::new().name("live-piano-read".into()).spawn(move || s.helper()).ok();
        let piano = LivePiano {
            params: Params::new(params::defaults()),
            sample_rate: AtomicU32::new(44100.0f32.to_bits()),
            shared,
            helper,
            kits: Mutex::new(kits()),
            kit: AtomicUsize::new(usize::MAX),
            control: Mutex::new(()),
            infos: Mutex::new(None),
        };
        piano.select_kit(0);
        (piano, None)
    }

    fn param(&self, i: usize) -> f32 {
        self.params.get(i)
    }

    fn set_param(&self, i: usize, v: f32) {
        self.store_param(i, v);
    }

    fn param_name(&self, i: usize) -> String {
        SPECS[i].name.to_string()
    }

    fn param_display(&self, i: usize) -> String {
        params::display(i, self.params.get(i), &self.kit_names())
    }

    /// The kit's name.
    fn program_name(&self, _i: usize) -> Option<String> {
        Some(self.kit_list().get(self.kit.load(Ordering::Relaxed)).map(|k| kit_name(k)).unwrap_or_else(|| Self::INFO.name.into()))
    }

    fn state(&self) -> Vec<u8> {
        let kit = self.kit_list().get(self.kit.load(Ordering::Relaxed)).map(|p| kit_name(p)).unwrap_or_default();
        format!("live-piano 1\nkit={kit}\nparams={}\n", self.params.text()).into_bytes()
    }

    fn set_state(&self, chunk: &[u8]) {
        self.apply_state(&String::from_utf8_lossy(chunk));
    }

    fn panel(&self, q: &str) -> Option<String> {
        Some(self.answer(q).to_string())
    }

    fn set_rate(&self, _audio: &mut Self::Audio, rate: f32) {
        self.sample_rate.store(rate.to_bits(), Ordering::Relaxed);
    }

    fn process(&self, audio: &mut Self::Audio, block: &Block, l: &mut [f32], r: &mut [f32]) {
        // A new engine (kit change) if one waits; the old one goes back for the helper to drop.
        if self.shared.handover.take(audio) {
            for slot in &self.shared.readahead.slots {
                slot.store(0, Ordering::Relaxed);
            }
        }
        let Some(engine) = audio.as_mut() else { return };
        engine.set_sample_rate(block.rate);
        engine.params = self.params.all();
        for step in block.steps(l.len()) {
            match step {
                Step::Render(at, len) => engine.render(l, r, at, len),
                Step::Midi(m) => engine.midi(m),
            }
        }
    }
}

export!(LivePiano);
