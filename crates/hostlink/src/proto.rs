// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The pipelined job protocol over a `Region`.
//!
//! The engine's render number `k` does `collect(k - 1)` then `post(k)`: the host renders job `k`
//! while the engine plays job `k - 1`. Job `k` lives in slot `k % 2`.
//!
//! Input is a seqlock: the engine swaps `in_seq` to `SEQ_WRITING`, writes, then stores `k`. The
//! host takes job `k` by copying its events and then compare-exchanging `in_seq` from `k` to
//! `k | SEQ_TAKEN`. That one atomic decides who owns the events: if the engine got there first
//! (its swap returns an untaken `k`), the copy is discarded and the engine carries the events
//! into the next job; if the host got there first, the engine sees the taken bit and does not
//! carry. Events are never lost and never delivered twice.
//!
//! Output: the host copies the audio and sets `out_seq = k` only while `in_seq` still holds its
//! taken job `k`; the engine accepts it only if `out_seq == k` before and after the copy and the
//! publishing host's generation is the header's.

use std::sync::atomic::{fence, Ordering};
use std::sync::Arc;

use vst2::{MidiEvent, MAX_EVENTS};

use crate::region::{HostState, JobSlot, Region, MAX_BLOCK, RING_LEN, SEQ_EMPTY, SEQ_TAKEN, SEQ_WRITING};
use crate::wake::Wake;

/// What `EngineSide::collect` found.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Collected {
    Ready { process_ns: u64 },
    /// The host's result for this job was not there (or stale); the output buffers are silent.
    Missed,
}

/// Decodes an `in_seq` value into (job, taken), or None for empty / being written.
fn decode_in(v: u64) -> Option<(u64, bool)> {
    if v == SEQ_WRITING || v == SEQ_EMPTY {
        None
    } else {
        Some((v & !SEQ_TAKEN, v & SEQ_TAKEN != 0))
    }
}

fn is_note_off(e: &MidiEvent) -> bool {
    let status = e.data[0] & 0xF0;
    status == 0x80 || (status == 0x90 && e.data[2] == 0)
}

/// Same channel and note number.
fn same_note(a: &MidiEvent, b: &MidiEvent) -> bool {
    a.data[0] & 0x0F == b.data[0] & 0x0F && a.data[1] == b.data[1]
}

fn is_note_on(e: &MidiEvent) -> bool {
    e.data[0] & 0xF0 == 0x90 && e.data[2] != 0
}

#[inline]
fn pack_event(e: MidiEvent) -> u64 {
    let d = (e.delta_frames as u32) as u64;
    let m = u32::from_le_bytes([e.data[0], e.data[1], e.data[2], 0]) as u64;
    d | (m << 32)
}

#[inline]
fn unpack_event(v: u64) -> MidiEvent {
    let delta_frames = (v as u32) as i32;
    let b = ((v >> 32) as u32).to_le_bytes();
    MidiEvent { delta_frames, data: [b[0], b[1], b[2]] }
}

/// The engine's end. `post` and `collect` never block and never allocate.
pub struct EngineSide {
    region: Arc<Region>,
    wake: Wake,
    scratch: [MidiEvent; MAX_EVENTS],
    old_buf: [MidiEvent; MAX_EVENTS],
    other_buf: [MidiEvent; MAX_EVENTS],
    /// Marks the old job's events that cancel out as note-on/note-off pairs.
    dropped: [bool; MAX_EVENTS],
}

impl EngineSide {
    pub fn new(region: Arc<Region>, wake: Wake) -> EngineSide {
        let zero = MidiEvent { delta_frames: 0, data: [0; 3] };
        EngineSide {
            region,
            wake,
            scratch: [zero; MAX_EVENTS],
            old_buf: [zero; MAX_EVENTS],
            other_buf: [zero; MAX_EVENTS],
            dropped: [false; MAX_EVENTS],
        }
    }

    pub fn state(&self) -> HostState {
        HostState::from_raw(self.region.shared().state.load(Ordering::Acquire))
    }

