// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Drives the built `vsthost` binary through a real region and FIFO.
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hostlink::spec::{HostSpec, RtSpec};
use hostlink::{Collected, EngineSide, HostState, Region, Wake};
use vst2::{MidiEvent, PluginState};

const BLOCK: usize = 128;
static N: AtomicUsize = AtomicUsize::new(0);

struct Rig {
    child: Child,
    engine: EngineSide,
    region: Arc<Region>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn spawn(plugin: PathBuf, state: PluginState) -> Rig {
    spawn_with(plugin, state, 0, None, None)
}

fn spawn_with(plugin: PathBuf, state: PluginState, generation: u32, load_delay_ms: Option<u32>, rt: Option<RtSpec>) -> Rig {
    spawn_env(plugin, state, generation, load_delay_ms, rt, &[])
}

fn spawn_env(plugin: PathBuf, state: PluginState, generation: u32, load_delay_ms: Option<u32>, rt: Option<RtSpec>, env: &[(&str, &str)]) -> Rig {
    let dir = std::env::temp_dir().join(format!("vsthost-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let (shm, fifo, spec) = (dir.join("slot-0.shm"), dir.join("slot-0.fifo"), dir.join("spec.json"));
    let region = Arc::new(Region::create(&shm, BLOCK as u32).unwrap());
    Wake::create(&fifo).unwrap();
    region.shared().generation.store(generation, Ordering::Release);
    let engine = EngineSide::new(region.clone(), Wake::open_writer(&fifo).unwrap());
    let s = HostSpec { plugin, state, block: BLOCK as u32, rt };
    std::fs::write(&spec, serde_json::to_string(&s).unwrap()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vsthost"));
    if let Some(ms) = load_delay_ms {
        cmd.env("VSTHOST_LOAD_DELAY_MS", ms.to_string());
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let child = cmd
        .arg("--region").arg(&shm).arg("--spec").arg(&spec)
        .stdin(Stdio::piped())
        .stderr(std::fs::File::create(dir.join("stderr.log")).unwrap())
        .spawn()
        .unwrap();
    Rig { child, engine, region, dir }
}

fn wait_running(r: &Rig) {
    let t = Instant::now();
    while r.region.shared().state.load(Ordering::Acquire) != HostState::Running.to_raw() {
        assert!(t.elapsed() < Duration::from_secs(2), "host never reached Running");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Posts a note-on at job 0 and collects until `jobs` jobs are done; returns the peak per Ready block.
fn peaks(r: &mut Rig, jobs: u64) -> Vec<f32> {
    let (mut l, mut rr) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    let mut out = vec![];
    for k in 0..jobs {
        let ev = [MidiEvent { delta_frames: 0, data: [0x90, 60, 100] }];
        r.engine.post(k, if k == 0 { &ev } else { &[] });
        std::thread::sleep(Duration::from_millis(3));
        if k > 0 {
            if let Collected::Ready { .. } = r.engine.collect(k - 1, &mut l, &mut rr) {
                out.push(l.iter().chain(rr.iter()).fold(0.0f32, |m, s| m.max(s.abs())));
            }
        }
    }
    out
}

#[test]
fn hosts_testplug_and_returns_audio() {
    let mut r = spawn(vst2::testing::testplug_path(), PluginState::default());
    wait_running(&r);
    let p = peaks(&mut r, 50);
    assert!(p.iter().any(|m| *m > 0.01), "no audio in {} ready blocks", p.len());
}

#[test]
fn sets_up_rt_after_load_and_keeps_serving() {
    let rt = RtSpec { cpu: None, prio: 10 };
    let mut r = spawn_with(vst2::testing::testplug_path(), PluginState::default(), 0, None, Some(rt));
    wait_running(&r);
    let p = peaks(&mut r, 50);
    assert!(p.iter().any(|m| *m > 0.01), "no audio in {} ready blocks", p.len());
    // Whether each step is granted depends on the machine; the host says what it got.
    let log = std::fs::read_to_string(r.dir.join("stderr.log")).unwrap();
    assert!(log.contains("vsthost: rt fifo="), "no rt line in: {log}");
}

#[test]
fn applies_the_spec_state() {
    let st = PluginState { params: vec![(0, 0.0)], ..PluginState::default() };
    let mut r = spawn(vst2::testing::testplug_path(), st);
    wait_running(&r);
    let p = peaks(&mut r, 50);
    assert!(!p.is_empty(), "no blocks collected");
    assert!(p.iter().all(|m| *m < 1e-6), "gain 0 should be silent: {p:?}");
}

#[test]
fn exits_when_stdin_closes() {
    let mut r = spawn(vst2::testing::testplug_path(), PluginState::default());
    wait_running(&r);
    drop(r.child.stdin.take());
    let t = Instant::now();
    while r.child.try_wait().unwrap().is_none() {
        assert!(t.elapsed() < Duration::from_secs(1), "host did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn bad_plugin_exits_2() {
    let bad = std::env::temp_dir().join(format!("vsthost-bad-{}.txt", std::process::id()));
    std::fs::write(&bad, "not a plugin").unwrap();
    let mut r = spawn(bad.clone(), PluginState::default());
    let t = Instant::now();
    let status = loop {
        if let Some(s) = r.child.try_wait().unwrap() {
            break s;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "host did not exit");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(2));
    assert_eq!(r.region.shared().state.load(Ordering::Acquire), HostState::Starting.to_raw());
    let _ = std::fs::remove_file(bad);
}

#[test]
fn stamps_the_generation_it_was_spawned_with() {
    let mut r = spawn_with(vst2::testing::testplug_path(), PluginState::default(), 3, None, None);
    wait_running(&r);
    let p = peaks(&mut r, 50);
    assert!(p.iter().any(|m| *m > 0.01), "generation-3 host's blocks were not accepted");
}

#[test]
fn a_host_that_was_superseded_while_loading_never_runs_or_publishes() {
    // The load is held up 600 ms; the generation is bumped while it is stuck, as the manager
    // does before it spawns a replacement.
    let mut r = spawn_with(vst2::testing::testplug_path(), PluginState::default(), 3, Some(600), None);
    let t = Instant::now();
    while r.region.shared().state.load(Ordering::Acquire) != HostState::Starting.to_raw() {
        assert!(t.elapsed() < Duration::from_secs(2), "host never reached Starting");
        std::thread::sleep(Duration::from_millis(2));
    }
    r.region.shared().generation.store(4, Ordering::Release);
    r.region.shared().state.store(HostState::Starting.to_raw(), Ordering::Release);
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(r.region.shared().state.load(Ordering::Acquire), HostState::Starting.to_raw(), "stale host set Running");
    assert!(peaks(&mut r, 30).is_empty(), "blocks of a stale generation were accepted");
}

/// The control socket next to the rig's region.
fn ctl_path(r: &Rig) -> PathBuf {
    hostlink::ctl::path_for(&r.dir.join("slot-0.shm"))
}

/// Plays a held note at the pace of the real engine (one job per period, collected one period
/// late) for `jobs` periods, running `during` on another thread from period `at`. Returns every
/// period's block, `None` for a miss.
fn play_while(r: &mut Rig, jobs: u64, at: u64, during: impl FnOnce(PathBuf) + Send + 'static) -> Vec<Option<Vec<f32>>> {
    let (mut l, mut rr) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    let mut out = vec![];
    let mut during = Some(during);
    let mut worker = None;
    let period = Duration::from_secs_f64(BLOCK as f64 / 44100.0);
    let t0 = Instant::now();
    for k in 0..jobs {
        if k == at {
            let (f, sock) = (during.take().unwrap(), ctl_path(r));
            worker = Some(std::thread::spawn(move || f(sock)));
        }
        let ev = [MidiEvent { delta_frames: 0, data: [0x90, 60, 100] }];
        r.engine.post(k, if k == 0 { &ev } else { &[] });
        // Sleep to the next period boundary, as the codec would wake the engine.
        let next = t0 + period * (k as u32 + 1);
        if let Some(d) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(d);
        }
        if k > 0 {
            out.push(match r.engine.collect(k - 1, &mut l, &mut rr) {
                Collected::Ready { .. } => Some(l.to_vec()),
                Collected::Missed => None,
            });
        }
    }
    if let Some(w) = worker {
        w.join().unwrap();
    }
    out
}

/// A state load that takes 100 ms (a large plugin's program) runs beside the audio, not on its thread:
/// the host keeps delivering every block meanwhile, so nothing drops out at a preset change.
#[test]
fn a_slow_state_load_does_not_stop_the_audio() {
    let mut r = spawn_env(vst2::testing::testplug_path(), PluginState::default(), 0, None, None, &[("TESTPLUG_SLOW_SET_CHUNK_MS", "100")]);
    wait_running(&r);
    let blocks = play_while(&mut r, 200, 40, |sock| {
        let state = PluginState { program: 0, chunk: Some([0.5f32.to_le_bytes(), 0.0f32.to_le_bytes()].concat()), params: vec![] };
        let got = hostlink::ctl::call(&sock, &hostlink::ctl::Req::SetState { state }, Duration::from_secs(3));
        assert!(matches!(got, Ok(hostlink::ctl::Resp::Ok)), "{got:?}");
    });
    let missed = blocks.iter().skip(5).filter(|b| b.is_none()).count();
    // A loaded test machine may miss the odd period; a 100 ms load on the audio thread misses ~34.
    assert!(missed <= 3, "{missed} of {} periods missed around a 100 ms state load", blocks.len());
}

/// A flood of panel requests (what a finger on a drawbar or a turning Q-Link causes) never makes
/// the host late.
#[test]
fn panel_requests_do_not_make_the_host_late() {
    let mut r = spawn_env(vst2::testing::testplug_path(), PluginState::default(), 0, None, None, &[("TESTPLUG_SLOW_QUERY_MS", "8")]);
    wait_running(&r);
    let blocks = play_while(&mut r, 200, 20, |sock| {
        use hostlink::ctl::{call, Req};
        let t = Instant::now();
        let mut i = 0;
        while t.elapsed() < Duration::from_millis(400) {
            let v = (i % 9) as f32 / 8.0;
            let _ = call(&sock, &Req::SetParam { index: 0, value: 0.4 + v * 0.1 }, Duration::from_secs(1));
            let _ = call(&sock, &Req::Query { q: r#"{"q":"big"}"#.into() }, Duration::from_secs(1));
            let _ = call(&sock, &Req::Params { first: 0, count: 2 }, Duration::from_secs(1));
            let _ = call(&sock, &Req::GetState, Duration::from_secs(1));
            i += 1;
        }
    });
    let missed = blocks.iter().skip(5).filter(|b| b.is_none()).count();
    assert!(missed <= 3, "{missed} of {} periods missed under panel requests", blocks.len());
}

/// A preset change on a sounding instance fades out, loads and fades back in: no step in the
/// waveform (a click) where the new state takes over.
#[test]
fn a_state_change_on_a_held_note_does_not_click() {
    let mut r = spawn(vst2::testing::testplug_path(), PluginState::default());
    wait_running(&r);
    let blocks = play_while(&mut r, 120, 40, |sock| {
        // Level 0.8 -> 0.1: an instant jump would step the sine by up to 0.35.
        let state = PluginState { program: 0, chunk: Some([0.1f32.to_le_bytes(), 0.0f32.to_le_bytes()].concat()), params: vec![] };
        let got = hostlink::ctl::call(&sock, &hostlink::ctl::Req::SetState { state }, Duration::from_secs(3));
        assert!(matches!(got, Ok(hostlink::ctl::Resp::Ok)), "{got:?}");
    });
    let mut worst = 0.0f32;
    let mut prev: Option<f32> = None;
    for b in blocks.iter().skip(3) {
        match b {
            Some(b) => {
                for &s in b {
                    if let Some(p) = prev {
                        worst = worst.max((s - p).abs());
                    }
                    prev = Some(s);
                }
            }
            None => prev = None,
        }
    }
    // A 262 Hz sine at amplitude 0.4 moves at most 0.015 per sample.
    assert!(worst < 0.05, "a step of {worst} in the waveform at the state change");
    let last = blocks.last().unwrap().as_ref().expect("audio at the end");
    let peak = last.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.05).abs() < 0.01, "the new level plays at the end: peak {peak}");
}

/// VSTHOST_CTL_ON_AUDIO=1, for a plugin that can't take calls from two threads: requests still
/// work, run between two blocks as before.
#[test]
fn ctl_on_the_audio_thread_still_serves() {
    let mut r = spawn_env(vst2::testing::testplug_path(), PluginState::default(), 0, None, None, &[("VSTHOST_CTL_ON_AUDIO", "1")]);
    wait_running(&r);
    let blocks = play_while(&mut r, 60, 10, |sock| {
        use hostlink::ctl::{call, Req, Resp};
        match call(&sock, &Req::SetParam { index: 0, value: 0.25 }, Duration::from_secs(2)) {
            Ok(Resp::Param { param }) => assert_eq!(param.value, 0.25),
            other => panic!("{other:?}"),
        }
        assert!(matches!(call(&sock, &Req::Tempo { bpm: 90.0 }, Duration::from_secs(2)), Ok(Resp::Ok)));
    });
    let last = blocks.last().unwrap().as_ref().expect("audio at the end");
    let peak = last.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.125).abs() < 0.01, "level 0.25 plays: peak {peak}");
}

/// Seen 2026-12-13: idle device layers took 13-15% of a block each. A host whose plugin was silent
/// a while with nothing held skips it (process time ~0) yet publishes every block, and a note
/// wakes it in the very block it comes in.
#[test]
fn a_silent_host_skips_the_plugin_and_a_note_wakes_it_in_the_same_block() {
    let mut r = spawn_env(vst2::testing::testplug_path(), PluginState::default(), 0, None, None, &[("TESTPLUG_BUSY_US", "300"), ("VSTHOST_IDLE_BLOCKS", "5")]);
    wait_running(&r);
    let (mut l, mut rr) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    let mut got = vec![];
    for k in 0..40u64 {
        let on = [MidiEvent { delta_frames: 0, data: [0x90, 60, 100] }];
        r.engine.post(k, if k == 30 { &on } else { &[] });
        std::thread::sleep(Duration::from_millis(3));
        if k > 0 {
            let c = r.engine.collect(k - 1, &mut l, &mut rr);
            let peak = l.iter().chain(rr.iter()).fold(0.0f32, |m, s| m.max(s.abs()));
            got.push((k - 1, c, peak));
        }
    }
    for (k, c, peak) in &got {
        let Collected::Ready { process_ns } = *c else { panic!("job {k} missed") };
        if (10..30).contains(k) {
            assert!(process_ns < 150_000, "job {k} called the plugin while idle: {process_ns} ns");
            assert_eq!(*peak, 0.0, "job {k}");
        }
        if *k == 30 {
            assert!(process_ns >= 300_000, "the note's job ran the plugin");
            assert!(*peak > 0.01, "the note sounds in its own block: {peak}");
        }
    }
}

/// VSTHOST_NO_IDLE=1 keeps calling the plugin every block.
#[test]
fn no_idle_keeps_calling_the_plugin() {
    let mut r = spawn_env(vst2::testing::testplug_path(), PluginState::default(), 0, None, None, &[("TESTPLUG_BUSY_US", "300"), ("VSTHOST_IDLE_BLOCKS", "5"), ("VSTHOST_NO_IDLE", "1")]);
    wait_running(&r);
    let (mut l, mut rr) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    for k in 0..25u64 {
        r.engine.post(k, &[]);
        std::thread::sleep(Duration::from_millis(3));
        if k > 15 {
            let Collected::Ready { process_ns } = r.engine.collect(k - 1, &mut l, &mut rr) else { panic!("missed") };
            assert!(process_ns >= 300_000, "job {}: {process_ns} ns", k - 1);
        }
    }
}

/// Seen 14 Dec 2026: plugin hosts grew over a set tour. After each sound load the host says how
/// big its heap is and how much of it is free; asked to (VSTHOST_TRIM=1), it gives the free part
/// back, and the sound still plays.
#[test]
fn a_host_reports_and_trims_its_heap_after_a_sound_load() {
    let rt = RtSpec { cpu: None, prio: 10 };
    let mut r = spawn_env(vst2::testing::testplug_path(), PluginState::default(), 0, None, Some(rt), &[("VSTHOST_TRIM", "1"), ("VSTHOST_TRIM_MIN_MB", "0"), ("VSTHOST_ARENAS", "2")]);
    wait_running(&r);
    let sock = ctl_path(&r);
    let state = PluginState { program: 0, chunk: Some([0.5f32.to_le_bytes(), 0.0f32.to_le_bytes()].concat()), params: vec![] };
    let got = hostlink::ctl::call(&sock, &hostlink::ctl::Req::SetState { state }, Duration::from_secs(3));
    assert!(matches!(got, Ok(hostlink::ctl::Resp::Ok)), "{got:?}");
    let p = peaks(&mut r, 50);
    assert!(p.iter().any(|m| *m > 0.01), "no audio after the trim");
    let log = std::fs::read_to_string(r.dir.join("stderr.log")).unwrap();
    if cfg!(all(target_os = "linux", target_env = "gnu")) {
        assert!(log.contains("vsthost: heap after a load") && log.contains("trimmed to"), "{log}");
    }
    assert!(!log.contains("arenas not capped") || !cfg!(all(target_os = "linux", target_env = "gnu")), "{log}");
}
