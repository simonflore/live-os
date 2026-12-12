// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live OS Launcher (2026-12-12): a plugin for the stock MPC app that installs, starts, updates and
//! removes Live OS, so a tester needs no computer, Developer mode or SSH. It makes no sound.
//!
//! Load it as an instrument on any track (External Plugins > Live OS). Its screen (Plugin Skins in
//! the plugin folder) shows two lines of text and five buttons. The text lines are parameters 0
//! and 1, read-only: their value text is the message. The buttons are parameters 2 to 5: a tap
//! sets one to 1, the plugin acts on it (on its own thread, never the host's) and reports it back
//! to 0, so the button springs back. Parameter 6 is the AUTOSTART toggle: its value is whether
//! Start at power-on is on, and the plugin reports the real state back after a tap. What the
//! buttons do is in `launcher.rs`.
//!
//! The host is only called from the plugin's own thread (`ticker`), never from the audio thread.

pub mod launcher;

use std::os::raw::c_void;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use launcher::{Button, Launcher, Shell, TEXT_MAX};
use vst2::abi::{flags, opcodes::*, AEffect, HostCallback, VstIntPtr, MAGIC};

pub const NAME: &str = "Live OS Launcher";
pub const VENDOR: &str = "Live OS";
pub const UID: [u8; 4] = *b"LvLn";
/// The parameters, in index order. Never reorder: the skin names them by index.
pub const PARAM_NAMES: [&str; 7] = ["Status", "Detail", "Install", "Update", "Start", "Remove", "PowerOn"];
/// Names are cut at 8 characters by the host: "PowerOn" is the AUTOSTART toggle.
const FIRST_BUTTON: usize = 2;
const BUTTONS: usize = Button::ALL.len();
/// The AUTOSTART toggle's place in `Button::ALL`.
const AUTOSTART: usize = 4;
/// Where Live OS lives on the MPC, and where Start leaves its log.
const ROOT: &str = "/storage/mpc-live-os";
const RUN: &str = "/run/live-launcher";
/// Open MPC's add-ins folder: Addin Restore loads every add-in here at power-on.
const ADDINS: &str = "/data/mpc-addins";
/// The project state: nothing to keep, but a chunk stops the host writing every parameter back
/// (and so pressing buttons) when a project loads.
const CHUNK: &[u8; 4] = b"LvL1";
const TICK: Duration = Duration::from_millis(50);
/// At most one redraw request this often (each one rebuilds the MPC's plugin screen).
const REDRAW_EVERY: Duration = Duration::from_millis(250);

fn now_ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

struct Shared {
    effect: usize,
    host: HostCallback,
    launcher: OnceLock<Arc<Launcher>>,
    /// Buttons pressed since the last tick (bit per button), and which to report back to 0.
    pressed: AtomicU8,
    spring: AtomicU8,
    last_press: [AtomicU64; BUTTONS],
    /// AUTOSTART asked for: 0 nothing, 1 off, 2 on.
    want_autostart: AtomicU8,
    /// Start at power-on, as last seen by the plugin's thread (the host reads it any time).
    autostart_on: AtomicBool,
    stop: AtomicBool,
}

