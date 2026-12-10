// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `HostManager` against real `vsthost` processes running `testplug`: an engine render loop on a
//! paced thread (64 frames at 44.1 kHz) holds a note on every slot, and the manager ticks on
//! another thread every 10 ms. The tests take a global lock so their timing does not compete.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use engine::{Adopt, Engine, HostManager, Timeouts};
use hostlink::spec::HostSpec;
use hostlink::{HostState, Region, SlotId};
use vst2::{MidiEvent, PluginState};

const BLOCK: usize = 64;
const SR: f64 = 44100.0;
/// Room for 95 s of periods.
const PEAKS: usize = 1 << 16;
const NOTE: MidiEvent = MidiEvent { delta_frames: 0, data: [0x90, 69, 100] };
const CC_ABORT: MidiEvent = MidiEvent { delta_frames: 0, data: [0xB0, 118, 127] };
const CC_HANG: MidiEvent = MidiEvent { delta_frames: 0, data: [0xB0, 119, 127] };
/// testplug's default gain param 0.8 gives an amplitude of 0.4.
const AUDIBLE: f32 = 0.05;
const SILENT: f32 = 1e-4;

static SERIAL: Mutex<()> = Mutex::new(());
static N: AtomicUsize = AtomicUsize::new(0);

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// The `vsthost` binary, built once per test process into its own target dir (like
/// `vst2::testing::testplug_path`), so it is current and never waits on the outer cargo's lock.
fn vsthost_path() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let target = root.join("target/vsthost");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "vsthost", "--target-dir"])
            .arg(&target)
            .current_dir(&root)
            .status()
            .expect("run cargo build -p vsthost");
        assert!(status.success(), "building vsthost failed");
        target.join("debug").join("vsthost")
    })
    .clone()
}

fn spec(params: Vec<(i32, f32)>) -> HostSpec {
    HostSpec {
        plugin: vst2::testing::testplug_path(),
        state: PluginState { program: 0, chunk: None, params },
        block: BLOCK as u32,
        rt: None,
    }
}

fn alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn signal(pid: u32, sig: i32) {
    assert_eq!(unsafe { libc::kill(pid as i32, sig) }, 0, "kill({pid}, {sig})");
}

