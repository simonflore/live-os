// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Sends crash reports and feedback from the outbox (common::reports, docs/reporting.md).
//!
//! One thread in mpc-ui, at the lowest CPU priority, wakes every few minutes (or at once when
//! the player presses Send) and posts what waits. Offline it just tries again later, waiting
//! longer each time up to half an hour. Nothing here runs in lived, and the screen never waits
//! on it.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use common::reports::{self, Kind, Report, Unit};

/// How often the thread looks when all went well, and the longest it waits after failures.
const EVERY: Duration = Duration::from_secs(5 * 60);
const FIRST_RETRY: Duration = Duration::from_secs(60);
const MAX_RETRY: Duration = Duration::from_secs(30 * 60);

/// What Settings shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// "none" (this build has nowhere to send), "ask" (not asked yet), "on" or "off".
    pub state: &'static str,
    /// Reports waiting to go out.
    pub waiting: usize,
}

pub fn status(root: &Path) -> Status {
    let state = if reports::dsn(root).is_none() {
        "none"
    } else {
        match reports::consent(root).crashes {
            None => "ask",
            Some(true) => "on",
            Some(false) => "off",
        }
    };
    Status { state, waiting: reports::pending(root).len() }
}

/// The unit as reports describe it: the model, Akai's OS version and the kernel.
pub fn unit() -> Unit {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let os = read("/etc/os-release")
        .lines()
        .find_map(|l| l.strip_prefix("VERSION=").map(|v| v.trim_matches('"').to_string()))
        .unwrap_or_default();
    Unit {
        model: read("/proc/device-tree/model").trim_end_matches(['\0', '\n']).to_string(),
        os,
        kernel: read("/proc/sys/kernel/osrelease").trim().to_string(),
    }
}

/// One POST; the status, or `None` without a connection.
pub fn post(url: &str, auth: &str, body: &str) -> Option<u16> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(30)).build();
    match agent.post(url).set("X-Sentry-Auth", auth).set("Content-Type", "application/x-sentry-envelope").send_string(body) {
        Ok(r) => Some(r.status()),
        Err(ureq::Error::Status(code, _)) => Some(code),
        Err(ureq::Error::Transport(_)) => None,
    }
}

/// Queues the player's feedback. The answer is what Settings says next.
pub fn send_feedback(root: &Path, text: &str) -> Result<(), String> {
    if reports::dsn(root).is_none() {
        return Err("This build has nowhere to send feedback.".into());
    }
    match reports::queue(root, &Report::new(Kind::Feedback, "mpc-ui", text)) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(reports::Dropped::Empty)) => Err("Type something first.".into()),
        Ok(Err(_)) => Err("Too much is waiting to be sent. Connect to Wi-Fi and try again.".into()),
        Err(e) => Err(format!("Could not keep it: {e}")),
    }
}

/// Starts the sending thread. `on_status` runs on that thread after every round; the returned
/// sender wakes it at once (after Send, or after a consent change).
pub fn start(root: PathBuf, on_status: impl Fn(Status, Option<String>) + Send + 'static) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("reports".into()).spawn(move || {
        lowest_priority();
        let unit = unit();
        let mut wait = Duration::from_secs(20); // let the unit settle after a start
        loop {
            match rx.recv_timeout(wait) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            while rx.try_recv().is_ok() {}
            let (sent, retry) = reports::send_pending(&root, &unit, &mut post);
            let note = (sent > 0).then(|| format!("Sent {sent} at {}", clock(reports::now())));
            wait = if retry { (wait * 2).clamp(FIRST_RETRY, MAX_RETRY) } else { EVERY };
            on_status(status(&root), note);
        }
    });
    if let Err(e) = spawned {
        eprintln!("mpc-ui: no reports thread: {e}");
    }
    tx
}

fn format_clock(r: &str) -> String {
    match r.get(11..16) {
        Some(t) => format!("{t} UTC"),
        None => r.to_string(),
    }
}

/// HH:MM in UTC (the unit's clock has no time zone we can trust).
fn clock(secs: u64) -> String {
    format_clock(&reports::rfc3339(secs))
}

#[cfg(target_os = "linux")]
fn lowest_priority() {
    // Per thread on Linux: setpriority on the thread id.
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

    #[test]
    fn settings_shows_none_ask_on_off() {
        let root = std::env::temp_dir().join(format!("liveos-ui-reports-{}", reports::random_hex(4)));
        std::fs::create_dir_all(root.join("live")).unwrap();
        if option_env!("LIVEOS_REPORT_DSN").is_none() {
            assert_eq!(status(&root).state, "none");
            assert!(send_feedback(&root, "hi").is_err(), "nowhere to send: nothing kept");
        }
        std::fs::write(root.join("live/report.dsn"), "https://k@example.invalid/1").unwrap();
        assert_eq!(status(&root).state, "ask");
        reports::set_crashes(&root, false).unwrap();
        assert_eq!(status(&root).state, "off");
        send_feedback(&root, "the drawbars feel great").unwrap();
        assert_eq!(status(&root), Status { state: "off", waiting: 1 });
        assert!(send_feedback(&root, "  ").is_err());
    }

    #[test]
    fn clock_reads_hours_and_minutes() {
        assert_eq!(clock(1_796_893_399), "09:03 UTC");
    }

    #[test]
    fn malformed_clock_timestamps_do_not_panic() {
        assert_eq!(format_clock("2026-12-10T09:03:19Z"), "09:03 UTC");
        assert_eq!(format_clock(""), "");
        assert_eq!(format_clock("2026-12-10T"), "2026-12-10T");
        assert_eq!(format_clock("éééééééééé"), "éééééééééé");
    }
}
