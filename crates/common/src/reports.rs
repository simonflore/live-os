// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Crash reports and feedback from a tester's unit (2026-12-10, docs/reporting.md).
//!
//! Three kinds of report wait in an outbox on /storage until the unit is online: a crash (superd
//! saw its engine die), a panic (a thread's panic, caught or not) and feedback (text the player
//! typed in Settings and sent). Crashes and panics are only queued after the player said yes on
//! the consent screen; feedback is queued when the player presses Send, which is its own consent.
//!
//! Nothing here touches the network: `mpc-ui` sends what waits (crates/ui/src/reporting.rs). This
//! module writes small JSON files and builds the request; it never runs on the audio thread except
//! in the panic hook of a process that is about to abort anyway.
//!
//! What a report holds, and nothing else: the kind, the time, the process and thread, the mode
//! (normal or safe), what happened (a signal, an exit code, the panic message, or the feedback
//! text), where (a panic's file and line), the Live OS version, and a random unit id the player
//! can reset. The sender adds the unit's model and OS version. No setlists, sounds, songs,
//! presets, Wi-Fi details, file paths of the player's own things, or IP address (the Sentry
//! project is set to drop IPs).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Where Live OS lives on the unit. `LIVEOS_ROOT` moves it (tests, the simulator).
pub const ROOT: &str = "/storage/mpc-live-os";
/// Where a process about to abort leaves its panic for superd: tmpfs, gone on a reboot.
pub const RUN: &str = "/run/mpc-live";
/// Reports kept waiting at most; past it new crashes are dropped (feedback still fits up to
/// `MAX_FILES + FEEDBACK_EXTRA`).
pub const MAX_FILES: usize = 50;
pub const FEEDBACK_EXTRA: usize = 50;
/// Crash and panic reports queued per rolling day at most, sent or not, so a crash loop
/// overnight doesn't send hundreds.
pub const MAX_CRASHES_PER_DAY: usize = 10;
/// Text kept: a panic message, a feedback text.
pub const MAX_PANIC_TEXT: usize = 1000;
pub const MAX_FEEDBACK_TEXT: usize = 4000;
const DAY: u64 = 24 * 3600;
/// Lines kept in `sent.log`.
const SENT_LINES: usize = 200;