    /// Writes job `k` into slot `k % 2` and wakes the host. If the job that slot held was never
    /// taken, its events go in front at delta 0, note-offs first (so no note sticks); a note-on
    /// and a later note-off of the same note among them cancel out, since that note was missed
    /// entirely. Past `MAX_EVENTS` in all, note-ons and other events are trimmed before any
    /// note-off. Under overload carried events can land after the next job's, so order across
    /// jobs is not guaranteed then.
    pub fn post(&mut self, k: u64, events: &[MidiEvent]) {
        self.write_job(k, events, true, None);
    }

    /// `post` with audio in: `in_l` and `in_r` (up to `MAX_BLOCK` frames) go with job `k`, for
    /// an FX host to process.
    pub fn post_audio(&mut self, k: u64, events: &[MidiEvent], in_l: &[f32], in_r: &[f32]) {
        self.write_job(k, events, true, Some((in_l, in_r)));
    }

    /// Writes job `k` with no events and drops whatever the slot's untaken job held, so nothing
    /// carries forward. For a slot whose host is not running: the next host starts with no notes.
    pub fn post_empty(&mut self, k: u64) {
        self.write_job(k, &[], false, None);
    }

    fn write_job(&mut self, k: u64, events: &[MidiEvent], carry: bool, input: Option<(&[f32], &[f32])>) {
        debug_assert!(k < SEQ_TAKEN);
        let slot = &self.region.shared().jobs[(k % 2) as usize];
        // Acquire pairs with the host's taking compare-exchange: its reads of the old events
        // happen before our writes below.
        let prev = slot.in_seq.swap(SEQ_WRITING, Ordering::AcqRel);
        let new_offs = events.iter().filter(|e| is_note_off(e)).count();
        let mut n = 0;
        // Room left for note-ons and other events once every note-off has its place.
        let mut others_room: usize;
        if let (true, Some((_, false))) = (carry, decode_in(prev)) {
            // Only the engine writes the events, so reading our own old input is safe.
            let old_n = (slot.n_events.load(Ordering::Relaxed) as usize).min(MAX_EVENTS);
            for i in 0..old_n {
                self.old_buf[i] = unpack_event(slot.events[i].load(Ordering::Relaxed));
            }
            let old = &self.old_buf[..old_n];
            // A note-on paired with a later note-off of the same note in the old job is dropped
            // with it: delivered offs-first they would arrive off-then-on and stick. Each note-on
            // takes the first free matching note-off after it, so no unpaired note-off is ever
            // left after an unpaired note-on of its note.
            let dropped = &mut self.dropped;
            dropped[..old_n].fill(false);
            for i in 0..old_n {
                if is_note_on(&old[i]) {
                    if let Some(j) = (i + 1..old_n).find(|&j| !dropped[j] && is_note_off(&old[j]) && same_note(&old[i], &old[j])) {
                        dropped[i] = true;
                        dropped[j] = true;
                    }
                }
            }
            // Job k-1 (the other slot) is our own input too. A carried note-on whose note-off
            // went out in job k-1 would reach the plugin after that note-off and stick, so drop
            // it. The opposite case, a carried note-off landing after a newer note-on of the same
            // note in job k-1, may cut that newer note short; a short note beats a stuck one.
            let other = &self.region.shared().jobs[((k + 1) % 2) as usize];
            let rel_n = match decode_in(other.in_seq.load(Ordering::Acquire)) {
                Some((j, _)) if k > 0 && j == k - 1 => {
                    let m = (other.n_events.load(Ordering::Relaxed) as usize).min(MAX_EVENTS);
                    for i in 0..m {
                        self.other_buf[i] = unpack_event(other.events[i].load(Ordering::Relaxed));
                    }
                    m
                }
                _ => 0,
            };
            let released = &self.other_buf[..rel_n];
            let released_later = |e: &MidiEvent| released.iter().any(|x| is_note_off(x) && same_note(x, e));
            let carried_offs = (0..old_n).filter(|&i| !dropped[i] && is_note_off(&old[i])).count();
            others_room = MAX_EVENTS.saturating_sub(carried_offs + new_offs);
            for pass_offs in [true, false] {
                for (i, e) in old.iter().enumerate() {
                    if dropped[i] || is_note_off(e) != pass_offs || (is_note_on(e) && released_later(e)) {
                        continue;
                    }
                    if !pass_offs {
                        if others_room == 0 {
                            continue;
                        }
                        others_room -= 1;
                    }
                    self.scratch[n] = MidiEvent { delta_frames: 0, data: e.data };
                    n += 1;
                }
            }
        } else {
            others_room = MAX_EVENTS.saturating_sub(new_offs);
        }
        for e in events {
            if n == MAX_EVENTS {
                break;
            }
            if !is_note_off(e) {
                if others_room == 0 {
                    continue;
                }
                others_room -= 1;
            }
            self.scratch[n] = *e;
            n += 1;
        }
        for i in 0..n {
            slot.events[i].store(pack_event(self.scratch[i]), Ordering::Relaxed);
        }
        slot.n_events.store(n as u32, Ordering::Relaxed);
        let frames = match input {
            Some((l, r)) => {
                let f = l.len().min(r.len()).min(MAX_BLOCK);
                for i in 0..f {
                    slot.in_left[i].store(l[i].to_bits(), Ordering::Relaxed);
                    slot.in_right[i].store(r[i].to_bits(), Ordering::Relaxed);
                }
                f
            }
            None => 0,
        };
        slot.in_frames.store(frames as u32, Ordering::Relaxed);
        slot.in_seq.store(k, Ordering::Release);
        self.wake.notify();
    }

