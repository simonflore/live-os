// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! One plugin instance as its own process, serving jobs from one shared-memory slot.
//!
//! Usage: `vsthost --region <slot-N.shm> --spec <spec.json>`
//!
//! The wake FIFO is derived from the region path by replacing the `.shm` extension with `.fifo`
//! (`slot-3.shm` -> `slot-3.fifo`). The spec is a JSON `hostlink::spec::HostSpec`. The host exits
//! when its stdin reaches EOF (the manager holds the write end, so a dead manager takes it too).
//! Exit codes: 0 stdin closed, 2 load failure (state stays `Starting`), 64 bad usage.
use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::process::exit;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hostlink::spec::HostSpec;
use hostlink::{HostSide, HostState, Region, Wake};
use vst2::{MidiEvent, Plugin, MAX_EVENTS};

const USAGE: &str = "usage: vsthost --region <slot-N.shm> --spec <spec.json> [--cgroup <cgroup.procs>]\n\
    the wake FIFO is the region path with .shm replaced by .fifo";

/// Stack for each thread the plugin starts, KB (`default_thread_stack`).
const THREAD_STACK_KB: usize = 1024;

/// Sets the stack size new threads get when their creator does not choose one. True when set.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn default_thread_stack(bytes: usize) -> bool {
    extern "C" {
        fn pthread_setattr_default_np(attr: *const libc::pthread_attr_t) -> libc::c_int;
    }
    unsafe {
        let mut a: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_attr_init(&mut a) != 0 {
            return false;
        }
        let ok = libc::pthread_attr_setstacksize(&mut a, bytes) == 0 && pthread_setattr_default_np(&a) == 0;
        libc::pthread_attr_destroy(&mut a);
        ok
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn default_thread_stack(_bytes: usize) -> bool {
    false
}

/// The plugin's heap, MB: what malloc holds from the system (`arena`) and how much of that is
/// free inside it (`free`). Seen 14 Dec 2026: the stage piano and synth hosts grew by 54 to 138 MB
/// over a set tour, their memory spread over 4 to 5 malloc arenas (one per thread that allocates), all
/// locked. Logged after each sound load, to see how much of the growth is free space malloc
/// keeps (which a trim could give back) and how much the plugin really holds.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn heap_mb() -> (u64, u64) {
    // SAFETY: plain glibc query.
    let m = unsafe { libc::mallinfo2() };
    let arena = (m.arena + m.hblkhd) as u64 >> 20;
    (arena, m.fordblks as u64 >> 20)
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn heap_mb() -> (u64, u64) {
    (0, 0)
}

/// Caps how many malloc arenas the plugin's threads spread over (`VSTHOST_ARENAS`, unset: glibc's
/// default of 8 per core). Fewer arenas reuse each other's free space, but threads then share
/// arena locks: a plugin that allocates on its audio thread could wait on a loading thread. Off
/// until measured on the unit.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn cap_arenas(n: i32) -> bool {
    // SAFETY: set before the plugin is loaded, from the only thread.
    unsafe { libc::mallopt(libc::M_ARENA_MAX, n) == 1 }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn cap_arenas(_n: i32) -> bool {
    false
}

/// Minimum free heap inside glibc arenas (MB) before `trim_heap` runs `munlockall` +
/// `malloc_trim` + `mlockall`. Skipping below this avoids unlocking and re-faulting 26–200 MB
/// RT hosts on every sound/FX load when 0–7 MB would be reclaimed.
const TRIM_MIN_FREE_MB: u64 = 16;

fn should_trim(free_mb: u64, min_free_mb: u64) -> bool {
    free_mb >= min_free_mb
}

/// Gives free heap back after a sound load (`VSTHOST_TRIM=1`, off by default): with memory locked
/// malloc cannot return it (the kernel refuses to drop locked pages), so the host unlocks, trims
/// and locks again. Locking again brings back any page dropped meanwhile, on this thread, not the
/// audio thread.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_heap(locked: bool) {
    // SAFETY: plain libc calls; the audio thread keeps running on pages that stay mapped.
    unsafe {
        if locked {
            libc::munlockall();
        }
        libc::malloc_trim(0);
        if locked {
            libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE);
        }
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_heap(_locked: bool) {}

/// Maximum concurrent control socket connections.
const MAX_CTL_CONNS: usize = 16;
/// Maximum bytes accepted for a single JSON-line control request (8 MiB).
const MAX_CTL_LINE: u64 = 8 * 1024 * 1024;
/// Read/write timeout on a control socket connection.
const CTL_IO_TIMEOUT: Duration = Duration::from_secs(10);

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Option<(PathBuf, PathBuf, Option<PathBuf>)> {
    let (mut region, mut spec, mut cgroup) = (None, None, None);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--region" => region = it.next().map(PathBuf::from),
            "--spec" => spec = it.next().map(PathBuf::from),
            "--cgroup" => cgroup = it.next().map(PathBuf::from),
            _ => {}
        }
    }
    Some((region?, spec?, cgroup))
}