pub fn root() -> PathBuf {
    std::env::var_os("LIVEOS_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(ROOT))
}

pub fn run_dir() -> PathBuf {
    std::env::var_os("LIVEOS_RUN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(RUN))
}

pub fn outbox(root: &Path) -> PathBuf {
    root.join("outbox")
}

fn consent_path(root: &Path) -> PathBuf {
    root.join("live/reporting.json")
}

fn sent_log(root: &Path) -> PathBuf {
    outbox(root).join("sent.log")
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The Live OS version a report names: the crate version and, in a release build, the commit.
pub fn version() -> String {
    match option_env!("LIVEOS_COMMIT") {
        Some(c) if !c.is_empty() => format!("{}+{}", env!("CARGO_PKG_VERSION"), c),
        _ => env!("CARGO_PKG_VERSION").to_string(),
    }
}

// ------------------------------------------------------------------ consent

/// The player's answer, kept in `live/reporting.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    /// Send crash reports: `None` not asked yet, then the player's answer.
    #[serde(default)]
    pub crashes: Option<bool>,
    /// A random id, so reports from one unit group together. Not tied to anything; Settings
    /// can make a new one.
    #[serde(default)]
    pub unit: String,
}

pub fn consent(root: &Path) -> Consent {
    std::fs::read_to_string(consent_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Saves the player's answer, making the unit id on the first save.
pub fn set_crashes(root: &Path, on: bool) -> std::io::Result<Consent> {
    let mut c = consent(root);
    c.crashes = Some(on);
    if c.unit.is_empty() {
        c.unit = random_hex(16);
    }
    save_consent(root, &c)?;
    if !on {
        // Withdrawn: what waits from before goes too. Feedback stays, the player sent it.
        for (p, r) in pending(root) {
            if r.kind != Kind::Feedback {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    Ok(c)
}

/// A new unit id: reports from now on no longer group with the earlier ones.
pub fn new_unit(root: &Path) -> std::io::Result<Consent> {
    let mut c = consent(root);
    c.unit = random_hex(16);
    save_consent(root, &c)?;
    Ok(c)
}

fn save_consent(root: &Path, c: &Consent) -> std::io::Result<()> {
    write_atomic(&consent_path(root), serde_json::to_string_pretty(c).unwrap_or_default().as_bytes())
}

/// The unit id to send under, made (and saved) if missing: feedback before any consent answer.
fn unit_id(root: &Path) -> String {
    let mut c = consent(root);
    if c.unit.is_empty() {
        c.unit = random_hex(16);
        let _ = save_consent(root, &c);
    }
    c.unit
}

// ------------------------------------------------------------------ reports

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Crash,
    Panic,
    Feedback,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Crash => "crash",
            Kind::Panic => "panic",
            Kind::Feedback => "feedback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub kind: Kind,
    /// Unix seconds.
    pub at: u64,
    /// `lived`, `mpc-ui`, `vsthost`, … (feedback: `mpc-ui`).
    pub process: String,
    /// The panicking thread, if a panic.
    #[serde(default)]
    pub thread: String,
    /// `normal` or `safe` (superd's mode), or empty when not known.
    #[serde(default)]
    pub mode: String,
    /// What happened: `SIGSEGV`, `exit 101`, `no heartbeat for 5 s`, the panic message, or the
    /// feedback text.
    pub what: String,
    /// A panic's `file:line`.
    #[serde(default)]
    pub place: String,
    /// The plugin a plugin host ran (its file name, no folder).
    #[serde(default)]
    pub plugin: String,
    /// The process caught the panic and kept going (lived's brain).
    #[serde(default)]
    pub handled: bool,
    pub version: String,
}

impl Report {
    pub fn new(kind: Kind, process: &str, what: &str) -> Report {
        let max = if kind == Kind::Feedback { MAX_FEEDBACK_TEXT } else { MAX_PANIC_TEXT };
        Report {
            kind,
            at: now(),
            process: process.to_string(),
            thread: String::new(),
            mode: String::new(),
            what: clip(what.trim(), max),
            place: String::new(),
            plugin: String::new(),
            handled: false,
            version: version(),
        }
    }

    /// Two reports of the same fault: one is enough in the outbox.
    fn same_fault(&self, o: &Report) -> bool {
        self.kind == o.kind && self.process == o.process && self.what == o.what && self.place == o.place && self.plugin == o.plugin
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Why a report was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Crash reports are off, or not asked yet.
    NoConsent,
    /// The same fault already waits.
    Duplicate,
    /// Too many today, or the outbox is full.
    TooMany,
    /// Feedback with no text.
    Empty,
    /// This build has nowhere to send (no DSN): nothing is kept.
    NoDsn,
}

/// Puts a report in the outbox. Crashes and panics only with the player's yes, and nothing at
/// all in a build with nowhere to send it (docs/reporting.md).
pub fn queue(root: &Path, r: &Report) -> Result<Result<PathBuf, Dropped>, std::io::Error> {
    if dsn(root).is_none() {
        return Ok(Err(Dropped::NoDsn));
    }
    if r.kind == Kind::Feedback {
        if r.what.is_empty() {
            return Ok(Err(Dropped::Empty));
        }
    } else if consent(root).crashes != Some(true) {
        return Ok(Err(Dropped::NoConsent));
    }
    let waiting = pending(root);
    let limit = if r.kind == Kind::Feedback { MAX_FILES + FEEDBACK_EXTRA } else { MAX_FILES };
    if waiting.len() >= limit {
        return Ok(Err(Dropped::TooMany));
    }
    if r.kind != Kind::Feedback {
        if waiting.iter().any(|(_, w)| w.same_fault(r)) {
            return Ok(Err(Dropped::Duplicate));
        }
        let since = r.at.saturating_sub(DAY);
        let queued = waiting.iter().filter(|(_, w)| w.kind != Kind::Feedback && w.at >= since && w.at <= r.at).count();
        if queued + sent_crashes_between(root, since, r.at) >= MAX_CRASHES_PER_DAY {
            return Ok(Err(Dropped::TooMany));
        }
    }
    let dir = outbox(root);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}-{}-{}.json", r.at, random_hex(4), r.kind.name()));
    write_atomic(&path, serde_json::to_string(r).unwrap_or_default().as_bytes())?;
    Ok(Ok(path))
}

/// What waits, oldest first. Files that don't read as a report are skipped (and left alone).
pub fn pending(root: &Path) -> Vec<(PathBuf, Report)> {
    let mut v: Vec<(PathBuf, Report)> = std::fs::read_dir(outbox(root))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .filter_map(|p| Some((p.clone(), serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?)))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.1.at.cmp(&b.1.at).then_with(|| a.0.cmp(&b.0)));
    v
}

/// A report went out: its file goes, a line in `sent.log` stays (for the daily cap).
pub fn mark_sent(root: &Path, path: &Path, r: &Report) {
    let _ = std::fs::remove_file(path);
    let log = sent_log(root);
    let mut lines: Vec<String> = std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_owned).collect();
    lines.push(format!("{} {}", r.at, r.kind.name()));
    let start = lines.len().saturating_sub(SENT_LINES);
    let _ = write_atomic(&log, (lines[start..].join("\n") + "\n").as_bytes());
}

fn sent_crashes_between(root: &Path, since: u64, until: u64) -> usize {
    std::fs::read_to_string(sent_log(root))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(at, kind)| *kind != "feedback" && at.parse::<u64>().is_ok_and(|a| a >= since && a <= until))
        .count()
}

// ------------------------------------------------------------------ panics handed to superd

/// A process about to abort leaves its panic here for superd, which reports it with the crash.
pub fn panic_note(run: &Path, pid: u32) -> PathBuf {
    run.join(format!("panic-{pid}.json"))
}

pub fn leave_panic(run: &Path, pid: u32, r: &Report) {
    let _ = write_atomic(&panic_note(run, pid), serde_json::to_string(r).unwrap_or_default().as_bytes());
}

/// The panic a child left before it died, if any (the note is removed).
pub fn take_panic(run: &Path, pid: u32) -> Option<Report> {
    let p = panic_note(run, pid);
    let r = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str(&t).ok());
    let _ = std::fs::remove_file(p);
    r
}

/// The report superd queues when its child died: the child's own panic if it left one,
/// otherwise how it ended.
pub fn crash_report(process: &str, mode: &str, how: &str, left: Option<Report>) -> Report {
    let mut r = match left {
        Some(mut p) => {
            p.at = now();
            p
        }
        None => Report::new(Kind::Crash, process, how),
    };
    r.process = process.to_string();
    r.mode = mode.to_string();
    r
}

/// A signal's name, as a report shows it.
pub fn signal_name(s: i32) -> String {
    match s {
        4 => "SIGILL".into(),
        6 => "SIGABRT".into(),
        7 => "SIGBUS".into(),
        8 => "SIGFPE".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        15 => "SIGTERM".into(),
        _ => format!("signal {s}"),
    }
}

// ------------------------------------------------------------------ the request

/// Where reports go: a Sentry DSN (`https://KEY@HOST/PROJECT`). The key only lets a client add
/// events to that one project; Sentry means it to ship inside apps. It is still not in the
/// repository: a release build gets it from `LIVEOS_REPORT_DSN`, or the unit from
/// `live/report.dsn`. Without either, reporting is off and Settings says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dsn {
    pub key: String,
    /// `https://host[:port]`.
    pub base: String,
    pub project: String,
}

impl Dsn {
    pub fn parse(s: &str) -> Option<Dsn> {
        let s = s.trim();
        let (scheme, rest) = s.split_once("://")?;
        if scheme != "https" && scheme != "http" {
            return None;
        }
        let (key, rest) = rest.split_once('@')?;
        let key = key.split(':').next()?;
        let (host, path) = rest.split_once('/')?;
        let project = path.trim_end_matches('/').rsplit('/').next()?;
        if key.is_empty() || host.is_empty() || project.is_empty() || !project.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        // A DSN with a path before the project id (self-hosted under a prefix).
        let prefix = path.trim_end_matches('/').rsplit_once('/').map(|(p, _)| format!("/{p}")).unwrap_or_default();
        Some(Dsn { key: key.into(), base: format!("{scheme}://{host}{prefix}"), project: project.into() })
    }

    pub fn url(&self) -> String {
        format!("{}/api/{}/envelope/", self.base, self.project)
    }

    pub fn auth(&self) -> String {
        format!("Sentry sentry_version=7, sentry_key={}, sentry_client=liveos/{}", self.key, env!("CARGO_PKG_VERSION"))
    }
}

/// The DSN this unit sends to: `live/report.dsn` first, then the one built in.
pub fn dsn(root: &Path) -> Option<Dsn> {
    if let Ok(t) = std::fs::read_to_string(root.join("live/report.dsn")) {
        return Dsn::parse(&t);
    }
    option_env!("LIVEOS_REPORT_DSN").and_then(Dsn::parse)
}

/// The unit, as the sender adds it to every report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unit {
    /// `/proc/device-tree/model`.
    pub model: String,
    /// `/etc/os-release` VERSION (Akai's OS).
    pub os: String,
    pub kernel: String,
}