    /// Copies job `k`'s audio into `l` and `r` (as many frames as fit, up to `MAX_BLOCK`) if the
    /// current-generation host has published it. `Ready` resets `misses_in_row`, `Missed`
    /// increments it and leaves `l` and `r` silent.
    pub fn collect(&mut self, k: u64, l: &mut [f32], r: &mut [f32]) -> Collected {
        let shared = self.region.shared();
        let slot = &shared.jobs[(k % 2) as usize];
        match Self::read_output(shared.generation.load(Ordering::Acquire), slot, k, l, r) {
            Some(process_ns) => {
                shared.misses_in_row.store(0, Ordering::Release);
                Collected::Ready { process_ns }
            }
            None => {
                l.fill(0.0);
                r.fill(0.0);
                shared.misses_in_row.fetch_add(1, Ordering::AcqRel);
                Collected::Missed
            }
        }
    }

    fn read_output(generation: u32, slot: &JobSlot, k: u64, l: &mut [f32], r: &mut [f32]) -> Option<u64> {
        if slot.out_seq.load(Ordering::Acquire) != k {
            return None;
        }
        let slot_gen = slot.generation.load(Ordering::Relaxed);
        let process_ns = slot.process_ns.load(Ordering::Relaxed);
        if slot_gen != generation {
            return None;
        }
        let n = l.len().min(r.len()).min(MAX_BLOCK);
        for i in 0..n {
            l[i] = f32::from_bits(slot.left[i].load(Ordering::Relaxed));
            r[i] = f32::from_bits(slot.right[i].load(Ordering::Relaxed));
        }
        fence(Ordering::Acquire);
        if slot.out_seq.load(Ordering::Relaxed) != k {
            return None;
        }
        l[n..].fill(0.0);
        r[n..].fill(0.0);
        Some(process_ns)
    }
}

/// The host process's end.
pub struct HostSide {
    region: Arc<Region>,
    wake: Wake,
    /// The header generation when this host started; stamped on everything it publishes.
    generation: u32,
    last_taken: Option<u64>,
}

impl HostSide {
    pub fn new(region: Arc<Region>, wake: Wake) -> HostSide {
        let generation = region.shared().generation.load(Ordering::Acquire);
        HostSide { region, wake, generation, last_taken: None }
    }

    /// The generation this host stamps on everything it publishes.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Marks the host busy with a control request (or done with it), so the manager's stall
    /// rule leaves it alone meanwhile. See `SlotShared::ctl_busy`.
    pub fn set_ctl_busy(&self, busy: bool) {
        let shared = self.region.shared();
        if shared.generation.load(Ordering::Acquire) == self.generation {
            shared.ctl_busy.store(busy as u32, Ordering::Release);
        }
    }

    /// Waits for and takes the lowest posted job after the last one taken, so a late host
    /// catches up job by job. Copies its events into `out` and returns its number.
    pub fn next_job(&mut self, out: &mut Vec<MidiEvent>) -> u64 {
        self.take_job(out, None).0
    }