fn args() -> (PathBuf, PathBuf, Option<PathBuf>) {
    match parse_args(std::env::args().skip(1)) {
        Some(a) => a,
        None => {
            eprintln!("{USAGE}");
            exit(64);
        }
    }
}

/// Moves this process into the cgroup v2 whose `cgroup.procs` is at `path` (writing "0\n").
/// Called before opening SHM or loading the plugin so all memory counts toward the slot's cap
/// without requiring `pre_exec` / `fork()` in `lived`.
fn join_cgroup(path: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.write_all(b"0\n")
}

fn fail(msg: String) -> ! {
    eprintln!("vsthost: {msg}");
    exit(2);
}

fn main() {
    common::panic::abort_unless_caught(&[]);
    let (region_path, spec_path, cgroup_path) = args();
    if let Some(procs) = cgroup_path {
        if let Err(e) = join_cgroup(&procs) {
            eprintln!("vsthost: warning: cgroup join {} failed: {e}", procs.display());
        }
    }
    let fifo_path = region_path.with_extension("fifo");

    // Exit when the manager goes away; a plugin that wedges must not keep us alive.
    std::thread::spawn(|| {
        let mut buf = [0u8; 64];
        let mut stdin = std::io::stdin();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => unsafe { libc::_exit(0) },
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => unsafe { libc::_exit(0) },
                Ok(_) => {}
            }
        }
    });

    let region = Arc::new(Region::open(&region_path).unwrap_or_else(|e| fail(format!("region {}: {e}", region_path.display()))));
    let wake = Wake::open_reader(&fifo_path).unwrap_or_else(|e| fail(format!("fifo {}: {e}", fifo_path.display())));
    let spec: HostSpec = std::fs::read_to_string(&spec_path)
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| fail(format!("spec {}: {e}", spec_path.display())));
    // Keep plugin loading, `mlockall()` faulting, `worker`/`ctl` threads, and plugin background
    // I/O threads off the real-time audio
    // big cores (4–7) and DMA IRQ core (1). Only the audio thread later moves to `rt.cpu` in
    // `setup_with`.
    if spec.rt.is_some() {
        let load = common::rt::load_cpus(common::device::Profile::here().cpus);
        common::rt::pin_many(&load);
    }

    // Stamp the generation of our own spawn before the slow load: if the manager has already
    // replaced us by the time the load finishes, our results are ignored and we stay quiet.
    let mut host = HostSide::new(region.clone(), wake);
    let generation = host.generation();
    let current = || region.shared().generation.load(Ordering::Acquire) == generation;
    let set_state = |st: HostState| {
        if current() {
            region.shared().state.store(st.to_raw(), Ordering::Release);
        }
    };

    set_state(HostState::Starting);
    // Test hook: hold the load up so a test can supersede this host mid-load.
    if let Some(ms) = std::env::var("VSTHOST_LOAD_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    // Threads the plugin starts get `THREAD_STACK_KB` of stack, not the 8 MB the stack limit
    // gives by default: every page of a stack is locked and brought in (mlockall below), so each
    // plugin thread cost 8 MB. Measured 2026-12-14 in a test process: four threads 34 MB, 6 MB with
    // 1 MB stacks. Plugins are written for 1 MB (Windows' default; macOS gives 512 KB).
    // VSTHOST_THREAD_STACK_KB sets another size, 0 keeps the default.
    let stack_kb = std::env::var("VSTHOST_THREAD_STACK_KB").ok().and_then(|v| v.parse().ok()).unwrap_or(THREAD_STACK_KB);
    if stack_kb > 0 && !default_thread_stack(stack_kb * 1024) {
        eprintln!("vsthost: warning: thread stack size not set, plugin threads take the default");
    }
    if let Some(n) = std::env::var("VSTHOST_ARENAS").ok().and_then(|v| v.parse::<i32>().ok()).filter(|&n| n > 0) {
        if !cap_arenas(n) {
            eprintln!("vsthost: warning: malloc arenas not capped");
        }
    }
    let mut plugin = vst2::resolve::library_path(&spec.plugin)
        .and_then(|lib| Plugin::load(&lib))
        .unwrap_or_else(|e| fail(format!("load {}: {e}", spec.plugin.display())));
    plugin.open_like_mpc(44100.0, 128, Some(&spec.state)).unwrap_or_else(|e| fail(format!("open: {e}")));

    let block = (spec.block as usize).min(region.max_block());
    // After the load: the slow load runs at normal priority, and mlockall's MCL_CURRENT then
    // covers everything the plugin allocated or mapped while loading (sample data included).
    // The control line (hostlink::ctl) runs on its own thread, beside the audio thread, as a
    // DAW's editor calls a plugin while it plays: a slow request (a large plugin's program, a panel
    // query) never makes this host late. Spawned before the RT setup, so its threads stay at
    // normal priority and on any core instead of inheriting the audio thread's FIFO priority.
    // VSTHOST_CTL_ON_AUDIO=1 brings back the old way (requests between two blocks), for a
    // plugin that can't take calls from two threads.
    let on_audio = std::env::var_os("VSTHOST_CTL_ON_AUDIO").is_some_and(|v| v == "1");
    let audio = Arc::new(Audio::default());
    let inbox: Arc<Mutex<VecDeque<Job>>> = Arc::new(Mutex::new(VecDeque::new()));
    if current() {
        let ctl = plugin.ctl();
        // Locked below (the RT setup) unless asked to lock only touched pages, where a trim is left
        // alone: relocking would differ.
        let locked = spec.rt.is_some();
        let jobs = spawn_worker(ctl, region.clone(), generation, audio.clone(), on_audio.then(|| inbox.clone()), locked);
        spawn_ctl(hostlink::ctl::path_for(&region_path), jobs);
    }
    let mut events: Vec<MidiEvent> = Vec::with_capacity(MAX_EVENTS);
    let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut todo: Vec<Job> = Vec::with_capacity(16);
    let mut fade = Fade::default();
    // A plugin silent this long (`vst2::idle::WAIT_SECS`) with nothing held stops being called until
    // something comes in (`vst2::idle`). VSTHOST_NO_IDLE=1 calls it every block, for a plugin
    // that makes sound on its own; VSTHOST_IDLE_BLOCKS sets the wait (tests).
    let idle_blocks = std::env::var("VSTHOST_IDLE_BLOCKS").ok().and_then(|v| v.parse().ok()).unwrap_or(vst2::idle::wait_blocks(block, 44100));
    let mut idle = (!std::env::var_os("VSTHOST_NO_IDLE").is_some_and(|v| v == "1")).then(|| vst2::idle::Idle::new(idle_blocks));
    if let Some(rt) = spec.rt {
        // Memory is locked and brought in whole BEFORE pinning and entering SCHED_FIFO
        // (`common::rt::setup_with`), so faulting sample/plugin pages never starves running hosts.
        // VSTHOST_MLOCK=onfault locks pages only as they are touched: smaller, but the audio
        // thread then faults on what the load mapped and did not touch.
        let lock = if std::env::var_os("VSTHOST_MLOCK").is_some_and(|v| v == "onfault") { common::rt::Lock::OnFault } else { common::rt::Lock::All };
        let st = common::rt::setup_with("vsthost", rt.cpu, rt.prio, lock);
        common::rt::flush_to_zero();
        eprintln!("vsthost: rt fifo={} affinity={} mlocked={} (cpu {:?}, prio {})", st.fifo, st.affinity, st.mlocked, rt.cpu, rt.prio);
    }
    set_state(HostState::Running);
    loop {
        // An FX host's job carries audio in; it is processed in place.
        let (k, frames) = host.next_job_with_input(&mut events, &mut l, &mut r);
        let t0 = Instant::now();
        let bpm = audio.tempo.swap(0, Ordering::AcqRel);
        if bpm != 0 {
            plugin.set_tempo(f64::from_bits(bpm));
        }
        let input_heard = frames > 0 && vst2::idle::peak(&l[..frames], &r[..frames]) >= vst2::idle::SILENT;
        if idle.as_mut().is_some_and(|i| !i.should_process(&events, input_heard)) {
            // Silent a while with nothing held or coming in: silence, without the plugin.
            l.fill(0.0);
            r.fill(0.0);
        } else {
            if !events.is_empty() {
                region.shared().woke_events.fetch_add(1, Ordering::Relaxed);
            } else if input_heard {
                region.shared().woke_input.fetch_add(1, Ordering::Relaxed);
            }
            if frames == 0 {
                plugin.process(&events, &mut l, &mut r);
            } else {
                l[frames..].fill(0.0);
                r[frames..].fill(0.0);
                plugin.process_in_place(&events, &mut l, &mut r);
            }
            if let Some(i) = idle.as_mut() {
                i.processed(vst2::idle::peak(&l, &r));
            }
        }
        fade.apply(&audio, &mut l, &mut r);
        host.publish(k, &l, &r, t0.elapsed().as_nanos() as u64);
        if !on_audio {
            continue;
        }
        if let Ok(mut q) = inbox.try_lock() {
            while todo.len() < todo.capacity() {
                match q.pop_front() {
                    Some(j) => todo.push(j),
                    None => break,
                }
            }
        }
        if !todo.is_empty() {
            // A program or state load can hold this thread past the stall rule: say so first.
            host.set_ctl_busy(true);
            for (req, answer) in todo.drain(..) {
                let _ = answer.send(hostlink::ctl::serve(&mut plugin, req));
            }
            host.set_ctl_busy(false);
        }
    }
}

