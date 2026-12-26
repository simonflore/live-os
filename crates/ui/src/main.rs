// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! mpc-ui: the stage screens of build step 6 (Perform and Setlist).
//!
//!   mpc-ui --help
//!   mpc-ui --dry [OUTDIR] [--set PATH] [--cmd CMD]... [--frames N]
//!         offscreen: applies the commands (`next`, `prev`, `step N`, `song N`), renders both pages as the
//!         panel buffer holds them, times N renders and writes perform-panel.ppm and setlist-panel.ppm.
//!         Touches no device.
//!   mpc-ui --send CMD [--sock PATH]
//!         sends one command (`next`, `prev`, `step N`, `song N`, `sync`) to a running mpc-ui.
//!   mpc-ui --sync-once [NAME-OR-ID] [--set PATH]
//!         reads the set into the cache once and exits. From /storage/mpc-live-os/setlist.txt (or the file in
//!         $MPC_SETLIST_FILE) when there is one; else from the setlist extension in
//!         /storage/mpc-live-os/extensions (docs/EXTENSIONS.md), which reads NAME-OR-ID as it understands it.
//!   mpc-ui --probe
//!         (Linux) builds Slint's linuxkms backend: dlopens libudev, libinput and libxkbcommon; opens no DRM
//!         device and no tty.
//!   mpc-ui [--set PATH] [--sock PATH] [--position PATH] [--seconds N]
//!         (Linux) full screen on KMS, rotated into the portrait panel. Takes DRM master: the MPC app must
//!         be stopped. The set is the cached copy (default /storage/mpc-live-os/setlist.json), else a demo.
//!         Commands arrive on the control socket (default /run/mpc-live-os/ui.sock); the position is kept in
//!         /run/mpc-live-os/position. Runs until killed, or N seconds when given. Touch comes from the
//!         touch screen's evdev node (found by name, or --touch DEV); MPC_UI_TOUCH=swap,flipx,flipy fixes
//!         the axes if taps land in the wrong place.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Instant;

use setlist::{Cache, Position, DEVICE_CACHE};
use ui::control::{self, Command};
use ui::{Page, Source, Stage, KMS_ROTATION};

const USAGE: &str = "usage: mpc-ui --help | --dry [OUTDIR] [--set PATH] [--cmd CMD]... [--frames N] | --send CMD [--sock PATH] | --probe | \
[--set PATH] [--sock PATH] [--position PATH] [--touch DEV] [--seconds N] [--engine PATH] [--web-port N] [--inbox PATH]";

const RUN_FLAGS: &[&str] = &["--set", "--sock", "--position", "--touch", "--seconds", "--engine", "--web-port", "--inbox"];

fn known_run_flags(args: &[String]) -> bool {
    args.iter().all(|a| !a.starts_with("--") || RUN_FLAGS.contains(&a.as_str()))
}

fn arg_after(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

fn args_after(args: &[String], flag: &str) -> Vec<String> {
    args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].clone()).collect()
}

/// The cached set at `path`, else no set yet: an empty one, as the engine plays (the demo is a tap away).
fn load_stage(path: &str, pos: Position) -> Stage {
    match Cache::new(path).load() {
        Ok(set) => Stage::new(set, Source::Cached, pos),
        Err(e) => {
            eprintln!("mpc-ui: no cached set at {path} ({e}); no set yet");
            Stage::new(setlist::Set::empty("No set yet"), Source::Demo, pos)
        }
    }
}

/// Applies a command to the stage. True when the position changed.
fn handle(stage: &mut Stage, cmd: Command) -> bool {
    match cmd {
        Command::Next => stage.next(),
        Command::Prev => stage.prev(),
        Command::Step(i) => stage.step(i),
        Command::Song(i) => stage.pick(i),
        Command::Sync => false,
    }
}

fn main() {
    // A kit from the network that fails to pack ends its job, not the screen.
    common::panic::abort_unless_caught(&[SOUNDS_GET]);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("--help") | Some("-h") => {
            println!("{USAGE}");
            0
        }
        Some("--dry") => dry(&args),
        Some("--probe") => probe(),
        Some("--send") => send(&args),
        Some("--sync-once") => sync_once(&args),
        _ if known_run_flags(&args) => run(&args),
        Some(other) => {
            eprintln!("unknown argument {other}\n{USAGE}");
            2
        }
        None => unreachable!(),
    };
    std::process::exit(code);
}

fn dry(args: &[String]) -> i32 {
    let out = PathBuf::from(args.get(1).filter(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| ".".into()));
    let frames: u32 = arg_after(args, "--frames").and_then(|s| s.parse().ok()).unwrap_or(10);
    let mut stage = match arg_after(args, "--set") {
        Some(p) => load_stage(&p, Position::start()),
        None => Stage::new(ui::demo::demo_set(), Source::Demo, Position::start()),
    };
    for c in args_after(args, "--cmd") {
        match Command::parse(&c) {
            Some(cmd) => {
                handle(&mut stage, cmd);
            }
            None => {
                eprintln!("bad --cmd '{c}'");
                return 2;
            }
        }
    }
    for (page, name) in [(Page::Perform, "perform-panel.ppm"), (Page::Setlist, "setlist-panel.ppm")] {
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..frames.max(1) {
            let t = Instant::now();
            match ui::render_panel(&stage, page) {
                Ok(s) => last = Some(s),
                Err(e) => {
                    eprintln!("render failed: {e}");
                    return 1;
                }
            }
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let snap = last.unwrap();
        println!(
            "{name}: {}x{} (rotation {KMS_ROTATION}) {} renders: min {:.2} ms median {:.2} ms max {:.2} ms (instance + full repaint)",
            snap.width,
            snap.height,
            times.len(),
            times[0],
            times[times.len() / 2],
            times[times.len() - 1]
        );
        let path = out.join(name);
        if let Err(e) = ui::write_ppm(&snap, &path) {
            eprintln!("{}: {e}", path.display());
            return 1;
        }
    }
    println!("position {} · wrote {}", stage.pos, out.display());
    0
}

/// The hand-written setlist on the MPC (setlist::FileSource). When it exists it wins over any service.
const SETLIST_FILE: &str = "/storage/mpc-live-os/setlist.txt";

/// Where extensions are looked for: `$MPC_EXTENSIONS_DIR`, else `setlist::EXTENSIONS_DIR`.
fn extensions_dir() -> PathBuf {
    std::env::var_os("MPC_EXTENSIONS_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(setlist::EXTENSIONS_DIR))
}

/// A setlist file is in use: `$MPC_SETLIST_FILE` is set or `SETLIST_FILE` exists. It wins over any extension.
fn setlist_file() -> Option<PathBuf> {
    std::env::var_os("MPC_SETLIST_FILE").map(PathBuf::from).or_else(|| {
        let p = PathBuf::from(SETLIST_FILE);
        p.is_file().then_some(p)
    })
}

/// The cached set's path, for the sources on worker threads (set once at the start).
static CACHE_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The sets kept on the MPC itself (`setlist::Local`), with the drives plugged in now.
fn local() -> setlist::Local {
    let cache = CACHE_PATH.get().cloned().unwrap_or_else(|| PathBuf::from(DEVICE_CACHE));
    setlist::Local::new(cache, common::drives::drives().into_iter().map(|d| d.path).collect())
}

/// No setlist app: no setlist file and no setlist extension. The sets are then the MPC's own.
fn standalone() -> bool {
    setlist_file().is_none() && setlist::find_extension(&extensions_dir(), "setlist").is_none()
}

/// Where a sync reads the set: the setlist file when there is one, else the first extension that provides
/// "setlist" (docs/EXTENSIONS.md), else the sets on the MPC. `wanted` goes to the source.
fn source() -> Result<Box<dyn setlist::Source>, String> {
    if let Some(p) = setlist_file() {
        return Ok(Box::new(setlist::FileSource::new(p)));
    }
    match setlist::find_extension(&extensions_dir(), "setlist") {
        Some(ext) => Ok(Box::new(setlist::CommandSource::new(ext))),
        None => Ok(Box::new(local())),
    }
}

/// The library to pick a set from: the first extension that provides "library", else the sets on the MPC,
/// unless a setlist file is in use.
fn library_source() -> Result<Box<dyn setlist::Library>, String> {
    if setlist_file().is_some() {
        return Err("a setlist file is in use".into());
    }
    match setlist::find_extension(&extensions_dir(), "library") {
        Some(ext) => Ok(Box::new(setlist::CommandSource::new(ext))),
        None if standalone() => Ok(Box::new(local())),
        None => Err("no library extension".into()),
    }
}

/// The library button shows when a library could be asked: no file in use, and a library extension or
/// the MPC's own sets.
fn library_available() -> bool {
    setlist_file().is_none() && (standalone() || setlist::find_extension(&extensions_dir(), "library").is_some())
}

/// Fetches the set into the cache. Returns the fresh set, or the error with the cached copy left alone.
fn fetch(cache_path: &str, wanted: Option<&str>) -> (Option<setlist::Set>, Option<String>) {
    let cache = Cache::new(cache_path);
    match source() {
        Ok(src) => {
            let o = setlist::sync(&src, &cache, wanted, &setlist::today_local());
            (o.set.filter(|_| o.fresh), o.error.map(|e| e.to_string()))
        }
        Err(e) => (None, Some(e)),
    }
}

fn sync_once(args: &[String]) -> i32 {
    let wanted = args.get(1).filter(|a| !a.starts_with("--")).cloned();
    let cache_path = arg_after(args, "--set").unwrap_or_else(|| DEVICE_CACHE.into());
    let _ = CACHE_PATH.set(PathBuf::from(&cache_path));
    match fetch(&cache_path, wanted.as_deref()) {
        (Some(set), err) => {
            println!("synced '{}' ({} songs) into {cache_path}", set.name, set.songs().count());
            if let Some(e) = err {
                eprintln!("but: {e}");
                return 1;
            }
            0
        }
        (None, err) => {
            eprintln!("sync failed: {}", err.unwrap_or_default());
            1
        }
    }
}

fn send(args: &[String]) -> i32 {
    let Some(cmd) = args.get(1).filter(|c| Command::parse(c).is_some()) else {
        eprintln!("--send needs a command: next, prev, step N, song N, sync");
        return 2;
    };
    let sock = PathBuf::from(arg_after(args, "--sock").unwrap_or_else(|| control::CONTROL_SOCK.into()));
    match control::send(&sock, cmd) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}: {e}", sock.display());
            1
        }
    }
}

