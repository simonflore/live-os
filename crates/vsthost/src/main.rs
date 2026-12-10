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
use std::io::Read;
use std::path::PathBuf;
use std::process::exit;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use hostlink::spec::HostSpec;
use hostlink::{HostSide, HostState, Region, Wake};
use vst2::{MidiEvent, Plugin, MAX_EVENTS};

const USAGE: &str = "usage: vsthost --region <slot-N.shm> --spec <spec.json>\n\
    the wake FIFO is the region path with .shm replaced by .fifo";

fn args() -> (PathBuf, PathBuf) {
    let (mut region, mut spec) = (None, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--region" => region = it.next().map(PathBuf::from),
            "--spec" => spec = it.next().map(PathBuf::from),
            _ => {}
        }
    }
    match (region, spec) {
        (Some(r), Some(s)) => (r, s),
        _ => {
            eprintln!("{USAGE}");
            exit(64);
        }
    }
}

fn fail(msg: String) -> ! {
    eprintln!("vsthost: {msg}");
    exit(2);
}

fn main() {
    common::panic::abort_unless_caught(&[]);
    let (region_path, spec_path) = args();
    let fifo_path = region_path.with_extension("fifo");

    // Exit when the manager goes away; a plugin that wedges must not keep us alive.
    std::thread::spawn(|| {
        let mut buf = [0u8; 64];
        let mut stdin = std::io::stdin();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => unsafe { libc::_exit(0) },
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
        let jobs = spawn_worker(ctl, region.clone(), audio.clone(), on_audio.then(|| inbox.clone()));
        spawn_ctl(hostlink::ctl::path_for(&region_path), jobs);
    }
    if let Some(rt) = spec.rt {
        let st = common::rt::setup("vsthost", rt.cpu, rt.prio);
        common::rt::flush_to_zero();
        eprintln!("vsthost: rt fifo={} affinity={} mlocked={} (cpu {:?}, prio {})", st.fifo, st.affinity, st.mlocked, rt.cpu, rt.prio);
    }
    set_state(HostState::Running);

    let mut events: Vec<MidiEvent> = Vec::with_capacity(MAX_EVENTS);
    let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut todo: Vec<Job> = Vec::with_capacity(16);
    let mut fade = Fade::default();
    loop {
        // An FX host's job carries audio in; it is processed in place.
        let (k, frames) = host.next_job_with_input(&mut events, &mut l, &mut r);
        let t0 = Instant::now();
        let bpm = audio.tempo.swap(0, Ordering::AcqRel);
        if bpm != 0 {
            plugin.set_tempo(f64::from_bits(bpm));
        }
        if frames == 0 {
            plugin.process(&events, &mut l, &mut r);
        } else {
            l[frames..].fill(0.0);
            r[frames..].fill(0.0);
            plugin.process_in_place(&events, &mut l, &mut r);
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
    /// Fade the output out (a sound is about to be loaded) and keep it silent until cleared.
    mute: AtomicBool,
    /// The output has faded all the way out: the control thread may load the sound now.
    silent: AtomicBool,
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
        let target = if a.mute.load(Ordering::Acquire) { 0.0 } else { 1.0 };
        if self.gain == target {
            if target == 0.0 {
                l.fill(0.0);
                r.fill(0.0);
                a.silent.store(true, Ordering::Release);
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
        a.silent.store(target == 0.0, Ordering::Release);
    }
}

/// How long a sound load waits for the fade-out: a host that gets no jobs (the engine paused)
/// never fades, and the load goes ahead anyway.
const FADE_WAIT: std::time::Duration = std::time::Duration::from_millis(30);

/// The control thread: runs the requests one at a time, beside the audio thread (or hands
/// them to it, `on_audio`). Returns where the connections send their requests.
fn spawn_worker(ctl: vst2::Ctl, region: Arc<Region>, audio: Arc<Audio>, on_audio: Option<Arc<Mutex<VecDeque<Job>>>>) -> std::sync::mpsc::Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    std::thread::spawn(move || {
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
                        audio.mute.store(true, Ordering::Release);
                        let t = Instant::now();
                        while !audio.silent.load(Ordering::Acquire) && t.elapsed() < FADE_WAIT {
                            std::thread::sleep(std::time::Duration::from_micros(500));
                        }
                    }
                    // The plugin may hold its audio thread on its own lock meanwhile: no hang.
                    region.shared().ctl_busy.store(1, Ordering::Release);
                    let resp = hostlink::ctl::serve_ctl(&ctl, req);
                    region.shared().ctl_busy.store(0, Ordering::Release);
                    if load {
                        audio.mute.store(false, Ordering::Release);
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

/// Listens on the control socket; one thread per connection, one request at a time.
fn spawn_ctl(path: PathBuf, jobs: std::sync::mpsc::Sender<Job>) {
    let _ = std::fs::remove_file(&path);
    let listener = match std::os::unix::net::UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("vsthost: control socket {}: {e}", path.display());
            return;
        }
    };
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let jobs = jobs.clone();
            std::thread::spawn(move || {
                use std::io::{BufRead, Write};
                let mut w = match conn.try_clone() {
                    Ok(w) => w,
                    Err(_) => return,
                };
                for line in std::io::BufReader::new(conn).lines() {
                    let Ok(line) = line else { return };
                    let resp = match serde_json::from_str::<hostlink::ctl::Req>(&line) {
                        Ok(req) => {
                            let (tx, rx) = std::sync::mpsc::sync_channel(1);
                            let _ = jobs.send((req, tx));
                            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap_or(hostlink::ctl::Resp::Error {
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
