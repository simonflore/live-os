// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine's render loop against hand-driven hosts: no threads, so the timing is exact.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use engine::Engine;
use hostlink::{EngineSide, HostSide, HostState, Region, SlotId, Wake};
use vst2::MidiEvent;

const BLOCK: usize = 64;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static A: Counting = Counting;

static N: AtomicUsize = AtomicUsize::new(0);

fn paths() -> (PathBuf, PathBuf) {
    let n = N.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("engine-render-{}-{n}", std::process::id()));
    (base.with_extension("shm"), base.with_extension("fifo"))
}

/// An engine-side slot plus the by-hand host end of it.
fn slot(state: HostState) -> (EngineSide, HostSide, Arc<Region>) {
    let (shm, fifo) = paths();
    let region = Arc::new(Region::create(&shm, BLOCK as u32).unwrap());
    Wake::create(&fifo).unwrap();
    let side = EngineSide::new(region.clone(), Wake::open_writer(&fifo).unwrap());
    let host = HostSide::new(region.clone(), Wake::open_reader(&fifo).unwrap());
    region.shared().state.store(state.to_raw(), Ordering::Release);
    let _ = std::fs::remove_file(&shm);
    let _ = std::fs::remove_file(&fifo);
    (side, host, region)
}

/// A reader end of a fresh FIFO, for a hand-driven host that is never waited on.
fn host_wake() -> Wake {
    let (_, fifo) = paths();
    Wake::create(&fifo).unwrap();
    let w = Wake::open_reader(&fifo).unwrap();
    let _ = std::fs::remove_file(&fifo);
    w
}

/// The host takes the next job and publishes a constant block for it.
fn host_runs(host: &mut HostSide, value: f32) -> u64 {
    let mut ev = Vec::with_capacity(vst2::MAX_EVENTS);
    let k = host.next_job(&mut ev);
    host.publish(k, &[value; BLOCK], &[value; BLOCK], 1);
    k
}

/// An engine at 0 dB from the start, so the tests read the slots' sums directly.
fn unity() -> Engine {
    let mut e = Engine::new(BLOCK as u32);
    e.set_volume_now(1.0);
    e
}

fn render(e: &mut Engine) -> ([f32; BLOCK], [f32; BLOCK]) {
    let (mut l, mut r) = ([9.0f32; BLOCK], [9.0f32; BLOCK]);
    e.render(&mut l, &mut r);
    (l, r)
}

#[test]
fn two_slots_are_summed_one_period_late() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, mut hb, _rb) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    let (l0, _) = render(&mut e); // k = 0 posts job 0, nothing to play yet
    assert!(l0.iter().all(|&x| x == 0.0));
    assert_eq!(host_runs(&mut ha, 0.25), 0);
    assert_eq!(host_runs(&mut hb, 0.5), 0);
    let (l, r) = render(&mut e);
    assert!(l.iter().all(|&x| (x - 0.75).abs() < 1e-6), "{l:?}");
    assert!(r.iter().all(|&x| (x - 0.75).abs() < 1e-6));
}

#[test]
fn slot_peak_reports_each_slots_own_contribution() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, mut hb, _rb) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    render(&mut e);
    assert_eq!((e.slot_peak(0), e.slot_peak(1)), (0.0, 0.0));
    host_runs(&mut ha, -0.25);
    host_runs(&mut hb, 0.5);
    render(&mut e);
    assert_eq!(e.slot_peak(0), 0.25);
    assert_eq!(e.slot_peak(1), 0.5);
    assert_eq!(e.slot_peak(2), 0.0, "no such slot");
}

#[test]
fn slot_pre_peak_is_the_sound_before_its_level() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.set_slot_gain(0, 0.0); // a sound that goes only into its own chain
    render(&mut e);
    for _ in 0..(engine::volume::RAMP_FRAMES / BLOCK + 2) {
        host_runs(&mut ha, 0.5);
        render(&mut e); // past the level's ramp
    }
    assert_eq!(e.slot_peak(0), 0.0, "nothing of it in the mix");
    assert_eq!(e.slot_pre_peak(0), 0.5, "but the strip still sees it play");
    assert_eq!(e.slot_pre_peak(1), 0.0, "no such slot");
}