#[cfg(target_os = "linux")]
fn probe() -> i32 {
    match i_slint_backend_linuxkms::BackendBuilder::default().with_renderer_name("software".into()).build() {
        Ok(_) => {
            if cfg!(feature = "libinput") {
                println!("linuxkms backend built: libudev.so.1, libinput.so.10 and libxkbcommon.so.0 loaded");
            } else {
                println!("linuxkms backend built (no libinput in this build: no input libraries needed)");
            }
            0
        }
        Err(e) => {
            eprintln!("linuxkms backend failed: {e}");
            1
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn probe() -> i32 {
    eprintln!("--probe needs Linux (the linuxkms backend)");
    2
}

thread_local! {
    // The stage lives on the UI thread; other threads reach it through slint::invoke_from_event_loop.
    static STAGE: RefCell<Option<Stage>> = const { RefCell::new(None) };
}

struct Paths {
    position: PathBuf,
    /// The cached set.
    cache: PathBuf,
}

thread_local! {
    // The link to the live engine, and the last hardware page request seen.
    static LINK: RefCell<Option<ui::engine::Link>> = const { RefCell::new(None) };
    static SCREEN_SEQ: RefCell<Option<u32>> = const { RefCell::new(None) };
}

/// Sends a command to the engine when it is connected; false when it is not (the screen then acts alone).
fn to_engine(c: &rig::proto::Cmd) -> bool {
    LINK.with(|l| l.borrow().as_ref().is_some_and(|l| l.send(c)))
}

fn line_to_engine(line: &str) -> bool {
    LINK.with(|l| l.borrow().as_ref().is_some_and(|l| l.send_line(line)))
}

/// A view from the engine: its position and sounds are the truth.
fn engine_view(app: &ui::App, mut v: rig::proto::View) {
    // The library comes only when it changed: keep the last one.
    if v.library.is_none() {
        v.library = STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).and_then(|o| o.library.clone()));
    }
    // So do the sample screens and their waveform.
    if v.samples.is_none() {
        v.samples = STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).and_then(|o| o.samples.clone()));
    }
    if v.wave.is_none() {
        v.wave = STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).and_then(|o| o.wave.clone()));
    }
    // So do the plugin, preset and effect lists.
    if std::mem::take(&mut v.lists_same) {
        STAGE.with(|c| {
            if let Some(o) = c.borrow().as_ref().and_then(|s| s.sound.as_ref()) {
                (v.plugins, v.presets, v.effects) = (o.plugins.clone(), o.presets.clone(), o.effects.clone());
            }
        });
    }
    let first = SCREEN_SEQ.with(|s| s.borrow().is_none());
    let asked = SCREEN_SEQ.with(|s| {
        let mut s = s.borrow_mut();
        let new = s.is_some_and(|old| old != v.screen_seq);
        *s = Some(v.screen_seq);
        new
    });
    if asked {
        match v.screen.as_str() {
            // An MPC control pressed while help is open (src/help.rs): its card, not its action.
            s if s.starts_with("help:") => {
                if app.get_help_open() {
                    ui::help::show_control(app, &s["help:".len()..]);
                }
            }
            // The wheel while a sheet with a long list is up: scroll it (or turn the store's page).
            s if s.starts_with("scroll:") => {
                if let Ok(d) = s["scroll:".len()..].parse::<i32>() {
                    app.invoke_list_wheel(d);
                }
            }
            "sound" => ui::set_page(app, Page::Sound),
            "perform" => ui::set_page(app, Page::Perform),
            "setlist" => ui::set_page(app, Page::Setlist),
            // SHIFT + NEXT SEQ: a Jam right after the song playing.
            "jam" => add_jam(app),
            // The engine changed the set's file (a song Claude added): read it again.
            "set" => reload_set(app),
            // MIXER: the Mixer sheet, again to close it.
            "mixer" => {
                let open = app.get_mixer_open();
                app.invoke_close_all();
                app.set_mixer_open(!open);
            }
            // The sample screens, again to close them.
            "samples" => {
                let open = app.get_samples_open();
                app.invoke_close_all();
                app.set_samples_open(!open);
            }
            "browser" => {
                ui::set_page(app, Page::Sound);
                app.set_picker_replace(false);
                app.set_picker_open(true);
            }
            // SHIFT + 16 LEVELS: the pads play notes and the PADS window opens; off, it closes.
            "pads" => {
                app.invoke_close_all();
                app.set_pads_open(true);
            }
            "pads-off" => app.set_pads_open(false),
            // MENU: the Global sheet, again to close it.
            "global" => {
                let open = app.get_pedals_open();
                app.invoke_close_all();
                app.set_pedals_open(!open);
            }
            // TRACK EDIT: how the selected sound is played.
            "touch" => {
                ui::set_page(app, Page::Sound);
                app.set_touch_open(true);
            }
            _ => {}
        }
    }
    // Simple mode came on or went off: page 0 is Play or Perform, and the engine's hands follow.
    let flipped = !first && app.get_simple() != v.simple && app.get_page() == 0;
    if first || flipped {
        // Tell a new engine which page is up, so its wheel and pads act accordingly.
        to_engine(&rig::proto::Cmd::Screen { name: ui::screen_now(app, v.simple).into() });
    }
    with_stage(app, |s| {
        let pos = Position { song: v.song, step: v.step };
        let moved = s.pos != pos;
        s.pos = s.set.clamp_position(pos);
        s.sound = Some(v);
        moved
    });
}

thread_local! {
    static PATHS: RefCell<Option<Paths>> = const { RefCell::new(None) };
    // Get plugins: the catalog and what is installing. UI thread.
    static STORE: RefCell<ui::store::Store> = RefCell::new(Default::default());
    // Catalog screenshots decoded for the cards, and those asked for already.
    static THUMBS: RefCell<std::collections::HashMap<String, slint::Image>> = RefCell::new(Default::default());
    static THUMBS_ASKED: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
}

/// Where the engine installs plugins (its view says), else the unit's folder.
fn plugins_dir() -> PathBuf {
    STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).map(|v| v.plugins_dir.clone()))
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/storage/VST2 Plugins"))
}

fn show_store(app: &ui::App) {
    THUMBS.with(|t| STORE.with(|st| ui::apply_store(app, &st.borrow(), &t.borrow())));
    // The cards' pictures only while they are up: First setup installs with Get plugins closed.
    if app.get_store_open() {
        fetch_thumbs(app);
    }
    show_welcome(app);
}

/// Where catalog screenshots are kept between runs: beside the plugins, out of their list.
fn thumbs_dir() -> PathBuf {
    plugins_dir().join(".openmpc-thumbs")
}

/// Fetches the screenshots of the cards on the page and of the open details, one worker at a time.
/// Ours: at most `MAX_THUMBS` decoded are kept (the oldest go).
fn fetch_thumbs(app: &ui::App) {
    const MAX_THUMBS: usize = 36;
    let wanted: Vec<rig::catalog::Entry> = STORE.with(|st| {
        let st = st.borrow();
        let mut v = st.page_entries();
        if let Some(e) = st.open.as_deref().and_then(|id| st.entry(id)) {
            v.push(e.clone());
        }
        v
    });
    let todo: Vec<rig::catalog::Entry> = THUMBS.with(|t| {
        let t = t.borrow();
        THUMBS_ASKED.with(|a| {
            let mut a = a.borrow_mut();
            wanted.into_iter().filter(|e| !e.screenshot.is_empty() && !t.contains_key(&e.id) && a.insert(e.id.clone())).collect()
        })
    });
    if todo.is_empty() {
        return;
    }
    let dir = thumbs_dir();
    let weak = app.as_weak();
    std::thread::spawn(move || {
        for e in todo {
            let got = rig::catalog::screenshot(&e, &dir).ok().and_then(|b| ui::thumbs::thumb(&b));
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(t) = got else {
                    THUMBS_ASKED.with(|a| {
                        a.borrow_mut().remove(&e.id);
                    });
                    return;
                };
                let img = slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&t.rgba, t.w, t.h));
                THUMBS.with(|m| {
                    let mut m = m.borrow_mut();
                    if m.len() >= MAX_THUMBS {
                        // Keep the ones on screen: drop any other.
                        let keep: Vec<String> = STORE.with(|st| st.borrow().page_entries().into_iter().map(|e| e.id).collect());
                        if let Some(k) = m.keys().find(|k| !keep.contains(k)).cloned() {
                            m.remove(&k);
                            THUMBS_ASKED.with(|a| a.borrow_mut().remove(&k));
                        }
                    }
                    m.insert(e.id.clone(), img);
                });
                if let Some(a) = weak.upgrade() {
                    THUMBS.with(|t| STORE.with(|st| ui::apply_store(&a, &st.borrow(), &t.borrow())));
                }
            });
        }
    });
}

/// Fetches the catalog unless it is fresh or coming (`Store::wants_catalog`; the screen and the
/// web page both ask).
fn ensure_catalog(app: &ui::App) {
    let fetch = STORE.with(|st| {
        let mut st = st.borrow_mut();
        let go = st.wants_catalog(std::time::Instant::now());
        if go {
            st.loading = true;
            st.status.clear();
        }
        go
    });
    if !fetch {
        return;
    }
    let weak = app.as_weak();
    let dir = plugins_dir();
    std::thread::spawn(move || {
        let got = rig::catalog::fetch(rig::catalog::ARCH);
        let _ = slint::invoke_from_event_loop(move || {
            STORE.with(|st| {
                let mut st = st.borrow_mut();
                st.loading = false;
                match got {
                    Ok(e) => {
                        st.entries = e;
                        st.fetched = Some(std::time::Instant::now());
                        st.refresh_installed(&dir);
                    }
                    // A list already shown stays (asked again next time); none: say why.
                    Err(_) if !st.entries.is_empty() => {}
                    Err(e) => st.status = format!("No catalog: {e}"),
                }
            });
            if let Some(a) = weak.upgrade() {
                show_store(&a);
            }
        });
    });
}

/// Opens Get plugins, fetching the catalog the first time, after a failure, or once it is old.
/// Free bytes on the drive that holds `dir` (None when it can't be read).
fn free_bytes(dir: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut v: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a zeroed statvfs the call fills in.
    if unsafe { libc::statvfs(c.as_ptr(), &mut v) } != 0 {
        return None;
    }
    Some(v.f_bavail as u64 * v.f_frsize as u64)
}

fn open_store(app: &ui::App) {
    app.set_store_open(true);
    let dir = plugins_dir();
    STORE.with(|st| {
        let mut st = st.borrow_mut();
        st.refresh_installed(&dir);
        st.free = free_bytes(&dir);
    });
    ensure_catalog(app);
    show_store(app);
}

/// Installs or updates one plugin on a worker thread; the engine lists it once it is there.
fn store_get(app: &ui::App, id: &str) -> Result<(), String> {
    let entry: Result<Option<rig::catalog::Entry>, String> = STORE.with(|st| {
        let mut st = st.borrow_mut();
        st.entry(id).ok_or("no such plugin")?;
        // Another plugin is being worked on: this one waits its turn (shown as Queued).
        let Some(id) = st.get_or_queue(id) else { return Ok(None) };
        let e = st.entry(&id).cloned().ok_or("no such plugin")?;
        st.busy = Some((e.id.clone(), ui::store::Job::Install));
        st.failed.remove(&e.id);
        st.status = format!("Installing {}…", e.name);
        Ok(Some(e))
    });
    let Some(e) = entry? else {
        show_store(app);
        return Ok(());
    };
    show_store(app);
    let dir = plugins_dir();
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let got = rig::catalog::download_and_install(&e, &dir);
        let _ = slint::invoke_from_event_loop(move || {
            STORE.with(|st| {
                let mut st = st.borrow_mut();
                st.busy = None;
                match &got {
                    Ok(_) => st.status = rig::catalog::installed_note(&e),
                    Err(err) => {
                        eprintln!("mpc-ui: install {}: {err}", e.id);
                        st.status = format!("{}: {err}", e.name);
                        st.failed.insert(e.id.clone(), err.clone());
                    }
                }
                st.refresh_installed(&dir);
                st.free = free_bytes(&dir);
            });
            if got.is_ok() {
                to_engine(&rig::proto::Cmd::Rescan);
            }
            if let Some(a) = weak.upgrade() {
                show_store(&a);
                store_next_queued(&a);
            }
        });
    });
    Ok(())
}

