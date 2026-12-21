// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Sampler: the sample synth that ships with Live OS (prototype, 2026-12-20). Kits are
//! `.lpk` files (live-kit) in its `Content/` folder and in Live OS's sound library (filled by
//! Live OS's Get sounds screen); a `catalog.json` beside it adds kits to get from the panel.
pub use live_kit::{catalog, library, pack, sfz};
pub use live_sampler_dsp::{engine, params};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use catalog::{Catalog, CatalogKit};
use engine::{Engine, Readahead};
use live_plugin::{export, lock, plugin_folder, Block, Handover, Host, Info, Params, Plugin, Step};
use pack::Pack;
use params::{PARAMS, SPECS};

/// Blocks the helper thread keeps read ahead of each voice (8 blocks = 340 ms at 48 kHz).
const AHEAD: usize = 8;

/// Where kits live: `LIVE_SAMPLER_CONTENT`, else the plugin folder's `Content/`.
fn content_dir() -> Option<PathBuf> {
    std::env::var_os("LIVE_SAMPLER_CONTENT").map(PathBuf::from).or_else(|| plugin_folder().map(|d| d.join("Content")))
}

/// Kits to offer as "Get" in the panel: `LIVE_SAMPLER_CATALOG`, else `catalog.json` in the plugin
/// folder. Live OS ships none (its Get sounds screen holds the library); other hosts can.
fn read_catalog() -> Catalog {
    let path = std::env::var_os("LIVE_SAMPLER_CATALOG").map(PathBuf::from).or_else(|| plugin_folder().map(|d| d.join("catalog.json")));
    path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| Catalog::parse(&t).ok()).unwrap_or_default()
}

