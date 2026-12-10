// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Runs one `vsthost` process per plugin instance and keeps it alive.
//!
//! Everything here runs on the manager thread: spawning, killing, waiting and file I/O. The audio
//! thread only ever touches the `EngineSide` that `add` hands out.
//!
//! `tick` restarts a slot when
//! - its child exited (`waitpid` WNOHANG), whatever the code: a load failure (exit 2) included;
//! - it did not reach `Running` within `Timeouts::load` of its spawn (the load hangs). Running
//!   needs no engine activity, so a slow engine start does not trip it;
//! - it stalled: armed (below), the state is `Running`, and `misses_in_row` has grown by at least
//!   `Timeouts::stall_ms` worth of periods (`ceil(stall_ms / 1000 * 44100 / block)`) since arming;
//! - it took a job but published nothing for `Timeouts::first_block` (a hang inside the very
//!   first process call).
//!
//! Arming: the stall rule applies once the timing ring's `ns_head` moves past its value at spawn.
//! The old host is reaped before the spawn, so only the new host can move it, and late results
//! move it too. The misses that piled up before that first result (a slow first block) are not
//! counted: the rule counts from the `misses_in_row` seen at arming, and from 0 once a Ready has
//! reset it below that. "Took a job" is `taken_seq` moving off `TAKEN_NONE`, which the manager
//! writes before every spawn.
//!
//! A restart is: `SIGKILL` the old pid, reap it (blocking), `generation += 1`,
//! `misses_in_row = 0`, `state = Starting`, then spawn with the stored spec. The kill and reap
//! come first because the generation does not stop an old host from taking jobs; two live hosts
//! never share a slot. The third automatic restart within `LOOP_WINDOW` sets `Stopped` instead
//! and spawns nothing, and so does a second load timeout in a row (a host reaching `Running`
//! resets that count). `restart(slot)` clears both.

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hostlink::region::RING_LEN;
use hostlink::spec::HostSpec;
use hostlink::{EngineSide, HostState, Region, SlotId, Wake};
use vst2::PluginState;

/// How long the manager waits before it calls a host dead.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Timeouts {
    pub load: Duration,
    pub first_block: Duration,
    /// Misses in a row covering this many milliseconds make a stall.
    pub stall_ms: u32,
}

impl Default for Timeouts {
    fn default() -> Timeouts {
        Timeouts { load: Duration::from_secs(20), first_block: Duration::from_secs(2), stall_ms: 50 }
    }
}
/// The third automatic restart within this window stops the slot.
pub const LOOP_WINDOW: Duration = Duration::from_secs(30);
/// Automatic restarts allowed within `LOOP_WINDOW`; the next one stops the slot.
const LOOP_RESTARTS: usize = 2;
/// Load timeouts in a row that stop the slot.
const LOAD_TIMEOUTS: u32 = 2;
/// Written to `taken_seq` before a spawn: the new host has taken no job yet.
const TAKEN_NONE: u64 = u64::MAX;
const SAMPLE_RATE: f64 = 44100.0;

/// One slot's load, from the host's process-time ring (its last `RING_LEN` calls).
#[derive(Clone, Debug, PartialEq)]
pub struct HostLoad {
    pub slot: SlotId,
    pub state: HostState,
    /// Longest process call in the ring.
    pub peak_us: u64,
    /// 99th percentile process call in the ring.
    pub p99_us: u64,
    /// Calls in the ring that took longer than one period (each of those is a likely miss).
    pub misses: u64,
    /// Restarts since `add`: automatic ones (the one that stopped the slot included) and manual.
    pub restarts: u32,
}

/// What `check` found for a slot.
enum Verdict {
    Fine,
    /// Exited, stalled, or hung in its first process call: restart.
    Dead,
    /// Not `Running` within `Timeouts::load`.
    LoadTimeout,
}