/// What the control thread tells the audio thread.
#[derive(Default)]
struct Audio {
    /// A tempo to hand the plugin before the next block (f64 bits); 0: none.
    tempo: AtomicU64,
    /// 0 = unmuted; non-zero = unique mute epoch for the current sound load.
    mute_epoch: AtomicU64,
    /// Latest mute epoch for which the audio thread has completed fading out to silence.
    silent_epoch: AtomicU64,
}

/// The audio thread's side of the fade around a sound load: one block down, one block up, so
/// the old sound does not jump into the new one (a click).
struct Fade {
    gain: f32,
}

impl Default for Fade {
    fn default() -> Fade {
        Fade { gain: 1.0 }
    }
}

impl Fade {
    fn apply(&mut self, a: &Audio, l: &mut [f32], r: &mut [f32]) {
        let epoch = a.mute_epoch.load(Ordering::Acquire);
        let target = if epoch != 0 { 0.0 } else { 1.0 };
        if self.gain == target {
            if target == 0.0 {
                l.fill(0.0);
                r.fill(0.0);
                a.silent_epoch.store(epoch, Ordering::Release);
            }
            return;
        }
        let n = l.len().min(r.len());
        let from = self.gain;
        for i in 0..n {
            let g = from + (target - from) * (i + 1) as f32 / n as f32;
            l[i] *= g;
            r[i] *= g;
        }
        self.gain = target;
        if target == 0.0 {
            a.silent_epoch.store(epoch, Ordering::Release);
        }
    }
}