impl Shared {
    fn launcher(&self) -> &Arc<Launcher> {
        self.launcher.get_or_init(|| {
            let root = std::env::var_os("LIVEOS_LAUNCHER_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(ROOT));
            let run = std::env::var_os("LIVEOS_LAUNCHER_RUN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(RUN));
            let feed = update::Layout::new(&root).feed_url();
            static ANY_JOB: OnceLock<Arc<AtomicBool>> = OnceLock::new();
            let any_job = Arc::clone(ANY_JOB.get_or_init(Default::default));
            let l = Launcher::new(&root, &run, update::key::public_key(), feed, Box::new(Shell), Box::new(|| Box::new(update::Net)), any_job);
            if let Some(p) = power_on() {
                l.set_power_on(p);
            }
            l
        })
    }

    fn call_host(&self, op: i32, index: i32, opt: f32) {
        // effClose sets `stop` and then waits for this thread: no new host call after that.
        // Reported (Open MPC wrapper, DISPLAY_REV_THREAD, 2026-11): its Plugin Manager calls the
        // host the same way from its own thread and joins it in effClose, on Gen1 and Gen2 units.
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        unsafe {
            (self.host)(self.effect as *mut AEffect, op, index, 0, ptr::null_mut(), opt);
        }
    }

    /// The plugin's own thread: acts on taps, springs buttons back, asks for redraws.
    fn ticker(self: Arc<Self>) {
        let mut drawn = u64::MAX;
        let mut drawn_at: Option<Instant> = None;
        self.autostart_on.store(self.launcher().autostart(), Ordering::Release);
        while !self.stop.load(Ordering::Acquire) {
            let pressed = self.pressed.swap(0, Ordering::AcqRel);
            for (i, b) in Button::ALL.iter().enumerate().take(AUTOSTART) {
                if pressed & (1 << i) != 0 {
                    self.launcher().tap(*b, Instant::now());
                }
            }
            match self.want_autostart.swap(0, Ordering::AcqRel) {
                1 => self.launcher().set_autostart(false),
                2 => self.launcher().set_autostart(true),
                _ => {}
            }
            self.autostart_on.store(self.launcher().autostart(), Ordering::Release);
            let spring = self.spring.swap(0, Ordering::AcqRel);
            for i in 0..BUTTONS {
                if spring & (1 << i) != 0 {
                    let v = if i == AUTOSTART && self.autostart_on.load(Ordering::Acquire) { 1.0 } else { 0.0 };
                    self.call_host(AM_AUTOMATE, (FIRST_BUTTON + i) as i32, v);
                }
            }
            let rev = self.launcher().rev();
            if rev != drawn && drawn_at.is_none_or(|t| t.elapsed() >= REDRAW_EVERY) {
                drawn = rev;
                drawn_at = Some(Instant::now());
                self.call_host(AM_UPDATE_DISPLAY, 0, 0.0);
            }
            std::thread::sleep(TICK);
        }
    }
}

#[repr(C)]
struct Instance {
    effect: AEffect, // first, so *mut AEffect == *mut Instance
    shared: Arc<Shared>,
    ticker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

unsafe fn inst<'a>(e: *mut AEffect) -> Option<&'a Instance> {
    if e.is_null() {
        None
    } else {
        Some(&*(e as *const Instance))
    }
}

/// The plugin's entry point.
///
/// # Safety
/// Called by a VST2 host, which owns the returned effect until `effClose`.
#[no_mangle]
pub unsafe extern "C" fn VSTPluginMain(host: HostCallback) -> *mut AEffect {
    let inst = Box::new(Instance {
        effect: AEffect {
            magic: MAGIC,
            dispatcher: Some(dispatcher),
            process: None,
            setParameter: Some(set_parameter),
            getParameter: Some(get_parameter),
            numPrograms: 1,
            numParams: PARAM_NAMES.len() as i32,
            numInputs: 0,
            numOutputs: 2,
            flags: flags::IS_SYNTH | flags::CAN_REPLACING | flags::PROGRAM_CHUNKS,
            resvd1: 0,
            resvd2: 0,
            initialDelay: 0,
            realQualities: 0,
            offQualities: 0,
            ioRatio: 1.0,
            object: ptr::null_mut(),
            user: ptr::null_mut(),
            uniqueID: i32::from_be_bytes(UID),
            version: 100,
            processReplacing: Some(process_replacing),
            processDoubleReplacing: None,
            future: [0; 56],
        },
        shared: Arc::new(Shared {
            effect: 0,
            host,
            launcher: OnceLock::new(),
            pressed: AtomicU8::new(0),
            spring: AtomicU8::new(0),
            last_press: std::array::from_fn(|_| AtomicU64::new(0)),
            want_autostart: AtomicU8::new(0),
            autostart_on: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        }),
        ticker: Mutex::new(None),
    });
    let p = Box::into_raw(inst);
    (*p).effect.object = p as *mut c_void;
    // The effect's address is only known now.
    Arc::get_mut(&mut (*p).shared).expect("not shared yet").effect = p as usize;
    p as *mut AEffect
}

unsafe fn put_str(p: *mut c_void, s: &str, cap: usize) {
    if p.is_null() || cap == 0 {
        return;
    }
    let mut n = s.len().min(cap - 1);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, n);
    *(p as *mut u8).add(n) = 0;
}

/// The folder this plugin was loaded from (`.../Live OS - VST - Live OS Launcher`, holding `VST/`).
fn plugin_dir() -> Option<PathBuf> {
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(plugin_dir as *const c_void, &mut info) == 0 || info.dli_fname.is_null() {
            return None;
        }
        let so = PathBuf::from(std::ffi::CStr::from_ptr(info.dli_fname).to_string_lossy().into_owned());
        so.parent()?.parent().map(PathBuf::from)
    }
}

/// AUTOSTART's start hook and Addin Restore, shipped in the plugin folder (`boot/liveos/`,
/// `addin-restore/`). Missing (a bare build): AUTOSTART only sets the flag.
fn power_on() -> Option<launcher::PowerOn> {
    let dir = plugin_dir()?;
    let hook = dir.join("boot").join(launcher::HOOK);
    let restore = dir.join("addin-restore/addin-restore-patch.sh");
    if !launcher::HOOK_FILES.iter().all(|f| hook.join(f).is_file()) || !restore.is_file() {
        return None;
    }
    let addins = std::env::var_os("LIVEOS_LAUNCHER_ADDINS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(ADDINS));
    Some(launcher::PowerOn { addins, hook, restore })
}

/// Keeps this library loaded for the life of the process. A job (a download, install.sh) runs on
/// past the instance that started it, so the host closing the plugin must not unmap its code.
fn pin_library() {
    static PINNED: OnceLock<()> = OnceLock::new();
    PINNED.get_or_init(|| unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(pin_library as *const c_void, &mut info) != 0 && !info.dli_fname.is_null() {
            // Already loaded: NOLOAD only takes another reference, NODELETE makes it permanent.
            libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_NOLOAD | libc::RTLD_NODELETE);
        }
    });
}

