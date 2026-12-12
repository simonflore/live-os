// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `superd CONFIG [--check] [--stock-cmd CMD]`
//!
//! Runs the config's `[normal]` command and keeps it running: restarts it after a crash, switches
//! to `[safe]` on a crash loop or when the child exits 11, and starts the stock MPC app when the
//! child exits 10 (or safe mode itself crash-loops), and powers the unit off when it exits 12 (the
//! power button, confirmed on the screen). SIGTERM or SIGINT stops the child and ends
//! without starting the stock app. One log line per decision on stderr, which is the journal
//! under systemd. The config's optional `[ui]` (the screen) runs next to the child in both modes
//! and is restarted on its own when it exits (after 1 s, or 5 s when it keeps dying young).

use std::path::Path;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use supervisor::config::{self, Config};
use supervisor::policy::{self, Action, Exit, Mode, Policy};

const USAGE: &str = "usage: superd CONFIG [--check] [--stock-cmd CMD] [--poweroff-cmd CMD]";
const STOCK_CMD: &str = "systemctl start acvs";
/// Seen 2026-12-09: the stock app execs `poweroff` (a link to systemctl) for its clean shutdown;
/// there is no logind on the unit.
const POWEROFF_CMD: &str = "systemctl poweroff";
const POLL: Duration = Duration::from_millis(100);
use policy::TERM_GRACE;
/// What a child that cannot even be spawned counts as: a crash, like the shell's 127.
const SPAWN_FAILED: i32 = 127;

static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: libc::c_int) {
    TERM.store(true, Ordering::SeqCst);
}

fn log(msg: &str) {
    eprintln!("superd: {msg}");
}

