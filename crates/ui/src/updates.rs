// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Settings > UPDATES: over-the-air updates (crates/update, docs/updates.md).
//!
//! One thread in mpc-ui, at the lowest CPU priority, looks at the signed feed a few minutes after
//! the start and then every six hours (or at once on Check), and downloads and stages a newer
//! version in the background. Nothing is installed until the player presses Update and confirms:
//! then `live-update.sh` runs in its own unit, stops Live OS (the sound stops for about a minute),
//! installs, starts the new version and puts the old one back when it doesn't come up healthy.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use update::state::Last;
use update::{Layout, Manifest, Outcome};

/// First look after the start (Wi-Fi and the set settle first), then every so often.
const FIRST: Duration = Duration::from_secs(3 * 60);
const EVERY: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(30 * 60);
/// Update pressed, and Live OS still runs this long after: live-update.sh stopped before it
/// stopped Live OS (nothing staged, a full disk). The screen stops saying "Updating".
pub const GIVE_UP: Duration = Duration::from_secs(90);

/// What the thread is doing or found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// This unit doesn't update itself: why.
    Off(&'static str),
    Idle,
    Checking,
    Downloading(String, u8),
    UpToDate(String),
    Skipped(String),
    Ready(Manifest),
    Failed(String),
    /// Update was pressed: Live OS is about to stop.
    Installing(String),
}

/// What Settings shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    /// "off", "idle", "busy", "ready", "installing"
    pub state: &'static str,
    pub current: String,
    pub line: String,
    pub version: String,
    pub notes: String,
    pub pct: i32,
    pub auto: bool,
    /// What the last update came to, one line, or "".
    pub last: String,
}

/// Whether this unit can update itself, and why not.
pub fn why_off(current: &str, has_key: bool, has_feed: bool) -> Option<&'static str> {
    if !has_key || !has_feed {
        Some("This build has no release key or update address, so it can't update itself.")
    } else if update::version::parse(current).is_none() {
        Some("Development install: updates are off (only release packages update themselves).")
    } else {
        None
    }
}

fn format_day_time(r: &str) -> String {
    match (r.get(..10), r.get(11..16)) {
        (Some(d), Some(t)) => format!("{d} {t} UTC"),
        _ => r.to_string(),
    }
}

fn day_time(secs: u64) -> String {
    format_day_time(&common::reports::rfc3339(secs))
}

/// The last update, as a line for Settings.
pub fn last_line(l: &Last) -> String {
    let when = if l.at > 0 { format!(" ({})", day_time(l.at)) } else { String::new() };
    match l.result.as_str() {
        "ok" => format!("Updated from {} to {}{when}.", l.from, l.to),
        "rolled-back" => format!("{} did not start, so {} came back{when}.", l.to, l.from),
        "stock" => format!("The update to {} did not start; the MPC app was started instead{when}.", l.to),
        "failed" => format!("The update to {} did not install; nothing changed{when}.", l.to),
        _ => String::new(),
    }
}

pub fn view(phase: &Phase, current: &str, auto: bool, last: Option<&Last>) -> View {
    let mut v = View { current: if current.is_empty() { "development build".into() } else { current.to_string() }, auto, last: last.map(last_line).unwrap_or_default(), ..View::default() };
    let (state, line) = match phase {
        Phase::Off(why) => ("off", why.to_string()),
        Phase::Idle => ("idle", if auto { "Checks for updates by itself while on Wi-Fi.".into() } else { "Automatic checks are off. Press Check now to look.".into() }),
        Phase::Checking => ("busy", "Looking for updates…".into()),
        Phase::Downloading(ver, pct) => {
            v.version = ver.clone();
            v.pct = *pct as i32;
            ("busy", if ver.is_empty() { format!("Downloading the update… {pct} %") } else { format!("Downloading {ver}… {pct} %") })
        }
        Phase::UpToDate(latest) => ("idle", if latest == current { "Up to date.".into() } else { format!("Up to date (newest is {latest}).") }),
        Phase::Skipped(ver) => ("idle", format!("{ver} did not install or start here before. Press Check now to get it again.")),
        Phase::Ready(m) => {
            v.version = m.version.clone();
            v.notes = m.notes.clone();
            ("ready", format!("Live OS {} is downloaded and checked. Update when you're not playing.", m.version))
        }
        Phase::Failed(e) => ("idle", format!("Could not update: {e}")),
        Phase::Installing(ver) => {
            v.version = ver.clone();
            ("installing", format!("Updating to {ver}. The screen goes dark; Live OS is back in about a minute."))
        }
    };
    v.state = state;
    v.line = line;
    v
}