struct Managed {
    id: SlotId,
    region: Arc<Region>,
    spec: HostSpec,
    env: Vec<(String, String)>,
    child: Option<Child>,
    spawned_at: Instant,
    ns_head_at_spawn: u64,
    /// The current host has published (see the module docs); only then do misses count.
    armed: bool,
    /// `misses_in_row` when the slot was armed; 0 once a Ready has reset it below that.
    misses_at_arm: u32,
    /// The current host has been seen `Running`.
    running: bool,
    /// When the current host was first seen to have taken a job, while not yet armed.
    first_take: Option<Instant>,
    /// Since when the host has been busy with a control request (`ctl_busy`).
    busy_since: Option<Instant>,
    /// Load timeouts in a row; reset when a host reaches `Running`, and by `restart`.
    load_timeouts: u32,
    /// Set once the crash loop rule fires; only `restart` clears it.
    stopped: bool,
    /// Times of the automatic restarts within the last `LOOP_WINDOW`.
    recent: VecDeque<Instant>,
    restarts: u32,
    /// Why `check` last found the host dead ("killed by signal 11", "stalled"), for the log.
    died: Option<String>,
}

pub struct HostManager {
    base: PathBuf,
    vsthost: PathBuf,
    block: u32,
    stall_periods: u32,
    timeouts: Timeouts,
    slots: Vec<Managed>,
}

impl HostManager {
    /// `base_dir` holds every slot's files (`slot-<n>.shm`, `.fifo`, `.json`, `.log`,
    /// `.log.1`); nothing is written elsewhere. `vsthost` is the host binary. `block` is the
    /// engine's period.
    pub fn new(base_dir: &Path, vsthost: &Path, block: u32) -> HostManager {
        HostManager::with_timeouts(base_dir, vsthost, block, Timeouts::default())
    }

    /// Like `new`, with other timeouts (tests use short ones).
    pub fn with_timeouts(base_dir: &Path, vsthost: &Path, block: u32, timeouts: Timeouts) -> HostManager {
        assert!(block > 0, "block must be positive");
        let stall_periods = (timeouts.stall_ms as f64 / 1000.0 * SAMPLE_RATE / block as f64).ceil() as u32;
        HostManager {
            base: base_dir.to_path_buf(),
            vsthost: vsthost.to_path_buf(),
            block,
            stall_periods,
            timeouts,
            slots: Vec::new(),
        }
    }

    fn path(&self, id: SlotId, ext: &str) -> PathBuf {
        slot_path(&self.base, id, ext)
    }

    /// Creates the slot's region and FIFO, spawns its host and returns the engine side for
    /// `Engine::attach`.
    pub fn add(&mut self, spec: HostSpec) -> io::Result<(SlotId, EngineSide)> {
        let id = SlotId(self.slots.len() as u32);
        let (shm, fifo) = (self.path(id, "shm"), self.path(id, "fifo"));
        let region = Arc::new(Region::create(&shm, self.block)?);
        Wake::create(&fifo)?;
        let side = EngineSide::new(region.clone(), Wake::open_writer(&fifo)?);
        region.shared().state.store(HostState::Starting.to_raw(), Ordering::Release);
        let mut m = Managed {
            id,
            region,
            spec,
            env: Vec::new(),
            child: None,
            spawned_at: Instant::now(),
            ns_head_at_spawn: 0,
            armed: false,
            misses_at_arm: 0,
            running: false,
            first_take: None,
            busy_since: None,
            load_timeouts: 0,
            stopped: false,
            recent: VecDeque::new(),
            restarts: 0,
            died: None,
        };
        spawn(&self.base, &self.vsthost, &mut m)?;
        self.slots.push(m);
        Ok((id, side))
    }

    /// Creates a slot with no host: `Stopped` until `assign` gives it a plugin. The live engine
    /// attaches a fixed pool of these before its audio loop starts, so slots never change there.
    pub fn add_idle(&mut self, block: u32) -> io::Result<(SlotId, EngineSide)> {
        let id = SlotId(self.slots.len() as u32);
        let (shm, fifo) = (self.path(id, "shm"), self.path(id, "fifo"));
        let region = Arc::new(Region::create(&shm, self.block)?);
        Wake::create(&fifo)?;
        let side = EngineSide::new(region.clone(), Wake::open_writer(&fifo)?);
        region.shared().state.store(HostState::Stopped.to_raw(), Ordering::Release);
        let spec = HostSpec { plugin: PathBuf::new(), state: PluginState::default(), block, rt: None };
        self.slots.push(Managed {
            id,
            region,
            spec,
            env: Vec::new(),
            child: None,
            spawned_at: Instant::now(),
            ns_head_at_spawn: 0,
            armed: false,
            misses_at_arm: 0,
            running: false,
            first_take: None,
            busy_since: None,
            load_timeouts: 0,
            stopped: true,
            recent: VecDeque::new(),
            restarts: 0,
            died: None,
        });
        Ok((id, side))
    }

