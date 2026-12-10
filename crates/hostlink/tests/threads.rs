// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A host thread and an engine loop over a real mapping and FIFO: no block is ever torn.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hostlink::{Collected, EngineSide, HostSide, Region, Wake};

const FRAMES: usize = 64;
const RATE: f64 = 48_000.0;
const PERIODS: u64 = 10_000;

/// The block the host renders for job `k`: `left[0]` carries `k`, the rest a sine.
fn block(k: u64) -> ([f32; FRAMES], [f32; FRAMES]) {
    let mut l = [0.0f32; FRAMES];
    let mut r = [0.0f32; FRAMES];
    for i in 0..FRAMES {
        let t = (k as f64 * FRAMES as f64 + i as f64) / RATE;
        l[i] = (t * 440.0 * std::f64::consts::TAU).sin() as f32;
        r[i] = (t * 660.0 * std::f64::consts::TAU).sin() as f32;
    }
    l[0] = k as f32;
    (l, r)
}

#[test]
fn no_torn_blocks_over_ten_thousand_periods() {
    let base = std::env::temp_dir().join(format!("hostlink-threads-{}", std::process::id()));
    let (shm, fifo) = (base.with_extension("shm"), base.with_extension("fifo"));
    let region = Arc::new(Region::create(&shm, FRAMES as u32).unwrap());
    Wake::create(&fifo).unwrap();
    let mut engine = EngineSide::new(region.clone(), Wake::open_writer(&fifo).unwrap());
    let mut host = HostSide::new(region.clone(), Wake::open_reader(&fifo).unwrap());
    let _ = std::fs::remove_file(&shm);
    let _ = std::fs::remove_file(&fifo);

    let stop = Arc::new(AtomicBool::new(false));
    let host_stop = stop.clone();
    let host_thread = std::thread::spawn(move || {
        let mut events = Vec::with_capacity(vst2::MAX_EVENTS);
        loop {
            let k = host.next_job(&mut events);
            if host_stop.load(Ordering::Acquire) {
                return;
            }
            let t0 = Instant::now();
            let (l, r) = block(k);
            host.publish(k, &l, &r, t0.elapsed().as_nanos() as u64);
        }
    });

    let period = Duration::from_secs_f64(FRAMES as f64 / RATE);
    let start = Instant::now();
    let (mut l, mut r) = ([0.0f32; FRAMES], [0.0f32; FRAMES]);
    let mut ready = 0u64;
    for k in 0..PERIODS {
        let deadline = start + period * k as u32;
        if let Some(d) = deadline.checked_duration_since(Instant::now()) {
            std::thread::sleep(d);
        }
        if k > 0 {
            if let Collected::Ready { .. } = engine.collect(k - 1, &mut l, &mut r) {
                let (el, er) = block(k - 1);
                assert_eq!(l, el, "torn or wrong left block for job {}", k - 1);
                assert_eq!(r, er, "torn or wrong right block for job {}", k - 1);
                ready += 1;
            }
        }
        engine.post(k, &[]);
    }
    stop.store(true, Ordering::Release);
    engine.post(PERIODS, &[]);
    engine.post(PERIODS + 1, &[]);
    host_thread.join().unwrap();
    eprintln!("{ready} of {} blocks ready", PERIODS - 1);
    assert!(ready > PERIODS / 2, "only {ready} blocks were ready in time");
}
