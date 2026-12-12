// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the four buttons do, without the plugin around it (so it is tested on any computer).
//!
//! - **Install**: reads the signed feed of the latest published release (the same feed and key as
//!   the over-the-air updates, docs/updates.md), downloads the package, checks it, unpacks it into
//!   `update/staged` and runs its own `install.sh`. Over a developer's build it asks first.
//! - **Update**: the same, only when the feed names a newer release than the installed one.
//! - **Start**: asks first (the MPC app closes, unsaved work is lost), then runs `live-start.sh` in
//!   its own systemd unit, so stopping the MPC app does not stop it (as the Live OS tile does).
//! - **Remove**: asks first, then runs the installed `uninstall.sh` (sounds and setlists stay).
//! - **Autostart**: a toggle, Start at power-on: the same flag file as the Live OS tile's
//!   (`live/autostart`). Turning it on also puts the start hook `liveos_boot.so` into
//!   `/data/mpc-addins/liveos` and, when missing, Open MPC's Addin Restore (which loads add-ins
//!   after every reboot). At power-on the MPC app starts, restarts once, and Live OS takes over.
//!
//! Everything it writes is under the Live OS folder (`/storage/mpc-live-os`) and `/run`; AUTOSTART
//! adds `/data/mpc-addins/liveos` and Addin Restore in `/storage/MPC Documents/Devices`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use update::{feed, stage, version, Fetch, Layout, Manifest};

/// Value text the host is given, NUL included. The VST2 spec says 8; our host takes 64.
/// Reported (Open MPC, vst.json of its Plugin Manager, 2026-11): the Plugin Manager hands the
/// MPC's host status lines of up to 128 bytes on Gen1 and Gen2 units. Not yet Seen on ours.
pub const TEXT_MAX: usize = 64;
/// A second press of the same button within this is the same tap. Reported (Open MPC,
/// docs/NOTES.md, 2026-10-30, a Live III): one tap on a Gen2 screen can arrive as two presses 30
/// to 140 ms apart.
pub const DEBOUNCE: Duration = Duration::from_millis(300);
/// A tap that asks first is confirmed by a second tap of the same button within this.
pub const CONFIRM_FOR: Duration = Duration::from_secs(8);
/// How long Start waits to hear that live-start.sh failed (it stops the MPC app, and this plugin
/// with it, when it works).
pub const START_WAIT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Install,
    Update,
    Start,
    Remove,
    Autostart,
}

impl Button {
    pub const ALL: [Button; 5] = [Button::Install, Button::Update, Button::Start, Button::Remove, Button::Autostart];

    pub fn name(self) -> &'static str {
        match self {
            Button::Install => "INSTALL",
            Button::Update => "UPDATE",
            Button::Start => "START",
            Button::Remove => "REMOVE",
            Button::Autostart => "AUTOSTART",
        }
    }
}

/// What is on the Live OS folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    None,
    /// Installed by hand from a checkout (deploy.sh): no release VERSION.
    Dev,
    Release(String),
}

/// The two lines on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Screen {
    pub status: String,
    pub detail: String,
}

impl Screen {
    fn new(status: impl Into<String>, detail: impl Into<String>) -> Screen {
        Screen { status: fit(&status.into()), detail: fit(&detail.into()) }
    }
}