/// The kits this plugin can play: its own `Content/`, then Live OS's sound library (a kit by the
/// same name in `Content/` wins), by name.
fn scan(content: Option<&Path>) -> Vec<KitInfo> {
    let lib = library::kind_dir(&library::root(), "sampler");
    let mut out: Vec<KitInfo> = Vec::new();
    for dir in content.into_iter().chain(std::iter::once(lib.as_path())) {
        for k in library::kits_in(dir) {
            if !out.iter().any(|o| o.name == k.name) {
                out.push(KitInfo {
                    category: if k.category.is_empty() { "Kits".into() } else { k.category },
                    mb: k.bytes as f64 / 1e6,
                    credit: k.credit,
                    name: k.name,
                    path: k.path,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// An installed kit.
#[derive(Clone)]
struct KitInfo {
    name: String,
    category: String,
    mb: f64,
    credit: String,
    path: PathBuf,
}

/// What a fetch in progress says.
#[derive(Clone, Default)]
struct Fetch {
    name: String,
    progress: f32,
    error: String,
    busy: bool,
}

/// Shared between the instance, its helper thread and a kit being fetched.
struct Shared {
    params: Params<PARAMS>,
    /// For engines built for a new kit; the audio thread follows the host's rate itself.
    sample_rate: AtomicU32,
    readahead: Arc<Readahead>,
    /// The pack the playing engine reads, for the helper thread.
    pack: Mutex<Option<Arc<Pack>>>,
    /// A new engine for the audio thread, or the one it gave back.
    handover: Handover<Engine>,
    stop: AtomicBool,
    content: Option<PathBuf>,
    kits: Mutex<Vec<KitInfo>>,
    catalog: Catalog,
    /// The kit loaded or loading, by name ("" for none).
    kit: Mutex<String>,
    fetch: Mutex<Fetch>,
    /// The thread getting a kit, joined when the plugin closes.
    fetcher: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Counts kit choices (a pick, a state): a download that ends after another choice was
    /// made does not change the kit.
    choice: AtomicU32,
    /// Serializes kit loads.
    control: Mutex<()>,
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

    fn kits(&self) -> Vec<KitInfo> {
        lock(&self.kits).clone()
    }

    fn rescan(&self) {
        *lock(&self.kits) = scan(self.content.as_deref());
    }

    /// Loads the kit called `name` (on the caller's thread) and hands the audio thread a new
    /// engine for it. `fresh`: picked by hand, so its category's envelope settings come with it.
    fn select_kit(&self, name: &str, fresh: bool) -> bool {
        let _g = lock(&self.control);
        let Some(k) = self.kits().into_iter().find(|k| k.name == name) else { return false };
        if *lock(&self.kit) == name && lock(&self.pack).is_some() {
            return true;
        }
        let pack = match Pack::open(&k.path) {
            Ok(p) => Arc::new(p),
            Err(e) => {
                eprintln!("live-sampler: {}: {e}", k.path.display());
                return false;
            }
        };
        if fresh {
            for &(i, plain) in params::kit_defaults(&k.category, pack.manifest.holds()) {
                self.params.set(i, params::from_plain(i, plain));
            }
        }
        let sr = f32::from_bits(self.sample_rate.load(Ordering::Relaxed));
        let mut engine = Box::new(Engine::new(Some(Arc::clone(&pack)), sr));
        engine.set_readahead(Arc::clone(&self.readahead));
        self.offer(engine, Some(pack), name);
        true
    }

    /// Offers `engine` (playing `pack`, kit `name`) to the audio thread. Whatever sat in the slot
    /// (an engine it gave back, or one it has not taken yet) is dropped here, off the audio thread.
    fn offer(&self, engine: Box<Engine>, pack: Option<Arc<Pack>>, name: &str) {
        self.handover.offer(engine);
        *lock(&self.pack) = pack;
        *lock(&self.kit) = name.to_string();
    }

    /// No kit plays; `name` is kept as the sound's kit.
    fn silence(&self, name: &str) {
        let _g = lock(&self.control);
        let sr = f32::from_bits(self.sample_rate.load(Ordering::Relaxed));
        self.offer(Box::new(Engine::new(None, sr)), None, name);
    }

    /// Fetches catalog kit `kit` on a thread of its own, then plays it.
    fn start_fetch(self: &Arc<Self>, kit: CatalogKit) -> Result<(), String> {
        // Kits got here go to the sound library, where every Live Sampler finds them.
        let dir = library::kind_dir(&library::root(), "sampler");
        {
            let mut f = lock(&self.fetch);
            if f.busy {
                return Err(format!("Still getting {}", f.name));
            }
            *f = Fetch { name: kit.name.clone(), progress: 0.0, error: String::new(), busy: true };
        }
        let choice = self.choice.fetch_add(1, Ordering::Relaxed) + 1;
        let me = Arc::clone(self);
        let spawned = std::thread::Builder::new().name("live-sampler-get".into()).spawn(move || {
            let _ = std::fs::create_dir_all(&dir);
            let progress = |p: f32| lock(&me.fetch).progress = p;
            // A plugin closing stops the download: its code must not run on after.
            let keep_on = || !me.stop.load(Ordering::Relaxed);
            let mut get = |u: &str| catalog::http_get_while(u, &keep_on);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| catalog::install(&kit, &dir, &mut get, &mut |p| progress(p))))
                .unwrap_or_else(|_| Err(std::io::Error::other("the kit's files could not be read")));
            me.rescan();
            let mut f = lock(&me.fetch);
            f.busy = false;
            match result {
                Ok(path) => {
                    drop(f);
                    // Only if nothing else was chosen meanwhile.
                    if keep_on() && me.choice.load(Ordering::Relaxed) == choice {
                        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        me.select_kit(&name, true);
                    }
                }
                Err(e) => f.error = format!("Couldn't get {}: {e}", kit.name),
            }
        });
        match spawned {
            Ok(h) => {
                // The last fetch has ended (busy was false), so its handle only needs reaping.
                if let Some(old) = lock(&self.fetcher).replace(h) {
                    let _ = old.join();
                }
                Ok(())
            }
            Err(e) => {
                lock(&self.fetch).busy = false;
                Err(e.to_string())
            }
        }
    }

    fn state_text(&self) -> String {
        let kit = lock(&self.kit).clone();
        format!("live-sampler 1\nkit={kit}\nparams={}\n", self.params.text())
    }

    fn apply_state(&self, text: &str) {
        let mut kit = None;
        for line in text.lines() {
            if let Some(k) = line.strip_prefix("kit=") {
                kit = Some(k.to_string());
            } else if let Some(ps) = line.strip_prefix("params=") {
                self.params.set_text(ps, |_| false);
            }
        }
        // The kit by name; its saved settings stay as they were. One not here (yet) stays the
        // sound's kit, silent, so saving again does not lose it; the panel offers to get it.
        if let Some(k) = kit.filter(|k| !k.is_empty()) {
            self.choice.fetch_add(1, Ordering::Relaxed);
            if !self.select_kit(&k, false) {
                self.silence(&k);
            }
        }
    }

    /// The categories: installed kits' first, then those only the catalog has.
    fn categories(&self, kits: &[KitInfo]) -> Vec<String> {
        let mut cats: Vec<String> = Vec::new();
        for c in kits.iter().map(|k| &k.category).chain(self.catalog.kits.iter().map(|k| &k.category)) {
            if !cats.contains(c) {
                cats.push(c.clone());
            }
        }
        cats
    }

    /// The answer to one Live OS panel question (docs/EXTENSIONS.md, "Device panels"). The
    /// sampler has one layer and calls it "": its panel's title is the plugin's name alone.
    fn answer(self: &Arc<Self>, q: &str) -> serde_json::Value {
        use serde_json::json;
        let q: serde_json::Value = serde_json::from_str(q).unwrap_or_default();
        // The list is asked for: Live OS may have got kits since.
        if q["q"] == "catalog" && q["category"].is_null() {
            self.rescan();
        }
        let kits = self.kits();
        let current = || {
            let name = lock(&self.kit).clone();
            let f = lock(&self.fetch).clone();
            let status = if f.busy {
                format!("Getting {}… {:.0}%", f.name, f.progress * 100.0)
            } else {
                f.error
            };
            let cur = match kits.iter().find(|k| k.name == name) {
                Some(k) => json!({"name": k.name, "category": k.category, "id": k.name, "variant": "", "status": status}),
                None if !name.is_empty() => json!({"name": name, "category": "", "id": name, "variant": "",
                    "status": if status.is_empty() { format!("{name} is not here: pick it in the list to get it") } else { status }}),
                None => json!({"name": "No kit", "category": "", "id": "", "variant": "",
                    "status": if status.is_empty() { "Pick a kit to get it".to_string() } else { status }}),
            };
            json!({ "": cur })
        };
        match q["q"].as_str().unwrap_or("") {
            "hello" => json!({"ok": true, "version": 1, "plugin": "Live Sampler", "device": "Live Sampler", "device_layer": "", "catalogue": true}),
            "params" => {
                let prefix = q["prefix"].as_str().unwrap_or("");
                let all = self.params.all();
                let list: Vec<serde_json::Value> = (0..PARAMS).filter(|&i| SPECS[i].name.starts_with(prefix)).map(|i| params::describe(i, &all)).collect();
                json!({"ok": true, "params": list})
            }
            "catalog" => {
                let remote: Vec<&CatalogKit> = self.catalog.kits.iter().filter(|c| !kits.iter().any(|k| k.name == c.name)).collect();
                match q["category"].as_str() {
                    None => {
                        let cats: Vec<serde_json::Value> = self
                            .categories(&kits)
                            .iter()
                            .map(|c| {
                                let have = kits.iter().filter(|k| &k.category == c).count();
                                let more = remote.iter().filter(|k| &k.category == c).count();
                                json!({"name": c, "items": have + more, "installed": have})
                            })
                            .collect();
                        json!({"ok": true, "kind": "kit", "categories": cats, "current": current()})
                    }
                    Some(cat) => {
                        let mut items: Vec<serde_json::Value> = kits
                            .iter()
                            .filter(|k| k.category == cat)
                            .map(|k| {
                                let label = format!("{:.0} MB{}", k.mb, if k.credit.is_empty() { String::new() } else { format!(" · {}", k.credit) });
                                json!({"name": k.name, "installed": true, "pick": k.name,
                                    "variants": [{"id": k.name, "label": label, "installed": true, "mb": k.mb}]})
                            })
                            .collect();
                        items.extend(remote.iter().filter(|k| k.category == cat).map(|k| {
                            // Live OS adds the size to a kit still to get.
                            let label = if k.credit.is_empty() { "Get".to_string() } else { format!("Get · {}", k.credit) };
                            json!({"name": k.name, "installed": false, "pick": k.name,
                                "variants": [{"id": k.name, "label": label, "installed": false, "mb": k.mb}]})
                        }));
                        json!({"ok": true, "kind": "kit", "category": cat, "current": current(), "items": items})
                    }
                }
            }
            "pick" => {
                let id = q["id"].as_str().unwrap_or("");
                if kits.iter().any(|k| k.name == id) {
                    self.choice.fetch_add(1, Ordering::Relaxed);
                    let mut f = lock(&self.fetch);
                    if !f.busy {
                        f.error.clear();
                    }
                    drop(f);
                    if self.select_kit(id, true) {
                        json!({"ok": true, "layer": "", "id": id})
                    } else {
                        json!({"ok": false, "error": format!("{id} would not open")})
                    }
                } else if let Some(c) = self.catalog.kits.iter().find(|k| k.name == id) {
                    match self.start_fetch(c.clone()) {
                        Ok(()) => json!({"ok": true, "layer": "", "id": id, "status": format!("Getting {id}…")}),
                        Err(e) => json!({"ok": false, "error": e}),
                    }
                } else {
                    json!({"ok": false, "error": format!("No kit called {id}")})
                }
            }
            other => json!({"ok": false, "error": format!("unknown question {other}")}),
        }
    }
}

pub struct LiveSampler {
    shared: Arc<Shared>,
    helper: Option<std::thread::JoinHandle<()>>,
}

impl Drop for LiveSampler {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.helper.take() {
            let _ = h.join();
        }
        if let Some(h) = lock(&self.shared.fetcher).take() {
            let _ = h.join();
        }
    }
}

impl Plugin for LiveSampler {
    const INFO: Info = Info { name: "Live Sampler", id: *b"LvSm", params: PARAMS, ..Info::INSTRUMENT };
    /// The engine playing.
    type Audio = Option<Box<Engine>>;

    fn new(_host: Host) -> (Self, Self::Audio) {
        let content = content_dir();
        let shared = Arc::new(Shared {
            params: Params::new(params::defaults()),
            sample_rate: AtomicU32::new(44100.0f32.to_bits()),
            readahead: Arc::new(Readahead::default()),
            pack: Mutex::new(None),
            handover: Handover::default(),
            stop: AtomicBool::new(false),
            kits: Mutex::new(scan(content.as_deref())),
            content,
            catalog: read_catalog(),
            kit: Mutex::new(String::new()),
            fetch: Mutex::new(Fetch::default()),
            fetcher: Mutex::new(None),
            choice: AtomicU32::new(0),
            control: Mutex::new(()),
        });
        let s = Arc::clone(&shared);
        let helper = std::thread::Builder::new().name("live-sampler-read".into()).spawn(move || s.helper()).ok();
        if let Some(k) = shared.kits().first().map(|k| k.name.clone()) {
            shared.select_kit(&k, true);
        }
        (LiveSampler { shared, helper }, None)
    }

    fn param(&self, i: usize) -> f32 {
        self.shared.params.get(i)
    }

    fn set_param(&self, i: usize, v: f32) {
        self.shared.params.set(i, v);
    }

    fn param_name(&self, i: usize) -> String {
        SPECS[i].name.to_string()
    }

    fn param_display(&self, i: usize) -> String {
        params::display(i, &self.shared.params.all())
    }

    /// The kit's name.
    fn program_name(&self, _i: usize) -> Option<String> {
        let name = lock(&self.shared.kit).clone();
        Some(if name.is_empty() { Self::INFO.name.to_string() } else { name })
    }

    fn state(&self) -> Vec<u8> {
        self.shared.state_text().into_bytes()
    }

    fn set_state(&self, chunk: &[u8]) {
        self.shared.apply_state(&String::from_utf8_lossy(chunk));
    }

    fn panel(&self, q: &str) -> Option<String> {
        Some(self.shared.answer(q).to_string())
    }

    fn set_rate(&self, _audio: &mut Self::Audio, rate: f32) {
        self.shared.sample_rate.store(rate.to_bits(), Ordering::Relaxed);
    }

    fn process(&self, audio: &mut Self::Audio, block: &Block, l: &mut [f32], r: &mut [f32]) {
        let sh = &self.shared;
        // A new engine (kit change) if one waits; the old one goes back for the helper to drop.
        if sh.handover.take(audio) {
            for slot in &sh.readahead.slots {
                slot.store(0, Ordering::Relaxed);
            }
        }
        let Some(engine) = audio.as_mut() else { return };
        if block.reset {
            engine.reset();
        }
        engine.set_sample_rate(block.rate);
        engine.params = sh.params.all();
        if let Some(bpm) = block.host.tempo() {
            engine.set_tempo(bpm);
        }
        for step in block.steps(l.len()) {
            match step {
                Step::Render(at, len) => engine.render(l, r, at, len),
                Step::Midi(m) => engine.midi(m),
            }
        }
    }
}

export!(LiveSampler);