    /// Loads `spec` into the slot: a new host replaces whatever ran there.
    pub fn assign(&mut self, slot: SlotId, spec: HostSpec) {
        if let Some(i) = self.index(slot) {
            self.slots[i].spec = spec;
            self.restart(slot);
        }
    }

    /// The slot already runs exactly this: the same plugin, sound and environment, with a host
    /// that has not been stopped. A brain that starts again beside a running engine asks this
    /// before `assign`, so the sounds that play keep playing (`live`'s link).
    /// `env`: None when the slot's environment is not being set (it keeps what it has).
    pub fn runs(&self, slot: SlotId, spec: &HostSpec, env: Option<&[(String, String)]>) -> bool {
        self.index(slot).is_some_and(|i| {
            let m = &self.slots[i];
            !m.stopped && m.child.is_some() && m.spec == *spec && env.is_none_or(|e| m.env == e)
        })
    }

    /// The slot's `slot-<n>.<ext>` file under `base`, as the manager names it.
    pub fn slot_file(base: &Path, slot: SlotId, ext: &str) -> PathBuf {
        slot_path(base, slot, ext)
    }

    /// Ends the slot's host and leaves it `Stopped` and silent, ready for another `assign`.
    pub fn release(&mut self, slot: SlotId) {
        if let Some(i) = self.index(slot) {
            let m = &mut self.slots[i];
            kill_and_reap(&mut m.child);
            m.stopped = true;
            let s = m.region.shared();
            s.generation.fetch_add(1, Ordering::AcqRel);
            s.misses_in_row.store(0, Ordering::Release);
            s.ctl_busy.store(0, Ordering::Release);
            s.state.store(HostState::Stopped.to_raw(), Ordering::Release);
            m.spec.plugin = PathBuf::new();
        }
    }

    /// The spec the slot's host was (or will be) started with.
    pub fn spec(&self, slot: SlotId) -> Option<&HostSpec> {
        self.index(slot).map(|i| &self.slots[i].spec)
    }

    /// The slot's control socket (`hostlink::ctl`).
    pub fn ctl_path(&self, slot: SlotId) -> PathBuf {
        hostlink::ctl::path_for(&self.path(slot, "shm"))
    }

    /// Watches every slot; call about every 10 ms from the manager thread.
    pub fn tick(&mut self, now: Instant) {
        for i in 0..self.slots.len() {
            rotate_log(&self.path(self.slots[i].id, "log"));
            if self.slots[i].stopped {
                continue;
            }
            match self.check(i, now) {
                Verdict::Fine => {}
                Verdict::Dead => self.restart_auto(i, now),
                Verdict::LoadTimeout => {
                    self.slots[i].load_timeouts += 1;
                    if self.slots[i].load_timeouts >= LOAD_TIMEOUTS {
                        self.stop(i, "load timed out twice in a row: slot stopped");
                    } else {
                        self.slots[i].died = Some("load timed out".to_string());
                        self.restart_auto(i, now);
                    }
                }
            }
        }
    }