    /// `next_job`, also copying the job's audio in into `in_l` and `in_r`; returns the job and
    /// how many frames of audio in it had (0: none, an instrument's job).
    pub fn next_job_with_input(&mut self, out: &mut Vec<MidiEvent>, in_l: &mut [f32], in_r: &mut [f32]) -> (u64, usize) {
        self.take_job(out, Some((in_l, in_r)))
    }

    fn take_job(&mut self, out: &mut Vec<MidiEvent>, mut input: Option<(&mut [f32], &mut [f32])>) -> (u64, usize) {
        let shared = self.region.shared();
        loop {
            let mut best: Option<(usize, u64)> = None;
            for (i, slot) in shared.jobs.iter().enumerate() {
                if let Some((j, false)) = decode_in(slot.in_seq.load(Ordering::Acquire)) {
                    let newer = self.last_taken.map_or(true, |t| j > t);
                    if newer && best.map_or(true, |(_, b)| j < b) {
                        best = Some((i, j));
                    }
                }
            }
            let Some((i, j)) = best else {
                self.wake.wait();
                continue;
            };
            let slot = &shared.jobs[i];
            out.clear();
            let n = (slot.n_events.load(Ordering::Relaxed) as usize).min(MAX_EVENTS);
            for e in 0..n {
                out.push(unpack_event(slot.events[e].load(Ordering::Relaxed)));
            }
            let mut frames = 0;
            if let Some((l, r)) = input.as_mut() {
                frames = (slot.in_frames.load(Ordering::Relaxed) as usize).min(MAX_BLOCK).min(l.len()).min(r.len());
                for f in 0..frames {
                    l[f] = f32::from_bits(slot.in_left[f].load(Ordering::Relaxed));
                    r[f] = f32::from_bits(slot.in_right[f].load(Ordering::Relaxed));
                }
            }
            // Release: our atomic reads above happen before any rewrite by the engine, whose swap
            // must see this value. Failure means the engine is rewriting the slot: it carries
            // these events into the new job, so drop the copy and look again.
            if slot.in_seq.compare_exchange(j, j | SEQ_TAKEN, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                shared.taken_seq.store(j, Ordering::Release);
                self.last_taken = Some(j);
                return (j, frames);
            }
        }
    }