/// The thread's orders: look now (by hand), or the auto setting changed.
pub enum Ask {
    Check,
    Auto(bool),
}

/// Starts the update thread. `on_view` runs on that thread whenever there is news.
pub fn start(root: PathBuf, on_view: impl Fn(View) + Send + 'static) -> mpsc::Sender<Ask> {
    let (tx, rx) = mpsc::channel::<Ask>();
    let spawned = std::thread::Builder::new().name("updates".into()).spawn(move || {
        lowest_priority();
        let layout = Layout::new(&root);
        let current = layout.current();
        let key = update::key::public_key();
        let show = |p: &Phase| on_view(view(p, &current, layout.auto(), layout.last().as_ref()));
        if let Some(why) = why_off(&current, key.is_some(), layout.feed_url().is_some()) {
            show(&Phase::Off(why));
            // Still answer the auto switch, so it shows what was pressed.
            while let Ok(ask) = rx.recv() {
                if let Ask::Auto(on) = ask {
                    let _ = layout.set_auto(on);
                }
                show(&Phase::Off(why));
            }
            return;
        }
        let key = key.unwrap_or_default();
        let mut phase = match layout.pending() {
            Some(m) => Phase::Ready(m),
            None => Phase::Idle,
        };
        show(&phase);
        let mut wait = FIRST;
        loop {
            let by_hand = match rx.recv_timeout(wait) {
                Ok(Ask::Check) => true,
                Ok(Ask::Auto(on)) => {
                    let _ = layout.set_auto(on);
                    show(&phase);
                    if !on {
                        wait = EVERY;
                        continue;
                    }
                    false
                }
                Err(mpsc::RecvTimeoutError::Timeout) => false,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            if !by_hand && !layout.auto() {
                wait = EVERY;
                continue;
            }
            show(&Phase::Checking);
            let mut shown = 255u8;
            let mut progress = |pct: u8| {
                if pct / 5 != shown / 5 || shown == 255 {
                    shown = pct;
                    show(&Phase::Downloading(String::new(), pct));
                }
            };
            let r = update::check(&layout, &current, &key, by_hand, &mut update::Net, &mut progress);
            let (next, again) = match r {
                Ok(Outcome::Ready(m)) => (Phase::Ready(m), EVERY),
                Ok(Outcome::UpToDate { latest }) => (Phase::UpToDate(latest), EVERY),
                Ok(Outcome::Skipped { version }) => (Phase::Skipped(version), EVERY),
                // A package already staged stays offered when a later look fails.
                Err(e) => (layout.pending().map(Phase::Ready).unwrap_or(Phase::Failed(e)), RETRY),
            };
            phase = next;
            wait = again;
            show(&phase);
        }
    });
    if let Err(e) = spawned {
        eprintln!("mpc-ui: no updates thread: {e}");
    }
    tx
}

/// Update pressed and confirmed: runs `live-update.sh apply` in its own unit, from a copy in the
/// run folder (install.sh replaces the one on /storage while it runs). Live OS stops shortly after.
pub fn install(root: &Path, run: &Path) -> Result<String, String> {
    let layout = Layout::new(root);
    let m = layout.pending().ok_or("No update is downloaded.")?;
    let script = run.join("live-update.sh");
    std::fs::create_dir_all(run).map_err(|e| e.to_string())?;
    std::fs::copy(root.join("live/live-update.sh"), &script).map_err(|e| format!("live-update.sh is missing ({e}). Install by hand once."))?;
    let staged = layout.staged();
    let st = std::process::Command::new("systemd-run")
        .args(["--quiet", "--collect", "--unit=mpc-live-update", "/bin/sh"])
        .arg(&script)
        .arg("apply")
        .arg(&staged)
        .status()
        .map_err(|e| format!("cannot start the update ({e})"))?;
    if !st.success() {
        return Err(format!("cannot start the update (systemd-run {st})"));
    }
    Ok(m.version)
}

/// What the screen says when Update was pressed and Live OS kept running (`GIVE_UP`): what
/// live-update.sh wrote, else a plain "it did not start".
pub fn stalled_line(root: &Path) -> String {
    match Layout::new(root).last().map(|l| last_line(&l)) {
        Some(line) if !line.is_empty() => line,
        _ => "The update did not start. Try again, or install by hand.".into(),
    }
}

#[cfg(target_os = "linux")]
fn lowest_priority() {
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
    }
}