    fn check(&mut self, i: usize, now: Instant) -> Verdict {
        let (stall_periods, t) = (self.stall_periods, self.timeouts);
        let m = &mut self.slots[i];
        let exited = match m.child.as_mut() {
            None => Some("not started".to_string()), // the last spawn failed
            Some(c) => match c.try_wait() {
                Ok(None) => None,
                Ok(Some(st)) => {
                    report_host_crash(&m.spec.plugin, c.id(), st);
                    Some(exit_reason(st))
                }
                Err(e) => Some(e.to_string()),
            },
        };
        if let Some(why) = exited {
            m.died = Some(why);
            return Verdict::Dead;
        }
        m.died = Some("stalled".to_string());
        let s = m.region.shared();
        let running = HostState::from_raw(s.state.load(Ordering::Acquire)) == HostState::Running;
        if running && !m.running {
            m.running = true;
            m.load_timeouts = 0;
        }
        if !m.running {
            return if now.saturating_duration_since(m.spawned_at) >= t.load { Verdict::LoadTimeout } else { Verdict::Fine };
        }
        let misses = s.misses_in_row.load(Ordering::Acquire);
        // A control request (a program or state load) can hold the host's audio thread past the
        // stall rule; that is no hang, unless it lasts as long as a whole load may.
        if s.ctl_busy.load(Ordering::Acquire) != 0 {
            let since = *m.busy_since.get_or_insert(now);
            m.misses_at_arm = misses;
            return if now.saturating_duration_since(since) >= t.load { Verdict::Dead } else { Verdict::Fine };
        }
        m.busy_since = None;
        if !m.armed && s.ns_head.load(Ordering::Acquire) != m.ns_head_at_spawn {
            m.armed = true;
            m.misses_at_arm = misses;
        }
        if m.armed {
            if misses < m.misses_at_arm {
                m.misses_at_arm = 0; // a Ready reset the count since arming
            }
            if running && misses - m.misses_at_arm >= stall_periods {
                return Verdict::Dead;
            }
        } else if running && s.taken_seq.load(Ordering::Acquire) != TAKEN_NONE {
            let since = *m.first_take.get_or_insert(now);
            if now.saturating_duration_since(since) >= t.first_block {
                return Verdict::Dead;
            }
        }
        Verdict::Fine
    }

    fn restart_auto(&mut self, i: usize, now: Instant) {
        let m = &mut self.slots[i];
        while m.recent.front().is_some_and(|&t| now.saturating_duration_since(t) >= LOOP_WINDOW) {
            m.recent.pop_front();
        }
        let why = m.died.take().unwrap_or_else(|| "load timed out".to_string());
        if m.recent.len() >= LOOP_RESTARTS {
            self.stop(i, &format!("host {why}: crash loop: slot stopped"));
            return;
        }
        self.note(i, &format!("host {why}: restarting"));
        let m = &mut self.slots[i];
        m.recent.push_back(now);
        self.respawn(i);
    }

    /// Kill, reap, new generation, `Stopped`; spawns nothing until `restart`.
    fn stop(&mut self, i: usize, why: &str) {
        let m = &mut self.slots[i];
        kill_and_reap(&mut m.child);
        m.restarts += 1;
        m.stopped = true;
        let s = m.region.shared();
        s.generation.fetch_add(1, Ordering::AcqRel);
        s.misses_in_row.store(0, Ordering::Release);
        s.ctl_busy.store(0, Ordering::Release);
        s.state.store(HostState::Stopped.to_raw(), Ordering::Release);
        self.note(i, why);
    }

    /// Kill, reap, new generation, spawn. Never lets two live hosts share the slot.
    fn respawn(&mut self, i: usize) {
        let m = &mut self.slots[i];
        kill_and_reap(&mut m.child);
        m.restarts += 1;
        let s = m.region.shared();
        s.generation.fetch_add(1, Ordering::AcqRel);
        s.misses_in_row.store(0, Ordering::Release);
        s.ctl_busy.store(0, Ordering::Release);
        s.state.store(HostState::Starting.to_raw(), Ordering::Release);
        let result = spawn(&self.base, &self.vsthost, m);
        if let Err(e) = result {
            // Counts as a crash at the next tick, so a binary that cannot start ends Stopped.
            self.note(i, &format!("spawn failed: {e}"));
        }
    }

    /// Restarts the slot now, also out of `Stopped`; clears the crash loop window.
    pub fn restart(&mut self, slot: SlotId) {
        if let Some(i) = self.index(slot) {
            let m = &mut self.slots[i];
            m.stopped = false;
            m.recent.clear();
            m.load_timeouts = 0;
            self.respawn(i);
        }
    }