/// Install all: on to the next queued plugin (a failed one stays as Try again, the rest go on).
fn store_next_queued(app: &ui::App) {
    while let Some(next) = STORE.with(|st| st.borrow_mut().next_queued()) {
        match store_get(app, &next) {
            Ok(()) => return,
            Err(e) => {
                STORE.with(|st| st.borrow_mut().status = e);
                show_store(app);
            }
        }
    }
}

/// Remove on the screen asks once ("sure?"), then removes; the web page asks in the browser.
fn store_remove(app: &ui::App, id: &str, confirmed: bool) -> Result<(), String> {
    let entry = STORE.with(|st| {
        let mut st = st.borrow_mut();
        if !confirmed && !st.confirm_remove {
            st.confirm_remove = true;
            return Ok(None);
        }
        st.confirm_remove = false;
        if st.busy.is_some() {
            return Err("another plugin is being worked on".to_string());
        }
        let e = st.entry(id).cloned().ok_or("no such plugin")?;
        if !st.installed.contains_key(&e.id) {
            return Err("it is not installed".to_string());
        }
        st.busy = Some((e.id.clone(), ui::store::Job::Remove));
        st.status = format!("Removing {}…", e.name);
        Ok(Some(e))
    });
    let e = match entry {
        Ok(Some(e)) => e,
        Ok(None) => {
            show_store(app);
            return Ok(());
        }
        Err(err) => {
            show_store(app);
            return Err(err);
        }
    };
    show_store(app);
    let dir = plugins_dir();
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let got = rig::catalog::remove(&e, &dir);
        let _ = slint::invoke_from_event_loop(move || {
            STORE.with(|st| {
                let mut st = st.borrow_mut();
                st.busy = None;
                st.status = match &got {
                    Ok(()) => format!("{} is removed", e.name),
                    Err(err) => format!("{}: {err}", e.name),
                };
                st.refresh_installed(&dir);
            });
            to_engine(&rig::proto::Cmd::Rescan);
            if let Some(a) = weak.upgrade() {
                show_store(&a);
                store_next_queued(&a); // Install all tapped while this was removed
            }
        });
    });
    Ok(())
}

// ---------------------------------------------------------------- get sounds
// The sound library (live_kit::library) on the screen: catalogs fetched, kits got one at a time on
// a worker thread, previews heard through the Samples desk. UI thread state, like Get plugins.

thread_local! {
    static SOUNDS: RefCell<ui::sounds::Sounds> = RefCell::new(Default::default());
    // Each Hear's number (its timer clears only its own), and previews being fetched now.
    static HEAR_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static PREVIEWS_COMING: RefCell<std::collections::HashSet<PathBuf>> = RefCell::new(Default::default());
}

fn show_sounds(app: &ui::App) {
    SOUNDS.with(|st| ui::apply_sounds(app, &st.borrow()));
    show_welcome(app);
}

/// Free bytes where the library is (or would be: its nearest folder that is there).
fn library_free(root: &Path) -> Option<u64> {
    root.ancestors().find(|p| p.exists()).and_then(free_bytes)
}

fn sounds_refresh(st: &mut ui::sounds::Sounds) {
    let root = live_kit::library::root();
    st.installed = live_kit::library::installed(&root);
    st.free = library_free(&root);
}

fn ensure_sound_catalog(app: &ui::App) {
    let fetch = SOUNDS.with(|st| {
        let mut st = st.borrow_mut();
        let go = st.wants_catalog(Instant::now());
        if go {
            st.loading = true;
            // The built-in catalog shows at once; the site's copy and other catalogs follow.
            if st.kits.is_empty() {
                st.kits = live_kit::catalog::Catalog::parse(live_kit::library::BUILT_IN).map(|c| c.kits).unwrap_or_default();
            }
        }
        go
    });
    if !fetch {
        return;
    }
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let root = live_kit::library::root();
        let (kits, failed) = live_kit::library::catalogs(&root, &mut |u| live_kit::catalog::http_get(u));
        for f in &failed {
            eprintln!("mpc-ui: sound catalog {f}");
        }
        let _ = slint::invoke_from_event_loop(move || {
            SOUNDS.with(|st| {
                let mut st = st.borrow_mut();
                st.loading = false;
                if !kits.is_empty() {
                    st.set_kits(kits);
                    st.fetched = Some(Instant::now());
                }
            });
            if let Some(a) = weak.upgrade() {
                show_sounds(&a);
            }
        });
    });
}

fn open_sounds(app: &ui::App) {
    app.set_sounds_open(true);
    SOUNDS.with(|st| {
        let mut st = st.borrow_mut();
        st.status.clear();
        st.confirm = None;
        sounds_refresh(&mut st);
    });
    ensure_sound_catalog(app);
    show_sounds(app);
}

/// Get tapped: gets the kit on a worker thread (or queues it behind the one coming); a queued
/// kit tapped again leaves the queue.
fn sounds_get(app: &ui::App, id: &str) {
    let kit = SOUNDS.with(|st| {
        let mut st = st.borrow_mut();
        st.confirm = None;
        if st.unqueue(id) {
            return None;
        }
        let id = st.get_or_queue(id)?;
        let kit = st.kit(&id).cloned()?;
        st.busy = Some((id.clone(), 0.0));
        st.failed.remove(&id);
        st.status = format!("Getting {}…", kit.name);
        Some(kit)
    });
    show_sounds(app);
    let Some(kit) = kit else { return };
    let weak = app.as_weak();
    let spawned = std::thread::Builder::new().name(SOUNDS_GET.into()).spawn(move || {
        let root = live_kit::library::root();
        let id = kit.key().to_string();
        // Progress reaches the screen at most every 1/4 s.
        let mut last = Instant::now();
        let mut progress = |f: f32| {
            if last.elapsed().as_millis() < 250 {
                return;
            }
            last = Instant::now();
            let (weak, id) = (weak.clone(), id.clone());
            let _ = slint::invoke_from_event_loop(move || {
                SOUNDS.with(|st| {
                    if let Some(b) = st.borrow_mut().busy.as_mut().filter(|b| b.0 == id) {
                        b.1 = f;
                    }
                });
                if let Some(a) = weak.upgrade() {
                    show_sounds(&a);
                }
            });
        };
        // Catalog data is from the network: a panic packing it must still end the job.
        let got = common::panic::catch(|| live_kit::library::get(&root, &kit, &mut |u| live_kit::catalog::http_get(u), &mut progress))
            .unwrap_or_else(|_| Err(std::io::Error::other("the kit could not be packed")));
        let _ = slint::invoke_from_event_loop(move || {
            SOUNDS.with(|st| {
                let mut st = st.borrow_mut();
                st.busy = None;
                match &got {
                    Ok(_) => {
                        let plugin = if kit.plays_in() == "piano" { "Live Piano" } else { "Live Sampler" };
                        st.status = format!("{} is in your library: pick it in {plugin}'s Kit list", kit.name);
                    }
                    Err(e) => {
                        eprintln!("mpc-ui: get sound {}: {e}", kit.key());
                        st.status = format!("{}: {e}", kit.name);
                        st.failed.insert(kit.key().to_string(), e.to_string());
                    }
                }
                sounds_refresh(&mut st);
            });
            if let Some(a) = weak.upgrade() {
                show_sounds(&a);
                sounds_next_queued(&a);
            }
        });
    });
    if let Err(e) = spawned {
        SOUNDS.with(|st| {
            let mut st = st.borrow_mut();
            st.busy = None;
            st.status = format!("Could not start the get: {e}");
        });
        show_sounds(app);
    }
}

/// The thread that fetches and packs a kit: a panic there is caught (see `main`).
const SOUNDS_GET: &str = "sounds-get";

fn sounds_next_queued(app: &ui::App) {
    if let Some(next) = SOUNDS.with(|st| st.borrow_mut().next_queued()) {
        sounds_get(app, &next);
    }
}

/// Remove tapped: asks once, then deletes the kit file (a plugin playing it keeps its copy open
/// until it picks another).
fn sounds_remove(app: &ui::App, id: &str) {
    let what = SOUNDS.with(|st| st.borrow_mut().remove_ask(id));
    if let Some((kind, name)) = what {
        let got = live_kit::library::remove(&live_kit::library::root(), &kind, &name);
        SOUNDS.with(|st| {
            let mut st = st.borrow_mut();
            st.removing = None;
            st.status = match got {
                Ok(()) => format!("{name} is removed"),
                Err(e) => format!("{name}: {e}"),
            };
            sounds_refresh(&mut st);
            let pages = st.pages();
            st.page = st.page.min(pages - 1);
        });
    }
    show_sounds(app);
}

/// How long the screen shows a preview as playing (they are one note of about 8 s).
const PREVIEW_SHOWN: std::time::Duration = std::time::Duration::from_secs(9);

fn sounds_play_preview(app: &ui::App, id: &str, path: &Path) {
    to_engine(&rig::proto::Cmd::Samples { op: rig::samples::SampleOp::Hear { path: path.to_string_lossy().into_owned() } });
    let seq = HEAR_SEQ.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let (weak, id) = (app.as_weak(), id.to_string());
    slint::Timer::single_shot(PREVIEW_SHOWN, move || {
        SOUNDS.with(|st| {
            let mut st = st.borrow_mut();
            if st.hearing.as_deref() == Some(id.as_str()) && HEAR_SEQ.with(|n| n.get()) == seq {
                st.hearing = None;
            }
        });
        if let Some(a) = weak.upgrade() {
            show_sounds(&a);
        }
    });
}

/// Hear tapped: plays the kit's preview, fetched into the library's `.previews` folder once.
fn sounds_hear(app: &ui::App, id: &str) {
    let found = SOUNDS.with(|st| {
        let mut st = st.borrow_mut();
        let k = st.kit(id).cloned()?;
        let path = ui::sounds::preview_path(&live_kit::library::root(), &k)?;
        st.hearing = Some(id.to_string());
        Some((k, path))
    });
    let Some((kit, path)) = found else { return };
    show_sounds(app);
    if path.exists() {
        sounds_play_preview(app, id, &path);
        return;
    }
    // Already on its way: it plays when it comes, if this kit is still the one asked for.
    if !PREVIEWS_COMING.with(|c| c.borrow_mut().insert(path.clone())) {
        return;
    }
    let weak = app.as_weak();
    let id = id.to_string();
    std::thread::spawn(move || {
        let url = live_kit::catalog::encode_url(kit.preview.as_deref().unwrap_or_default());
        let got = live_kit::catalog::http_get(&url).and_then(|b| setlist::write_atomic(&path, &b));
        let _ = slint::invoke_from_event_loop(move || {
            PREVIEWS_COMING.with(|c| c.borrow_mut().remove(&path));
            let Some(a) = weak.upgrade() else { return };
            let still = SOUNDS.with(|st| {
                let mut st = st.borrow_mut();
                let still = st.hearing.as_deref() == Some(id.as_str());
                if let Err(e) = &got {
                    st.status = format!("No preview of {}: {e}", kit.name);
                    if still {
                        st.hearing = None;
                    }
                }
                still
            });
            if got.is_ok() && still {
                sounds_play_preview(&a, &id, &path);
            }
            show_sounds(&a);
        });
    });
}