/// Polls `f` until it holds or `within` has passed.
fn wait_until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + within;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= end {
            return f();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

struct Rig {
    dir: PathBuf,
    mgr: Option<Arc<Mutex<HostManager>>>,
    slots: Vec<SlotId>,
    /// Our own mappings of the slot files, to watch generation, state and misses.
    regions: Vec<Region>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    /// Peak of the mixed output per period (f32 bits), indexed by period number.
    peaks: Arc<Vec<AtomicU32>>,
    /// Periods rendered so far.
    period: Arc<AtomicU64>,
    /// Highest `misses_in_row` seen per slot after a render, since the last reset.
    max_misses: Arc<Vec<AtomicU32>>,
    /// Periods per slot whose collect missed (`misses_in_row > 0` after the render).
    missed: Arc<Vec<AtomicU64>>,
    inject: Arc<Mutex<Vec<(SlotId, MidiEvent)>>>,
    /// While set the render thread renders nothing (an engine that has not started, or a pause).
    paused: Arc<AtomicBool>,
    /// Set by `inject_then_pause`: pause right after the render that queued the injection.
    pause_after_inject: Arc<AtomicBool>,
    /// Whether the render thread holds the note on every slot.
    notes: Arc<AtomicBool>,
}

impl Rig {
    fn new(params: &[Vec<(i32, f32)>]) -> Rig {
        Rig::build(params, Timeouts::default(), false)
    }

    fn build(params: &[Vec<(i32, f32)>], timeouts: Timeouts, start_paused: bool) -> Rig {
        let dir = std::env::temp_dir().join(format!("engine-faults-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut mgr = HostManager::with_timeouts(&dir, &vsthost_path(), BLOCK as u32, timeouts);
        let mut engine = Engine::new(BLOCK as u32);
        engine.set_volume_now(1.0); // unity, so the thresholds read the slots directly
        let mut slots = Vec::new();
        let mut regions = Vec::new();
        for p in params {
            let (id, side) = mgr.add(spec(p.clone())).expect("add slot");
            engine.attach(id, side);
            regions.push(Region::open(&dir.join(format!("slot-{}.shm", id.0))).unwrap());
            slots.push(id);
        }
        let shared_regions: Arc<Vec<Region>> =
            Arc::new(slots.iter().map(|id| Region::open(&dir.join(format!("slot-{}.shm", id.0))).unwrap()).collect());
        let mgr = Arc::new(Mutex::new(mgr));
        let stop = Arc::new(AtomicBool::new(false));
        let peaks: Arc<Vec<AtomicU32>> = Arc::new((0..PEAKS).map(|_| AtomicU32::new(0)).collect());
        let period = Arc::new(AtomicU64::new(0));
        let max_misses: Arc<Vec<AtomicU32>> = Arc::new(slots.iter().map(|_| AtomicU32::new(0)).collect());
        let missed: Arc<Vec<AtomicU64>> = Arc::new(slots.iter().map(|_| AtomicU64::new(0)).collect());
        let inject: Arc<Mutex<Vec<(SlotId, MidiEvent)>>> = Arc::new(Mutex::new(Vec::new()));
        let paused = Arc::new(AtomicBool::new(start_paused));
        let pause_after_inject = Arc::new(AtomicBool::new(false));
        let notes = Arc::new(AtomicBool::new(true));

        let render = {
            let (stop, peaks, period, max_misses, missed, inject, slots) =
                (stop.clone(), peaks.clone(), period.clone(), max_misses.clone(), missed.clone(), inject.clone(), slots.clone());
            let (paused, pause_after_inject, notes) = (paused.clone(), pause_after_inject.clone(), notes.clone());
            std::thread::spawn(move || {
                let dt = Duration::from_secs_f64(BLOCK as f64 / SR);
                let (mut l, mut r) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
                let mut next = Instant::now();
                let mut p = 0usize;
                while !stop.load(Ordering::Relaxed) {
                    if paused.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                        next = Instant::now();
                        continue;
                    }
                    if notes.load(Ordering::Relaxed) {
                        for &s in &slots {
                            engine.queue(s, NOTE);
                        }
                    }
                    let mut injected = false;
                    if let Ok(mut q) = inject.try_lock() {
                        for (s, e) in q.drain(..) {
                            engine.queue(s, e);
                            injected = true;
                        }
                    }
                    engine.render(&mut l, &mut r);
                    if injected && pause_after_inject.swap(false, Ordering::AcqRel) {
                        paused.store(true, Ordering::Release);
                    }
                    let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
                    peaks[p % PEAKS].store(peak.to_bits(), Ordering::Relaxed);
                    for (i, reg) in shared_regions.iter().enumerate() {
                        let m = reg.shared().misses_in_row.load(Ordering::Acquire);
                        max_misses[i].fetch_max(m, Ordering::Relaxed);
                        if m > 0 {
                            missed[i].fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    p += 1;
                    period.store(p as u64, Ordering::Release);
                    // Paced on a deadline: sleep most of the way, spin the rest. If we fell far
                    // behind, start over rather than render a burst the hosts cannot keep up with.
                    next += dt;
                    let now = Instant::now();
                    if now > next + dt * 4 {
                        next = now;
                    } else {
                        if next > now + Duration::from_micros(400) {
                            std::thread::sleep(next - now - Duration::from_micros(400));
                        }
                        while Instant::now() < next {
                            std::hint::spin_loop();
                        }
                    }
                }
            })
        };
        let ticker = {
            let (stop, mgr) = (stop.clone(), mgr.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    mgr.lock().unwrap().tick(Instant::now());
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        };
        Rig { dir, mgr: Some(mgr), slots, regions, stop, threads: vec![render, ticker], peaks, period, max_misses, missed, inject, paused, pause_after_inject, notes }
    }

    fn mgr(&self) -> MutexGuard<'_, HostManager> {
        self.mgr.as_ref().unwrap().lock().unwrap()
    }

    fn pid(&self, i: usize) -> Option<u32> {
        self.mgr().pid(self.slots[i])
    }

    fn generation(&self, i: usize) -> u32 {
        self.regions[i].shared().generation.load(Ordering::Acquire)
    }

    fn state(&self, i: usize) -> HostState {
        HostState::from_raw(self.regions[i].shared().state.load(Ordering::Acquire))
    }

    fn restarts(&self, i: usize) -> u32 {
        let slot = self.slots[i];
        self.mgr().loads().into_iter().find(|l| l.slot == slot).expect("load for slot").restarts
    }

    fn load_state(&self, i: usize) -> HostState {
        let slot = self.slots[i];
        self.mgr().loads().into_iter().find(|l| l.slot == slot).expect("load for slot").state
    }

    fn inject(&self, i: usize, ev: MidiEvent) {
        self.inject.lock().unwrap().push((self.slots[i], ev));
    }

    /// Queues `ev` and pauses the render thread right after the render that posts it.
    fn inject_then_pause(&self, i: usize, ev: MidiEvent) {
        let mut q = self.inject.lock().unwrap();
        self.pause_after_inject.store(true, Ordering::Release);
        q.push((self.slots[i], ev));
    }

    fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    fn set_paused(&self, p: bool) {
        self.paused.store(p, Ordering::Release);
    }

    fn misses(&self, i: usize) -> u32 {
        self.regions[i].shared().misses_in_row.load(Ordering::Acquire)
    }

    fn ns_head(&self, i: usize) -> u64 {
        self.regions[i].shared().ns_head.load(Ordering::Acquire)
    }

    fn now(&self) -> u64 {
        self.period.load(Ordering::Acquire)
    }

    fn peak_at(&self, p: u64) -> f32 {
        f32::from_bits(self.peaks[(p as usize) % PEAKS].load(Ordering::Relaxed))
    }

    /// Highest peak over the last `n` rendered periods.
    fn recent_peak(&self, n: u64) -> f32 {
        let now = self.now();
        (now.saturating_sub(n)..now).map(|p| self.peak_at(p)).fold(0.0, f32::max)
    }

    fn audible(&self) -> bool {
        self.recent_peak(8) > AUDIBLE
    }

    /// Since period `from`: a silent period, then 8 audible ones in a row after it.
    fn dropped_out_and_came_back(&self, from: u64) -> bool {
        let now = self.now();
        let Some(silent) = (from..now).find(|&p| self.peak_at(p) < SILENT) else { return false };
        let mut run = 0;
        for p in silent..now {
            run = if self.peak_at(p) > AUDIBLE { run + 1 } else { 0 };
            if run >= 8 {
                return true;
            }
        }
        false
    }

    /// Waits for every slot to play: Running, published, and the mix audible.
    fn wait_playing(&self) {
        for i in 0..self.slots.len() {
            assert!(
                wait_until(Duration::from_secs(10), || self.state(i) == HostState::Running
                    && self.regions[i].shared().misses_in_row.load(Ordering::Acquire) == 0
                    && self.regions[i].shared().ns_head.load(Ordering::Acquire) > 0),
                "slot {i} never started playing (state {:?})",
                self.state(i)
            );
        }
        assert!(wait_until(Duration::from_secs(5), || self.audible()), "never audible");
        // Let the fade-in pass and the output settle.
        std::thread::sleep(Duration::from_millis(200));
    }

    fn stop_threads(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            t.join().unwrap();
        }
    }

    /// Stops the threads and hands back the manager itself.
    fn take_manager(&mut self) -> HostManager {
        self.stop_threads();
        let m = self.mgr.take().unwrap();
        Arc::try_unwrap(m).ok().expect("manager still shared").into_inner().unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop_threads();
        drop(self.mgr.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn killed_host_comes_back_with_sound() {
    let _g = serial();
    let rig = Rig::new(&[vec![]]);
    rig.wait_playing();
    let pid = rig.pid(0).expect("pid");
    let from = rig.now();
    signal(pid, libc::SIGKILL);
    assert!(
        wait_until(Duration::from_secs(1), || rig.dropped_out_and_came_back(from)),
        "not audible again within 1 s (state {:?}, restarts {})",
        rig.state(0),
        rig.restarts(0)
    );
    assert_ne!(rig.pid(0), Some(pid));
    assert_eq!(rig.restarts(0), 1);
}

#[test]
fn hung_host_is_restarted() {
    let _g = serial();
    let rig = Rig::new(&[vec![]]);
    rig.wait_playing();
    let (pid, gen) = (rig.pid(0).expect("pid"), rig.generation(0));
    rig.inject(0, CC_HANG);
    assert!(
        wait_until(Duration::from_secs(1), || rig.generation(0) > gen && rig.state(0) == HostState::Running),
        "not Running in a new generation within 1 s (generation {}, state {:?})",
        rig.generation(0),
        rig.state(0)
    );
    assert_ne!(rig.pid(0), Some(pid));
    assert!(!alive(pid), "the hung host is still there");
    assert_eq!(rig.restarts(0), 1);
}

#[test]
fn crash_during_process_is_restarted() {
    let _g = serial();
    let rig = Rig::new(&[vec![]]);
    rig.wait_playing();
    let (pid, gen) = (rig.pid(0).expect("pid"), rig.generation(0));
    let from = rig.now();
    rig.inject(0, CC_ABORT);
    // An abort goes through the crash reporter on macOS, which can hold the exit up a little.
    assert!(
        wait_until(Duration::from_secs(3), || rig.generation(0) > gen
            && rig.state(0) == HostState::Running
            && rig.dropped_out_and_came_back(from)),
        "not playing again in a new generation (generation {}, state {:?})",
        rig.generation(0),
        rig.state(0)
    );
    assert_ne!(rig.pid(0), Some(pid));
    assert_eq!(rig.restarts(0), 1);
}

#[test]
fn restart_keeps_the_sound() {
    let _g = serial();
    let rig = Rig::new(&[vec![(0, 0.25)]]);
    rig.wait_playing();
    let before = rig.recent_peak(100);
    // Gain 0.25 gives an amplitude of 0.125, not the default 0.4: the spec's params were applied.
    assert!((before - 0.125).abs() < 0.125 * 0.05, "steady peak before {before}");
    let pid = rig.pid(0).expect("pid");
    let from = rig.now();
    signal(pid, libc::SIGKILL);
    assert!(wait_until(Duration::from_secs(1), || rig.dropped_out_and_came_back(from)), "did not come back");
    std::thread::sleep(Duration::from_millis(200));
    let after = rig.recent_peak(100);
    assert!((after - before).abs() <= before * 0.05, "peak before {before}, after {after}");
}

#[test]
fn crash_loop_ends_stopped() {
    let _g = serial();
    let rig = Rig::new(&[vec![]]);
    rig.wait_playing();
    let slot = rig.slots[0];
    rig.mgr().set_env(slot, vec![("TESTPLUG_CRASH_ON_LOAD".into(), "1".into())]);
    signal(rig.pid(0).expect("pid"), libc::SIGKILL);
    assert!(
        wait_until(Duration::from_secs(20), || rig.load_state(0) == HostState::Stopped),
        "never Stopped (state {:?}, restarts {})",
        rig.load_state(0),
        rig.restarts(0)
    );
    assert_eq!(rig.restarts(0), 3);
    assert_eq!(rig.state(0), HostState::Stopped);
    assert_eq!(rig.pid(0), None, "a Stopped slot has no host");
    // And it stays down: nothing is spawned any more.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.pid(0), None);
    assert_eq!(rig.load_state(0), HostState::Stopped);
    assert!(rig.recent_peak(50) < SILENT, "a Stopped slot is silent");

    rig.mgr().set_env(slot, vec![]);
    let from = rig.now();
    rig.mgr().restart(slot);
    assert!(
        wait_until(Duration::from_secs(5), || rig.state(0) == HostState::Running && rig.dropped_out_and_came_back(from)),
        "restart(slot) did not bring it back (state {:?})",
        rig.state(0)
    );
    assert!(rig.pid(0).is_some());
}

/// B must not notice A going down. Not "B never misses a block": this Mac schedules a debug,
/// non-real-time host at a 1.45 ms period, and with no fault at all B misses up to 4 blocks in a
/// row now and then. A takes about 10-16 periods to come back, and a B tied to A would miss
/// through all of them, so B must miss fewer than half the periods A is out and never stall.
#[test]
fn other_slots_keep_playing() {
    let _g = serial();
    let rig = Rig::new(&[vec![], vec![]]);
    rig.wait_playing();
    let (pid_a, gen_a, gen_b, pid_b) = (rig.pid(0).unwrap(), rig.generation(0), rig.generation(1), rig.pid(1).unwrap());
    rig.max_misses[1].store(0, Ordering::Relaxed);
    let (p0, b0) = (rig.now(), rig.missed[1].load(Ordering::Relaxed));
    signal(pid_a, libc::SIGKILL);
    assert!(
        wait_until(Duration::from_secs(1), || rig.generation(0) > gen_a && rig.state(0) == HostState::Running),
        "A did not come back"
    );
    let (out, b_missed) = (rig.now() - p0, rig.missed[1].load(Ordering::Relaxed) - b0);
    // The share of misses says something only when A was out for a while. On a fast Linux
    // machine the test plugin is back within 3 or 4 periods, fewer than B misses by chance, and
    // a hard failure there made this test fail one run in a few without any fault. What still
    // holds B to account then is below: no stall, the same host, no restart.
    if out >= 5 {
        assert!(b_missed * 2 < out, "B missed {b_missed} of the {out} periods A was out");
    } else {
        eprintln!("other_slots_keep_playing: A was out only {out} periods, too few to judge B's share of misses");
    }
    std::thread::sleep(Duration::from_millis(300));
    // 35 periods (50 ms) would be a stall.
    let worst = rig.max_misses[1].load(Ordering::Relaxed);
    assert!(worst < 35, "B stalled: {worst} misses in a row");
    assert_eq!(rig.generation(1), gen_b);
    assert_eq!(rig.pid(1), Some(pid_b));
    assert_eq!(rig.restarts(1), 0);
    assert_eq!(rig.restarts(0), 1);
}

#[test]
fn drop_leaves_no_orphans() {
    let _g = serial();
    let mut rig = Rig::new(&[vec![], vec![]]);
    rig.wait_playing();
    let pids: Vec<u32> = (0..2).map(|i| rig.pid(i).expect("pid")).collect();
    assert!(pids.iter().all(|&p| alive(p)));
    let mgr = rig.take_manager();
    drop(mgr);
    assert!(wait_until(Duration::from_secs(1), || pids.iter().all(|&p| !alive(p))), "orphans left: {pids:?}");
}

#[test]
fn old_host_cannot_publish_after_restart() {
    let _g = serial();
    let rig = Rig::new(&[vec![]]);
    rig.wait_playing();
    let (pid, gen) = (rig.pid(0).expect("pid"), rig.generation(0));
    signal(pid, libc::SIGSTOP);
    assert!(wait_until(Duration::from_secs(1), || rig.generation(0) > gen), "the stalled host was not replaced");
    // The generation moves on only after the old host was killed and reaped, so by now it is gone
    // from the process table: it can never run again, let alone publish.
    assert!(!alive(pid), "the stopped host outlived the generation bump");
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGCONT) }, -1, "SIGCONT reached the old host");
    assert!(wait_until(Duration::from_secs(1), || rig.state(0) == HostState::Running), "new host not Running");
    assert_eq!(rig.generation(0), gen + 1);
    assert_eq!(rig.restarts(0), 1);
}

/// Review I1. The host's first result shows up only after the misses in a row already exceed the
/// stall threshold, and it never gets a Ready after that. This is a slow first block, then a hang.
/// testplug's param-1 CPU burn hits only every 100th call, and a CC 119 after the first Ready
/// arms the old rule normally, so neither reproduces I1. So the test makes the slow first block
/// itself: the host is SIGSTOPped once Running, the engine renders 50+ missed periods, CC 119 goes
/// into the newest job only, the render thread pauses, and SIGCONT lets the host take the older
/// job (publish, stale) and then the CC job (hang). Under the old rule it would only be caught by
/// the 20 s load timeout.
#[test]
fn slow_first_block_then_hang_is_restarted() {
    let _g = serial();
    let rig = Rig::build(&[vec![]], Timeouts::default(), true);
    rig.notes.store(false, Ordering::Relaxed);
    assert!(wait_until(Duration::from_secs(10), || rig.state(0) == HostState::Running), "never Running");
    assert_eq!(rig.ns_head(0), 0, "published before any job");
    let (pid, gen) = (rig.pid(0).expect("pid"), rig.generation(0));
    signal(pid, libc::SIGSTOP);
    rig.set_paused(false);
    assert!(wait_until(Duration::from_secs(2), || rig.misses(0) >= 50), "misses did not pile up");
    rig.inject_then_pause(0, CC_HANG);
    assert!(wait_until(Duration::from_secs(1), || rig.paused()), "render did not pause");
    signal(pid, libc::SIGCONT);
    assert!(wait_until(Duration::from_secs(1), || rig.ns_head(0) > 0), "the late first block never came");
    assert!(rig.misses(0) >= 35, "the first block was not late enough to reproduce I1");
    // Let the manager see the late publish before the engine moves again.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.generation(0), gen, "restarted before the hang");
    rig.set_paused(false);
    assert!(
        wait_until(Duration::from_secs(1), || rig.generation(0) > gen),
        "a late first block followed by a hang was not restarted (misses {})",
        rig.misses(0)
    );
    assert!(!alive(pid));
    assert_eq!(rig.restarts(0), 1);
}

/// A hang inside the very first process call: the host took a job and never published.
#[test]
fn hang_in_first_process_is_restarted() {
    let _g = serial();
    let rig = Rig::build(&[vec![]], Timeouts::default(), true);
    assert!(wait_until(Duration::from_secs(10), || rig.state(0) == HostState::Running), "never Running");
    let (pid, gen) = (rig.pid(0).expect("pid"), rig.generation(0));
    rig.inject(0, CC_HANG);
    let t0 = Instant::now();
    rig.set_paused(false);
    assert!(
        wait_until(Duration::from_secs(4), || rig.generation(0) > gen && rig.state(0) == HostState::Running),
        "not restarted within the 2 s first-block grace (generation {}, state {:?})",
        rig.generation(0),
        rig.state(0)
    );
    assert!(t0.elapsed() >= Duration::from_millis(1900), "restarted before the grace ran out: {:?}", t0.elapsed());
    assert!(!alive(pid));
    assert_eq!(rig.restarts(0), 1);
}

/// Review I2. Two load timeouts in a row stop the slot, without the 3-in-30-s rule (the first
/// spawn here is a manual restart, which clears that window).
#[test]
fn load_timeout_twice_stops_the_slot() {
    let _g = serial();
    let t = Timeouts { load: Duration::from_millis(500), ..Timeouts::default() };
    let rig = Rig::build(&[vec![]], t, false);
    rig.wait_playing();
    let slot = rig.slots[0];
    rig.mgr().set_env(slot, vec![("VSTHOST_LOAD_DELAY_MS".into(), "3000".into())]);
    rig.mgr().restart(slot);
    let t0 = Instant::now();
    assert!(
        wait_until(Duration::from_secs(5), || rig.load_state(0) == HostState::Stopped),
        "never Stopped (state {:?}, restarts {})",
        rig.load_state(0),
        rig.restarts(0)
    );
    // Two timeouts of 500 ms each, plus ticks.
    assert!(t0.elapsed() >= Duration::from_millis(950), "stopped too early: {:?}", t0.elapsed());
    // The manual restart, the restart after the first timeout, and the one that stopped the slot.
    assert_eq!(rig.restarts(0), 3);
    assert_eq!(rig.pid(0), None, "a Stopped slot has no host");
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(rig.pid(0), None, "spawned again after Stopped");

    rig.mgr().set_env(slot, vec![]);
    let from = rig.now();
    rig.mgr().restart(slot);
    assert!(
        wait_until(Duration::from_secs(5), || rig.state(0) == HostState::Running && rig.dropped_out_and_came_back(from)),
        "restart(slot) did not bring it back (state {:?})",
        rig.state(0)
    );
}

/// Review I2. An engine that does not render yet posts no jobs, so the hosts cannot publish;
/// they are loaded (Running), and that is what the load timeout measures.
#[test]
fn slow_engine_start_does_not_restart_hosts() {
    let _g = serial();
    let t = Timeouts { load: Duration::from_millis(500), first_block: Duration::from_millis(300), ..Timeouts::default() };
    let rig = Rig::build(&[vec![], vec![]], t, true);
    let t0 = Instant::now();
    assert!(wait_until(Duration::from_secs(10), || (0..2).all(|i| rig.state(i) == HostState::Running)), "never Running");
    let pids: Vec<_> = (0..2).map(|i| rig.pid(i)).collect();
    // Well past the load timeout and the first-block grace, still without rendering.
    let wait = Duration::from_millis(1500).saturating_sub(t0.elapsed()).max(Duration::from_millis(1000));
    std::thread::sleep(wait);
    for i in 0..2 {
        assert_eq!(rig.state(i), HostState::Running, "slot {i}");
        assert_eq!(rig.restarts(i), 0, "slot {i} restarted while the engine was not rendering");
        assert_eq!(rig.pid(i), pids[i]);
    }
    rig.set_paused(false);
    rig.wait_playing();
    assert_eq!(rig.restarts(0) + rig.restarts(1), 0);
}

/// A state load (setChunk) that holds the host's audio thread for 300 ms, far past the 50 ms
/// stall rule, is a control request and not a hang: the host is not restarted.
#[test]
fn slow_state_load_is_not_a_stall() {
    let _g = serial();
    // Read by the host's plugin at each setChunk; the host inherits it when it is spawned.
    std::env::set_var("TESTPLUG_SLOW_SET_CHUNK_MS", "300");
    let rig = Rig::new(&[vec![]]);
    std::env::remove_var("TESTPLUG_SLOW_SET_CHUNK_MS");
    rig.wait_playing();
    let (pid, gen) = (rig.pid(0).expect("pid"), rig.generation(0));
    let sock = rig.mgr().ctl_path(rig.slots[0]);
    let state = vst2::PluginState { program: 0, chunk: Some(vec![0; 8]), params: vec![] };
    let r = hostlink::ctl::call(&sock, &hostlink::ctl::Req::SetState { state }, Duration::from_secs(3));
    assert!(matches!(r, Ok(hostlink::ctl::Resp::Ok)), "{r:?}");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(rig.generation(0), gen, "the host was restarted during its state load");
    assert_eq!(rig.pid(0), Some(pid));
    assert_eq!(rig.restarts(0), 0);
}

/// A host killed by a signal is restarted at once: its crash report is written on another thread,
/// so the manager's lock (which the brain's questions wait on) never waits on the disk.
#[test]
fn a_crashed_host_restarts_without_waiting_for_its_report() {
    let _g = serial();
    let dir = std::env::temp_dir().join(format!("engine-faults-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut mgr = HostManager::new(&dir, &vsthost_path(), BLOCK as u32);
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (got, written) = std::sync::mpsc::channel::<engine::manager::HostCrash>();
    // A writer as slow as a /storage that hangs: it holds until the test lets it go.
    mgr.set_crash_writer(move |c| {
        let _ = hold.recv_timeout(Duration::from_secs(10));
        let _ = got.send(c);
    });
    let (slot, _side) = mgr.add(spec(vec![])).unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        mgr.tick(Instant::now());
        mgr.state(slot) == Some(HostState::Running)
    }));
    let pid = mgr.pid(slot).unwrap();
    signal(pid, libc::SIGKILL);
    let t0 = Instant::now();
    assert!(wait_until(Duration::from_secs(5), || {
        mgr.tick(Instant::now());
        mgr.pid(slot).is_some_and(|p| p != pid)
    }));
    assert!(t0.elapsed() < Duration::from_secs(3), "the restart waited {:?} for the report to be written", t0.elapsed());
    release.send(()).unwrap();
    let c = written.recv_timeout(Duration::from_secs(5)).expect("the crash reached the writer");
    assert_eq!((c.pid, c.signal), (pid, libc::SIGKILL));
    assert_eq!(c.plugin, vst2::testing::testplug_path().file_stem().unwrap().to_string_lossy());
    drop(mgr);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A brain that starts again beside a playing engine asks for each slot's saved sound. A slot
/// whose sound was edited and not saved runs the same plugin with another sound: it is kept,
/// the brain sets the saved sound on it, and it is not restarted (a restart cuts what plays).
#[test]
fn a_brain_restart_keeps_a_host_whose_sound_was_edited() {
    let _g = serial();
    let rig = Rig::new(&[vec![(0, 0.25)]]);
    rig.wait_playing();
    let id = rig.slots[0];
    let pid = rig.pid(0).expect("pid");
    // An edit the old brain remembered and never saved.
    rig.mgr().set_state(id, spec(vec![(0, 0.5)]).state);
    let saved = spec(vec![(0, 0.25)]);
    assert!(!rig.mgr().runs(id, &saved, None), "another sound is not this sound");
    assert_eq!(rig.mgr().adopt(id, &saved, None), Adopt::OtherSound);
    assert_eq!(rig.pid(0), Some(pid), "the host was restarted");
    // From now on the slot comes back with the saved sound.
    assert!(rig.mgr().runs(id, &saved, None));
    assert_eq!(rig.mgr().adopt(id, &saved, None), Adopt::Same);
    // Another plugin is no host to keep.
    let mut other = saved.clone();
    other.plugin = PathBuf::from("/nonexistent/other.so");
    assert_eq!(rig.mgr().adopt(id, &other, None), Adopt::No);
}