/// A Sentry envelope for one report: the body to POST to `Dsn::url()` with `Dsn::auth()` as
/// the `X-Sentry-Auth` header.
pub fn envelope(r: &Report, unit_id: &str, u: &Unit) -> String {
    let id = random_hex(16);
    let ts = r.at;
    let mut tags = serde_json::json!({ "process": r.process, "model": u.model, "os": u.os });
    if !r.mode.is_empty() {
        tags["mode"] = r.mode.clone().into();
    }
    let mut ev = serde_json::json!({
        "event_id": id,
        "timestamp": ts,
        "platform": "native",
        "release": format!("live-os@{}", r.version),
        "environment": "tester",
        // Sentry fills server_name from the host name otherwise: leave nothing to fill.
        "server_name": "",
        "user": { "id": unit_id },
        "tags": tags,
        "contexts": {
            "os": { "name": "Akai MPC OS", "version": u.os, "kernel_version": u.kernel },
            "device": { "model": u.model },
        },
    });
    let item = match r.kind {
        Kind::Feedback => {
            ev["level"] = "info".into();
            ev["contexts"]["feedback"] = serde_json::json!({ "message": r.what, "source": "settings" });
            "feedback"
        }
        Kind::Panic | Kind::Crash => {
            ev["level"] = if r.handled { "error" } else { "fatal" }.into();
            let ty = if r.kind == Kind::Panic { "panic".to_string() } else { r.what.split(' ').next().unwrap_or("crash").to_string() };
            let mut ex = serde_json::json!({
                "type": ty,
                "value": r.what,
                "mechanism": { "type": if r.kind == Kind::Panic { "panic" } else { "supervisor" }, "handled": r.handled },
            });
            if !r.place.is_empty() {
                let (file, line) = r.place.rsplit_once(':').map(|(f, l)| (f, l.parse::<u64>().unwrap_or(0))).unwrap_or((&r.place, 0));
                // The file's line part is file:line:col from the panic location; keep file:line.
                let (file, line) = match file.rsplit_once(':') {
                    Some((f, l)) if l.parse::<u64>().is_ok() => (f, l.parse().unwrap_or(line)),
                    _ => (file, line),
                };
                ex["stacktrace"] = serde_json::json!({ "frames": [{ "filename": file, "lineno": line, "in_app": true }] });
            }
            ev["exception"] = serde_json::json!({ "values": [ex] });
            if !r.thread.is_empty() {
                ev["tags"]["thread"] = r.thread.clone().into();
            }
            if !r.plugin.is_empty() {
                ev["tags"]["plugin"] = r.plugin.clone().into();
            }
            // One issue per process and fault, whatever the message's numbers say.
            ev["fingerprint"] = serde_json::json!([r.process, r.kind.name(), r.plugin, if r.place.is_empty() { &r.what } else { &r.place }]);
            "event"
        }
    };
    let payload = ev.to_string();
    let head = serde_json::json!({ "event_id": id, "sent_at": rfc3339(now()) });
    let item_head = serde_json::json!({ "type": item, "length": payload.len() });
    format!("{head}\n{item_head}\n{payload}\n")
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn rfc3339(secs: u64) -> String {
    let (days, rem) = (secs / 86400, secs % 86400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// What the sender does with an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Taken: drop it from the outbox.
    Sent,
    /// Refused for good (bad request, too large): drop it, don't retry.
    Refused,
    /// Try later (offline, rate limited, server trouble): stop for now.
    Later,
}

pub fn answer(status: Option<u16>) -> Answer {
    match status {
        Some(200..=299) => Answer::Sent,
        Some(429) | Some(500..=599) | None => Answer::Later,
        // 401/403: a revoked key; keep the reports, a new build or report.dsn may fix it.
        Some(401) | Some(403) => Answer::Later,
        Some(400..=499) => Answer::Refused,
        // Anything else is no real answer (curl's 000, a proxy's odd code): keep it, try later.
        Some(_) => Answer::Later,
    }
}

/// A server that is down, or a key that is revoked, answers every report alike; a report the
/// server chokes on is one alone. After this many "later" answers in a row the round stops.
const LATER_IN_A_ROW: usize = 3;

/// Sends what waits, oldest first. `post` does the HTTP and gives the status (`None` = no
/// connection). Without a connection, or rate limited (429), the round stops at once. A report
/// the server answers with an error (5xx, 401, 403) is kept and the next one is tried, so one
/// report the server keeps refusing does not hold back every later one, feedback too; the round
/// stops after `LATER_IN_A_ROW` such answers in a row. Returns how many went out and whether to
/// retry.
pub fn send_pending(root: &Path, unit: &Unit, post: &mut dyn FnMut(&str, &str, &str) -> Option<u16>) -> (usize, bool) {
    let Some(dsn) = dsn(root) else { return (0, false) };
    let consent = consent(root);
    let (mut sent, mut retry, mut later) = (0, false, 0);
    for (path, r) in pending(root) {
        if r.kind != Kind::Feedback && consent.crashes != Some(true) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let body = envelope(&r, &unit_id(root), unit);
        let status = post(&dsn.url(), &dsn.auth(), &body);
        match answer(status) {
            Answer::Sent => {
                mark_sent(root, &path, &r);
                sent += 1;
                later = 0;
            }
            Answer::Refused => {
                let _ = std::fs::remove_file(&path);
                later = 0;
            }
            Answer::Later => {
                retry = true;
                later += 1;
                if matches!(status, None | Some(429)) || later >= LATER_IN_A_ROW {
                    break;
                }
            }
        }
    }
    (sent, retry)
}

// ------------------------------------------------------------------ small things

static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".tmp.{}.{seq}", std::process::id()));
    let tmp = PathBuf::from(tmp_os);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `n` random bytes as hex, from the kernel.
pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok();
    if !ok {
        // No /dev/urandom (never on the unit or the Mac): time and pid, still unique enough.
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) ^ (std::process::id() as u128) << 64;
        for (i, x) in b.iter_mut().enumerate() {
            *x = (t >> ((i % 16) * 8)) as u8;
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root with somewhere to send to.
    fn tmp(name: &str) -> PathBuf {
        let d = bare(name);
        std::fs::write(d.join("live/report.dsn"), "https://k@example.invalid/1\n").unwrap();
        d
    }

    /// A root without a DSN.
    fn bare(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("liveos-reports-{name}-{}", random_hex(4)));
        std::fs::create_dir_all(d.join("live")).unwrap();
        d
    }

    fn crash(what: &str) -> Report {
        Report::new(Kind::Crash, "lived", what)
    }

    #[test]
    fn nothing_but_feedback_is_queued_before_the_player_says_yes() {
        let root = tmp("consent");
        assert_eq!(queue(&root, &crash("SIGSEGV")).unwrap(), Err(Dropped::NoConsent));
        assert!(queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "the arp is great")).unwrap().is_ok());
        set_crashes(&root, false).unwrap();
        assert_eq!(queue(&root, &crash("SIGSEGV")).unwrap(), Err(Dropped::NoConsent));
        set_crashes(&root, true).unwrap();
        assert!(queue(&root, &crash("SIGSEGV")).unwrap().is_ok());
        assert_eq!(pending(&root).len(), 2);
    }

    #[test]
    fn saying_no_later_drops_waiting_crashes_but_keeps_feedback() {
        let root = tmp("withdraw");
        set_crashes(&root, true).unwrap();
        queue(&root, &crash("SIGSEGV")).unwrap().unwrap();
        queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "hello")).unwrap().unwrap();
        set_crashes(&root, false).unwrap();
        let left = pending(&root);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].1.kind, Kind::Feedback);
    }

    #[test]
    fn the_same_fault_waits_once_and_a_crash_loop_stops_at_the_daily_cap() {
        let root = tmp("caps");
        set_crashes(&root, true).unwrap();
        queue(&root, &crash("SIGSEGV")).unwrap().unwrap();
        assert_eq!(queue(&root, &crash("SIGSEGV")).unwrap(), Err(Dropped::Duplicate));
        for i in 1..MAX_CRASHES_PER_DAY {
            queue(&root, &crash(&format!("exit {i}"))).unwrap().unwrap();
        }
        assert_eq!(queue(&root, &crash("SIGBUS")).unwrap(), Err(Dropped::TooMany));
        // Sent ones still count for the day.
        let all = pending(&root);
        for (p, r) in &all {
            mark_sent(&root, p, r);
        }
        assert_eq!(queue(&root, &crash("SIGILL")).unwrap(), Err(Dropped::TooMany));
        // Feedback is never held back by crashes.
        assert!(queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "still here")).unwrap().is_ok());
    }

    #[test]
    fn long_text_is_clipped_and_empty_feedback_is_not_sent() {
        let root = tmp("clip");
        let r = Report::new(Kind::Feedback, "mpc-ui", &"é".repeat(MAX_FEEDBACK_TEXT));
        assert!(r.what.len() <= MAX_FEEDBACK_TEXT + "…".len());
        assert_eq!(queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "   ")).unwrap(), Err(Dropped::Empty));
    }

    #[test]
    fn a_dsn_reads_into_the_envelope_url_and_key() {
        let d = Dsn::parse("https://abc123@o42.ingest.de.sentry.io/4507").unwrap();
        assert_eq!(d.url(), "https://o42.ingest.de.sentry.io/api/4507/envelope/");
        assert!(d.auth().contains("sentry_key=abc123"));
        let p = Dsn::parse("https://k@sentry.example.com/prefix/7").unwrap();
        assert_eq!(p.url(), "https://sentry.example.com/prefix/api/7/envelope/");
        assert_eq!(Dsn::parse("not a dsn"), None);
        assert_eq!(Dsn::parse("https://host/7"), None, "no key");
        assert_eq!(Dsn::parse("ftp://k@host/7"), None);
    }

    #[test]
    fn an_envelope_holds_the_report_and_nothing_personal() {
        let mut r = Report::new(Kind::Panic, "lived", "index out of bounds: the len is 3 but the index is 7");
        r.place = "crates/live/src/brain.rs:120:9".into();
        r.thread = "brain".into();
        r.handled = true;
        let u = Unit { model: "MPC Key 37 G2".into(), os: "3.10.1".into(), kernel: "5.10".into() };
        let e = envelope(&r, "unit1", &u);
        let lines: Vec<&str> = e.lines().collect();
        assert_eq!(lines.len(), 3);
        let item: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(item["type"], "event");
        assert_eq!(item["length"].as_u64().unwrap() as usize, lines[2].len());
        let ev: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(ev["level"], "error");
        assert_eq!(ev["user"], serde_json::json!({ "id": "unit1" }), "only the random id: no IP, name or email");
        assert_eq!(ev["server_name"], "");
        let f = &ev["exception"]["values"][0]["stacktrace"]["frames"][0];
        assert_eq!(f["filename"], "crates/live/src/brain.rs");
        assert_eq!(f["lineno"], 120);
        assert_eq!(ev["tags"]["thread"], "brain");

        let fb = envelope(&Report::new(Kind::Feedback, "mpc-ui", "love it"), "unit1", &u);
        let fl: Vec<&str> = fb.lines().collect();
        assert_eq!(serde_json::from_str::<serde_json::Value>(fl[1]).unwrap()["type"], "feedback");
        assert_eq!(serde_json::from_str::<serde_json::Value>(fl[2]).unwrap()["contexts"]["feedback"]["message"], "love it");
    }

    #[test]
    fn sending_stops_at_the_first_failure_and_keeps_the_rest() {
        let root = tmp("send");
        std::fs::write(root.join("live/report.dsn"), "https://k@example.invalid/1\n").unwrap();
        set_crashes(&root, true).unwrap();
        queue(&root, &crash("SIGSEGV")).unwrap().unwrap();
        queue(&root, &crash("SIGBUS")).unwrap().unwrap();
        queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "hi")).unwrap().unwrap();
        let mut n = 0;
        let (sent, retry) = send_pending(&root, &Unit::default(), &mut |url, auth, _| {
            assert_eq!(url, "https://example.invalid/api/1/envelope/");
            assert!(auth.contains("sentry_key=k"));
            n += 1;
            if n == 1 { Some(200) } else { None }
        });
        assert_eq!((sent, retry), (1, true));
        assert_eq!(pending(&root).len(), 2);
        // A 400 is dropped for good, the rest go.
        let mut n = 0;
        let (sent, retry) = send_pending(&root, &Unit::default(), &mut |_, _, _| {
            n += 1;
            Some(if n == 1 { 400 } else { 202 })
        });
        assert_eq!((sent, retry), (1, false));
        assert!(pending(&root).is_empty());
    }

    #[test]
    fn one_report_the_server_keeps_refusing_does_not_hold_back_the_later_ones() {
        let root = tmp("stuck");
        std::fs::write(root.join("live/report.dsn"), "https://k@example.invalid/1\n").unwrap();
        set_crashes(&root, true).unwrap();
        queue(&root, &crash("SIGSEGV")).unwrap().unwrap();
        queue(&root, &crash("SIGBUS")).unwrap().unwrap();
        queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "hi")).unwrap().unwrap();
        // The server answers 500 to the oldest report every time, and takes the others.
        for code in [500, 401, 403] {
            let (sent, retry) = send_pending(&root, &Unit::default(), &mut |_, _, body| Some(if body.contains("SIGSEGV") { code } else { 200 }));
            let left = pending(&root);
            assert_eq!((left.len(), left[0].1.what.as_str()), (1, "SIGSEGV"), "after a {code}");
            assert!(retry, "the report that was not taken is tried again later");
            if code == 500 {
                assert_eq!(sent, 2, "the crash and the feedback behind it went out");
                queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "more")).unwrap().unwrap();
            }
        }
        assert_eq!(pending(&root).len(), 1);
        // A server that is down answers every report alike: the round stops after three in a
        // row, and everything is kept.
        for what in ["a", "b", "c", "d"] {
            queue(&root, &crash(what)).unwrap().unwrap();
        }
        let mut posts = 0;
        let (sent, retry) = send_pending(&root, &Unit::default(), &mut |_, _, _| {
            posts += 1;
            Some(503)
        });
        assert_eq!((sent, retry, posts, pending(&root).len()), (0, true, LATER_IN_A_ROW, 5));
        // Rate limited: nothing more is asked in this round.
        let mut posts = 0;
        let (sent, retry) = send_pending(&root, &Unit::default(), &mut |_, _, _| {
            posts += 1;
            Some(429)
        });
        assert_eq!((sent, retry, posts, pending(&root).len()), (0, true, 1, 5));
    }

    #[test]
    fn without_a_dsn_nothing_is_queued_or_sent() {
        if option_env!("LIVEOS_REPORT_DSN").is_some() {
            return; // a release build: the built-in DSN applies
        }
        // docs/reporting.md: a build with nowhere to send keeps nothing, crashes or feedback.
        let root = bare("nodsn");
        set_crashes(&root, true).unwrap();
        assert_eq!(queue(&root, &crash("SIGSEGV")).unwrap(), Err(Dropped::NoDsn));
        assert_eq!(queue(&root, &Report::new(Kind::Feedback, "mpc-ui", "hi")).unwrap(), Err(Dropped::NoDsn));
        assert!(pending(&root).is_empty());
        // What waits from a build that had one is kept, unsent, until one comes back.
        let with = tmp("hadone");
        queue(&with, &Report::new(Kind::Feedback, "mpc-ui", "hi")).unwrap().unwrap();
        std::fs::remove_file(with.join("live/report.dsn")).unwrap();
        let (sent, retry) = send_pending(&with, &Unit::default(), &mut |_, _, _| panic!("no DSN, no request"));
        assert_eq!((sent, retry), (0, false));
        assert_eq!(pending(&with).len(), 1);
    }

    #[test]
    fn superd_reports_the_panic_a_child_left_or_how_it_died() {
        let run = tmp("run");
        let mut p = Report::new(Kind::Panic, "lived", "boom");
        p.place = "a.rs:1:1".into();
        leave_panic(&run, 77, &p);
        let r = crash_report("lived", "normal", "SIGABRT", take_panic(&run, 77));
        assert_eq!((r.kind, r.what.as_str(), r.mode.as_str()), (Kind::Panic, "boom", "normal"));
        assert!(take_panic(&run, 77).is_none(), "the note is used once");
        let r = crash_report("lived", "safe", &signal_name(11), None);
        assert_eq!((r.kind, r.what.as_str()), (Kind::Crash, "SIGSEGV"));
    }

    #[test]
    fn only_a_real_client_error_drops_a_report() {
        assert_eq!(answer(Some(200)), Answer::Sent);
        assert_eq!(answer(Some(400)), Answer::Refused);
        assert_eq!(answer(Some(413)), Answer::Refused);
        for s in [None, Some(0), Some(301), Some(401), Some(403), Some(429), Some(503), Some(999)] {
            assert_eq!(answer(s), Answer::Later, "{s:?}");
        }
    }

    #[test]
    fn rfc3339_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_796_893_399), "2026-12-10T09:03:19Z");
    }

    #[test]
    fn pre_ntp_clock_skew_does_not_count_future_entries_against_daily_cap() {
        let root = tmp("skew");
        set_crashes(&root, true).unwrap();
        // Fill the daily cap at a synced 2026 timestamp and mark them sent.
        let future_ts = 1_797_000_000u64;
        for i in 0..MAX_CRASHES_PER_DAY {
            let mut r = crash(&format!("future-{i}"));
            r.at = future_ts;
            let p = queue(&root, &r).unwrap().unwrap();
            mark_sent(&root, &p, &r);
        }
        // Now boot before NTP syncs (clock at 1970 + 100s): new crash must NOT be dropped.
        let mut early = crash("early-boot");
        early.at = 100;
        assert!(queue(&root, &early).unwrap().is_ok(), "future-dated sent entries must not block pre-NTP crash");
    }

    #[test]
    fn leave_panic_creates_missing_parent_dir_atomically() {
        let run = bare("missing-run").join("nested/run");
        assert!(!run.exists());
        let p = Report::new(Kind::Panic, "lived", "boom");
        leave_panic(&run, 123, &p);
        let got = take_panic(&run, 123).expect("panic note written");
        assert_eq!(got.what, "boom");
    }
}