fn sounds_stop(app: &ui::App) {
    let was = SOUNDS.with(|st| st.borrow_mut().hearing.take());
    if was.is_some() {
        to_engine(&rig::proto::Cmd::Samples { op: rig::samples::SampleOp::Stop });
    }
    show_sounds(app);
}

// ---------------------------------------------------------------- first setup
// The window of a fresh install (src/welcome.rs): packs put in the queues of Get plugins and Get
// sounds, which call `show_welcome` after every change. UI thread state.

thread_local! {
    static WELCOME: RefCell<ui::welcome::Welcome> = RefCell::new(Default::default());
}

fn show_welcome(app: &ui::App) {
    let finished = WELCOME.with(|w| STORE.with(|st| SOUNDS.with(|so| {
        let (w, st, so) = (w.borrow(), st.borrow(), so.borrow());
        if app.get_welcome_open() {
            ui::apply_welcome(app, &w.view(&st, &so));
        }
        w.finished(&st, &so)
    })));
    if finished {
        welcome_answered();
        // Closed meanwhile: opened again it starts from what is here. Open: the result stays.
        if !app.get_welcome_open() {
            WELCOME.with(|w| w.borrow_mut().started = false);
        }
    }
}

/// Not shown at a start any more. Written once: `show_welcome` comes here often.
fn welcome_answered() {
    let root = common::reports::root();
    if ui::welcome::pending(&root).is_some() {
        if let Err(e) = ui::welcome::mark_done(&root) {
            eprintln!("mpc-ui: first setup's answer not kept: {e}");
        }
    }
}

fn open_welcome(app: &ui::App) {
    app.set_welcome_open(true);
    WELCOME.with(|w| STORE.with(|st| SOUNDS.with(|so| {
        let mut w = w.borrow_mut();
        // An earlier run that ended: pick again.
        if w.finished(&st.borrow(), &so.borrow()) {
            w.started = false;
        }
    })));
    let dir = plugins_dir();
    STORE.with(|st| {
        let mut st = st.borrow_mut();
        st.refresh_installed(&dir);
        st.free = free_bytes(&dir);
    });
    SOUNDS.with(|st| sounds_refresh(&mut st.borrow_mut()));
    ensure_catalog(app);
    ensure_sound_catalog(app);
    show_welcome(app);
}

/// Install (or Try again): what the picked packs miss goes in the two queues.
fn welcome_install(app: &ui::App) {
    let missing = WELCOME.with(|w| STORE.with(|st| SOUNDS.with(|so| {
        let mut w = w.borrow_mut();
        w.started = true;
        if let Err(e) = ui::welcome::mark_started(&common::reports::root(), &w) {
            eprintln!("mpc-ui: first setup not kept: {e}");
        }
        w.missing(&st.borrow(), &so.borrow())
    })));
    // All in the queues before the first starts, so none of it looks finished halfway.
    let plugin = STORE.with(|st| st.borrow_mut().get_all(missing.plugins));
    let kit = SOUNDS.with(|so| so.borrow_mut().get_all(missing.kits));
    if let Some(id) = plugin {
        if let Err(e) = store_get(app, &id) {
            STORE.with(|st| st.borrow_mut().status = e);
        }
    }
    if let Some(id) = kit {
        sounds_get(app, &id);
    }
    show_welcome(app);
}

/// Stop: the plugin and the kit coming now finish, what waits of the packs does not start.
fn welcome_stop(app: &ui::App) {
    let missing = WELCOME.with(|w| STORE.with(|st| SOUNDS.with(|so| {
        let mut w = w.borrow_mut();
        w.started = false;
        w.missing(&st.borrow(), &so.borrow())
    })));
    STORE.with(|st| st.borrow_mut().queue.retain(|q| !missing.plugins.contains(q)));
    SOUNDS.with(|so| so.borrow_mut().queue.retain(|q| !missing.kits.contains(q)));
    show_store(app);
    show_sounds(app);
}

fn welcome_hooks(app: &ui::App) {
    let on = |f: fn(&ui::App)| {
        let weak = app.as_weak();
        move || {
            if let Some(a) = weak.upgrade() {
                f(&a);
            }
        }
    };
    app.on_welcome_show(on(open_welcome));
    app.on_welcome_again(on(open_welcome));
    app.on_welcome_install(on(welcome_install));
    app.on_welcome_stop(on(welcome_stop));
    app.on_welcome_answered(welcome_answered);
    let weak = app.as_weak();
    app.on_welcome_toggle(move |i| {
        WELCOME.with(|w| w.borrow_mut().toggle(i.max(0) as usize));
        if let Some(a) = weak.upgrade() {
            show_welcome(&a);
        }
    });
    // The first start after a fresh install, or one that was cut short.
    if let Some(w) = ui::welcome::pending(&common::reports::root()) {
        WELCOME.with(|s| *s.borrow_mut() = w);
        open_welcome(app);
    }
}

fn api_route(path: &str) -> &str {
    path.split('?').next().unwrap_or("")
}

/// The web page's requests, answered on the UI thread (where the store lives).
fn web_answer(weak: slint::Weak<ui::App>, req: ui::web::Request) -> ui::web::Response {
    use ui::web::Response;
    match (req.method.as_str(), api_route(&req.path)) {
        ("GET", "/") => Response::page(),
        ("GET", "/api/store") | ("POST", "/api/install") | ("POST", "/api/remove") => {
            if req.method == "POST" && !req.may_change() {
                return Response::error(403, "changes come from the page itself");
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(a) = weak.upgrade() else { return };
                let result = match api_route(&req.path) {
                    "/api/install" => req.id().ok_or("no id".to_string()).and_then(|id| store_get(&a, &id)),
                    "/api/remove" => req.id().ok_or("no id".to_string()).and_then(|id| store_remove(&a, &id, true)),
                    _ => {
                        let dir = plugins_dir();
                        STORE.with(|st| {
                            let mut st = st.borrow_mut();
                            if !st.loading && st.busy.is_none() {
                                st.refresh_installed(&dir);
                            }
                        });
                        ensure_catalog(&a);
                        if a.get_store_open() {
                            show_store(&a);
                        }
                        Ok(())
                    }
                };
                let json = STORE.with(|st| ui::web::store_json(&st.borrow()));
                let _ = tx.send(result.map(|_| json));
            });
            match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Ok(json)) => Response::json(&json),
                Ok(Err(e)) => Response::error(409, &e),
                Err(_) => Response::error(503, "the MPC is busy"),
            }
        }
        _ => Response::error(404, "not here"),
    }
}

/// Runs `f` on the stage, then shows the result and keeps the position. UI thread only.
fn with_stage(app: &ui::App, f: impl FnOnce(&mut Stage) -> bool) {
    STAGE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(stage) = guard.as_mut() else { return };
        let moved = f(stage);
        ui::apply(app, stage);
        if moved {
            PATHS.with(|p| {
                if let Some(p) = p.borrow().as_ref() {
                    if let Err(e) = control::write_position(&p.position, stage.pos) {
                        eprintln!("mpc-ui: position not kept: {e}");
                    }
                }
            });
        }
    });
}

/// Fetches the set on a worker thread; the result comes back to the UI thread.
fn start_sync(app: &ui::App, cache_path: String) {
    start_sync_wanted(app, cache_path, None);
}

/// A sync for `wanted` (a library pick); without it, the pick kept beside the cache, else the config's.
fn start_sync_wanted(app: &ui::App, cache_path: String, wanted: Option<String>) {
    let already = STAGE.with(|c| c.borrow().as_ref().is_some_and(|s| s.syncing));
    if already {
        return;
    }
    with_stage(app, |s| {
        s.syncing = true;
        false
    });
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let wanted = wanted.or_else(|| ui::library::read_choice(&ui::library::choice_path(Path::new(&cache_path))));
        let outcome = fetch(&cache_path, wanted.as_deref());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else { return };
            with_stage(&app, |s| {
                s.syncing = false;
                s.sync_error = outcome.1.clone();
                if let Some(e) = &outcome.1 {
                    eprintln!("mpc-ui: sync: {e}");
                }
                match outcome.0 {
                    Some(set) => {
                        s.replace_set(set, Source::Fresh);
                        to_engine(&rig::proto::Cmd::ReloadSet);
                        true
                    }
                    None => false,
                }
            });
        });
    });
}