#[test]
fn a_miss_fades_out_then_silence() {
    let (s, mut h, _r) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    render(&mut e);
    host_runs(&mut h, 1.0);
    let (l, _) = render(&mut e); // job 0 ready
    assert!(l.iter().all(|&x| x == 1.0));
    // Job 1 is never published: render k=2 misses it.
    let (l, r) = render(&mut e);
    assert!((l[0] - 1.0).abs() < 1e-3, "{}", l[0]);
    assert!(l[BLOCK - 1].abs() < 1e-3, "{}", l[BLOCK - 1]);
    assert!(l.windows(2).all(|w| w[1] <= w[0]), "not monotonic");
    assert!((r[0] - 1.0).abs() < 1e-3);
    let (l, r) = render(&mut e); // second miss
    assert!(l.iter().all(|&x| x == 0.0));
    assert!(r.iter().all(|&x| x == 0.0));
}

#[test]
fn recovery_fades_in() {
    let (s, mut h, _r) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    render(&mut e); // posts 0
    host_runs(&mut h, 1.0); // publishes 0
    render(&mut e); // plays 0, posts 1
    render(&mut e); // job 1 missed: fade-out, posts 2
    render(&mut e); // job 2 missed: silence, posts 3
    // The host catches up on the two jobs still in the slots: 2, then 3.
    assert_eq!(host_runs(&mut h, 1.0), 2);
    assert_eq!(host_runs(&mut h, 1.0), 3);
    let (l, _) = render(&mut e); // collects job 3
    assert!(l[0].abs() < 1e-3, "{}", l[0]);
    assert!((l[BLOCK - 1] - 1.0).abs() < 1e-3, "{}", l[BLOCK - 1]);
    assert!(l.windows(2).all(|w| w[1] >= w[0]), "not monotonic");
}

#[test]
fn not_running_slot_is_silent_but_still_posted() {
    let (s, _h, region) = slot(HostState::Starting);
    let mut e = unity();
    e.attach(SlotId(0), s);
    for _ in 0..3 {
        let (l, r) = render(&mut e);
        assert!(l.iter().all(|&x| x == 0.0));
        assert!(r.iter().all(|&x| x == 0.0));
    }
    let jobs = &region.shared().jobs;
    assert_eq!(jobs[0].in_seq.load(Ordering::Acquire), 2);
    assert_eq!(jobs[1].in_seq.load(Ordering::Acquire), 1);
}

#[test]
fn queued_events_reach_the_host_and_are_bounded() {
    let (s, mut h, _r) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    for i in 0..300 {
        e.queue(SlotId(0), MidiEvent { delta_frames: i % 64, data: [0x90, 60, 100] });
    }
    render(&mut e);
    let mut ev = Vec::new();
    assert_eq!(h.next_job(&mut ev), 0);
    assert_eq!(ev.len(), vst2::MAX_EVENTS);
    // The queue is emptied by the render.
    render(&mut e);
    assert_eq!(h.next_job(&mut ev), 1);
    assert!(ev.is_empty());
}

#[test]
fn render_does_not_allocate() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, _hb, _rb) = slot(HostState::Starting);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    let (mut l, mut r) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    let mut ev = Vec::with_capacity(vst2::MAX_EVENTS);
    let mut total = 0;
    for i in 0..1000u32 {
        // Every fifth job the host skips, to exercise the concealment paths too.
        if i % 5 != 0 {
            let k = ha.next_job(&mut ev);
            ha.publish(k, &[0.5; BLOCK], &[0.5; BLOCK], 1);
        }
        e.queue(SlotId(0), MidiEvent { delta_frames: 0, data: [0x90, 60, 100] });
        // Note-offs too, so the carried jobs exercise the pair cancelling.
        e.queue(SlotId(0), MidiEvent { delta_frames: 1, data: [0x80, 60, 0] });
        // The second slot is not running: every render takes the `post_empty` path and drops
        // the event queued for it.
        e.queue(SlotId(1), MidiEvent { delta_frames: 0, data: [0x90, 61, 100] });
        ALLOCS.with(|a| a.set(0));
        COUNTING.with(|c| c.set(true));
        e.render(&mut l, &mut r);
        COUNTING.with(|c| c.set(false));
        total += ALLOCS.with(|a| a.get());
    }
    assert_eq!(total, 0, "render allocated");
}