    /// Sets the sound the next spawn of the slot loads.
    pub fn set_state(&mut self, slot: SlotId, state: PluginState) {
        if let Some(i) = self.index(slot) {
            self.slots[i].spec.state = state;
        }
    }

    /// Extra environment for the slot's next spawn (a fault-injection hook for tests); an empty
    /// vec removes it.
    pub fn set_env(&mut self, slot: SlotId, env: Vec<(String, String)>) {
        if let Some(i) = self.index(slot) {
            self.slots[i].env = env;
        }
    }

    /// What the slot's host is doing now (as `loads` reports it, without the timings).
    pub fn state(&self, slot: SlotId) -> Option<HostState> {
        self.index(slot).map(|i| {
            let m = &self.slots[i];
            if m.stopped { HostState::Stopped } else { HostState::from_raw(m.region.shared().state.load(Ordering::Acquire)) }
        })
    }

    /// The pid of the slot's current host, if one is running. For diagnostics and tests.
    pub fn pid(&self, slot: SlotId) -> Option<u32> {
        self.index(slot).and_then(|i| self.slots[i].child.as_ref()).map(|c| c.id())
    }

    pub fn loads(&self) -> Vec<HostLoad> {
        let period_ns = (self.block as f64 / SAMPLE_RATE * 1e9) as u64;
        self.slots
            .iter()
            .map(|m| {
                let s = m.region.shared();
                let n = (s.ns_head.load(Ordering::Acquire) as usize).min(RING_LEN);
                // Until the ring wraps, its first `n` entries are all the calls so far.
                let mut ns: Vec<u64> = s.ns[..n].iter().map(|x| x.load(Ordering::Relaxed)).collect();
                ns.sort_unstable();
                let peak = ns.last().copied().unwrap_or(0);
                let p99 = if ns.is_empty() { 0 } else { ns[((ns.len() * 99).div_ceil(100)).saturating_sub(1)] };
                HostLoad {
                    slot: m.id,
                    state: if m.stopped { HostState::Stopped } else { HostState::from_raw(s.state.load(Ordering::Acquire)) },
                    peak_us: peak / 1000,
                    p99_us: p99 / 1000,
                    misses: ns.iter().filter(|&&x| x > period_ns).count() as u64,
                    restarts: m.restarts,
                }
            })
            .collect()
    }

    fn index(&self, slot: SlotId) -> Option<usize> {
        self.slots.iter().position(|m| m.id == slot)
    }

    /// Appends a manager note to the slot's log.
    /// To the slot's log, and to lived's stderr (the journal on the unit), which outlives the
    /// slot logs in RAM: a plugin's crash was found only in /dev/shm on 9 Dec.
    fn note(&self, i: usize, msg: &str) {
        use std::io::Write;
        let m = &self.slots[i];
        let plugin = m.spec.plugin.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        eprintln!("hostmanager: slot {} ({plugin}): {msg}", m.id.0);
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(self.path(self.slots[i].id, "log")) {
            let _ = writeln!(f, "hostmanager: {msg}");
        }
    }
}

/// A plugin host's `oom_score_adj`: the first the kernel stops when memory runs out.
pub const HOST_OOM_SCORE: i32 = 900;

/// A plugin host killed by a signal (a crash in the plugin or the host): a crash report, if the
/// player said yes to them (docs/reporting.md). A host that panicked has queued its own report
/// already and left a note saying so. Exit codes are load failures, not crashes: not reported.
fn report_host_crash(plugin: &std::path::Path, pid: u32, st: std::process::ExitStatus) {
    use common::reports;
    use std::os::unix::process::ExitStatusExt;
    let Some(sig) = st.signal() else { return };
    if reports::take_panic(&reports::run_dir(), pid).is_some() {
        return;
    }
    // The plugin's file name only, never the folder it sits in.
    let name = plugin.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut r = reports::Report::new(reports::Kind::Crash, "vsthost", &reports::signal_name(sig));
    r.plugin = name;
    let _ = reports::queue(&reports::root(), &r);
}