/// A stamp that makes an added song's ids its own: "20261211T194500Z".
fn stamp() -> String {
    setlist::now_utc().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Adds `song` to the set right after the song playing (`setlist::add_extra`: kept across syncs)
/// and goes there. Without a real set (the demo) it starts a set of its own. Ours (2026-12-11).
fn add_extra(app: &ui::App, song: setlist::Song) {
    let Some(cache) = PATHS.with(|p| p.borrow().as_ref().map(|p| p.cache.clone())) else { return };
    let mut to = None;
    with_stage(app, |s| {
        let real = s.source != Source::Demo;
        let mut set = s.set.clone();
        match setlist::add_extra(&setlist::Cache::new(&cache), &mut set, real, Some(s.pos.song), song, "On the fly") {
            Ok(i) => {
                s.replace_set(set, Source::Cached);
                to = Some(i);
            }
            Err(e) => {
                eprintln!("mpc-ui: cannot add the song: {e}");
                s.sync_error = Some(format!("Song not added: {e}"));
            }
        }
        false
    });
    let Some(i) = to else { return };
    // The engine reads the set again first (the new song is then the next one, loaded ahead with
    // the sounds playing), then goes there.
    to_engine(&rig::proto::Cmd::ReloadSet);
    if !to_engine(&rig::proto::Cmd::Goto { song: i, step: 0 }) {
        with_stage(app, |s| s.pick(i));
    }
    ui::set_page(app, Page::Perform);
}

/// The set read again from the cache after the engine changed it (live-mcp's `add_song`); the
/// position follows the engine's view as always.
fn reload_set(app: &ui::App) {
    let Some(cache) = PATHS.with(|p| p.borrow().as_ref().map(|p| p.cache.clone())) else { return };
    match Cache::new(&cache).load() {
        Ok(set) => {
            with_stage(app, |s| {
                s.replace_set(set, Source::Cached);
                false
            });
        }
        Err(e) => eprintln!("mpc-ui: cannot read the set again: {e}"),
    }
}

/// A new song called `name` after the song playing; a Jam when the name is empty.
fn new_song(app: &ui::App, name: &str) {
    if name.trim().is_empty() {
        add_jam(app);
    } else {
        add_extra(app, setlist::Song::named(name, &stamp()));
    }
}

/// Keeps the set playing on the MPC as `name` (`setlist::Local::save_set`) and makes it the pick, so SYNC
/// reads it again; `export`: a copy as text on the first USB stick or card too.
fn save_set(app: &ui::App, name: &str, export: bool) {
    let Some(cache) = PATHS.with(|p| p.borrow().as_ref().map(|p| p.cache.clone())) else { return };
    with_stage(app, |s| {
        match local().save_set(&s.set, name) {
            Ok(saved) => {
                if let Err(e) = ui::library::write_choice(&ui::library::choice_path(&cache), &saved.setlist_id) {
                    eprintln!("mpc-ui: cannot keep the pick: {e}");
                }
                if export {
                    match common::drives::drives().first() {
                        Some(d) => match setlist::Local::export(&saved, &d.path) {
                            Ok(p) => eprintln!("mpc-ui: set copied to {}", p.display()),
                            Err(e) => s.sync_error = Some(format!("Not copied to the stick or card: {e}")),
                        },
                        None => s.sync_error = Some("No USB stick or card to copy the set to".into()),
                    }
                }
                s.replace_set(saved, Source::Cached);
            }
            Err(e) => s.sync_error = Some(format!("Set not saved: {e}")),
        }
        false
    });
    to_engine(&rig::proto::Cmd::ReloadSet);
}

/// The demo set, into the cache: something to play and shape sounds on before making a set.
fn try_demo(app: &ui::App) {
    let Some(cache) = PATHS.with(|p| p.borrow().as_ref().map(|p| p.cache.clone())) else { return };
    let set = ui::demo::demo_set();
    let _ = ui::library::clear_choice(&ui::library::choice_path(&cache));
    with_stage(app, |s| {
        match Cache::new(&cache).save(&set) {
            Ok(()) => s.replace_set(set, Source::Cached),
            Err(e) => s.sync_error = Some(format!("Demo not loaded: {e}")),
        }
        true
    });
    to_engine(&rig::proto::Cmd::ReloadSet);
    if !to_engine(&rig::proto::Cmd::Goto { song: 0, step: 0 }) {
        with_stage(app, |s| s.pick(0));
    }
}

/// A Jam: a blank song after the song playing, with the sounds playing.
fn add_jam(app: &ui::App) {
    let title = STAGE.with(|c| c.borrow().as_ref().map(|s| if s.source == Source::Demo { "Jam".to_string() } else { s.set.next_jam_title() }));
    add_extra(app, setlist::Song::jam(&title.unwrap_or_else(|| "Jam".into()), &stamp()));
}

/// A song from the library, played next: fetched on a worker thread (it needs the network), then
/// put after the song playing.
fn play_next(app: &ui::App, id: String) {
    let already = STAGE.with(|c| c.borrow().as_ref().is_some_and(|s| s.syncing));
    if already {
        return;
    }
    with_stage(app, |s| {
        s.syncing = true;
        false
    });
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let got = library_source().and_then(|lib| lib.fetch(Some(&id), None, &setlist::today_local()).map_err(|e| e.to_string()));
        let song = got.and_then(|set| set.songs().next().cloned().ok_or_else(|| "the library sent no song".to_string()));
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else { return };
            with_stage(&app, |s| {
                s.syncing = false;
                if let Err(e) = &song {
                    eprintln!("mpc-ui: play next: {e}");
                    s.sync_error = Some(format!("Song not added: {e}"));
                }
                false
            });
            if let Ok(song) = song {
                add_extra(&app, song.into_extra(&stamp()));
            }
        });
    });
}

thread_local! {
    // The library sheet's shelves. UI thread.
    static LIBRARY: RefCell<ui::library::Shelves> = RefCell::new(Default::default());
}

fn show_library(app: &ui::App, cache_path: &str) {
    let current = STAGE.with(|c| c.borrow().as_ref().map(|s| s.set.setlist_id.clone())).unwrap_or_default();
    let auto = ui::library::read_choice(&ui::library::choice_path(Path::new(cache_path))).is_none();
    LIBRARY.with(|l| ui::library::apply(app, &l.borrow(), &current, auto));
}

/// Lists a shelf on a worker thread when it isn't listed yet.
fn library_shelf(app: &ui::App, cache_path: &str, shelf: setlist::Shelf) {
    let ask = LIBRARY.with(|l| {
        let mut l = l.borrow_mut();
        let ask = l.show(shelf);
        if ask {
            l.loading[shelf.index()] = true;
        }
        ask
    });
    show_library(app, cache_path);
    if !ask {
        return;
    }
    let weak = app.as_weak();
    let cp = cache_path.to_string();
    std::thread::spawn(move || {
        let got = library_source().and_then(|lib| lib.list(shelf, &setlist::today_local()).map_err(|e| e.to_string()));
        if let Err(e) = &got {
            eprintln!("mpc-ui: library: {e}");
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = weak.upgrade() else { return };
            LIBRARY.with(|l| l.borrow_mut().listed(shelf, got));
            show_library(&app, &cp);
        });
    });
}

/// The library sheet (ui/library.slint): look, pick, and AUTO.
fn library_hooks(app: &ui::App, cache_path: &str) {
    app.set_library_on(library_available());
    app.set_standalone(standalone());
    app.set_set_source(source().map(|s| s.name().to_uppercase()).unwrap_or_else(|_| "FILE".into()).into());
    let weak = app.as_weak();
    let cp = cache_path.to_string();
    app.on_library_show(move || {
        let Some(a) = weak.upgrade() else { return };
        let current = STAGE.with(|c| c.borrow().as_ref().map(|s| s.set.setlist_id.clone())).unwrap_or_default();
        LIBRARY.with(|l| l.borrow_mut().clear());
        a.set_library_open(true);
        library_shelf(&a, &cp, ui::library::shelf_of(&current));
    });
    let weak = app.as_weak();
    let cp = cache_path.to_string();
    app.on_library_pick_shelf(move |i| {
        let (Some(a), Some(shelf)) = (weak.upgrade(), setlist::Shelf::from_index(i.max(0) as usize)) else { return };
        library_shelf(&a, &cp, shelf);
    });
    let weak = app.as_weak();
    let cp = cache_path.to_string();
    app.on_library_pick_letter(move |l| {
        let Some(a) = weak.upgrade() else { return };
        if let Some(c) = l.chars().next() {
            LIBRARY.with(|s| s.borrow_mut().pick_letter(c));
        }
        show_library(&a, &cp);
    });
    let weak = app.as_weak();
    let cp = cache_path.to_string();
    app.on_library_choose(move |i| {
        let Some(a) = weak.upgrade() else { return };
        let Some(id) = LIBRARY.with(|l| l.borrow().item(i.max(0) as usize).map(|it| it.id.clone())) else { return };
        // A song is played next, inside the set; a setlist or a group becomes the set.
        if ui::library::shelf_of(&id) == setlist::Shelf::Songs {
            a.set_library_open(false);
            play_next(&a, id);
            return;
        }
        if let Err(e) = ui::library::write_choice(&ui::library::choice_path(Path::new(&cp)), &id) {
            eprintln!("mpc-ui: library: cannot keep the pick: {e}");
        }
        a.set_library_open(false);
        start_sync_wanted(&a, cp.clone(), Some(id));
    });
    let weak = app.as_weak();
    let cp = cache_path.to_string();
    app.on_library_auto_pick(move || {
        let Some(a) = weak.upgrade() else { return };
        if let Err(e) = ui::library::clear_choice(&ui::library::choice_path(Path::new(&cp))) {
            eprintln!("mpc-ui: library: cannot clear the pick: {e}");
        }
        a.set_library_open(false);
        start_sync_wanted(&a, cp.clone(), Some(setlist::WANT_UPCOMING.to_string()));
    });
}

use slint::ComponentHandle;

/// A touch as Slint pointer events: press, move, release, then exit so no hover state stays behind.
#[allow(dead_code)]
fn dispatch_touch(app: &ui::App, t: ui::touch::Touch) {
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::LogicalPosition;
    use ui::touch::Touch;
    let w = app.window();
    match t {
        Touch::Down(x, y) => {
            let position = LogicalPosition::new(x, y);
            w.dispatch_event(WindowEvent::PointerMoved { position });
            w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        }
        Touch::Move(x, y) => {
            w.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
        }
        Touch::Up(x, y) => {
            w.dispatch_event(WindowEvent::PointerReleased { position: LogicalPosition::new(x, y), button: PointerEventButton::Left });
            w.dispatch_event(WindowEvent::PointerExited);
        }
    }
}