#[test]
fn notes_queued_while_not_running_are_not_replayed_after_a_restart() {
    let (s, mut h, region) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    render(&mut e); // posts 0
    host_runs(&mut h, 1.0);
    render(&mut e); // plays 0, posts 1
    host_runs(&mut h, 1.0);
    // The host goes down; notes pressed meanwhile.
    region.shared().state.store(HostState::Starting.to_raw(), Ordering::Release);
    let note = MidiEvent { delta_frames: 3, data: [0x90, 60, 100] };
    for _ in 0..2 {
        e.queue(SlotId(0), note);
        render(&mut e); // posts 2, then 3
    }
    // The restarted host: new generation, Running again. Its first jobs are checked directly.
    region.shared().generation.fetch_add(1, Ordering::AcqRel);
    region.shared().state.store(HostState::Running.to_raw(), Ordering::Release);
    let mut h2 = HostSide::new(region.clone(), host_wake());
    let mut ev = Vec::new();
    for want in [2u64, 3] {
        assert_eq!(h2.next_job(&mut ev), want);
        assert!(ev.is_empty(), "new host's job {want} replayed {ev:?}");
    }
    render(&mut e); // posts 4; job 3 was never published: miss, silence
    let k = h2.next_job(&mut ev);
    assert_eq!(k, 4, "picks up from the current k");
    assert!(ev.is_empty(), "replayed {ev:?}");
    h2.publish(k, &[1.0; BLOCK], &[1.0; BLOCK], 1);
    let (l, _) = render(&mut e);
    assert!(l[0].abs() < 1e-3 && (l[BLOCK - 1] - 1.0).abs() < 1e-3, "first Ready fades in");
}

#[test]
fn a_note_untaken_before_a_restart_does_not_stick_on_the_new_host() {
    let (s, mut h, region) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    render(&mut e); // posts 0
    host_runs(&mut h, 1.0);
    // C4 pressed in the stall window: job 1 holds the note-on and the hung host never takes it.
    e.queue(SlotId(0), MidiEvent { delta_frames: 3, data: [0x90, 60, 100] });
    render(&mut e); // plays 0, posts 1
    // The manager kills the host; C4 is released while the new one loads.
    region.shared().state.store(HostState::Starting.to_raw(), Ordering::Release);
    e.queue(SlotId(0), MidiEvent { delta_frames: 5, data: [0x80, 60, 0] });
    render(&mut e); // posts 2
    render(&mut e); // posts 3
    region.shared().generation.fetch_add(1, Ordering::AcqRel);
    region.shared().state.store(HostState::Running.to_raw(), Ordering::Release);
    let mut h2 = HostSide::new(region.clone(), host_wake());
    let mut ev = Vec::new();
    let mut got = Vec::new();
    for _ in 0..2 {
        h2.next_job(&mut ev);
        got.extend_from_slice(&ev);
    }
    render(&mut e); // posts 4
    assert_eq!(h2.next_job(&mut ev), 4);
    got.extend_from_slice(&ev);
    // Neither the note-on nor its note-off reaches the fresh instance: it starts with no notes.
    assert!(got.is_empty(), "new host received {got:?}");
}

#[test]
fn the_engine_starts_at_minus_20_db() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let mut e = Engine::new(BLOCK as u32);
    e.attach(SlotId(0), sa);
    render(&mut e);
    host_runs(&mut ha, 1.0);
    let (l, r) = render(&mut e);
    assert!(l.iter().chain(&r).all(|&x| (x - 0.1).abs() < 1e-4), "{l:?}");
    assert_eq!(e.slot_peak(0), 1.0, "slot_peak is before the volume");
}