fn start_ticker(me: &Instance) {
    pin_library();
    let mut t = me.ticker.lock().unwrap_or_else(|e| e.into_inner());
    if t.is_none() {
        let s = Arc::clone(&me.shared);
        *t = std::thread::Builder::new().name("liveos-launcher-ui".into()).spawn(move || s.ticker()).ok();
    }
}

unsafe extern "C" fn dispatcher(e: *mut AEffect, op: i32, idx: i32, v: VstIntPtr, p: *mut c_void, _opt: f32) -> VstIntPtr {
    if e.is_null() {
        return 0;
    }
    if op == EFF_CLOSE {
        let me = Box::from_raw(e as *mut Instance);
        me.shared.stop.store(true, Ordering::Release);
        if let Some(t) = me.ticker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
        drop(me);
        return 1;
    }
    let Some(me) = inst(e) else { return 0 };
    match op {
        EFF_OPEN => {
            start_ticker(me);
            0
        }
        EFF_GET_CHUNK if !p.is_null() => {
            *(p as *mut *const u8) = CHUNK.as_ptr();
            CHUNK.len() as VstIntPtr
        }
        EFF_SET_CHUNK => {
            let _ = v;
            1
        }
        EFF_GET_PROGRAM => 0,
        EFF_GET_PROGRAM_NAME | EFF_GET_PROGRAM_NAME_INDEXED if !p.is_null() => {
            put_str(p, "Launcher", vst2::abi::MAX_PROG_NAME_LEN);
            1
        }
        EFF_GET_PARAM_NAME if !p.is_null() => {
            let name = usize::try_from(idx).ok().and_then(|i| PARAM_NAMES.get(i).copied()).unwrap_or("");
            put_str(p, name, 8 + 1);
            1
        }
        EFF_GET_PARAM_LABEL if !p.is_null() => {
            put_str(p, "", 8);
            1
        }
        EFF_GET_PARAM_DISPLAY if !p.is_null() => {
            let text = match idx {
                0 => me.shared.launcher().screen().status,
                1 => me.shared.launcher().screen().detail,
                _ => String::new(),
            };
            put_str(p, &text, TEXT_MAX);
            1
        }
        EFF_GET_EFFECT_NAME | EFF_GET_PRODUCT_STRING if !p.is_null() => {
            put_str(p, NAME, vst2::abi::MAX_EFFECT_NAME_LEN);
            1
        }
        EFF_GET_VENDOR_STRING if !p.is_null() => {
            put_str(p, VENDOR, vst2::abi::MAX_VENDOR_STR_LEN);
            1
        }
        EFF_GET_VENDOR_VERSION => 100,
        EFF_CAN_DO if !p.is_null() => {
            let q = std::ffi::CStr::from_ptr(p as *const std::ffi::c_char).to_bytes();
            matches!(q, b"receiveVstEvents" | b"receiveVstMidiEvent") as VstIntPtr
        }
        EFF_GET_PLUG_CATEGORY => 2, // kPlugCategSynth
        // Nothing: a recorded press would be replayed by automation (an install mid-song).
        EFF_CAN_BE_AUTOMATED => 0,
        EFF_GET_VST_VERSION => 2400,
        _ => 0,
    }
}

/// A press: recorded for the plugin's thread. The host calls this on its audio or UI thread, so
/// it only touches atomics.
unsafe extern "C" fn set_parameter(e: *mut AEffect, i: i32, v: f32) {
    let Some(me) = inst(e) else { return };
    let Some(b) = usize::try_from(i).ok().and_then(|i| i.checked_sub(FIRST_BUTTON)).filter(|&b| b < BUTTONS) else { return };
    let s = &me.shared;
    // AUTOSTART is a toggle: either value is a tap, asking for that state.
    if b != AUTOSTART && !(v > 0.5) {
        return;
    }
    s.spring.fetch_or(1 << b, Ordering::AcqRel);
    let now = now_ms();
    let last = s.last_press[b].load(Ordering::Acquire);
    if last != 0 && now.saturating_sub(last) < launcher::DEBOUNCE.as_millis() as u64 {
        return;
    }
    s.last_press[b].store(now, Ordering::Release);
    if b == AUTOSTART {
        s.want_autostart.store(if v > 0.5 { 2 } else { 1 }, Ordering::Release);
    } else {
        s.pressed.fetch_or(1 << b, Ordering::AcqRel);
    }
}

unsafe extern "C" fn get_parameter(e: *mut AEffect, i: i32) -> f32 {
    match inst(e) {
        Some(me) if i as usize == FIRST_BUTTON + AUTOSTART && me.shared.autostart_on.load(Ordering::Acquire) => 1.0,
        _ => 0.0,
    }
}

unsafe extern "C" fn process_replacing(_e: *mut AEffect, _in: *mut *mut f32, out: *mut *mut f32, frames: i32) {
    if out.is_null() || frames <= 0 {
        return;
    }
    for c in 0..2 {
        let ch = *out.add(c);
        if !ch.is_null() {
            std::slice::from_raw_parts_mut(ch, frames as usize).fill(0.0);
        }
    }
}