fn run(args: &[String]) -> i32 {
    #[cfg(target_os = "linux")]
    {
        // Before any thread starts. Respect values the caller set.
        if std::env::var_os("SLINT_BACKEND").is_none() {
            std::env::set_var("SLINT_BACKEND", "linuxkms-software");
        }
        if std::env::var_os("SLINT_KMS_ROTATION").is_none() {
            std::env::set_var("SLINT_KMS_ROTATION", ui::kms_rotation());
        }
    }
    let cache_path = arg_after(args, "--set").unwrap_or_else(|| DEVICE_CACHE.into());
    let _ = CACHE_PATH.set(PathBuf::from(&cache_path));
    let sock = PathBuf::from(arg_after(args, "--sock").unwrap_or_else(|| control::CONTROL_SOCK.into()));
    let position = PathBuf::from(arg_after(args, "--position").unwrap_or_else(|| control::POSITION_FILE.into()));
    let seconds: Option<u64> = arg_after(args, "--seconds").and_then(|s| s.parse().ok());

    let pos = control::read_position(&position).unwrap_or_default();
    let stage = load_stage(&cache_path, pos);
    let app = match ui::App::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("could not start the UI: {e}");
            return 1;
        }
    };
    ui::help::wire(&app);
    ui::wire_typed_cmds(&app);
    app.set_model_note(common::device::Profile::untested_note_here().unwrap_or_default().into());
    #[cfg(not(target_os = "linux"))]
    {
        use slint::ComponentHandle;
        app.global::<ui::Pointer>().set_shown(true);
    }
    ui::apply(&app, &stage);
    STAGE.with(|c| *c.borrow_mut() = Some(stage));
    PATHS.with(|p| *p.borrow_mut() = Some(Paths { position, cache: PathBuf::from(&cache_path) }));

    let weak = app.as_weak();
    app.on_next(move || {
        if to_engine(&rig::proto::Cmd::Next) {
            return;
        }
        if let Some(a) = weak.upgrade() {
            with_stage(&a, |s| s.next());
        }
    });
    let weak = app.as_weak();
    app.on_prev(move || {
        if to_engine(&rig::proto::Cmd::Prev) {
            return;
        }
        if let Some(a) = weak.upgrade() {
            with_stage(&a, |s| s.prev());
        }
    });
    let weak = app.as_weak();
    app.on_step(move |i| {
        let song = STAGE.with(|c| c.borrow().as_ref().map(|s| s.pos.song)).unwrap_or(0);
        if to_engine(&rig::proto::Cmd::Goto { song, step: i.max(0) as usize }) {
            return;
        }
        if let Some(a) = weak.upgrade() {
            with_stage(&a, |s| s.step(i.max(0) as usize));
        }
    });
    let weak = app.as_weak();
    app.on_jam(move || {
        if let Some(a) = weak.upgrade() {
            add_jam(&a);
        }
    });
    let weak = app.as_weak();
    app.on_pick(move |i| {
        if let Some(a) = weak.upgrade() {
            if i >= 0 {
                if !to_engine(&rig::proto::Cmd::Goto { song: i as usize, step: 0 }) {
                    with_stage(&a, |s| s.pick(i as usize));
                }
                ui::set_page(&a, Page::Perform);
            }
        }
    });
    let weak = app.as_weak();
    let cp = cache_path.clone();
    app.on_sync(move || {
        if let Some(a) = weak.upgrade() {
            start_sync(&a, cp.clone());
        }
    });
    library_hooks(&app, &cache_path);

    // Wi-Fi (src/wifi.rs): connman's calls block, so each runs on a thread of its own.
    wifi_hooks(&app);
    welcome_hooks(&app);
    // Crash reports and feedback (src/reporting.rs): a low-priority thread sends what waits.
    reporting_hooks(&app);
    // Over-the-air updates (src/updates.rs): a low-priority thread checks and downloads.
    updates_hooks(&app);
    // Setups (src/setups.rs): the Live OS folder is the one that holds the cached set.
    setups_hooks(&app, Path::new(&cache_path).parent().unwrap_or(Path::new("/storage/mpc-live-os")).to_path_buf());

    // Commands from the Sound page go to the engine as they are.
    app.on_send(|line| {
        if !line_to_engine(&line) {
            eprintln!("mpc-ui: engine not connected, dropped {line}");
        }
    });
    let weak = app.as_weak();
    app.on_choose_plugin(move |i, replace| {
        let Some(a) = weak.upgrade() else { return };
        let folder = STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).and_then(|v| v.plugins.get(i.max(0) as usize).cloned()));
        if let Some(plugin) = folder {
            let c = if replace { rig::proto::Cmd::SetPlugin { plugin } } else { rig::proto::Cmd::AddLayer { plugin } };
            to_engine(&c);
        }
        a.set_confirm_remove(false);
    });
    app.on_choose_effect(move |i| {
        let folder = STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).and_then(|v| v.effects.get(i.max(0) as usize).cloned()));
        if let Some(plugin) = folder {
            to_engine(&rig::proto::Cmd::AddFx { plugin });
        }
    });
    app.on_load_preset(|tab, name| {
        to_engine(&rig::proto::Cmd::LoadPreset { kind: ui::presets::kind_of(tab).into(), name: name.to_string() });
    });
    app.on_try_presets(|tab, source, letter, name| {
        let opt = |x: &str| (!x.is_empty()).then(|| x.to_string());
        to_engine(&rig::proto::Cmd::TryPresets {
            kind: ui::presets::kind_of(tab).into(),
            from: opt(&name),
            letter: opt(&letter),
            source: opt(&source),
        });
    });
    app.on_save_preset(|tab, name| {
        to_engine(&rig::proto::Cmd::SavePreset { kind: ui::presets::kind_of(tab).into(), name: Some(name.trim().to_string()) });
    });
    app.on_update_preset(|tab| {
        to_engine(&rig::proto::Cmd::UpdatePreset { kind: ui::presets::kind_of(tab).into() });
    });
    {
        let weak = app.as_weak();
        app.on_bank_refresh(move || {
            let Some(app) = weak.upgrade() else { return };
            let lib = STAGE.with(|c| c.borrow().as_ref().and_then(|s| s.sound.as_ref()).and_then(|v| v.library.clone())).unwrap_or_default();
            ui::apply_presets(&app, &lib);
            // Bind the hardware wheel so the very first click inside My presets starts auditioning
            // the active tab/source/letter (once auditioning begins, `trying` owns the wheel).
            if app.get_bank_open() {
                let opt = |x: String| (!x.is_empty()).then_some(x);
                let cmd = rig::proto::Cmd::TryPresets {
                    kind: ui::presets::kind_of(app.get_bank_tab()).into(),
                    from: None,
                    letter: opt(app.get_bank_letter().to_string()),
                    source: opt(app.get_bank_source().to_string()),
                };
                if let Ok(run) = serde_json::to_string(&cmd) {
                    to_engine(&rig::proto::Cmd::Wheel { run, step: 1.0 });
                }
            } else {
                to_engine(&rig::proto::Cmd::Wheel { run: String::new(), step: 0.0 });
            }
        });
    }
    app.on_panel_set(|param, value| {
        to_engine(&rig::proto::Cmd::PanelSet { param, value });
    });
    let weak = app.as_weak();
    app.on_store_show(move || {
        if let Some(a) = weak.upgrade() {
            open_store(&a);
        }
    });
    let weak = app.as_weak();
    app.on_store_get(move |id| {
        if let Some(a) = weak.upgrade() {
            if let Err(e) = store_get(&a, &id) {
                STORE.with(|st| st.borrow_mut().status = e);
                show_store(&a);
            }
        }
    });
    let weak = app.as_weak();
    app.on_store_install_all({
        let weak = app.as_weak();
        move || {
            if let Some(a) = weak.upgrade() {
                let first = STORE.with(|st| st.borrow_mut().install_all());
                if let Some(id) = first {
                    if let Err(e) = store_get(&a, &id) {
                        STORE.with(|st| st.borrow_mut().status = e);
                    }
                }
                show_store(&a);
            }
        }
    });
    app.on_store_update_all({
        let weak = app.as_weak();
        move || {
            if let Some(a) = weak.upgrade() {
                if let Some(id) = STORE.with(|st| st.borrow_mut().update_all()) {
                    if let Err(e) = store_get(&a, &id) {
                        STORE.with(|st| st.borrow_mut().status = e);
                    }
                }
                show_store(&a);
            }
        }
    });
    app.on_store_next_sort({
        let weak = app.as_weak();
        move || {
            if let Some(a) = weak.upgrade() {
                STORE.with(|st| {
                    let mut st = st.borrow_mut();
                    let next = st.sort.next();
                    st.set_sort(next);
                });
                show_store(&a);
            }
        }
    });
    // Search: the words as typed on the screen's keyboard; the list follows each key.
    let search = |f: fn(&mut String)| {
        move |a: &ui::App| {
            STORE.with(|st| {
                let mut st = st.borrow_mut();
                let mut q = st.query.clone();
                f(&mut q);
                st.set_query(&q);
            });
            show_store(a);
        }
    };
    app.on_store_type({
        let weak = app.as_weak();
        move |t| {
            if let Some(a) = weak.upgrade() {
                STORE.with(|st| {
                    let mut st = st.borrow_mut();
                    let q = format!("{}{t}", st.query);
                    st.set_query(&q);
                });
                show_store(&a);
            }
        }
    });
    app.on_store_erase({
        let weak = app.as_weak();
        let erase = search(|q| {
            q.pop();
        });
        move || {
            if let Some(a) = weak.upgrade() {
                erase(&a);
            }
        }
    });
    app.on_store_clear({
        let weak = app.as_weak();
        let clear = search(|q| q.clear());
        move || {
            if let Some(a) = weak.upgrade() {
                clear(&a);
            }
        }
    });
    app.on_store_remove(move |id| {
        if let Some(a) = weak.upgrade() {
            if let Err(e) = store_remove(&a, &id, false) {
                STORE.with(|st| st.borrow_mut().status = e);
                show_store(&a);
            }
        }
    });
    let weak = app.as_weak();
    app.on_store_details(move |id| {
        STORE.with(|st| st.borrow_mut().open_details(Some(id.to_string()).filter(|i| !i.is_empty())));
        if let Some(a) = weak.upgrade() {
            show_store(&a);
        }
    });
    let weak = app.as_weak();
    app.on_store_set_tab(move |t| {
        let t = match t {
            1 => ui::store::Tab::Installed,
            2 => ui::store::Tab::Updates,
            3 => ui::store::Tab::Stage,
            _ => ui::store::Tab::Discover,
        };
        STORE.with(|st| st.borrow_mut().set_tab(t));
        if let Some(a) = weak.upgrade() {
            show_store(&a);
        }
    });
    // The store on a phone or laptop (ui::web): http://<the MPC>:8790/.
    let weak = app.as_weak();
    let web_port = arg_after(args, "--web-port").and_then(|p| p.parse().ok()).unwrap_or(ui::web::PORT);
    // Files dropped on http://<the MPC>:8790/drop go to the sample inbox beside the set's cache
    // (/storage/mpc-live-os/inbox on the unit, where lived's Samples screen looks).
    let inbox = arg_after(args, "--inbox").map(PathBuf::from).or_else(|| Path::new(&cache_path).parent().map(|d| d.join("inbox")));
    match ui::web::serve(web_port, inbox, move |req| web_answer(weak.clone(), req)) {
        Ok(()) => println!("mpc-ui: plugin store page at http://<this MPC>:{web_port}/, sample drop at /drop"),
        Err(e) => eprintln!("mpc-ui: no plugin store page on port {web_port}: {e}"),
    }
    let weak = app.as_weak();
    app.on_store_turn(move |d| {
        STORE.with(|st| st.borrow_mut().turn(d));
        if let Some(a) = weak.upgrade() {
            show_store(&a);
        }
    });
    let weak = app.as_weak();
    app.on_store_set_filter(move |f| {
        let f = match f {
            1 => ui::store::Filter::Instruments,
            2 => ui::store::Filter::Effects,
            _ => ui::store::Filter::All,
        };
        STORE.with(|st| st.borrow_mut().set_filter(f));
        if let Some(a) = weak.upgrade() {
            show_store(&a);
        }
    });
    // Get sounds (src/sounds.rs).
    let weak = app.as_weak();
    app.on_sounds_show(move || {
        if let Some(a) = weak.upgrade() {
            open_sounds(&a);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_done(move || {
        if let Some(a) = weak.upgrade() {
            sounds_stop(&a);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_set_tab(move |t| {
        SOUNDS.with(|st| st.borrow_mut().set_tab(if t == 1 { ui::sounds::Tab::Mine } else { ui::sounds::Tab::Discover }));
        if let Some(a) = weak.upgrade() {
            show_sounds(&a);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_next_category(move || {
        SOUNDS.with(|st| st.borrow_mut().next_category());
        if let Some(a) = weak.upgrade() {
            show_sounds(&a);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_turn(move |d| {
        SOUNDS.with(|st| st.borrow_mut().turn(d));
        if let Some(a) = weak.upgrade() {
            show_sounds(&a);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_get(move |id| {
        if let Some(a) = weak.upgrade() {
            sounds_get(&a, &id);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_remove(move |id| {
        if let Some(a) = weak.upgrade() {
            sounds_remove(&a, &id);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_hear(move |id| {
        if let Some(a) = weak.upgrade() {
            sounds_hear(&a, &id);
        }
    });
    let weak = app.as_weak();
    app.on_sounds_stop(move || {
        if let Some(a) = weak.upgrade() {
            sounds_stop(&a);
        }
    });
    let sound_words = |f: fn(&mut String, &str)| {
        move |a: &ui::App, t: &str| {
            SOUNDS.with(|st| {
                let mut st = st.borrow_mut();
                let mut q = st.query.clone();
                f(&mut q, t);
                st.set_query(&q);
            });
            show_sounds(a);
        }
    };
    app.on_sounds_type({
        let weak = app.as_weak();
        let add = sound_words(|q, t| q.push_str(t));
        move |t| {
            if let Some(a) = weak.upgrade() {
                add(&a, &t);
            }
        }
    });
    app.on_sounds_erase({
        let weak = app.as_weak();
        let erase = sound_words(|q, _| {
            q.pop();
        });
        move || {
            if let Some(a) = weak.upgrade() {
                erase(&a, "");
            }
        }
    });
    app.on_sounds_clear({
        let weak = app.as_weak();
        let clear = sound_words(|q, _| q.clear());
        move || {
            if let Some(a) = weak.upgrade() {
                clear(&a, "");
            }
        }
    });
    let weak = app.as_weak();
    app.on_page_shown(move |p| {
        let simple = weak.upgrade().is_some_and(|a| a.get_simple());
        to_engine(&rig::proto::Cmd::Screen { name: ui::screen_name(p, simple).into() });
        // The engine lets go of a tapped value on another page; so does the screen. A sheet with
        // a long list that is up keeps the wheel.
        if let Some(a) = weak.upgrade() {
            a.set_wheel_focus("".into());
            if a.get_wheel_list() {
                a.set_wheel_focus("list".into());
                to_engine(&rig::proto::Cmd::Wheel { run: a.get_wheel_list_run().to_string(), step: 1.0 });
            }
        }
    });
    // A value tapped on the screen: the big wheel turns it from now on (2026-12-08).
    let weak = app.as_weak();
    app.on_focus_wheel(move |id, run, step| {
        if let Some(a) = weak.upgrade() {
            a.set_wheel_focus(id);
        }
        to_engine(&rig::proto::Cmd::Wheel { run: run.to_string(), step });
    });

    // The live engine: it owns the position and the sounds once it is there.
    let weak_v = app.as_weak();
    let weak_d = app.as_weak();
    let engine_sock = PathBuf::from(arg_after(args, "--engine").unwrap_or_else(|| rig::proto::ENGINE_SOCK.into()));
    let link = ui::engine::Link::spawn(
        engine_sock,
        move |v| {
            let weak = weak_v.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(a) = weak.upgrade() {
                    engine_view(&a, v);
                }
            });
        },
        move || {
            // In the journal: the screen showing an empty Sound page for a moment was this (9 Dec).
            eprintln!("mpc-ui: engine link lost (no view for {} s, or closed): reconnecting", ui::engine::VIEW_TIMEOUT.as_secs());
            let weak = weak_d.clone();
            let _ = slint::invoke_from_event_loop(move || {
                SCREEN_SEQ.with(|s| *s.borrow_mut() = None);
                if let Some(a) = weak.upgrade() {
                    with_stage(&a, |s| {
                        s.sound = None;
                        false
                    });
                }
            });
        },
    );
    LINK.with(|l| *l.borrow_mut() = Some(link));

    // The control socket: the engine (or a shell) moves the screen.
    let control = match control::Control::bind(&sock) {
        Ok(c) => Some(c),
        Err(e) => {
            eprintln!("mpc-ui: no control socket at {} ({e}); touch only", sock.display());
            None
        }
    };
    if let Some(c) = control {
        let weak = app.as_weak();
        let cp = cache_path.clone();
        std::thread::spawn(move || {
            while let Ok(cmd) = c.recv() {
                let weak = weak.clone();
                let cp = cp.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(a) = weak.upgrade() else { return };
                    match cmd {
                        Command::Sync => start_sync(&a, cp),
                        cmd => with_stage(&a, |s| handle(s, cmd)),
                    }
                });
            }
        });
    }

    // Touch: our own evdev reader unless Slint's libinput input is built in.
    #[cfg(target_os = "linux")]
    if !cfg!(feature = "libinput") {
        // MPC_UI_TOUCH, else the touch file (docs/OTHER-MODELS.md), else the model's profile
        // (`common::device::Screen::touch`), else as the panel sits.
        let landscape = std::env::var("SLINT_KMS_ROTATION").is_ok_and(|r| r == "0");
        let model_touch = Some(common::device::Profile::here().screen.touch).filter(|t| !t.is_empty()).map(str::to_string);
        let set = std::env::var("MPC_UI_TOUCH").ok().or_else(|| std::fs::read_to_string(ui::TOUCH_FILE).ok().map(|s| s.trim().to_string())).or(model_touch);
        let orient = match set {
            Some(v) => ui::touch::Orient::parse(&v).unwrap_or_else(|| {
                eprintln!("mpc-ui: touch orientation '{v}' not understood (swap, flipx, flipy, landscape); using the default");
                ui::touch::Orient { landscape, ..Default::default() }
            }),
            None => ui::touch::Orient { landscape, ..Default::default() },
        };
        let device = arg_after(args, "--touch").map(PathBuf::from);
        let weak = app.as_weak();
        let weak2 = app.as_weak();
        if let Err(e) = ui::touch::spawn(
            device,
            orient,
            move |t| {
                let weak = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(a) = weak.upgrade() else { return };
                    dispatch_touch(&a, t);
                });
            },
            // Every finger: on an organ's drawbars, each pulls its own bar.
            move |_slot, x, y| {
                let weak = weak2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    // Drawbars are on the organ's first tab only.
                    if weak.upgrade().is_none_or(|app| app.get_s4_tab() != 0) {
                        return;
                    }
                    if let Some((param, value)) = ui::s4_drawbar_pull(x, y) {
                        to_engine(&rig::proto::Cmd::PanelSet { param, value });
                    }
                });
            },
        ) {
            eprintln!("mpc-ui: no touch ({e})");
        }
    }

    let _quit = seconds.map(|n| {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(n), || {
            let _ = slint::quit_event_loop();
        });
        t
    });
    let start = Instant::now();
    if let Err(e) = app.run() {
        eprintln!("UI failed: {e}");
        return 1;
    }
    println!("ran {:.1} s", start.elapsed().as_secs_f32());
    0
}

/// Crash reports and feedback: the consent answer, Send, and the sending thread's news.
fn reporting_hooks(app: &ui::App) {
    use ui::reporting;
    let root = common::reports::root();
    fn show(a: &ui::App, st: &reporting::Status) {
        a.set_reports_state(st.state.into());
        a.set_reports_waiting(st.waiting as i32);
    }
    show(app, &reporting::status(&root));
    let weak = app.as_weak();
    let nudge = reporting::start(root.clone(), move |st, note| {
        let weak = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(a) = weak.upgrade() {
                show(&a, &st);
                if let Some(n) = note {
                    a.set_reports_note(n.into());
                }
            }
        });
    });
    let (weak, r, n) = (app.as_weak(), root.clone(), nudge.clone());
    app.on_reports_set(move |on| {
        if let Err(e) = common::reports::set_crashes(&r, on) {
            eprintln!("mpc-ui: crash report answer not kept: {e}");
        }
        if let Some(a) = weak.upgrade() {
            show(&a, &reporting::status(&r));
        }
        let _ = n.send(());
    });
    let (weak, r) = (app.as_weak(), root.clone());
    app.on_reports_new_unit(move || {
        let ok = common::reports::new_unit(&r).is_ok();
        if let Some(a) = weak.upgrade() {
            a.set_reports_note(if ok { "New unit id: reports from now on start a new group." } else { "Could not make a new unit id." }.into());
        }
    });
    let (weak, r, n) = (app.as_weak(), root, nudge);
    app.on_fb_send(move || {
        let Some(a) = weak.upgrade() else { return };
        match reporting::send_feedback(&r, a.get_fb_text().as_str()) {
            Ok(()) => {
                a.set_fb_text("".into());
                a.set_reports_note("Thanks! Sent when the unit is on Wi-Fi.".into());
                let _ = n.send(());
            }
            Err(e) => a.set_reports_note(e.into()),
        }
        show(&a, &reporting::status(&r));
    });
    let weak = app.as_weak();
    app.on_fb_erase(move || {
        if let Some(a) = weak.upgrade() {
            let mut t = a.get_fb_text().to_string();
            t.pop();
            a.set_fb_text(t.into());
        }
    });
}

/// Settings > UPDATES: the update thread's news, Check now, the auto switch and Update.
fn updates_hooks(app: &ui::App) {
    use ui::updates;
    fn show(a: &ui::App, v: &updates::View) {
        // Once Update was pressed the screen keeps saying so until Live OS stops.
        if a.get_upd_state() == "installing" {
            return;
        }
        a.set_upd_state(v.state.into());
        a.set_upd_current(v.current.as_str().into());
        a.set_upd_line(v.line.as_str().into());
        a.set_upd_version(v.version.as_str().into());
        a.set_upd_notes(v.notes.as_str().into());
        a.set_upd_pct(v.pct);
        a.set_upd_auto(v.auto);
        a.set_upd_last(v.last.as_str().into());
    }
    let root = common::reports::root();
    let weak = app.as_weak();
    let ask = updates::start(root.clone(), move |v| {
        let weak = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(a) = weak.upgrade() {
                show(&a, &v);
            }
        });
    });
    let a2 = ask.clone();
    app.on_upd_check(move || {
        let _ = a2.send(updates::Ask::Check);
    });
    let a2 = ask.clone();
    let weak = app.as_weak();
    app.on_upd_auto_set(move |on| {
        if let Some(a) = weak.upgrade() {
            a.set_upd_auto(on);
        }
        let _ = a2.send(updates::Ask::Auto(on));
    });
    let weak = app.as_weak();
    app.on_upd_install(move || {
        let Some(a) = weak.upgrade() else { return };
        match updates::install(&root, &common::reports::run_dir()) {
            Ok(version) => {
                let v = updates::view(&updates::Phase::Installing(version), a.get_upd_current().as_str(), a.get_upd_auto(), None);
                show(&a, &v);
                a.set_upd_state("installing".into());
                // Live OS normally stops within seconds. Still here after GIVE_UP: the update
                // stopped before that, so the sheet closes and says why.
                let (weak, root, ask) = (weak.clone(), root.clone(), ask.clone());
                slint::Timer::single_shot(updates::GIVE_UP, move || {
                    let Some(a) = weak.upgrade() else { return };
                    if a.get_upd_state() != "installing" {
                        return;
                    }
                    a.set_upd_state("idle".into());
                    a.set_upd_confirm(false);
                    a.set_upd_line(updates::stalled_line(&root).into());
                    let _ = ask.send(updates::Ask::Check);
                });
            }
            Err(e) => {
                a.set_upd_confirm(false);
                a.set_upd_line(format!("Could not update: {e}").into());
            }
        }
    });
}

/// RAII guard for a single in-flight background Wi-Fi operation (scan, join, or forget) so rapid
/// taps cannot spawn concurrent threads racing on connman's D-Bus agent path.
struct BusyGuard(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl BusyGuard {
    fn try_acquire(flag: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> Option<Self> {
        use std::sync::atomic::Ordering;
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self(flag.clone()))
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Wi-Fi: the list on open and on Scan (a scan takes a few seconds), joining and forgetting,
/// the password's backspace, and the joined network's name every 30 s for Settings.
fn wifi_hooks(app: &ui::App) {
    fn list(weak: slint::Weak<ui::App>, status: String) {
        let nets = ui::wifi::networks();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(a) = weak.upgrade() else { return };
            match nets {
                Ok(n) => {
                    ui::apply_wifi(&a, &n);
                    let joining = if ui::wifi::JOIN_ALLOWED { "" } else { "  ·  Joining from here is off" };
                    a.set_wifi_status(format!("{status}{joining}").trim_start_matches("  ·  ").into());
                }
                Err(e) => a.set_wifi_status(e.into()),
            }
        });
    }
    let busy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let weak = app.as_weak();
    let b = busy.clone();
    app.on_wifi_refresh(move || {
        let Some(guard) = BusyGuard::try_acquire(&b) else { return };
        let weak = weak.clone();
        if let Some(a) = weak.upgrade() {
            a.set_wifi_status("Looking for networks…".into());
        }
        std::thread::spawn(move || {
            let _guard = guard;
            let _ = ui::wifi::scan();
            std::thread::sleep(std::time::Duration::from_secs(3));
            list(weak, String::new());
        });
    });
    let weak = app.as_weak();
    let b = busy.clone();
    app.on_wifi_join(move |path, pass| {
        let Some(guard) = BusyGuard::try_acquire(&b) else { return };
        let weak = weak.clone();
        if let Some(a) = weak.upgrade() {
            a.set_wifi_status("Joining…".into());
        }
        let (path, pass) = (path.to_string(), pass.to_string());
        std::thread::spawn(move || {
            let _guard = guard;
            let r = ui::wifi::connect(&path, (!pass.is_empty()).then_some(pass));
            list(weak, match r {
                Ok(()) => "Connected".into(),
                Err(e) => e,
            });
        });
    });
    let weak = app.as_weak();
    let b = busy;
    app.on_wifi_forget(move |path| {
        let Some(guard) = BusyGuard::try_acquire(&b) else { return };
        let weak = weak.clone();
        let path = path.to_string();
        std::thread::spawn(move || {
            let _guard = guard;
            let r = ui::wifi::forget(&path);
            list(weak, match r {
                Ok(()) => "Forgotten".into(),
                Err(e) => e,
            });
        });
    });
    let weak = app.as_weak();
    app.on_save_erase(move || {
        if let Some(a) = weak.upgrade() {
            let mut n = a.get_save_name().to_string();
            n.pop();
            a.set_save_name(n.into());
        }
    });
    let weak = app.as_weak();
    app.on_rename_erase(move || {
        if let Some(a) = weak.upgrade() {
            let mut n = a.get_rename_name().to_string();
            n.pop();
            a.set_rename_name(n.into());
        }
    });
    let weak = app.as_weak();
    app.on_rename(move |layer, name| {
        let Some(a) = weak.upgrade() else { return };
        match layer {
            -1 => new_song(&a, &name),
            -2 => save_set(&a, &name, false),
            _ => {
                to_engine(&rig::proto::Cmd::RenameLayer { layer: layer.max(0) as usize, name: name.trim().to_string() });
            }
        }
    });
    let weak = app.as_weak();
    app.on_save_export(move |name| {
        if let Some(a) = weak.upgrade() {
            save_set(&a, &name, true);
        }
    });
    let weak = app.as_weak();
    app.on_name_open(move |layer, name| {
        if let Some(a) = weak.upgrade() {
            a.set_drive_on(!common::drives::drives().is_empty());
            a.set_rename_layer(layer);
            a.set_rename_name(name.clone());
            a.set_rename_from(name);
            a.set_rename_open(true);
        }
    });
    let weak = app.as_weak();
    app.on_try_demo(move || {
        if let Some(a) = weak.upgrade() {
            try_demo(&a);
        }
    });
    let weak = app.as_weak();
    app.on_wifi_erase(move || {
        if let Some(a) = weak.upgrade() {
            let mut p = a.get_wifi_pass().to_string();
            p.pop();
            a.set_wifi_pass(p.into());
        }
    });
    let weak = app.as_weak();
    std::thread::spawn(move || loop {
        if let Ok(n) = ui::wifi::networks() {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(a) = weak.upgrade() {
                    ui::apply_wifi(&a, &n);
                }
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
}

thread_local! {
    /// The Setups sheet's rows as last listed, for Restore's index.
    static SETUP_ROWS: RefCell<Vec<ui::setups::Row>> = const { RefCell::new(Vec::new()) };
}

/// Setups: the list on open and on Look again, Save to card on a thread with its progress, and
/// Restore asked for, then lived restarted to carry it out (`live::setups`).
fn setups_hooks(app: &ui::App, root: PathBuf) {
    fn relist(weak: slint::Weak<ui::App>, root: PathBuf, plugins: PathBuf, status: Option<String>) {
        std::thread::spawn(move || {
            let drives = common::drives::drives();
            let rows = ui::setups::rows(&root, &plugins, &drives);
            let target = ui::setups::target(&drives).map(|t| t.1);
            let pending = setup::pending(&root);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(a) = weak.upgrade() else { return };
                ui::apply_setups(&a, &rows, target.as_deref());
                SETUP_ROWS.with(|r| *r.borrow_mut() = rows);
                if a.get_setups_name().is_empty() {
                    let n = a.get_set_name().to_string();
                    a.set_setups_name(if n.trim().is_empty() { "My setup".into() } else { n.trim().into() });
                }
                if let Some(st) = status {
                    a.set_setups_status(st.into());
                } else if pending {
                    a.set_setups_status("A restore is waiting for Live OS to restart".into());
                } else if !a.get_setups_busy() {
                    a.set_setups_status("".into());
                }
            });
        });
    }
    let (weak, r) = (app.as_weak(), root.clone());
    app.on_setups_refresh(move || relist(weak.clone(), r.clone(), plugins_dir(), None));
    let weak = app.as_weak();
    app.on_setups_erase(move || {
        if let Some(a) = weak.upgrade() {
            let mut n = a.get_setups_name().to_string();
            n.pop();
            a.set_setups_name(n.into());
        }
    });
    let (weak, r) = (app.as_weak(), root.clone());
    app.on_setups_save(move || {
        let Some(a) = weak.upgrade() else { return };
        if a.get_setups_busy() {
            return;
        }
        let Some((dir, _)) = ui::setups::target(&common::drives::drives()) else {
            a.set_setups_status("Put in an SD card or a USB stick".into());
            return;
        };
        let (name, with_samples) = (a.get_setups_name().to_string(), a.get_setups_samples());
        a.set_setups_busy(true);
        a.set_setups_status(format!("Saving {name}…").into());
        let (weak, root, plugins) = (weak.clone(), r.clone(), plugins_dir());
        std::thread::spawn(move || {
            let opts = setup::ExportOptions { with_samples, made_by: format!("Live OS {}", option_env!("LIVEOS_COMMIT").unwrap_or(env!("CARGO_PKG_VERSION"))) };
            let mut shown = std::time::Instant::now();
            let w = weak.clone();
            let r = setup::export(&root, &dir, &name, &opts, &mut |done, total, _| {
                if shown.elapsed() >= std::time::Duration::from_millis(250) {
                    shown = std::time::Instant::now();
                    let line = format!("Saving… {} of {}", setup::size_text(done), setup::size_text(total));
                    let w = w.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(a) = w.upgrade() {
                            a.set_setups_status(line.into());
                        }
                    });
                }
            });
            let status = match r {
                Ok(f) => format!("Saved: {} on the card", f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                Err(e) => e,
            };
            let w = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(a) = w.upgrade() {
                    a.set_setups_busy(false);
                }
            });
            relist(weak, root, plugins, Some(status));
        });
    });
    let weak = app.as_weak();
    app.on_setups_restore(move |i| {
        let Some(a) = weak.upgrade() else { return };
        if a.get_setups_busy() {
            return;
        }
        let Some(row) = usize::try_from(i).ok().and_then(|idx| SETUP_ROWS.with(|r| r.borrow().get(idx).cloned())) else { return };
        match setup::request(&root, &row.folder) {
            Ok(_) => {
                a.set_setups_busy(true);
                let restarting = line_to_engine(r#"{"cmd":"restart"}"#);
                a.set_setups_status(if restarting { format!("Restoring {}: Live OS restarts…", row.name) } else { format!("{} is restored when Live OS starts", row.name) }.into());
                // The sheet waits until lived has carried it out (or dropped it), then lists again.
                let (weak, root, plugins) = (weak.clone(), root.clone(), plugins_dir());
                std::thread::spawn(move || {
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(if restarting { 600 } else { 2 });
                    while setup::pending(&root) && std::time::Instant::now() < until {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                    let status = if setup::pending(&root) {
                        format!("{} is restored when Live OS starts", row.name)
                    } else if setup::backups(&root).first().is_some_and(|b| b.manifest.name == format!("Before {}", row.name)) {
                        format!("{} restored. The setup before it is kept below", row.name)
                    } else {
                        format!("{} was not restored: see the message on Perform", row.name)
                    };
                    let w = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(a) = w.upgrade() {
                            a.set_setups_busy(false);
                        }
                    });
                    relist(weak, root, plugins, Some(status));
                });
            }
            Err(e) => a.set_setups_status(e.into()),
        }
    });
}

#[cfg(test)]
mod main_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn cli_run_flags_accept_web_port_and_inbox() {
        let ok: Vec<String> = ["--set", "/tmp/s", "--web-port", "8790", "--inbox", "/tmp/in", "--engine", "/tmp/e"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(known_run_flags(&ok));
        let bad: Vec<String> = ["--web-port", "8790", "--unknown-flag"].into_iter().map(String::from).collect();
        assert!(!known_run_flags(&bad));
    }

    #[test]
    fn api_route_strips_query_string() {
        assert_eq!(api_route("/api/install?x=1"), "/api/install");
        assert_eq!(api_route("/api/remove?id=foo&bar=1"), "/api/remove");
        assert_eq!(api_route("/api/store"), "/api/store");
        assert_eq!(api_route("/"), "/");
    }

    #[test]
    fn busy_guard_prevents_concurrent_ops_and_releases_on_drop() {
        let busy = Arc::new(AtomicBool::new(false));
        let first = BusyGuard::try_acquire(&busy);
        assert!(first.is_some());
        assert!(BusyGuard::try_acquire(&busy).is_none(), "second acquire must be blocked while busy");
        drop(first);
        assert!(BusyGuard::try_acquire(&busy).is_some(), "acquire must succeed again after drop");
    }

    #[test]
    fn setups_restore_is_ignored_while_busy() {
        ui::use_offscreen_platform();
        let app = ui::App::new().unwrap();
        let root = std::env::temp_dir().join(format!("ui-setups-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let fake_setup = root.join("backup-1");
        std::fs::create_dir_all(&fake_setup).unwrap();
        SETUP_ROWS.with(|r| {
            *r.borrow_mut() = vec![ui::setups::Row {
                name: "Backup".into(),
                detail: String::new(),
                place: String::new(),
                warn: String::new(),
                folder: fake_setup.clone(),
            }];
        });
        setups_hooks(&app, root.clone());
        app.set_setups_busy(true);
        app.invoke_setups_restore(0);
        assert!(!setup::pending(&root), "restore must not run while setups_busy is true");
        SETUP_ROWS.with(|r| r.borrow_mut().clear());
        let _ = std::fs::remove_dir_all(&root);
    }
}