    /// Publishes the audio for job `k` (up to `MAX_BLOCK` frames). If the engine has already
    /// reused the slot for a later job, the result is dropped. `process_ns` always goes to the
    /// timing ring.
    pub fn publish(&mut self, k: u64, l: &[f32], r: &[f32], process_ns: u64) {
        let shared = self.region.shared();
        let slot = &shared.jobs[(k % 2) as usize];
        let ours = k | SEQ_TAKEN;
        if slot.in_seq.load(Ordering::Acquire) == ours {
            // Mark output as being written before touching payload so collect() never sees a
            // torn block.
            slot.out_seq.store(SEQ_WRITING, Ordering::Release);
            let engine_block = (shared.max_block.load(Ordering::Relaxed) as usize).min(MAX_BLOCK);
            let nl = l.len().min(MAX_BLOCK);
            let nr = r.len().min(MAX_BLOCK);
            for i in 0..nl {
                slot.left[i].store(l[i].to_bits(), Ordering::Relaxed);
            }
            for i in nl..engine_block {
                slot.left[i].store(0, Ordering::Relaxed);
            }
            for i in 0..nr {
                slot.right[i].store(r[i].to_bits(), Ordering::Relaxed);
            }
            for i in nr..engine_block {
                slot.right[i].store(0, Ordering::Relaxed);
            }
            slot.process_ns.store(process_ns, Ordering::Relaxed);
            slot.generation.store(self.generation, Ordering::Relaxed);
            if slot.in_seq.load(Ordering::Acquire) == ours {
                slot.out_seq.store(k, Ordering::Release);
            }
        }
        let h = shared.ns_head.load(Ordering::Acquire);
        shared.ns[(h % RING_LEN as u64) as usize].store(process_ns, Ordering::Release);
        shared.ns_head.store(h + 1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::Region;
    use crate::wake::Wake;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    static N: AtomicUsize = AtomicUsize::new(0);

    fn paths() -> (PathBuf, PathBuf) {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("hostlink-proto-{}-{n}", std::process::id()));
        (base.with_extension("shm"), base.with_extension("fifo"))
    }

    fn pair() -> (EngineSide, HostSide, Arc<Region>) {
        let (shm, fifo) = paths();
        let region = Arc::new(Region::create(&shm, 64).unwrap());
        Wake::create(&fifo).unwrap();
        let engine = EngineSide::new(region.clone(), Wake::open_writer(&fifo).unwrap());
        let host = HostSide::new(region.clone(), Wake::open_reader(&fifo).unwrap());
        let _ = std::fs::remove_file(&shm);
        let _ = std::fs::remove_file(&fifo);
        (engine, host, region)
    }

    fn on(note: u8, delta: i32) -> MidiEvent {
        MidiEvent { delta_frames: delta, data: [0x90, note, 100] }
    }
    fn off(note: u8, delta: i32) -> MidiEvent {
        MidiEvent { delta_frames: delta, data: [0x80, note, 0] }
    }

    #[test]
    fn result_is_collected_for_its_job() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[on(60, 5)]);
        assert_eq!(host.next_job(&mut ev), 0);
        assert_eq!(ev, vec![on(60, 5)]);
        host.publish(0, &[1.0; 64], &[1.0; 64], 1234);
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        assert_eq!(engine.collect(0, &mut l, &mut r), Collected::Ready { process_ns: 1234 });
        assert_eq!(l, [1.0; 64]);
        assert_eq!(r, [1.0; 64]);
    }

    #[test]
    fn late_host_is_a_miss_then_recovers() {
        let (mut engine, mut host, region) = pair();
        let mut ev = Vec::new();
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        engine.post(0, &[]);
        assert_eq!(engine.collect(0, &mut l, &mut r), Collected::Missed);
        assert_eq!(region.shared().misses_in_row.load(Ordering::Acquire), 1);
        assert_eq!(host.next_job(&mut ev), 0);
        host.publish(0, &[0.5; 64], &[0.5; 64], 1);
        engine.post(1, &[]);
        assert_eq!(host.next_job(&mut ev), 1);
        host.publish(1, &[1.0; 64], &[1.0; 64], 2);
        assert_eq!(engine.collect(1, &mut l, &mut r), Collected::Ready { process_ns: 2 });
        assert_eq!(l, [1.0; 64]);
        assert_eq!(region.shared().misses_in_row.load(Ordering::Acquire), 0);
    }

    #[test]
    fn audio_in_goes_with_its_job_and_an_instrument_job_has_none() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        let (mut l, mut r) = (vec![0.0f32; 64], vec![0.0f32; 64]);
        engine.post_audio(0, &[on(60, 0)], &[0.25; 64], &[-0.5; 64]);
        assert_eq!(host.next_job_with_input(&mut ev, &mut l, &mut r), (0, 64));
        assert_eq!((l[63], r[0]), (0.25, -0.5));
        assert_eq!(ev, vec![on(60, 0)]);
        engine.post(1, &[]);
        assert_eq!(host.next_job_with_input(&mut ev, &mut l, &mut r), (1, 0));
    }

    #[test]
    fn untaken_events_are_carried() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[on(60, 5)]);
        engine.post(1, &[]);
        engine.post(2, &[off(60, 3)]);
        assert_eq!(host.next_job(&mut ev), 1);
        assert!(ev.is_empty());
        assert_eq!(host.next_job(&mut ev), 2);
        assert_eq!(ev, vec![on(60, 0), off(60, 3)]);
    }

    #[test]
    fn carried_note_offs_come_first_and_the_total_is_capped() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[on(61, 1), off(60, 2), MidiEvent { delta_frames: 3, data: [0x90, 62, 0] }]);
        engine.post(1, &[]);
        let many: Vec<MidiEvent> = (0..MAX_EVENTS).map(|i| on(70, i as i32 % 64)).collect();
        engine.post(2, &many);
        assert_eq!(host.next_job(&mut ev), 1);
        assert_eq!(host.next_job(&mut ev), 2);
        assert_eq!(ev.len(), MAX_EVENTS);
        assert_eq!(&ev[..3], &[off(60, 0), MidiEvent { delta_frames: 0, data: [0x90, 62, 0] }, on(61, 0)]);
        assert_eq!(ev[3], on(70, 0));
    }

    #[test]
    fn carried_note_on_dropped_when_next_job_has_its_note_off() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[]);
        assert_eq!(host.next_job(&mut ev), 0); // the host stalls on job 0
        engine.post(1, &[on(60, 5), on(64, 6)]);
        engine.post(2, &[off(60, 2), MidiEvent { delta_frames: 3, data: [0x91, 64, 0] }]);
        engine.post(3, &[]); // carries job 1's untaken events
        assert_eq!(host.next_job(&mut ev), 2);
        assert_eq!(host.next_job(&mut ev), 3);
        // 60 was released in job 2 on the same channel: its note-on must not follow the note-off.
        // 64 was released on channel 2 only, so channel 1's note-on 64 still goes out.
        assert_eq!(ev, vec![on(64, 0)]);
    }

    #[test]
    fn a_pair_carried_twice_is_dropped_not_reordered() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[on(60, 0)]);
        engine.post(1, &[]);
        engine.post(2, &[off(60, 3)]); // carries job 0: [on 60, off 60]
        engine.post(3, &[]);
        engine.post(4, &[]); // carries job 2 again
        assert_eq!(host.next_job(&mut ev), 3);
        assert_eq!(host.next_job(&mut ev), 4);
        // The note was missed entirely: neither half goes out, and never off before on.
        assert!(ev.is_empty(), "{ev:?}");
    }

    #[test]
    fn carried_pairs_cancel_but_an_unpaired_note_survives() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        let off_v0 = |n: u8, d: i32| MidiEvent { delta_frames: d, data: [0x90, n, 0] };
        let cc = MidiEvent { delta_frames: 4, data: [0xB0, 64, 127] };
        // off 59 first (ends a note from before), then a retriggered 60 with a velocity-0 off,
        // a held 62, and 60 pressed again.
        engine.post(0, &[off(59, 0), on(60, 1), cc, off_v0(60, 2), on(62, 3), on(60, 5)]);
        engine.post(1, &[]);
        engine.post(2, &[]);
        assert_eq!(host.next_job(&mut ev), 1);
        assert_eq!(host.next_job(&mut ev), 2);
        let z = |e: MidiEvent| MidiEvent { delta_frames: 0, data: e.data };
        assert_eq!(ev, vec![z(off(59, 0)), z(cc), on(62, 0), on(60, 0)]);
    }

    #[test]
    fn no_note_off_is_trimmed_past_the_cap() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        let cc = |v: u8| MidiEvent { delta_frames: 1, data: [0xB0, 1, v] };
        engine.post(0, &[on(61, 1), off(62, 2), cc(0)]);
        engine.post(1, &[]);
        // 200 CCs and then 56 note-offs: with the 3 carried events that is 259.
        let mut new: Vec<MidiEvent> = (0..200).map(|i| cc(i as u8)).collect();
        new.extend((0..56).map(|i| off(i as u8, 7)));
        engine.post(2, &new);
        assert_eq!(host.next_job(&mut ev), 1);
        assert_eq!(host.next_job(&mut ev), 2);
        assert_eq!(ev.len(), MAX_EVENTS);
        let offs: Vec<&MidiEvent> = ev.iter().filter(|e| is_note_off(e)).collect();
        assert_eq!(offs.len(), 57, "every note-off kept");
        for i in 0..56u8 {
            assert!(ev.contains(&off(i, 7)), "note-off {i} trimmed");
        }
        assert!(ev.contains(&off(62, 0)));
    }

    #[test]
    fn post_empty_discards_the_carry() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[on(60, 0)]);
        engine.post(1, &[]);
        engine.post_empty(2);
        assert_eq!(host.next_job(&mut ev), 1);
        assert_eq!(host.next_job(&mut ev), 2);
        assert!(ev.is_empty(), "{ev:?}");
    }

    #[test]
    fn taken_events_are_not_carried() {
        let (mut engine, mut host, _r) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[on(60, 5)]);
        assert_eq!(host.next_job(&mut ev), 0);
        engine.post(1, &[]);
        engine.post(2, &[off(60, 3)]);
        assert_eq!(host.next_job(&mut ev), 1);
        assert_eq!(host.next_job(&mut ev), 2);
        assert_eq!(ev, vec![off(60, 3)]);
    }

    #[test]
    fn late_publish_into_a_reused_slot_is_dropped() {
        let (mut engine, mut host, region) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[]);
        assert_eq!(host.next_job(&mut ev), 0);
        engine.post(1, &[]);
        engine.post(2, &[]);
        host.publish(0, &[1.0; 64], &[1.0; 64], 1);
        assert_ne!(region.shared().jobs[0].out_seq.load(Ordering::Acquire), 0);
        assert_ne!(region.shared().jobs[0].out_seq.load(Ordering::Acquire), 2);
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        assert_eq!(engine.collect(2, &mut l, &mut r), Collected::Missed);
        assert_eq!(engine.collect(0, &mut l, &mut r), Collected::Missed);
    }

    #[test]
    fn full_fifo_does_not_block() {
        let (_, fifo) = paths();
        Wake::create(&fifo).unwrap();
        Wake::create(&fifo).unwrap(); // idempotent
        let w = Wake::open_writer(&fifo).unwrap();
        let _ = std::fs::remove_file(&fifo);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..100_000 {
                w.notify();
            }
            tx.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(1)).expect("notify blocked on a full FIFO");
    }

    #[test]
    fn stale_generation_is_ignored() {
        let (mut engine, mut host, region) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[]);
        assert_eq!(host.next_job(&mut ev), 0);
        host.publish(0, &[1.0; 64], &[1.0; 64], 1);
        region.shared().generation.fetch_add(1, Ordering::AcqRel);
        let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
        assert_eq!(engine.collect(0, &mut l, &mut r), Collected::Missed);
    }

    #[test]
    fn state_reads_the_header() {
        let (engine, _host, region) = pair();
        assert_eq!(engine.state(), HostState::Empty);
        region.shared().state.store(2, Ordering::Release);
        assert_eq!(engine.state(), HostState::Running);
        region.shared().state.store(9, Ordering::Release);
        assert_eq!(engine.state(), HostState::Empty);
    }

    #[test]
    fn publish_pushes_process_time_to_the_ring() {
        let (mut engine, mut host, region) = pair();
        let mut ev = Vec::new();
        engine.post(0, &[]);
        host.next_job(&mut ev);
        host.publish(0, &[0.0; 64], &[0.0; 64], 777);
        let s = region.shared();
        assert_eq!(s.ns_head.load(Ordering::Acquire), 1);
        assert_eq!(s.ns[0].load(Ordering::Acquire), 777);
        assert_eq!(s.taken_seq.load(Ordering::Acquire), 0);
    }

    #[test]
    fn short_publish_zeroes_trailing_frames_and_stale_generation_cannot_set_ctl_busy() {
        let (mut engine, mut host, region) = pair();
        let mut ev = Vec::new();
        // First publish full 64 frames of 1.0 into slot 0.
        engine.post(0, &[]);
        assert_eq!(host.next_job(&mut ev), 0);
        host.publish(0, &[1.0; 64], &[1.0; 64], 10);
        engine.post(1, &[]);
        assert_eq!(host.next_job(&mut ev), 1);
        host.publish(1, &[0.0; 64], &[0.0; 64], 10);
        // Next publish into slot 0 only provides 16 frames: frames 16..64 must be zeroed.
        engine.post(2, &[]);
        assert_eq!(host.next_job(&mut ev), 2);
        host.publish(2, &[0.5; 16], &[0.25; 16], 20);
        let (mut l, mut r) = ([9.0f32; 64], [9.0f32; 64]);
        assert_eq!(engine.collect(2, &mut l, &mut r), Collected::Ready { process_ns: 20 });
        assert_eq!(&l[..16], &[0.5; 16]);
        assert_eq!(&l[16..], &[0.0; 48]);
        assert_eq!(&r[..16], &[0.25; 16]);
        assert_eq!(&r[16..], &[0.0; 48]);

        // Stale host generation cannot clobber ctl_busy.
        host.set_ctl_busy(true);
        assert_eq!(region.shared().ctl_busy.load(Ordering::Acquire), 1);
        region.shared().generation.fetch_add(1, Ordering::AcqRel);
        host.set_ctl_busy(false);
        assert_eq!(region.shared().ctl_busy.load(Ordering::Acquire), 1);
    }
}