/// How long a sound load waits for the fade-out: a host that gets no jobs (the engine paused)
/// never fades, and the load goes ahead anyway.
const FADE_WAIT: Duration = Duration::from_millis(30);

/// The control thread: runs the requests one at a time, beside the audio thread (or hands
/// them to it, `on_audio`). Returns where the connections send their requests.
fn spawn_worker(
    ctl: vst2::Ctl,
    region: Arc<Region>,
    generation: u32,
    audio: Arc<Audio>,
    on_audio: Option<Arc<Mutex<VecDeque<Job>>>>,
    locked: bool,
) -> std::sync::mpsc::Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    let onfault = std::env::var_os("VSTHOST_MLOCK").is_some_and(|v| v == "onfault");
    let trim = std::env::var_os("VSTHOST_TRIM").is_some_and(|v| v == "1") && !(locked && onfault);
    let trim_min_mb = std::env::var("VSTHOST_TRIM_MIN_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(TRIM_MIN_FREE_MB);
    std::thread::spawn(move || {
        let mut next_epoch = 0u64;
        let is_current = || region.shared().generation.load(Ordering::Acquire) == generation;
        for (req, answer) in rx {
            if let Some(inbox) = &on_audio {
                inbox.lock().unwrap().push_back((req, answer));
                continue;
            }
            let resp = match req {
                hostlink::ctl::Req::Tempo { bpm } => {
                    if bpm.is_finite() && bpm > 0.0 {
                        audio.tempo.store(bpm.to_bits(), Ordering::Release);
                    }
                    hostlink::ctl::Resp::Ok
                }
                req => {
                    let load = hostlink::ctl::loads_a_sound(&req);
                    if load {
                        next_epoch = next_epoch.wrapping_add(1).max(1);
                        audio.mute_epoch.store(next_epoch, Ordering::Release);
                        let t = Instant::now();
                        while audio.silent_epoch.load(Ordering::Acquire) != next_epoch && t.elapsed() < FADE_WAIT {
                            std::thread::sleep(Duration::from_micros(500));
                        }
                    }
                    // The plugin may hold its audio thread on its own lock meanwhile: no hang.
                    if is_current() {
                        region.shared().ctl_busy.store(1, Ordering::Release);
                    }
                    let resp = hostlink::ctl::serve_ctl(&ctl, req);
                    if is_current() {
                        region.shared().ctl_busy.store(0, Ordering::Release);
                    }
                    if load {
                        // Still faded out: a malloc lock held here costs no heard block.
                        let (before, free) = heap_mb();
                        if trim && should_trim(free, trim_min_mb) {
                            trim_heap(locked);
                            let (after, left) = heap_mb();
                            eprintln!("vsthost: heap after a load {before} MB ({free} free), trimmed to {after} MB ({left} free)");
                        } else {
                            eprintln!("vsthost: heap after a load {before} MB ({free} free)");
                        }
                        audio.mute_epoch.store(0, Ordering::Release);
                    }
                    resp
                }
            };
            let _ = answer.send(resp);
        }
    });
    tx
}

