// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI clock to MIDI OUT: 24 per beat, placed to the sample, Start/Stop, tempo changes.
use live::clock::{Anchor, MidiClock, CLOCK, START, STOP};

const SR: u32 = 44100;

/// Runs `blocks` blocks of `frames`, returning (absolute sample, byte) for every byte sent.
fn run(c: &mut MidiClock, frames: usize, blocks: usize, at: &mut u64) -> Vec<(u64, u8)> {
    let mut out = Vec::new();
    for _ in 0..blocks {
        let base = *at;
        c.render(frames, &mut |off, b| {
            assert!(off < frames, "offset {off} outside a block of {frames}");
            out.push((base + off as u64, b));
        });
        *at += frames as u64;
    }
    out
}

fn ticks(v: &[(u64, u8)]) -> Vec<u64> {
    v.iter().filter(|(_, b)| *b == CLOCK).map(|(s, _)| *s).collect()
}

#[test]
fn twenty_four_ticks_per_beat_within_half_a_sample() {
    for &bpm in &[60.0, 87.5, 120.0, 133.0, 174.0, 300.0] {
        for &frames in &[32usize, 64, 128, 256, 1024] {
            let mut c = MidiClock::new(SR);
            c.start(bpm);
            let mut at = 0;
            let beats = 8.0;
            let total = (beats * 60.0 / bpm * SR as f64).ceil() as usize;
            let out = run(&mut c, frames, total.div_ceil(frames), &mut at);
            assert_eq!(out[0], (0, START), "{bpm} BPM, block {frames}: Start first");
            let t = ticks(&out);
            let spacing = SR as f64 * 60.0 / (bpm * 24.0);
            let in_beats: Vec<_> = t.iter().filter(|&&s| (s as f64) < beats * 24.0 * spacing - 0.5).collect();
            assert_eq!(in_beats.len(), (beats * 24.0) as usize, "{bpm} BPM, block {frames}");
            for (k, &s) in t.iter().enumerate() {
                let err = s as f64 - k as f64 * spacing;
                assert!(err.abs() <= 0.5, "{bpm} BPM, block {frames}: tick {k} off by {err} samples");
            }
        }
    }
}

#[test]
fn start_comes_before_the_first_tick_at_the_same_sample() {
    let mut c = MidiClock::new(SR);
    assert!(!c.running());
    let mut at = 0;
    assert!(run(&mut c, 128, 4, &mut at).is_empty(), "nothing before a Start");
    c.start(120.0);
    let out = run(&mut c, 128, 1, &mut at);
    assert_eq!(&out[..2], &[(512, START), (512, CLOCK)]);
    assert!(c.running());
}

#[test]
fn stop_ends_the_ticks_and_is_sent_once() {
    let mut c = MidiClock::new(SR);
    c.start(120.0);
    let mut at = 0;
    run(&mut c, 128, 10, &mut at);
    c.stop();
    let out = run(&mut c, 128, 20, &mut at);
    assert_eq!(out, vec![(1280, STOP)]);
    assert!(!c.running());
    c.stop();
    assert!(run(&mut c, 128, 5, &mut at).is_empty(), "a second Stop while stopped sends nothing");
}

#[test]
fn a_new_song_restarts_with_stop_then_start() {
    let mut c = MidiClock::new(SR);
    c.start(120.0);
    let mut at = 0;
    run(&mut c, 128, 10, &mut at);
    c.start(90.0);
    let out = run(&mut c, 128, 1, &mut at);
    assert_eq!(&out[..3], &[(1280, STOP), (1280, START), (1280, CLOCK)]);
}

#[test]
fn tempo_change_keeps_running_without_a_restart() {
    let mut c = MidiClock::new(SR);
    c.start(120.0);
    let mut at = 0;
    let before = run(&mut c, 128, 100, &mut at);
    c.set_tempo(140.0);
    let after = run(&mut c, 128, 400, &mut at);
    assert!(after.iter().all(|(_, b)| *b == CLOCK), "no Start or Stop on a tempo change");
    let t = ticks(&after);
    let new = SR as f64 * 60.0 / (140.0 * 24.0);
    let old = SR as f64 * 60.0 / (120.0 * 24.0);
    // The gap across the change lies between the two spacings (the phase is carried over)...
    let last_before = ticks(&before).last().copied().unwrap();
    let gap = (t[0] - last_before) as f64;
    assert!(gap >= new - 1.0 && gap <= old + 1.0, "gap across the change {gap}");
    // ...and after it every gap is the new spacing, within a sample.
    for w in t.windows(2) {
        let d = (w[1] - w[0]) as f64;
        assert!((d - new).abs() <= 1.0, "gap {d}, want {new}");
    }
    // Long run: no drift against the exact grid from the first tick after the change.
    for (k, &s) in t.iter().enumerate() {
        let err = s as f64 - (t[0] as f64 + k as f64 * new);
        assert!(err.abs() <= 1.0, "tick {k} drifted {err}");
    }
}

#[test]
fn same_tempo_again_changes_nothing() {
    let mut a = MidiClock::new(SR);
    let mut b = MidiClock::new(SR);
    a.start(120.0);
    b.start(120.0);
    let (mut x, mut y) = (0, 0);
    run(&mut a, 128, 7, &mut x);
    run(&mut b, 128, 7, &mut y);
    b.set_tempo(120.0);
    assert_eq!(run(&mut a, 128, 50, &mut x), run(&mut b, 128, 50, &mut y));
}

#[test]
fn tempo_is_kept_within_20_to_300() {
    let mut c = MidiClock::new(SR);
    c.start(5000.0);
    let mut at = 0;
    let t = ticks(&run(&mut c, 128, 100, &mut at));
    let spacing = SR as f64 * 60.0 / (300.0 * 24.0);
    assert!(((t[1] - t[0]) as f64 - spacing).abs() <= 1.0);
}

#[test]
fn anchor_smooths_wakeup_jitter_and_resets_after_a_gap() {
    let period = 128.0 * 1e9 / SR as f64;
    let mut a = Anchor::new(SR, 128);
    let t0 = 1_000_000_000u64;
    assert_eq!(a.block(t0), t0);
    // Wakeups jittering ±200 µs around the true block times stay close to the true grid.
    let mut worst = 0.0f64;
    for k in 1..2000u64 {
        let jitter = if k % 2 == 0 { 200_000.0 } else { -200_000.0 };
        let now = (t0 as f64 + k as f64 * period + jitter) as u64;
        let t = a.block(now) as f64;
        if k > 200 {
            worst = worst.max((t - (t0 as f64 + k as f64 * period)).abs());
        }
    }
    assert!(worst < 30_000.0, "smoothed block time off by {worst} ns");
    // A long stall (a gap of many periods) starts over from the wall clock.
    let late = t0 + 10_000_000_000;
    assert_eq!(a.block(late), late);
    // A tick's deadline: the block time, its offset, and one block of headroom.
    assert_eq!(a.deadline(late, 0), late + period as u64);
    assert_eq!(a.deadline(late, 441), late + period as u64 + 10_000_000);
}