#[test]
fn a_volume_jump_ramps_without_a_step() {
    use engine::volume::RAMP_FRAMES;
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let mut e = Engine::new(BLOCK as u32);
    e.attach(SlotId(0), sa);
    render(&mut e);
    host_runs(&mut ha, 1.0);
    let (l, _) = render(&mut e);
    let mut out = vec![l[BLOCK - 1]];
    e.set_volume(1.0);
    for _ in 0..(RAMP_FRAMES / BLOCK + 2) {
        host_runs(&mut ha, 1.0);
        let (l, _) = render(&mut e);
        out.extend_from_slice(&l);
    }
    let max_step = 1.0 / RAMP_FRAMES as f32 + 1e-6;
    for w in out.windows(2) {
        assert!((w[1] - w[0]).abs() <= max_step, "step {} > {max_step}", (w[1] - w[0]).abs());
    }
    assert!((out[RAMP_FRAMES] - 1.0).abs() < 1e-6, "not at 1.0 after RAMP_FRAMES: {}", out[RAMP_FRAMES]);
    assert!((e.volume() - 1.0).abs() < 1e-6);
}

#[test]
fn a_slot_sends_to_a_bus_that_an_fx_host_takes_as_audio_in() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, mut hb, _rb) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    // An insert: the sound goes only to bus 5, the FX host on slot 1 takes bus 5.
    e.set_slot_gain(0, 0.0);
    e.set_slot_send(0, 5, 1.0);
    e.set_slot_input(1, Some(5));
    let mut ev = Vec::new();
    let (mut il, mut ir) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let mut out = [0.0f32; BLOCK];
    let mut heard = 0.0;
    for _ in 0..60 {
        let (l, _) = render(&mut e);
        out = l;
        host_runs(&mut ha, 0.25);
        let (k, frames) = hb.next_job_with_input(&mut ev, &mut il, &mut ir);
        heard = if frames > 0 { il[BLOCK - 1] } else { -1.0 };
        let doubled: Vec<f32> = il.iter().map(|x| x * 2.0).collect();
        hb.publish(k, &doubled, &doubled, 1);
    }
    assert!((heard - 0.25).abs() < 1e-6, "the FX host hears the sound: {heard}");
    assert!(out.iter().all(|&x| (x - 0.5).abs() < 1e-6), "only the FX host's output is heard: {out:?}");
}

#[test]
fn move_slot_send_transfers_bus_without_dip_or_splash() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sold, mut hold, _rold) = slot(HostState::Running);
    let (snew, mut hnew, _rnew) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sold); // old rack on bus 2 -> moves to tail bus 10
    e.attach(SlotId(2), snew); // spare rack takes bus 2
    e.set_slot_gain(0, 0.0);
    e.set_slot_send(0, 2, 1.0);
    e.set_slot_input(1, Some(2));
    e.set_slot_gain(2, 0.0);
    // Prime steady state: slot 0 sends 1.0 to bus 2, old rack reads bus 2.
    let mut ev = Vec::new();
    let (mut il, mut ir) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    for _ in 0..4 {
        render(&mut e);
        host_runs(&mut ha, 0.5);
        let (k, _) = hold.next_job_with_input(&mut ev, &mut il, &mut ir);
        hold.publish(k, &il, &ir, 1);
        host_runs(&mut hnew, 0.0);
    }
    // Atomic rack swap on the same block: old rack moves to bus 10, new rack takes bus 2,
    // and slot 0's send transfers from bus 2 -> bus 10 with zero dip and zero splash.
    e.set_slot_input(1, Some(10));
    e.set_slot_input(2, Some(2));
    e.set_slot_gain(2, 1.0);
    e.move_slot_send(0, 2, 10);
    e.set_slot_send(0, 2, 0.0);
    e.set_slot_send(0, 10, 1.0);
    render(&mut e);
    let (_, f_old) = hold.next_job_with_input(&mut ev, &mut il, &mut ir);
    assert_eq!(f_old, BLOCK);
    assert!(il.iter().all(|&x| (x - 0.5).abs() < 1e-6), "old rack must see zero dip: {il:?}");
    let (_, f_new) = hnew.next_job_with_input(&mut ev, &mut il, &mut ir);
    assert_eq!(f_new, BLOCK);
    assert!(il.iter().all(|&x| x == 0.0), "new rack must see zero splash from old sound: {il:?}");
}