type Job = (hostlink::ctl::Req, std::sync::mpsc::SyncSender<hostlink::ctl::Resp>);

struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Listens on the control socket; one thread per connection (capped at `MAX_CTL_CONNS`),
/// one request at a time.
fn spawn_ctl(path: PathBuf, jobs: std::sync::mpsc::Sender<Job>) {
    let _ = std::fs::remove_file(&path);
    let listener = match std::os::unix::net::UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("vsthost: control socket {}: {e}", path.display());
            return;
        }
    };
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            // Reserve a connection slot; reject excess connections instead of spawning unbounded threads.
            let mut cur = active.load(Ordering::Acquire);
            let reserved = loop {
                if cur >= MAX_CTL_CONNS {
                    break false;
                }
                match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => break true,
                    Err(v) => cur = v,
                }
            };
            if !reserved {
                drop(conn);
                continue;
            }
            let guard = ConnGuard(active.clone());
            let jobs = jobs.clone();
            std::thread::spawn(move || {
                let _guard = guard;
                use std::io::{BufRead, Write};
                let _ = conn.set_read_timeout(Some(CTL_IO_TIMEOUT));
                let _ = conn.set_write_timeout(Some(CTL_IO_TIMEOUT));
                let mut w = match conn.try_clone() {
                    Ok(w) => w,
                    Err(_) => return,
                };
                let mut reader = std::io::BufReader::new(conn);
                let mut line = String::new();
                loop {
                    line.clear();
                    let n = match (&mut reader).take(MAX_CTL_LINE + 1).read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    if n as u64 > MAX_CTL_LINE || (!line.ends_with('\n') && n as u64 == MAX_CTL_LINE) {
                        let resp = hostlink::ctl::Resp::Error { message: "request too large".into() };
                        let mut out = serde_json::to_string(&resp).unwrap_or_default();
                        out.push('\n');
                        let _ = w.write_all(out.as_bytes());
                        return;
                    }
                    let resp = match serde_json::from_str::<hostlink::ctl::Req>(&line) {
                        Ok(req) => {
                            let (tx, rx) = std::sync::mpsc::sync_channel(1);
                            let _ = jobs.send((req, tx));
                            rx.recv_timeout(CTL_IO_TIMEOUT).unwrap_or(hostlink::ctl::Resp::Error {
                                message: "the host did not answer in time".into(),
                            })
                        }
                        Err(e) => hostlink::ctl::Resp::Error { message: format!("bad request: {e}") },
                    };
                    let mut out = serde_json::to_string(&resp).unwrap_or_default();
                    out.push('\n');
                    if w.write_all(out.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_to_back_mute_epochs_never_observe_stale_silent() {
        let audio = Audio::default();
        let mut fade = Fade::default();
        let (mut l, mut r) = (vec![1.0; 16], vec![1.0; 16]);

        // Load 1 requests mute with epoch 1.
        audio.mute_epoch.store(1, Ordering::Release);
        assert_ne!(audio.silent_epoch.load(Ordering::Acquire), 1);
        fade.apply(&audio, &mut l, &mut r);
        assert_eq!(audio.silent_epoch.load(Ordering::Acquire), 1);
        assert_eq!(l[15], 0.0);

        // Load 1 unmutes, and immediately Load 2 requests mute with epoch 2 BEFORE audio thread runs.
        audio.mute_epoch.store(0, Ordering::Release);
        audio.mute_epoch.store(2, Ordering::Release);
        // Load 2 MUST NOT observe stale silent_epoch == 1 as ready.
        assert_ne!(audio.silent_epoch.load(Ordering::Acquire), 2);
        l.fill(1.0);
        r.fill(1.0);
        fade.apply(&audio, &mut l, &mut r);
        assert_eq!(audio.silent_epoch.load(Ordering::Acquire), 2);
        assert!(l.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn should_trim_skips_small_free_heaps() {
        assert!(!should_trim(0, TRIM_MIN_FREE_MB));
        assert!(!should_trim(7, TRIM_MIN_FREE_MB));
        assert!(!should_trim(15, TRIM_MIN_FREE_MB));
        assert!(should_trim(16, TRIM_MIN_FREE_MB));
        assert!(should_trim(64, TRIM_MIN_FREE_MB));
    }

    #[test]
    fn parse_args_accepts_optional_cgroup_and_join_writes_zero() {
        let a = parse_args(["--region", "/tmp/s.shm", "--spec", "/tmp/s.json"].into_iter().map(String::from)).unwrap();
        assert_eq!(a, (PathBuf::from("/tmp/s.shm"), PathBuf::from("/tmp/s.json"), None));
        let b = parse_args(["--cgroup", "/sys/fs/cgroup/host-1/cgroup.procs", "--region", "/tmp/s.shm", "--spec", "/tmp/s.json"].into_iter().map(String::from)).unwrap();
        assert_eq!(b.2, Some(PathBuf::from("/sys/fs/cgroup/host-1/cgroup.procs")));
        let path = std::env::temp_dir().join(format!("vsthost-cgroup-test-{}.procs", std::process::id()));
        std::fs::write(&path, "").unwrap();
        join_cgroup(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "0\n");
        let _ = std::fs::remove_file(&path);
    }
}