#[cfg(not(target_os = "linux"))]
fn lowest_priority() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &str) -> Manifest {
        Manifest { format: 1, version: v.into(), file: "f.tar.gz".into(), url: "https://x".into(), sha256: "0".repeat(64), size: 1, notes: "Faster.".into() }
    }

    #[test]
    fn an_update_that_never_stopped_live_os_says_why() {
        let d = std::env::temp_dir().join(format!("upd-stalled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("update")).unwrap();
        assert!(stalled_line(&d).contains("did not start"));
        std::fs::write(d.join("update/last"), "result=failed\nfrom=0.2.0\nto=0.3.0\nwhy=x\n").unwrap();
        assert!(stalled_line(&d).contains("0.3.0 did not install"), "{}", stalled_line(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_unit_without_a_key_or_a_release_does_not_update() {
        assert!(why_off("0.2.0", false, true).unwrap().contains("no release key"));
        assert!(why_off("0.2.0", true, false).unwrap().contains("update address"));
        assert!(why_off("", true, true).unwrap().contains("Development"));
        assert!(why_off("20261211-996ad8f", true, true).is_some());
        assert_eq!(why_off("0.2.0", true, true), None);
        let v = view(&Phase::Off(why_off("", true, true).unwrap()), "", true, None);
        assert_eq!((v.state, v.current.as_str()), ("off", "development build"));
    }

    #[test]
    fn ready_shows_the_version_and_its_notes() {
        let v = view(&Phase::Ready(m("0.3.0")), "0.2.0", true, None);
        assert_eq!((v.state, v.version.as_str(), v.notes.as_str()), ("ready", "0.3.0", "Faster."));
        assert!(v.line.contains("0.3.0"));
        let v = view(&Phase::Downloading("".into(), 40), "0.2.0", true, None);
        assert_eq!((v.state, v.pct), ("busy", 40));
    }

    #[test]
    fn the_last_update_reads_as_a_sentence() {
        let l = |r: &str| Last { result: r.into(), from: "0.2.0".into(), to: "0.3.0".into(), at: 1_796_893_399, why: String::new() };
        assert_eq!(last_line(&l("ok")), "Updated from 0.2.0 to 0.3.0 (2026-12-10 09:03 UTC).");
        assert!(last_line(&l("rolled-back")).starts_with("0.3.0 did not start, so 0.2.0 came back"));
        assert!(last_line(&l("stock")).contains("MPC app"));
        assert!(last_line(&l("failed")).contains("nothing changed"));
        assert_eq!(last_line(&l("")), "");
        assert_eq!(view(&Phase::Idle, "0.3.0", true, Some(&l("ok"))).last, last_line(&l("ok")));
    }

    #[test]
    fn installing_without_a_staged_update_does_nothing() {
        let d = std::env::temp_dir().join(format!("ui-updates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("live")).unwrap();
        assert_eq!(install(&d, &d.join("run")), Err("No update is downloaded.".into()));
        assert!(!d.join("run/live-update.sh").exists());
    }

    #[test]
    fn malformed_timestamps_do_not_panic() {
        assert_eq!(format_day_time("2026-12-10T09:03:19Z"), "2026-12-10 09:03 UTC");
        assert_eq!(format_day_time(""), "");
        assert_eq!(format_day_time("short"), "short");
        assert_eq!(format_day_time("2026-12-10T09"), "2026-12-10T09");
        // Multi-byte UTF-8 where byte indices 10 / 11 / 16 fall inside a char.
        assert_eq!(format_day_time("éééééééééé"), "éééééééééé");
    }
}
