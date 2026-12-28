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
use live_plugin::vst2::abi::opcodes::{AM_AUTOMATE, AM_UPDATE_DISPLAY};
use live_plugin::{export, lock, plugin_folder, Block, Host, Info, Plugin};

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
/// The same on a unit whose /storage is no drive (a Live III, Reported 2026-12-21): what install.sh
/// and live-start.sh then put on /storage (tools/boot/storage.sh).
const DATA_ROOT: &str = "/data/mpc-live-os";
const RUN: &str = "/run/live-launcher";
/// Open MPC's add-ins folder: Addin Restore loads every add-in here at power-on.
const ADDINS: &str = "/data/mpc-addins";
/// The project state: nothing to keep, but a chunk stops the host writing every parameter back
/// (and so pressing buttons) when a project loads.
const CHUNK: &[u8; 4] = b"LvL1";
const TICK: Duration = Duration::from_millis(50);
/// At most one redraw request this often (each one rebuilds the MPC's plugin screen).
const REDRAW_EVERY: Duration = Duration::from_millis(250);

/// Where Live OS is or goes, from `/proc/mounts`: /storage where that is a drive (the Key 37 G2, and
/// a Live III once Live OS has run since the last restart), else /data where that is a writable one.
fn root_in(mounts: &str) -> &'static str {
    let mounted = |at: &str| mounts.lines().filter_map(|l| l.split_whitespace().nth(1).zip(l.split_whitespace().nth(3))).rfind(|(p, _)| *p == at).map(|(_, o)| o);
    match (mounted("/storage"), mounted("/data")) {
        (None, Some(o)) if o.split(',').any(|o| o == "rw") => DATA_ROOT,
        _ => ROOT,
    }
}

fn now_ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

struct Shared {
    host: Host,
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
            let root = std::env::var_os("LIVEOS_LAUNCHER_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(root_in(&std::fs::read_to_string("/proc/mounts").unwrap_or_default())));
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
            self.host.call(op, index, 0, ptr::null_mut(), opt);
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

/// AUTOSTART's start hook and Addin Restore, shipped in the plugin folder (`boot/liveos/`,
/// `addin-restore/`). Missing (a bare build): AUTOSTART only sets the flag.
fn power_on() -> Option<launcher::PowerOn> {
    let dir = plugin_folder()?;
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

pub struct LiveOsLauncher {
    shared: Arc<Shared>,
    ticker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Drop for LiveOsLauncher {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = lock(&self.ticker).take() {
            let _ = t.join();
        }
    }
}

impl Plugin for LiveOsLauncher {
    const INFO: Info = Info {
        name: NAME,
        vendor: VENDOR,
        id: UID,
        params: PARAM_NAMES.len(),
        // Nothing: a recorded press would be replayed by automation (an install mid-song).
        automatable: false,
        // The host cuts names at 8 characters; the two text lines are long.
        name_len: 8 + 1,
        display_len: TEXT_MAX,
        ..Info::INSTRUMENT
    };
    type Audio = ();

    fn new(host: Host) -> (Self, ()) {
        let shared = Arc::new(Shared {
            host,
            launcher: OnceLock::new(),
            pressed: AtomicU8::new(0),
            spring: AtomicU8::new(0),
            last_press: std::array::from_fn(|_| AtomicU64::new(0)),
            want_autostart: AtomicU8::new(0),
            autostart_on: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        (LiveOsLauncher { shared, ticker: Mutex::new(None) }, ())
    }

    fn open(&self) {
        pin_library();
        let mut t = lock(&self.ticker);
        if t.is_none() {
            let s = Arc::clone(&self.shared);
            *t = std::thread::Builder::new().name("liveos-launcher-ui".into()).spawn(move || s.ticker()).ok();
        }
    }

    fn param(&self, i: usize) -> f32 {
        if i == FIRST_BUTTON + AUTOSTART && self.shared.autostart_on.load(Ordering::Acquire) {
            1.0
        } else {
            0.0
        }
    }

    /// A press: recorded for the plugin's thread. The host calls this on its audio or UI thread,
    /// so it only touches atomics.
    fn set_param(&self, i: usize, v: f32) {
        let Some(b) = i.checked_sub(FIRST_BUTTON).filter(|&b| b < BUTTONS) else { return };
        let s = &self.shared;
        // AUTOSTART is a toggle: either value is a tap, asking for that state.
        if b != AUTOSTART && v <= 0.5 {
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

    fn param_name(&self, i: usize) -> String {
        PARAM_NAMES[i].to_string()
    }

    /// The two text lines; the buttons show nothing.
    fn param_display(&self, i: usize) -> String {
        match i {
            0 => self.shared.launcher().screen().status,
            1 => self.shared.launcher().screen().detail,
            _ => String::new(),
        }
    }

    fn program_name(&self, _i: usize) -> Option<String> {
        Some("Launcher".into())
    }

    fn state(&self) -> Vec<u8> {
        CHUNK.to_vec()
    }

    fn process(&self, _audio: &mut (), _block: &Block, _l: &mut [f32], _r: &mut [f32]) {}
}

export!(LiveOsLauncher);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_os_goes_where_the_internal_drive_is() {
        // Seen 2026-12-09 on the Key 37 G2 (trimmed).
        assert_eq!(root_in("/dev/mmcblk0p12 /data ext4 rw,relatime 0 0\n/dev/loop0p1 /storage exfat rw,relatime 0 0\n"), ROOT);
        // Reported 2026-12-21 on a Live III, before and after storage.sh.
        let live3 = "/dev/dm-0 / ext4 ro,relatime 0 0\n/dev/mmcblk0p11 /data ext4 rw,relatime 0 0\n/dev/nvme0n1p2 /nvme exfat rw,relatime 0 0\n";
        assert_eq!(root_in(live3), DATA_ROOT);
        assert_eq!(root_in(&format!("{live3}/dev/mmcblk0p11 /storage ext4 rw,relatime 0 0\n")), ROOT);
        assert_eq!(root_in(""), ROOT);
    }
}