fn main() -> ExitCode {
    common::panic::abort_unless_caught(&[]);
    // Before any child starts: lived, engined and their plugin hosts inherit it.
    common::plugin_env::apply();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (mut path, mut check, mut stock_cmd, mut poweroff_cmd) = (None, false, STOCK_CMD.to_string(), POWEROFF_CMD.to_string());
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--check" => check = true,
            "--stock-cmd" => match it.next() {
                Some(c) => stock_cmd = c.clone(),
                None => return usage("--stock-cmd needs a command"),
            },
            "--poweroff-cmd" => match it.next() {
                Some(c) => poweroff_cmd = c.clone(),
                None => return usage("--poweroff-cmd needs a command"),
            },
            _ if a.starts_with("--") => return usage(&format!("unknown option {a}")),
            _ if path.is_none() => path = Some(a.clone()),
            _ => return usage("one config only"),
        }
    }
    let Some(path) = path else { return usage("no config") };
    let cfg = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| config::parse(&t)) {
        Ok(c) => c,
        Err(e) => {
            log(&format!("{path}: {e}"));
            return ExitCode::from(2);
        }
    };
    if check {
        log(&format!("{path}: ok, normal runs {}, safe runs {}", cfg.normal[0], cfg.safe[0]));
        return ExitCode::SUCCESS;
    }
    unsafe {
        libc::signal(libc::SIGTERM, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
    run(&cfg, &stock_cmd, &poweroff_cmd)
}

fn usage(msg: &str) -> ExitCode {
    log(&format!("{msg}\n{USAGE}"));
    ExitCode::from(2)
}

/// The screen: kept running beside the engine, never part of the crash policy.
struct Ui {
    argv: Vec<String>,
    child: Option<Child>,
    started: Instant,
    retry_at: Option<Instant>,
}

impl Ui {
    fn new(argv: Option<Vec<String>>) -> Option<Ui> {
        let mut ui = Ui { argv: argv?, child: None, started: Instant::now(), retry_at: None };
        ui.start();
        Some(ui)
    }

    fn start(&mut self) {
        self.retry_at = None;
        self.started = Instant::now();
        log(&format!("starting the screen: {}", self.argv.join(" ")));
        match Command::new(&self.argv[0]).args(&self.argv[1..]).spawn() {
            Ok(c) => self.child = Some(c),
            Err(e) => {
                log(&format!("cannot start the screen: {e}"));
                self.retry_at = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }

    fn poll(&mut self) {
        if let Some(c) = self.child.as_mut() {
            if let Ok(Some(st)) = c.try_wait() {
                self.child = None;
                let young = self.started.elapsed() < Duration::from_secs(10);
                log(&format!("the screen exited ({st}): restarting it"));
                self.retry_at = Some(Instant::now() + Duration::from_secs(if young { 5 } else { 1 }));
            }
        } else if self.retry_at.is_some_and(|t| Instant::now() >= t) {
            self.start();
        }
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            stop(&mut c);
        }
    }
}

fn run(cfg: &Config, stock_cmd: &str, poweroff_cmd: &str) -> ExitCode {
    // A healthy mark from an earlier run must not vouch for this one.
    let _ = std::fs::remove_file(healthy_file());
    let mut ui = Ui::new(cfg.ui.clone());
    // Akai's kernel panics (and reboots 3 s later) when memory runs out. Seen 9 Dec: the MPC
    // rebooted on a song change. While Live OS runs the kernel stops a process instead, a plugin
    // host first (they come back with their sound); the stock app gets Akai's value back.
    let akai = no_panic_on_oom(Path::new(PANIC_ON_OOM));
    let code = run_engine(cfg, stock_cmd, poweroff_cmd, &mut ui);
    if let Some(u) = ui.as_mut() {
        u.stop();
    }
    if let Some(v) = akai {
        restore_panic_on_oom(Path::new(PANIC_ON_OOM), &v);
    }
    match code {
        Ok(c) => c,
        Err(Then::Stock(cmd)) => to_stock(&cmd),
        Err(Then::PowerOff(cmd)) => run_cmd("powering off", &cmd),
    }
}

const PANIC_ON_OOM: &str = "/proc/sys/vm/panic_on_oom";

fn healthy_file() -> std::path::PathBuf {
    common::reports::run_dir().join(policy::HEALTHY_FILE)
}

/// `policy::healthy`; `LIVEOS_HEALTHY_AFTER_MS` shortens both times (tests only).
fn healthy_now(mode: Mode, engine_up: Duration, has_ui: bool, ui_up: Option<Duration>) -> bool {
    match std::env::var("LIVEOS_HEALTHY_AFTER_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        Some(ms) => policy::healthy_after(mode, engine_up, has_ui, ui_up, Duration::from_millis(ms), Duration::from_millis(ms)),
        None => policy::healthy(mode, engine_up, has_ui, ui_up),
    }
}

/// Says the start is healthy, once (`policy::healthy`): an update waits for this file.
fn mark_healthy() {
    let f = healthy_file();
    let _ = std::fs::create_dir_all(f.parent().unwrap_or(Path::new("/")));
    match std::fs::write(&f, format!("{}\n", std::process::id())) {
        Ok(()) => log("healthy: normal mode and the screen are up"),
        Err(e) => log(&format!("cannot mark the start healthy: {e}")),
    }
}

/// Sets `path` (vm.panic_on_oom) to 0; the value it had, when it was another.
fn no_panic_on_oom(path: &Path) -> Option<String> {
    let was = std::fs::read_to_string(path).ok()?.trim().to_string();
    if was == "0" {
        return None;
    }
    match std::fs::write(path, "0") {
        Ok(()) => {
            log(&format!("panic on out-of-memory off while Live OS runs (was {was})"));
            Some(was)
        }
        Err(e) => {
            log(&format!("panic on out-of-memory stays {was}: {e}"));
            None
        }
    }
}

fn restore_panic_on_oom(path: &Path, was: &str) {
    if let Err(e) = std::fs::write(path, was) {
        log(&format!("panic on out-of-memory not set back to {was}: {e}"));
    }
}

/// What runs once the screen has let go of the panel.
enum Then {
    Stock(String),
    PowerOff(String),
}

/// Err when the stock app should start or the unit power off, after the screen has let go.
fn run_engine(cfg: &Config, stock_cmd: &str, poweroff_cmd: &str, ui: &mut Option<Ui>) -> Result<ExitCode, Then> {
    let mut policy = Policy::new();
    let mut mode = Mode::Normal;
    loop {
        let (exit, pid, hung) = match spawn(cfg.argv(mode), mode, cfg.watchdog.as_ref().map(|(_, f)| f.as_path())) {
            Ok(child) => {
                let pid = child.id();
                match wait(child, mode, ui, cfg.watchdog.as_ref()) {
                    Some((exit, hung)) => (exit, Some(pid), hung),
                    None => {
                        log("stopped");
                        return Ok(ExitCode::SUCCESS);
                    }
                }
            }
            Err(e) => {
                log(&format!("cannot start {}: {e}", cfg.argv(mode)[0]));
                (Exit::Code(SPAWN_FAILED), None, false)
            }
        };
        let action = policy.on_exit(exit, Instant::now());
        if should_report_crash(action, exit) {
            report_crash(&cfg.argv(mode)[0], mode, exit, pid, hung, cfg.watchdog.as_ref().map(|w| w.0));
        }
        log(&format!("{} child exited ({exit:?}): {action:?}", name(mode)));
        match action {
            Action::Stop => return Ok(ExitCode::SUCCESS),
            Action::ToStock => return Err(Then::Stock(stock_cmd.to_string())),
            Action::PowerOff => return Err(Then::PowerOff(poweroff_cmd.to_string())),
            Action::Restart { mode: next, after } => {
                // Any restart takes the healthy mark away (it comes back once the new run has been
                // up long enough): an update that crashes now and then, slower than the crash-loop
                // window, must still be seen as broken by live-update.sh. Safe mode never marks.
                let _ = std::fs::remove_file(healthy_file());
                if next != mode {
                    log(&format!("entering {}", name(next)));
                }
                mode = next;
                if !pause(after) {
                    log("stopped");
                    return Ok(ExitCode::SUCCESS);
                }
            }
        }
    }
}

/// Whether a child's exit is a crash that warrants a crash report: intentional exits (safe mode,
/// stock app, setup-restore restart) are never reported as crashes.
fn should_report_crash(action: Action, exit: Exit) -> bool {
    matches!(action, Action::Restart { .. } | Action::ToStock)
        && !matches!(exit, Exit::Code(policy::EXIT_SAFE_MODE) | Exit::Code(policy::EXIT_TO_STOCK) | Exit::Code(policy::EXIT_RESTART))
}

/// Startup timeout for normal mode's watchdog; `LIVEOS_WATCHDOG_STARTUP_MS` overrides it (tests).
fn startup_limit(limit: Duration) -> Duration {
    let base = match std::env::var("LIVEOS_WATCHDOG_STARTUP_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        Some(ms) => Duration::from_millis(ms),
        None => supervisor::watchdog::STARTUP_LIMIT,
    };
    base.max(limit)
}

/// The engine died (or hung and was killed): a crash report, if the player said yes to them
/// (docs/reporting.md). A child that panicked has queued its own report and left a note; then
/// nothing more is said. Writes one small file; never waits on the network.
fn report_crash(program: &str, mode: Mode, exit: Exit, pid: Option<u32>, hung: bool, limit: Option<Duration>) {
    use common::reports;
    if pid.is_some_and(|p| reports::take_panic(&reports::run_dir(), p).is_some()) {
        return;
    }
    let how = if hung {
        format!("hang: no heartbeat for {} s", limit.unwrap_or_default().as_secs())
    } else {
        match exit {
            Exit::Signal(s) => reports::signal_name(s),
            Exit::Code(SPAWN_FAILED) => "could not start".to_string(),
            Exit::Code(c) => format!("exit {c}"),
        }
    };
    let process = Path::new(program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let r = reports::crash_report(&process, if mode == Mode::Safe { "safe" } else { "normal" }, &how, None);
    match reports::queue(&reports::root(), &r) {
        Ok(Ok(_)) => log(&format!("crash report queued: {process} {how}")),
        Ok(Err(_)) => {}
        Err(e) => log(&format!("crash report not queued: {e}")),
    }
}

fn name(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "normal mode",
        Mode::Safe => "safe mode",
    }
}

fn spawn(argv: &[String], mode: Mode, heartbeat: Option<&Path>) -> std::io::Result<Child> {
    log(&format!("starting {}: {}", name(mode), argv.join(" ")));
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    if let Some(f) = heartbeat {
        // The last child's beats must not arm the watchdog for this one.
        let _ = std::fs::remove_file(f);
        cmd.env(supervisor::watchdog::HEARTBEAT_ENV, f);
    }
    cmd.spawn()
}

/// Waits for the child. `None` when a SIGTERM arrived: the child has been stopped then. The bool
/// says the watchdog killed it for hanging.
fn wait(mut child: Child, mode: Mode, ui: &mut Option<Ui>, watchdog: Option<&(Duration, std::path::PathBuf)>) -> Option<(Exit, bool)> {
    let mut hung = false;
    let spawned = Instant::now();
    let mut said_healthy = healthy_file().exists();
    let mut dog = watchdog.map(|(limit, file)| {
        let w = match mode {
            Mode::Normal => supervisor::watchdog::Watchdog::with_startup(*limit, startup_limit(*limit), spawned),
            Mode::Safe => supervisor::watchdog::Watchdog::new(*limit),
        };
        (w, file)
    });
    loop {
        if let Some(u) = ui.as_mut() {
            u.poll();
        }
        if let Some((dog, file)) = dog.as_mut() {
            if !hung && dog.hung(std::fs::read_to_string(&**file).ok(), Instant::now()) {
                // SIGKILL: a hung child may not answer SIGTERM, and its plugin hosts end with it
                // (they exit when its end of their stdin pipe closes). The exit counts as a crash.
                let limit = watchdog.map(|w| w.0).unwrap_or_default();
                if dog.has_beaten() {
                    log(&format!("the engine has not beaten for {:?}: killing it for a restart", limit));
                } else {
                    log(&format!("the engine has not beaten within startup {:?}: killing it for a restart", startup_limit(limit)));
                }
                let _ = child.kill();
                let _ = std::fs::remove_file(&**file);
                hung = true;
            }
        }
        if !said_healthy && !hung && dog.as_ref().is_none_or(|(d, _)| d.has_beaten()) {
            let ui_up = ui.as_ref().and_then(|u| u.child.as_ref().map(|_| u.started.elapsed()));
            if healthy_now(mode, spawned.elapsed(), ui.is_some(), ui_up) {
                mark_healthy();
                said_healthy = true;
            }
        }
        if TERM.load(Ordering::SeqCst) {
            stop(&mut child);
            return None;
        }
        match child.try_wait() {
            Ok(Some(st)) => {
                let exit = match (st.code(), st.signal()) {
                    (Some(c), _) => Exit::Code(c),
                    (None, Some(s)) => Exit::Signal(s),
                    (None, None) => Exit::Code(-1),
                };
                return Some((exit, hung));
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => {
                log(&format!("waiting for the child: {e}"));
                stop(&mut child);
                return Some((Exit::Code(-1), hung));
            }
        }
    }
}

/// SIGTERM, then SIGKILL after the grace period; always reaps.
fn stop(child: &mut Child) {
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let t0 = Instant::now();
    while t0.elapsed() < TERM_GRACE {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    log("child ignored SIGTERM: killing it");
    let _ = child.kill();
    let _ = child.wait();
}

/// Sleeps, unless a SIGTERM arrives first. Returns false then.
fn pause(d: Duration) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < d {
        if TERM.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20).min(d));
    }
    !TERM.load(Ordering::SeqCst)
}

fn to_stock(cmd: &str) -> ExitCode {
    run_cmd("back to the stock app", cmd)
}

fn run_cmd(what: &str, cmd: &str) -> ExitCode {
    log(&format!("{what}: {cmd}"));
    match Command::new("/bin/sh").arg("-c").arg(cmd).status() {
        Ok(st) if st.success() => ExitCode::SUCCESS,
        Ok(st) => {
            log(&format!("'{cmd}' failed: {st}"));
            ExitCode::from(1)
        }
        Err(e) => {
            log(&format!("cannot run '{cmd}': {e}"));
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn panic_on_oom_goes_off_and_comes_back() {
        let p = std::env::temp_dir().join(format!("superd-oom-{}", std::process::id()));
        std::fs::write(&p, "1\n").unwrap();
        let was = super::no_panic_on_oom(&p);
        assert_eq!(was.as_deref(), Some("1"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "0");
        super::restore_panic_on_oom(&p, was.as_deref().unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "1");
        assert_eq!(super::no_panic_on_oom(&p.with_extension("none")), None);
        std::fs::write(&p, "0").unwrap();
        assert_eq!(super::no_panic_on_oom(&p), None, "already off: nothing to give back");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn intentional_exit_codes_do_not_report_crashes() {
        use super::should_report_crash;
        use supervisor::policy::{self, Action, Exit, Mode};
        use std::time::Duration;

        let restart = Action::Restart { mode: Mode::Normal, after: Duration::ZERO };
        assert!(!should_report_crash(restart, Exit::Code(policy::EXIT_RESTART)));
        assert!(!should_report_crash(Action::Restart { mode: Mode::Safe, after: Duration::ZERO }, Exit::Code(policy::EXIT_SAFE_MODE)));
        assert!(!should_report_crash(Action::ToStock, Exit::Code(policy::EXIT_TO_STOCK)));
        assert!(!should_report_crash(Action::Stop, Exit::Code(policy::EXIT_STOPPED)));
        assert!(!should_report_crash(Action::PowerOff, Exit::Code(policy::EXIT_POWER_OFF)));
        assert!(should_report_crash(Action::Restart { mode: Mode::Normal, after: policy::RESTART_DELAY }, Exit::Code(1)));
        assert!(should_report_crash(Action::Restart { mode: Mode::Normal, after: policy::RESTART_DELAY }, Exit::Signal(9)));
        assert!(should_report_crash(Action::ToStock, Exit::Code(1)));
    }
}