/// Cut to what the host takes, on a character.
pub fn fit(s: &str) -> String {
    let s = s.trim();
    if s.len() < TEXT_MAX {
        return s.to_string();
    }
    let mut end = TEXT_MAX - 4;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// Running commands: the real one is `Shell`; tests stand in for it.
pub trait Sys: Send + Sync {
    /// Runs `script` with `/bin/sh -c` in a clean environment and waits. Err: the last line it
    /// printed, or why it could not run.
    fn run(&self, script: &str, log: &Path) -> Result<(), String>;
    /// Starts `script` with `/bin/sh -c` in its own systemd unit `unit` and returns at once.
    fn detach(&self, unit: &str, script: &str) -> Result<(), String>;
}

/// The network: `update::Net` on the MPC.
pub type NetFactory = Box<dyn Fn() -> Box<dyn Fetch + Send> + Send + Sync>;

struct State {
    screen: Screen,
    /// A job runs (only one at a time).
    busy: bool,
    /// The button that asked to be tapped again, and when.
    confirm: Option<(Button, Instant)>,
}

pub struct Launcher {
    root: PathBuf,
    run_dir: PathBuf,
    key: Option<[u8; 32]>,
    feed: Option<String>,
    sys: Box<dyn Sys>,
    net: NetFactory,
    state: Mutex<State>,
    /// Counts screen changes: the plugin asks the host to redraw when it moves.
    rev: std::sync::atomic::AtomicU64,
    /// Shared by every Launcher in the process (the MPC app can make the plugin more than once):
    /// set while any of them runs a job.
    any_job: Arc<std::sync::atomic::AtomicBool>,
    power_on: Mutex<Option<PowerOn>>,
}

/// Where AUTOSTART's start hook comes from and goes.
#[derive(Debug, Clone)]
pub struct PowerOn {
    /// The MPC's add-ins folder, `/data/mpc-addins`.
    pub addins: PathBuf,
    /// The hook shipped in the plugin folder: `liveos_boot.so` and `addin.manifest`.
    pub hook: PathBuf,
    /// Open MPC's `addin-restore-patch.sh` (MIT), shipped unchanged in the plugin folder.
    pub restore: PathBuf,
}

/// The hook's folder name in the add-ins folder, and its files.
pub const HOOK: &str = "liveos";
pub const HOOK_FILES: [&str; 2] = ["liveos_boot.so", "addin.manifest"];
/// Left in the Live OS folder when the Launcher installed Addin Restore (REMOVE then takes it away).
const RESTORE_MARK: &str = "launcher-installed-addin-restore";

/// Addin Restore's `STATE state=...` line in a log.
fn restore_state(log: &Path) -> Option<String> {
    let text = std::fs::read_to_string(log).ok()?;
    let line = text.lines().rev().find(|l| l.starts_with("STATE "))?;
    line.split_whitespace().find_map(|w| w.strip_prefix("state=")).map(str::to_string)
}

/// Another add-in than ours in the add-ins folder.
fn other_addins(addins: &Path) -> bool {
    std::fs::read_dir(addins)
        .map(|d| d.flatten().any(|e| e.file_name() != HOOK && !e.file_name().to_string_lossy().starts_with('.') && e.path().is_dir()))
        .unwrap_or(false)
}

impl Launcher {
    /// `root`: the Live OS folder. `run_dir`: where Start leaves its log (tmpfs). `feed`: the
    /// release feed's base URL, None for a build without one.
    /// `any_job`: one flag for every Launcher in the process.
    pub fn new(root: &Path, run_dir: &Path, key: Option<[u8; 32]>, feed: Option<String>, sys: Box<dyn Sys>, net: NetFactory, any_job: Arc<std::sync::atomic::AtomicBool>) -> Arc<Launcher> {
        let l = Arc::new(Launcher {
            root: root.to_path_buf(),
            run_dir: run_dir.to_path_buf(),
            key,
            feed,
            sys,
            net,
            state: Mutex::new(State { screen: Screen::default(), busy: false, confirm: None }),
            rev: std::sync::atomic::AtomicU64::new(0),
            any_job,
            power_on: Mutex::new(None),
        });
        l.show(l.resting());
        l
    }

    fn layout(&self) -> Layout {
        Layout::new(&self.root)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn screen(&self) -> Screen {
        self.lock().screen.clone()
    }

    pub fn rev(&self) -> u64 {
        self.rev.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn busy(&self) -> bool {
        self.lock().busy
    }

    fn show(&self, s: Screen) {
        let mut st = self.lock();
        if st.screen != s {
            st.screen = s;
            self.rev.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
    }

    pub fn installed(&self) -> Installed {
        let live = self.root.join("live");
        if !live.join("live-start.sh").is_file() || !live.join("bin/superd").is_file() {
            return Installed::None;
        }
        let v = self.layout().current();
        if version::parse(&v).is_some() {
            Installed::Release(v)
        } else {
            Installed::Dev
        }
    }

    fn autostart_flag(&self) -> PathBuf {
        self.root.join("live/autostart")
    }

    /// Start at power-on is on (the same flag as the Live OS tile's).
    pub fn autostart(&self) -> bool {
        self.autostart_flag().exists()
    }

    /// Once per boot, shared with the Live OS tile's tile-start.sh (`/run/mpc-live/boot-checked`
    /// beside our `/run/live-launcher`): whoever looks first decides, the other leaves it.
    fn boot_marker(&self) -> PathBuf {
        self.run_dir.parent().unwrap_or(&self.run_dir).join("mpc-live/boot-checked")
    }

    /// Marks this boot as checked. True when this call was the first.
    fn claim_boot(&self) -> bool {
        let m = self.boot_marker();
        if let Some(d) = m.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        std::fs::OpenOptions::new().write(true).create_new(true).open(&m).is_ok()
    }

    /// Where AUTOSTART puts the start hook. Without it (a build run outside the plugin folder),
    /// AUTOSTART only sets the flag, which the Live OS tile reads.
    pub fn set_power_on(&self, p: PowerOn) {
        *self.power_on.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
    }

    fn power_on(&self) -> Option<PowerOn> {
        self.power_on.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Turns Start at power-on on or off.
    pub fn set_autostart(self: &Arc<Self>, on: bool) {
        if self.lock().busy {
            return;
        }
        if self.installed() == Installed::None {
            self.show(Screen::new("Live OS is not installed", "INSTALL it first, then turn on AUTOSTART."));
            return;
        }
        self.job(if on { Job::AutostartOn } else { Job::AutostartOff });
    }

    fn autostart_on(&self) -> Result<Screen, String> {
        if let Some(p) = self.power_on() {
            self.show(Screen::new("Setting up start at power-on...", "Keep the MPC on."));
            self.install_hook(&p)?;
        }
        // Turning it on is not a power-on: this boot must not start Live OS by itself.
        self.claim_boot();
        std::fs::write(self.autostart_flag(), b"").map_err(|e| format!("live/autostart: {e}"))?;
        Ok(Screen::new("Start at power-on: on", "At power-on the MPC app starts, then Live OS."))
    }

    fn autostart_off(&self) -> Result<Screen, String> {
        // The hook stays: without the flag it does nothing. REMOVE takes it away.
        match std::fs::remove_file(self.autostart_flag()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("live/autostart: {e}")),
            _ => {}
        }
        Ok(Screen::new("Start at power-on: off", "The MPC starts in the MPC app."))
    }

    /// Puts liveos_boot.so into the add-ins folder and makes sure Addin Restore is there.
    fn install_hook(&self, p: &PowerOn) -> Result<(), String> {
        let dest = p.addins.join(HOOK);
        let new = p.addins.join(format!(".{HOOK}.new"));
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(&new).map_err(|e| format!("{}: {e}", new.display()))?;
        for f in HOOK_FILES {
            std::fs::copy(p.hook.join(f), new.join(f)).map_err(|e| format!("{f}: {e}"))?;
        }
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&new, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;

        let log = self.layout().dir().join("launcher-autostart.log");
        let script = quote(&p.restore);
        self.sys.run(&format!("sh {script} status"), &log).map_err(|e| format!("Addin Restore: {e}"))?;
        match restore_state(&log).as_deref() {
            // An older Addin Restore also loads add-ins: leave it (it may carry other patches).
            Some("patched") | Some("old-patch") => Ok(()),
            Some("unsupported") | None => Err(last_line(&log).unwrap_or_else(|| "Addin Restore cannot run on this MPC.".into())),
            Some(_) => {
                self.sys.run(&format!("sh {script} install --confirmed"), &log).map_err(|e| format!("Addin Restore: {e}"))?;
                let _ = std::fs::write(self.root.join(RESTORE_MARK), b"");
                Ok(())
            }
        }
    }

    /// After REMOVE: the hook goes, and Addin Restore too if the Launcher put it there and no
    /// other add-in needs it.
    fn remove_hook(&self) -> Result<(), String> {
        let Some(p) = self.power_on() else { return Ok(()) };
        let dest = p.addins.join(HOOK);
        if dest.exists() {
            std::fs::remove_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
        let mark = self.root.join(RESTORE_MARK);
        if mark.exists() && !other_addins(&p.addins) {
            let log = self.run_dir.join("remove.log");
            self.sys.run(&format!("sh {} uninstall", quote(&p.restore)), &log).map_err(|e| format!("Addin Restore: {e}"))?;
            let _ = std::fs::remove_file(&mark);
        }
        Ok(())
    }

    /// The screen when nothing happens.
    fn resting(&self) -> Screen {
        match self.installed() {
            Installed::None => Screen::new("Live OS is not installed", "INSTALL downloads the latest release over Wi-Fi."),
            Installed::Dev => Screen::new("A development build of Live OS is installed", "START closes the MPC app. Save your project first."),
            Installed::Release(v) => Screen::new(format!("Live OS {v} is installed"), "START closes the MPC app. Save your project first."),
        }
    }

    /// A tap on `b` at `now` (already debounced by the plugin).
    pub fn tap(self: &Arc<Self>, b: Button, now: Instant) {
        let confirmed = {
            let mut st = self.lock();
            if st.busy {
                return;
            }
            let c = matches!(st.confirm, Some((cb, at)) if cb == b && now.duration_since(at) <= CONFIRM_FOR);
            st.confirm = None;
            c
        };
        let installed = self.installed();
        let ask = |s: Screen| {
            self.lock().confirm = Some((b, now));
            self.show(s);
        };
        match b {
            Button::Install if installed == Installed::Dev && !confirmed => {
                ask(Screen::new("Replace the development build?", "Tap INSTALL again to install the latest release."))
            }
            Button::Install => self.job(Job::Install),
            Button::Update => match installed {
                Installed::None => self.show(Screen::new("Live OS is not installed", "INSTALL downloads the latest release over Wi-Fi.")),
                Installed::Dev => self.show(Screen::new("A development build is installed", "INSTALL replaces it with the latest release.")),
                Installed::Release(_) => self.job(Job::Update),
            },
            Button::Start | Button::Remove if installed == Installed::None => {
                self.show(Screen::new("Live OS is not installed", "INSTALL downloads the latest release over Wi-Fi."))
            }
            Button::Start if !confirmed => ask(Screen::new("Tap START again to start Live OS", "The MPC app closes: save your project first.")),
            Button::Start => self.job(Job::Start),
            Button::Remove if !confirmed => ask(Screen::new("Tap REMOVE again to remove Live OS", "Your sounds and setlists stay on the MPC.")),
            Button::Remove => self.job(Job::Remove),
            Button::Autostart => self.set_autostart(!self.autostart()),
        }
    }

    fn job(self: &Arc<Self>, j: Job) {
        {
            let mut st = self.lock();
            if st.busy {
                return;
            }
            if self.any_job.swap(true, std::sync::atomic::Ordering::AcqRel) {
                drop(st);
                self.show(Screen::new("Another Launcher is busy", "Wait for it to finish."));
                return;
            }
            st.busy = true;
        }
        let me = Arc::clone(self);
        let spawned = std::thread::Builder::new().name("liveos-launcher".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.run_job(j)));
            let screen = match result {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => Screen::new(j.failed(), e),
                Err(_) => Screen::new(j.failed(), "Something went wrong inside the Launcher."),
            };
            me.show(screen);
            me.lock().busy = false;
            me.any_job.store(false, std::sync::atomic::Ordering::Release);
        });
        if spawned.is_err() {
            self.lock().busy = false;
            self.any_job.store(false, std::sync::atomic::Ordering::Release);
            self.show(Screen::new(j.failed(), "Could not start a worker thread."));
        }
    }

    fn run_job(&self, j: Job) -> Result<Screen, String> {
        match j {
            Job::Install => self.install(false),
            Job::Update => self.install(true),
            Job::Start => self.start(),
            Job::Remove => self.remove(),
            Job::AutostartOn => self.autostart_on(),
            Job::AutostartOff => self.autostart_off(),
        }
    }

    /// Install (or, with `only_newer`, update to) the latest published release.
    fn install(&self, only_newer: bool) -> Result<Screen, String> {
        self.show(Screen::new("Looking for the latest release...", "Wi-Fi must be on."));
        let base = self.feed.clone().ok_or("This Launcher build has no release address.")?;
        let key = self.key.ok_or("This Launcher build has no release key.")?;
        let mut net = (self.net)();
        let body = net.get(&format!("{base}update.json"), feed::MAX_FEED)?;
        let sig = net.get(&format!("{base}update.json.sig"), 1024)?;
        let m = feed::verified(&body, &sig, &key)?;
        let installed = self.installed();
        if let Installed::Release(cur) = &installed {
            if version::newer(cur, &m.version) {
                return Ok(Screen::new(format!("Live OS {cur} is newer than the latest release"), format!("The latest release is {}: nothing changed.", m.version)));
            }
            if only_newer && !version::newer(&m.version, cur) {
                return Ok(Screen::new(format!("Live OS {cur} is up to date"), format!("The latest release is {}.", m.version)));
            }
        }
        let layout = self.layout();
        layout.clear_staged();
        let file = layout.download_dir().join(&m.file);
        let v = m.version.clone();
        let mut last = 255u8;
        let downloaded = net.download(&m, &file, &mut |p| {
            if p / 5 != last / 5 {
                last = p;
                self.show(Screen::new(format!("Downloading Live OS {v}: {p}%"), format!("{} MB. Keep the MPC on.", m.size.div_ceil(1_000_000))));
            }
        });
        if let Err(e) = downloaded {
            layout.clear_staged();
            return Err(e);
        }
        self.show(Screen::new(format!("Checking Live OS {v}..."), "Keep the MPC on."));
        let staged = stage::unpack(&file, &m, &layout);
        let _ = std::fs::remove_dir_all(layout.download_dir());
        let staged = staged.inspect_err(|_| layout.clear_staged())?;
        self.show(Screen::new(format!("Installing Live OS {v}..."), "Keep the MPC on."));
        let log = layout.dir().join("launcher-install.log");
        // Over an installed Live OS, the package's own live-update.sh keeps the installed version
        // first and puts it back if install.sh stops (and live-start.sh does after a power cut).
        let updater = staged.join("live/live-update.sh");
        let script = if installed != Installed::None && updater.is_file() {
            format!("sh {} install {}", quote(&updater), quote(&staged))
        } else {
            format!("sh {}", quote(&staged.join("install.sh")))
        };
        let ran = self.sys.run(&script, &log);
        layout.clear_staged();
        ran.map_err(|e| format!("install.sh: {e}"))?;
        // install.sh succeeds on an MPC OS Live OS was not tested on, and only warns: say it now,
        // not after the player has saved and pressed START.
        let live = self.root.join("live");
        if live.join("stock-check.sh").is_file() {
            let check = format!("sh {} {}", quote(&live.join("stock-check.sh")), quote(&live.join("stock-firmware")));
            if let Err(e) = self.sys.run(&check, &layout.dir().join("launcher-stock-check.log")) {
                return Ok(Screen::new(format!("Live OS {v} is installed, but will not start here"), e));
            }
        }
        Ok(installed_screen(&m))
    }

    fn start(&self) -> Result<Screen, String> {
        self.show(Screen::new("Starting Live OS...", "The MPC app closes in a moment."));
        std::fs::create_dir_all(&self.run_dir).map_err(|e| format!("{}: {e}", self.run_dir.display()))?;
        let log = self.run_dir.join("start.log");
        let rc = self.run_dir.join("start.rc");
        let _ = std::fs::remove_file(&rc);
        let script = format!(
            "sh {} > {} 2>&1; echo $? > {}",
            quote(&self.root.join("live/live-start.sh")),
            quote(&log),
            quote(&rc)
        );
        self.sys.detach("live-launcher-start", &script)?;
        // When it works, the MPC app (and this plugin) stops within seconds. Still here: say why.
        let t = Instant::now();
        while t.elapsed() < START_WAIT {
            if let Some(code) = std::fs::read_to_string(&rc).ok().filter(|c| !c.trim().is_empty()) {
                if code.trim() != "0" {
                    return Err(last_line(&log).unwrap_or_else(|| format!("live-start.sh ended with {}", code.trim())));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if t.elapsed() >= START_WAIT {
            let why = last_line(&log).unwrap_or_else(|| "no word from live-start.sh".into());
            return Ok(Screen::new("Live OS is still starting", why));
        }
        Ok(self.resting())
    }

    fn remove(&self) -> Result<Screen, String> {
        self.show(Screen::new("Removing Live OS...", "Your sounds and setlists stay on the MPC."));
        let log = self.run_dir.join("remove.log");
        std::fs::create_dir_all(&self.run_dir).map_err(|e| format!("{}: {e}", self.run_dir.display()))?;
        let uninstall = self.root.join("live/uninstall.sh");
        if !uninstall.is_file() {
            return Err("This Live OS has no uninstall.sh: remove it by hand.".into());
        }
        self.sys.run(&format!("sh {}", quote(&uninstall)), &log).map_err(|e| format!("uninstall.sh: {e}"))?;
        self.remove_hook()?;
        Ok(Screen::new("Live OS is removed", "Your sounds and setlists stay in mpc-live-os."))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Install,
    Update,
    Start,
    Remove,
    AutostartOn,
    AutostartOff,
}

impl Job {
    fn failed(self) -> &'static str {
        match self {
            Job::Install => "Install did not work",
            Job::Update => "Update did not work",
            Job::Start => "Live OS did not start",
            Job::Remove => "Remove did not work",
            Job::AutostartOn | Job::AutostartOff => "AUTOSTART did not change",
        }
    }
}

fn installed_screen(m: &Manifest) -> Screen {
    Screen::new(format!("Live OS {} is installed", m.version), "START closes the MPC app. Save your project first.")
}

/// A path for `sh`, in single quotes.
pub fn quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', r"'\''"))
}

/// The last line with text in a log.
pub fn last_line(log: &Path) -> Option<String> {
    let text = std::fs::read_to_string(log).ok()?;
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).map(str::to_string)
}

/// The commands on the MPC. Children get a clean environment: the MPC app runs with add-ins in
/// LD_PRELOAD, which must not reach the shell scripts.
pub struct Shell;

const PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

impl Sys for Shell {
    fn run(&self, script: &str, log: &Path) -> Result<(), String> {
        use std::process::{Command, Stdio};
        if let Some(d) = log.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        // The exit code goes to a file too: if the host process ignores SIGCHLD, waiting for the
        // child fails although it ran.
        let rc = log.with_extension("rc");
        let _ = std::fs::remove_file(&rc);
        let full = format!("{script} > {} 2>&1; echo $? > {}", quote(log), quote(&rc));
        let status = Command::new("/bin/sh")
            .arg("-c")
            .arg(&full)
            .env_clear()
            .env("PATH", PATH)
            .env("HOME", "/root")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let code = std::fs::read_to_string(&rc).ok().map(|c| c.trim().to_string());
        let _ = std::fs::remove_file(&rc);
        match (code.as_deref(), status) {
            (Some("0"), _) => Ok(()),
            (Some(c), _) => Err(last_line(log).unwrap_or_else(|| format!("ended with {c}"))),
            (None, Err(e)) => Err(format!("could not run ({e})")),
            (None, Ok(s)) => Err(last_line(log).unwrap_or_else(|| format!("ended with {s}"))),
        }
    }

    fn detach(&self, unit: &str, script: &str) -> Result<(), String> {
        use std::process::{Command, Stdio};
        // A unit of the same name left from a run that failed would refuse the name.
        let _ = Command::new("systemctl").args(["reset-failed", unit]).env_clear().env("PATH", PATH).stdout(Stdio::null()).stderr(Stdio::null()).status();
        let status = Command::new("systemd-run")
            .args(["--quiet", "--collect", &format!("--unit={unit}"), "/bin/sh", "-c", script])
            .env_clear()
            .env("PATH", PATH)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("systemd-run ended with {s}")),
            // The child may have run although waiting failed (SIGCHLD ignored): Start then
            // finds out from the log.
            Err(e) if e.raw_os_error() == Some(10) => Ok(()), // ECHILD
            Err(e) => Err(format!("cannot run systemd-run ({e})")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_on_a_character_with_room_for_the_nul() {
        assert_eq!(fit("  short  "), "short");
        let long = "é".repeat(60);
        let f = fit(&long);
        assert!(f.len() < TEXT_MAX && f.ends_with("..."), "{f}");
    }

    #[test]
    fn paths_are_quoted_for_sh() {
        assert_eq!(quote(Path::new("/storage/VST2 Plugins/x")), "'/storage/VST2 Plugins/x'");
        assert_eq!(quote(Path::new("/a'b")), r"'/a'\''b'");
    }
}