/// How a host's process ended, as the log says it.
fn exit_reason(st: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (st.code(), st.signal()) {
        (_, Some(sig)) => format!("killed by signal {sig}"),
        (Some(code), _) => format!("exited with {code}"),
        _ => "exited".to_string(),
    }
}

/// Past this size a slot's log is rotated: `slot-<n>.log` moves to `slot-<n>.log.1` (replacing
/// it) and starts empty. The base dir is RAM on the unit, so the logs stay under about twice this.
pub const LOG_CAP: u64 = 256 * 1024;

/// Rotates `log` if it is over `LOG_CAP`. The host keeps its descriptor, opened for appending,
/// so after the truncate its next line goes to the start of the emptied file. Lines written
/// between the copy and the truncate are lost.
fn rotate_log(log: &Path) {
    if std::fs::metadata(log).is_ok_and(|m| m.len() > LOG_CAP) {
        let mut old = log.as_os_str().to_owned();
        old.push(".1");
        let _ = std::fs::copy(log, &old);
        let _ = OpenOptions::new().write(true).open(log).and_then(|f| f.set_len(0));
    }
}

/// The path of one of a slot's files in `base`.
fn slot_path(base: &Path, id: SlotId, ext: &str) -> PathBuf {
    base.join(format!("slot-{}.{ext}", id.0))
}

/// Writes the spec to `slot-<n>.json` and starts the host on the slot, output appended to
/// `slot-<n>.log` (rotated first if it is over `LOG_CAP`).
fn spawn(base: &Path, vsthost: &Path, m: &mut Managed) -> io::Result<()> {
    let (shm, json, log) = (slot_path(base, m.id, "shm"), slot_path(base, m.id, "json"), slot_path(base, m.id, "log"));
    let text = serde_json::to_vec(&m.spec).map_err(io::Error::other)?;
    std::fs::write(&json, text)?;
    rotate_log(&log);
    let log = OpenOptions::new().create(true).append(true).open(log)?;
    // The old host is reaped by now: nobody else writes these.
    m.region.shared().taken_seq.store(TAKEN_NONE, Ordering::Release);
    m.ns_head_at_spawn = m.region.shared().ns_head.load(Ordering::Acquire);
    m.armed = false;
    m.misses_at_arm = 0;
    m.running = false;
    m.first_take = None;
    m.busy_since = None;
    m.spawned_at = Instant::now();
    let child = Command::new(vsthost)
        .arg("--region")
        .arg(&shm)
        .arg("--spec")
        .arg(&json)
        .envs(m.env.iter().map(|(k, v)| (k, v)))
        // The host exits when this pipe closes: we keep the write end in `Child::stdin`.
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    // Out of memory, the kernel picks a plugin host first: a host comes back with its sound,
    // lived and the screen do not (lived lowers its own score, `protect_from_oom`).
    let _ = std::fs::write(format!("/proc/{}/oom_score_adj", child.id()), HOST_OOM_SCORE.to_string());
    m.child = Some(child);
    Ok(())
}

/// `SIGKILL` and a blocking `waitpid`; then the child (and its stdin pipe) is dropped.
fn kill_and_reap(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Drop for HostManager {
    fn drop(&mut self) {
        for m in &mut self.slots {
            kill_and_reap(&mut m.child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_log_over_the_cap_is_rotated_and_the_writer_continues_at_the_start() {
        let dir = std::env::temp_dir().join(format!("manager-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("slot-0.log");
        // The host's end: opened for appending, as `spawn` hands it to the child.
        let mut host = OpenOptions::new().create(true).append(true).open(&log).unwrap();
        host.write_all(&vec![b'a'; LOG_CAP as usize]).unwrap();
        rotate_log(&log);
        assert_eq!(std::fs::metadata(&log).unwrap().len(), LOG_CAP, "at the cap: left alone");
        host.write_all(b"b").unwrap();
        rotate_log(&log);
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
        assert_eq!(std::fs::metadata(dir.join("slot-0.log.1")).unwrap().len(), LOG_CAP + 1);
        host.write_all(b"next\n").unwrap();
        assert_eq!(std::fs::read(&log).unwrap(), b"next\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