#[test]
fn silent_slot_snaps_gain_and_sends_without_50ms_fade_in() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    // Slot sits muted and silent (preloaded ahead, muted by quiet_idle).
    e.set_slot_gain(0, 0.0);
    render(&mut e);
    host_runs(&mut ha, 0.0);
    render(&mut e);
    // Unmuted on entry, and its first note starts on the next block: full level from sample 0.
    e.set_slot_gain(0, 1.0);
    host_runs(&mut ha, 0.5);
    let (l, _) = render(&mut e);
    assert!((l[0] - 0.5).abs() < 1e-6, "no 50 ms fade-in on first note: {}", l[0]);
    // Once sounding, a subsequent gain change still ramps smoothly without a jump.
    e.set_slot_gain(0, 0.0);
    host_runs(&mut ha, 0.5);
    let (l2, _) = render(&mut e);
    assert!(l2[0] > 0.49 && l2[BLOCK - 1] < l2[0], "sounding slot still ramps: {} -> {}", l2[0], l2[BLOCK - 1]);
}

#[test]
fn a_trim_scales_a_slot_before_its_level_and_its_sends() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, mut hb, _rb) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    e.set_slot_send(0, 5, 1.0);
    e.set_slot_input(1, Some(5));
    e.set_slot_gain(1, 0.0);
    e.set_slot_trim(0, 0.5);
    let mut ev = Vec::new();
    let (mut il, mut ir) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let (mut out, mut heard) = ([0.0f32; BLOCK], 0.0);
    for _ in 0..60 {
        let (l, _) = render(&mut e);
        out = l;
        host_runs(&mut ha, 0.8);
        let (k, frames) = hb.next_job_with_input(&mut ev, &mut il, &mut ir);
        heard = if frames > 0 { il[BLOCK - 1] } else { -1.0 };
        hb.publish(k, &il, &ir, 1);
    }
    assert!((out[BLOCK - 1] - 0.4).abs() < 1e-6, "the mix: {}", out[BLOCK - 1]);
    assert!((heard - 0.4).abs() < 1e-6, "the send too: {heard}");
}

#[test]
fn a_slot_that_takes_the_line_in_hears_it_and_plays_into_the_mix() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.set_slot_input(0, Some(engine::LINE_IN_BUS));
    let mut ev = Vec::new();
    let (mut il, mut ir) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let (mut heard, mut out) = ((0.0, 0.0), [0.0f32; BLOCK]);
    for _ in 0..60 {
        e.set_line_in(&[0.3; BLOCK], &[-0.2; BLOCK]);
        let (l, _) = render(&mut e);
        out = l;
        let (k, frames) = ha.next_job_with_input(&mut ev, &mut il, &mut ir);
        heard = if frames > 0 { (il[BLOCK - 1], ir[BLOCK - 1]) } else { (-1.0, -1.0) };
        let half: Vec<f32> = il.iter().map(|x| x * 0.5).collect();
        ha.publish(k, &half, &half, 1);
    }
    assert_eq!(heard, (0.3, -0.2), "the host hears the line in");
    assert!(out.iter().all(|&x| (x - 0.15).abs() < 1e-6), "and its output is in the mix: {out:?}");
}

#[test]
fn two_slots_hear_the_line_in_and_the_usb_input_each_their_own() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, mut hb, _rb) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    e.set_slot_input(0, Some(engine::LINE_IN_BUS));
    e.set_slot_input(1, Some(engine::USB_IN_BUS));
    let mut ev = Vec::new();
    let (mut il, mut ir) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let (mut a, mut b) = (0.0, 0.0);
    for _ in 0..8 {
        e.set_line_in(&[0.3; BLOCK], &[0.3; BLOCK]);
        e.set_usb_in(&[0.7; BLOCK], &[0.7; BLOCK]);
        render(&mut e);
        let (k, f) = ha.next_job_with_input(&mut ev, &mut il, &mut ir);
        if f > 0 {
            a = il[0];
        }
        ha.publish(k, &il, &ir, 1);
        let (k, f) = hb.next_job_with_input(&mut ev, &mut il, &mut ir);
        if f > 0 {
            b = il[0];
        }
        hb.publish(k, &il, &ir, 1);
    }
    assert_eq!((a, b), (0.3, 0.7), "line in to one, the USB mic to the other");
}

#[test]
fn the_line_in_reaches_only_the_slots_that_take_it() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    let mut ev = Vec::new();
    let (mut il, mut ir) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let mut frames = 1;
    for _ in 0..4 {
        e.set_line_in(&[0.3; BLOCK], &[0.3; BLOCK]);
        render(&mut e);
        let (k, f) = ha.next_job_with_input(&mut ev, &mut il, &mut ir);
        frames = f;
        ha.publish(k, &il, &ir, 1);
    }
    assert_eq!(frames, 0, "an instrument without the line in gets no audio in");
}

#[test]
fn a_block_with_a_nan_is_played_as_a_miss() {
    let (sa, mut ha, _ra) = slot(HostState::Running);
    let (sb, mut hb, _rb) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), sa);
    e.attach(SlotId(1), sb);
    render(&mut e);
    host_runs(&mut ha, f32::NAN);
    host_runs(&mut hb, 0.5);
    let (l, r) = render(&mut e);
    assert!(l.iter().chain(r.iter()).all(|x| x.is_finite()), "{l:?}");
    assert!(l.iter().all(|&x| (x - 0.5).abs() < 1e-6), "only the good slot: {l:?}");
    assert_eq!(e.nonfinite(0), 1);
    assert_eq!(e.nonfinite(1), 0);
    host_runs(&mut ha, f32::INFINITY);
    host_runs(&mut hb, 0.5);
    let (l, _) = render(&mut e);
    assert!(l.iter().all(|x| x.is_finite()));
    assert_eq!(e.nonfinite(0), 2);
}

/// Seen 2026-12-13: thousands of late blocks in a quarter of an hour that the player did not
/// hear. A miss is heard only when the slot was sounding: its last real block reached the mix
/// above -60 dBFS. Every miss still counts in `missed`.
#[test]
fn a_miss_is_heard_only_when_the_slot_was_sounding() {
    let (s, mut h, _r) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    render(&mut e); // posts 0
    host_runs(&mut h, 0.0);
    render(&mut e); // plays a silent job 0, posts 1
    render(&mut e); // job 1 missed while silent
    assert_eq!((e.missed(0), e.missed_heard(0)), (1, 0));

    host_runs(&mut h, 0.5); // job 2
    host_runs(&mut h, 0.5); // job 3
    render(&mut e); // job 2... collects the latest: sounding again
    render(&mut e); // job 4 not published: a miss while sounding
    assert_eq!((e.missed(0), e.missed_heard(0)), (2, 1));
}

#[test]
fn a_miss_on_a_silenced_slot_is_not_heard_and_a_racks_only_send_is_heard() {
    let (s, mut h, _r) = slot(HostState::Running);
    let mut e = unity();
    e.attach(SlotId(0), s);
    render(&mut e); // posts 0
    host_runs(&mut h, 0.5);
    render(&mut e); // plays 0 at gain 1.0 -> last_real_peak = 0.5
    // Mute the slot (gain 0, sends 0) and let the gain ramp down to silence; even if a miss
    // arrives before another ready block clears last_real_peak, gain == 0 cannot be heard.
    e.set_slot_gain(0, 0.0);
    for _ in 0..40 {
        host_runs(&mut h, 0.0);
        render(&mut e);
    }
    // Now force a sounding block at gain 1.0, then snap gain to 0 via silence and miss immediately.
    e.set_slot_gain(0, 1.0);
    host_runs(&mut h, 0.5);
    render(&mut e); // plays sounding block (last_real_peak = 0.5)
    // Simulate a racks_only slot: gain 0.0, send to bus 2 = 1.0 -> sounding via bus 2!
    e.set_slot_gain(0, 0.0);
    e.set_slot_send(0, 2, 1.0);
    for _ in 0..40 {
        host_runs(&mut h, 0.5);
        render(&mut e);
    }
    let heard_before = e.missed_heard(0);
    render(&mut e); // miss while sounding ONLY through send bus 2 (racks_only)
    assert_eq!(e.missed_heard(0), heard_before + 1, "racks_only slot miss must count as heard");

    // Now silence both gain and send (like end_rack_tail muting a spare) and settle to 0.
    e.set_slot_send(0, 2, 0.0);
    for _ in 0..40 {
        host_runs(&mut h, 0.5);
        render(&mut e);
    }
    let heard_muted = e.missed_heard(0);
    render(&mut e); // miss while muted (gain 0, all sends 0)
    assert_eq!(e.missed_heard(0), heard_muted, "fully muted slot miss must not count as heard");
}
