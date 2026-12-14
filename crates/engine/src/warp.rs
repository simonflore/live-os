// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Warp lanes: stretched audio for loop pads, made ahead of time by a worker thread and read by
//! the sampler on the render thread (`docs/samples.md`, "Pad board").
//!
//! Seen 2026-12-13 on the unit: a time-stretcher costs little on average (2.7 % of an A76 core
//! for a stereo loop) but works in bursts (a 128-frame period now and then takes 30 % of its
//! time on an A76, 88 % on an A55). So it never runs in the render loop: the worker keeps each
//! lane's audio about `AHEAD` frames ahead, frame by frame on the render loop's own frame count,
//! and the sampler only copies.
//!
//! A lane is claimed by the render thread for one loop start (its buffer, its length in beats and
//! the beat it starts on), filled by the worker, read by the render thread, and released by it;
//! the worker drops the buffer it was lent, so the render thread never frees anything. Nothing
//! here allocates after `Lanes::new`, and nothing blocks.

use crate::sampler::Buf;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

/// Loops that can stretch at once; past that a loop plays as Repitch.
pub const LANES: usize = 12;
/// Frames a lane holds (about 370 ms).
pub const CAP: u64 = 16384;
/// Frames the worker keeps ready ahead of the render loop (about 140 ms).
pub const AHEAD: u64 = 6144;
/// Frames a Warp loop pressed to start at once waits, so the worker can have its start ready
/// (about 23 ms). A loop that waits for its beat or bar has its lane claimed well before.
pub const LEAD: u32 = 1024;
/// The fastest a loop is stretched (source frames per frame); faster plays as Repitch.
pub const MAX_RATE: f64 = 3.5;

const FREE: u8 = 0;
const CLAIMED: u8 = 1;
const RELEASED: u8 = 2;

struct Lane {
    state: AtomicU8,
    /// Bumped at each claim, so the worker starts over.
    gen: AtomicU32,
    /// The lent buffer (`Arc::into_raw`), owned by the lane while claimed or released.
    buf: AtomicPtr<Buf>,
    lock: AtomicU64,
    origin: AtomicU64,
    /// The first frame (render loop count) the lane has, and one past the last.
    start: AtomicU64,
    head: AtomicU64,
    data: Box<[AtomicU32]>,
}

impl Lane {
    fn new() -> Lane {
        Lane {
            state: AtomicU8::new(FREE),
            gen: AtomicU32::new(0),
            buf: AtomicPtr::new(std::ptr::null_mut()),
            lock: AtomicU64::new(0),
            origin: AtomicU64::new(0),
            start: AtomicU64::new(0),
            head: AtomicU64::new(0),
            data: (0..CAP * 2).map(|_| AtomicU32::new(0)).collect(),
        }
    }
}

/// The lanes, and where the render loop is.
pub struct Lanes {
    lanes: Box<[Lane]>,
    /// The render loop's frame count at the start of this period.
    now: AtomicU64,
    beat: AtomicU64,
    spb: AtomicU64,
    running: AtomicBool,
}

/// One lane's work for the worker: what to stretch and how it lines up with the song.
#[derive(Clone)]
pub struct Job {
    pub gen: u32,
    pub buf: Arc<Buf>,
    /// The loop's length in beats.
    pub lock: f64,
    /// The beat its start is on.
    pub origin: f64,
}

/// Where the render loop is: its frame count and the song transport at that frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct At {
    pub frame: u64,
    pub beat: f64,
    pub spb: f64,
    pub running: bool,
}

impl At {
    /// The beat at render frame `f`, as the tempo is now.
    pub fn beat_at(&self, f: u64) -> f64 {
        self.beat + (f as f64 - self.frame as f64) / self.spb
    }

    /// The render frame (rounded) of beat `b`.
    pub fn frame_of(&self, b: f64) -> f64 {
        self.frame as f64 + (b - self.beat) * self.spb
    }
}

/// Reads one period's stretched frames.
pub struct Read<'a> {
    lane: &'a Lane,
    i: u64,
    end: u64,
}

impl Iterator for Read<'_> {
    type Item = (f32, f32);
    fn next(&mut self) -> Option<(f32, f32)> {
        if self.i >= self.end {
            return None;
        }
        let k = ((self.i % CAP) * 2) as usize;
        self.i += 1;
        Some((f32::from_bits(self.lane.data[k].load(Ordering::Relaxed)), f32::from_bits(self.lane.data[k + 1].load(Ordering::Relaxed))))
    }
}

impl Default for Lanes {
    fn default() -> Lanes {
        Lanes::new()
    }
}

impl Lanes {
    pub fn new() -> Lanes {
        Lanes {
            lanes: (0..LANES).map(|_| Lane::new()).collect(),
            now: AtomicU64::new(0),
            beat: AtomicU64::new(0f64.to_bits()),
            spb: AtomicU64::new(22050f64.to_bits()),
            running: AtomicBool::new(false),
        }
    }

    // ---- the render thread

    /// The start of a period: the render loop's frame count and the transport there.
    pub fn tick(&self, frame: u64, beat: f64, spb: f64, running: bool) {
        self.beat.store(beat.to_bits(), Ordering::Relaxed);
        self.spb.store(spb.to_bits(), Ordering::Relaxed);
        self.running.store(running, Ordering::Relaxed);
        self.now.store(frame, Ordering::Release);
    }

    /// A lane for a loop of `buf`, `lock` beats long, starting on beat `origin`. None: all are
    /// in use.
    pub fn claim(&self, buf: &Arc<Buf>, lock: f64, origin: f64) -> Option<u8> {
        let (k, lane) = self.lanes.iter().enumerate().find(|(_, l)| l.state.load(Ordering::Acquire) == FREE)?;
        lane.buf.store(Arc::into_raw(buf.clone()) as *mut Buf, Ordering::Relaxed);
        lane.lock.store(lock.to_bits(), Ordering::Relaxed);
        lane.origin.store(origin.to_bits(), Ordering::Relaxed);
        lane.start.store(u64::MAX, Ordering::Relaxed);
        lane.head.store(0, Ordering::Relaxed);
        lane.gen.fetch_add(1, Ordering::Relaxed);
        lane.state.store(CLAIMED, Ordering::Release);
        Some(k as u8)
    }

    /// Whether lane `k` is claimed for this loop start.
    pub fn is_for(&self, k: usize, buf: &Arc<Buf>, lock: f64, origin: f64) -> bool {
        let Some(l) = self.lanes.get(k) else { return false };
        l.state.load(Ordering::Acquire) == CLAIMED
            && std::ptr::eq(l.buf.load(Ordering::Relaxed), Arc::as_ptr(buf))
            && f64::from_bits(l.lock.load(Ordering::Relaxed)) == lock
            && (f64::from_bits(l.origin.load(Ordering::Relaxed)) - origin).abs() < 1e-6
    }

    /// `n` frames of lane `k` from `off` frames into this period, when it has all of them.
    pub fn read(&self, k: usize, off: usize, n: usize) -> Option<Read<'_>> {
        let lane = self.lanes.get(k)?;
        if lane.state.load(Ordering::Acquire) != CLAIMED || n == 0 {
            return None;
        }
        let from = self.now.load(Ordering::Relaxed) + off as u64;
        let head = lane.head.load(Ordering::Acquire);
        let start = lane.start.load(Ordering::Acquire);
        let end = from + n as u64;
        (start <= from && end <= head && head - from <= CAP).then_some(Read { lane, i: from, end })
    }

    /// The transport jumped `d` beats and lane `k`'s loop went with it: its start beat moves too.
    pub fn shift(&self, k: usize, d: f64) {
        if let Some(l) = self.lanes.get(k) {
            let o = f64::from_bits(l.origin.load(Ordering::Relaxed));
            l.origin.store((o + d).to_bits(), Ordering::Release);
        }
    }

    /// The render thread is done with lane `k`; the worker frees it.
    pub fn release(&self, k: usize) {
        if let Some(l) = self.lanes.get(k) {
            if l.state.load(Ordering::Relaxed) == CLAIMED {
                l.state.store(RELEASED, Ordering::Release);
            }
        }
    }

    // ---- the worker

    /// Where the render loop was at its last period.
    pub fn at(&self) -> At {
        let frame = self.now.load(Ordering::Acquire);
        At {
            frame,
            beat: f64::from_bits(self.beat.load(Ordering::Relaxed)),
            spb: f64::from_bits(self.spb.load(Ordering::Relaxed)),
            running: self.running.load(Ordering::Relaxed),
        }
    }

    pub fn lanes(&self) -> usize {
        self.lanes.len()
    }

    /// Lane `k`'s work, if it is claimed; a released lane is freed here.
    pub fn job(&self, k: usize) -> Option<Job> {
        let l = self.lanes.get(k)?;
        match l.state.load(Ordering::Acquire) {
            CLAIMED => {
                let p = l.buf.load(Ordering::Relaxed);
                if p.is_null() {
                    return None;
                }
                // SAFETY: the lane owns one count of this Arc while claimed; take another.
                let buf = unsafe {
                    Arc::increment_strong_count(p);
                    Arc::from_raw(p)
                };
                Some(Job { gen: l.gen.load(Ordering::Relaxed), buf, lock: f64::from_bits(l.lock.load(Ordering::Relaxed)), origin: f64::from_bits(l.origin.load(Ordering::Relaxed)) })
            }
            RELEASED => {
                let p = l.buf.swap(std::ptr::null_mut(), Ordering::Relaxed);
                if !p.is_null() {
                    // SAFETY: the count the lane took in `claim`, given back once.
                    drop(unsafe { Arc::from_raw(p) });
                }
                l.state.store(FREE, Ordering::Release);
                None
            }
            _ => None,
        }
    }

    /// Whether lane `k` still holds claim `gen`.
    pub fn current(&self, k: usize, gen: u32) -> bool {
        self.lanes.get(k).is_some_and(|l| l.state.load(Ordering::Acquire) == CLAIMED && l.gen.load(Ordering::Relaxed) == gen)
    }

    /// Lane `k` starts over: its audio begins at render frame `frame`.
    pub fn restart(&self, k: usize, frame: u64) {
        if let Some(l) = self.lanes.get(k) {
            l.head.store(frame, Ordering::Release);
            l.start.store(frame, Ordering::Release);
        }
    }

    /// One past the last frame lane `k` has.
    pub fn head(&self, k: usize) -> u64 {
        self.lanes.get(k).map_or(0, |l| l.head.load(Ordering::Relaxed))
    }

    /// Append frames to lane `k` (at its head) and publish them. Frames past what the render
    /// loop can take yet (`AHEAD` past its frame) are not written: returns how many were.
    pub fn push(&self, k: usize, frames: &[(f32, f32)]) -> usize {
        let Some(l) = self.lanes.get(k) else { return 0 };
        let head = l.head.load(Ordering::Relaxed);
        let room = (self.now.load(Ordering::Acquire) + AHEAD).saturating_sub(head) as usize;
        let n = frames.len().min(room);
        for (j, (a, b)) in frames[..n].iter().enumerate() {
            let i = (((head + j as u64) % CAP) * 2) as usize;
            l.data[i].store(a.to_bits(), Ordering::Relaxed);
            l.data[i + 1].store(b.to_bits(), Ordering::Relaxed);
        }
        l.head.store(head + n as u64, Ordering::Release);
        n
    }

    /// Frames lane `k` may still take now.
    pub fn room(&self, k: usize) -> usize {
        let Some(l) = self.lanes.get(k) else { return 0 };
        (self.now.load(Ordering::Acquire) + AHEAD).saturating_sub(l.head.load(Ordering::Relaxed)) as usize
    }
}

impl Drop for Lanes {
    fn drop(&mut self) {
        for l in self.lanes.iter() {
            let p = l.buf.swap(std::ptr::null_mut(), Ordering::Relaxed);
            if !p.is_null() {
                // SAFETY: the lane's own count.
                drop(unsafe { Arc::from_raw(p) });
            }
        }
    }
}

/// Frames the worker stretches at a time.
const CHUNK: usize = 512;
/// Past this many loops stretching at once, new ones take the cheaper preset (Seen 2026-12-13:
/// 8 default-preset loops are about 22 % of an A76 core).
const CHEAPER_PAST: usize = 8;
/// A loop this many source frames off where the song says it should be starts over there (a
/// tempo jump, the transport restarted); less is pulled in by speeding up or slowing down.
const RESEEK: f64 = 2048.0;
/// The most the worker speeds up or slows down a loop to pull it back in line.
const PULL: f64 = 0.02;
/// Output frames over which an offset is pulled in.
const PULL_OVER: f64 = 8192.0;

/// The worker: keeps every claimed lane's stretched audio ahead of the render loop, in line with
/// the song (each lane's loop is `lock` beats long from its `origin` beat), on its own thread
/// (`lived`: a big core, below the plugins). Allocates only when a loop starts.
pub struct Worker {
    lanes: Arc<Lanes>,
    sr: f32,
    runs: Vec<Option<Run>>,
    pool: Vec<stretch::Stretch>,
    il: Vec<f32>,
    ir: Vec<f32>,
    ol: Vec<f32>,
    or: Vec<f32>,
    out: Vec<(f32, f32)>,
}

struct Run {
    gen: u32,
    buf: Arc<Buf>,
    lock: f64,
    origin: f64,
    st: stretch::Stretch,
    /// The next source frame to feed (frames from the loop's start, not wrapped), with its
    /// fraction, and the rate (source frames per output frame) it was last fed at.
    fed: i64,
    fed_f: f64,
    rate: f64,
}

impl Worker {
    pub fn new(lanes: Arc<Lanes>, sample_rate: f32) -> Worker {
        let n = lanes.lanes();
        Worker {
            lanes,
            sr: sample_rate,
            runs: (0..n).map(|_| None).collect(),
            pool: Vec::new(),
            il: vec![0.0; CHUNK * 4],
            ir: vec![0.0; CHUNK * 4],
            ol: vec![0.0; CHUNK],
            or: vec![0.0; CHUNK],
            out: vec![(0.0, 0.0); CHUNK],
        }
    }

    /// Loops stretching now.
    pub fn active(&self) -> usize {
        self.runs.iter().filter(|r| r.is_some()).count()
    }

    /// One pass over the lanes: start, follow and end their loops, and fill what has room.
    /// Returns the frames made.
    pub fn step(&mut self) -> usize {
        let at = self.lanes.at();
        let mut made = 0;
        for k in 0..self.runs.len() {
            let job = self.lanes.job(k);
            let same = matches!((&job, &self.runs[k]), (Some(j), Some(r)) if j.gen == r.gen);
            if same {
                // The loop's start beat moves with a transport jump (`Lanes::shift`).
                if let (Some(j), Some(r)) = (&job, self.runs[k].as_mut()) {
                    r.origin = j.origin;
                }
            } else {
                if let Some(r) = self.runs[k].take() {
                    self.pool.push(r.st);
                }
                if let Some(j) = job {
                    self.start(k, j, &at);
                }
            }
            made += self.fill(k, &at);
        }
        made
    }

    /// The source position (not wrapped) the song puts at render frame `f`.
    fn src_at(at: &At, f: u64, origin: f64, lock: f64, frames: f64) -> f64 {
        (at.beat_at(f) - origin) / lock * frames
    }

    fn start(&mut self, k: usize, j: Job, at: &At) {
        let frames = j.buf.frames();
        if frames == 0 || j.lock.is_nan() || j.lock <= 0.0 || at.spb.is_nan() || at.spb <= 0.0 {
            return;
        }
        let cheaper = self.active() >= CHEAPER_PAST;
        let st = match self.pool.iter().position(|s| s.cheaper() == cheaper) {
            Some(i) => {
                let mut s = self.pool.swap_remove(i);
                s.reset();
                s
            }
            None => stretch::Stretch::new(self.sr, cheaper),
        };
        // From the loop's first frame, or from now when that has passed (one frame early, so
        // a start rounded down still finds its audio).
        let first = at.frame_of(j.origin).floor() - 1.0;
        let f0 = first.max(at.frame as f64) as u64;
        let mut r = Run { gen: j.gen, buf: j.buf, lock: j.lock, origin: j.origin, st, fed: 0, fed_f: 0.0, rate: 1.0 };
        let s = Self::src_at(at, f0, r.origin, r.lock, frames as f64);
        let rate = frames as f64 / (r.lock * at.spb);
        self.seek(&mut r, s, rate);
        self.lanes.restart(k, f0);
        self.runs[k] = Some(r);
    }

    /// The stretcher starts over at source position `s`, at `rate`.
    fn seek(&mut self, r: &mut Run, s: f64, rate: f64) {
        r.st.reset();
        let (lat_in, lat_out) = (r.st.input_latency(), r.st.output_latency());
        let end = (s + lat_out as f64 * rate + lat_in as f64).round() as i64;
        let pre = (lat_in * 4).min(self.il.len());
        Self::source(&r.buf, end - pre as i64, &mut self.il[..pre], &mut self.ir[..pre]);
        r.st.seek(&self.il[..pre], &self.ir[..pre], rate);
        r.fed = end;
        r.fed_f = end as f64;
        r.rate = rate;
    }

    /// Source frames from `from` (not wrapped: the loop repeats), into `l`/`r`.
    fn source(buf: &Buf, from: i64, l: &mut [f32], r: &mut [f32]) {
        let n = buf.frames() as i64;
        for (j, (a, b)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
            let (x, y) = buf.frame((from + j as i64).rem_euclid(n) as usize);
            *a = x;
            *b = y;
        }
    }

    fn fill(&mut self, k: usize, at: &At) -> usize {
        let Some(mut r) = self.runs[k].take() else { return 0 };
        let frames = r.buf.frames() as f64;
        let base = frames / (r.lock * at.spb);
        let mut made = 0;
        while self.lanes.room(k) >= CHUNK && self.lanes.current(k, r.gen) {
            let head = self.lanes.head(k);
            let mut rate = base;
            if at.running {
                // Where the lane's next frame is in the source: the input fed, less what the
                // stretcher holds (its input latency, and its output latency at the last rate).
                let (lat_in, lat_out) = (r.st.input_latency() as f64, r.st.output_latency() as f64);
                let q = r.fed_f - lat_in - lat_out * r.rate;
                let off = Self::src_at(at, head, r.origin, r.lock, frames) - q;
                if off.abs() > RESEEK.max(base * RESEEK) {
                    self.seek(&mut r, q + off, base);
                } else {
                    rate = (base + off / PULL_OVER).clamp(base * (1.0 - PULL), base * (1.0 + PULL));
                }
            }
            r.rate = rate;
            r.fed_f += CHUNK as f64 * rate;
            let n_in = ((r.fed_f.floor() as i64) - r.fed).clamp(0, self.il.len() as i64) as usize;
            Self::source(&r.buf, r.fed, &mut self.il[..n_in], &mut self.ir[..n_in]);
            r.fed += n_in as i64;
            r.st.process(&self.il[..n_in], &self.ir[..n_in], &mut self.ol, &mut self.or);
            for (o, (a, b)) in self.out.iter_mut().zip(self.ol.iter().zip(self.or.iter())) {
                *o = (*a, *b);
            }
            made += self.lanes.push(k, &self.out);
        }
        self.runs[k] = Some(r);
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A click at each beat of a loop `beats` long, recorded at `bpm`.
    fn clicks(beats: usize, bpm: f64) -> Arc<Buf> {
        let per = (44100.0 * 60.0 / bpm) as usize;
        let mut x = vec![0.0f32; per * beats];
        for b in 0..beats {
            for i in 0..64 {
                x[b * per + i] = 0.9 * (1.0 - i as f32 / 64.0) * if i % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        Arc::new(Buf::from_planar(&[x]))
    }

    /// Runs a render loop of `periods` 128-frame periods with the worker beside it; the song is
    /// at `spb(period)`. Returns what the lane gave each frame (NaN where it had nothing).
    fn play(lanes: &Arc<Lanes>, k: usize, periods: usize, spb: impl Fn(usize) -> f64) -> Vec<f32> {
        let mut w = Worker::new(lanes.clone(), 44100.0);
        let (mut beat, mut out) = (-0.5f64, Vec::new());
        for p in 0..periods {
            let s = spb(p);
            lanes.tick(p as u64 * 128, beat, s, true);
            w.step();
            match lanes.read(k, 0, 128) {
                Some(r) => out.extend(r.map(|(l, _)| l)),
                // The period the lane starts in: frame by frame.
                None => out.extend((0..128).map(|i| lanes.read(k, i, 1).and_then(|mut r| r.next()).map_or(f32::NAN, |(l, _)| l))),
            }
            beat += 128.0 / s;
        }
        out
    }

    /// The loudest frame within `win` of `at`, as an offset from it.
    fn click_near(out: &[f32], at: usize, win: usize) -> i64 {
        let (lo, hi) = (at.saturating_sub(win), (at + win).min(out.len()));
        let v = |i: usize| if out[i].is_nan() { 0.0 } else { out[i].abs() };
        let i = (lo..hi).max_by(|&a, &b| v(a).total_cmp(&v(b))).unwrap();
        i as i64 - at as i64
    }

    #[test]
    fn a_stretched_loop_lands_its_beats_on_the_song_beats() {
        // Recorded at 132 BPM, played in a 120 BPM song: each beat 22050 frames, pitch kept.
        let lanes = Arc::new(Lanes::new());
        let k = lanes.claim(&clicks(4, 132.0), 4.0, 0.0).unwrap() as usize;
        let out = play(&lanes, k, 6000, |_| 22050.0);
        let bar1 = 11025; // beat 0: half a beat after the start
        assert!(out[bar1 + 10].is_finite(), "ready when the loop starts");
        // Seen in this test: within 20 frames (half a millisecond), and it does not drift.
        for b in 1..32 {
            let d = click_near(&out, bar1 + b * 22050, 2000);
            assert!(d.abs() <= 32, "beat {b} lands {d} frames off");
        }
    }

    #[test]
    fn a_tempo_change_is_followed() {
        let lanes = Arc::new(Lanes::new());
        let k = lanes.claim(&clicks(4, 120.0), 4.0, 0.0).unwrap() as usize;
        // 120 BPM, then 126 from period 700 (about 2 s in).
        let spb = |p: usize| if p < 700 { 22050.0 } else { 21000.0 };
        let out = play(&lanes, k, 2400, spb);
        // Beats after the change: where the song puts them.
        let change = 700 * 128;
        let beat_at_change = -0.5 + change as f64 / 22050.0;
        for b in [6usize, 8, 10, 12] {
            let f = change as f64 + (b as f64 - beat_at_change) * 21000.0;
            let d = click_near(&out, f as usize, 2000);
            assert!(d.abs() <= 32, "beat {b} after the change lands {d} frames off");
        }
    }

    #[test]
    fn a_lane_is_lent_read_and_given_back() {
        let lanes = Lanes::new();
        let buf = Arc::new(Buf::from_planar(&[vec![0.5; 100]]));
        let k = lanes.claim(&buf, 4.0, 8.0).unwrap() as usize;
        assert_eq!(Arc::strong_count(&buf), 2, "the lane holds one");
        assert!(lanes.is_for(k, &buf, 4.0, 8.0));
        lanes.tick(1000, 0.0, 22050.0, true);
        assert!(lanes.read(k, 0, 64).is_none(), "nothing written yet");
        let job = lanes.job(k).unwrap();
        assert_eq!((job.lock, job.origin), (4.0, 8.0));
        drop(job);
        lanes.restart(k, 1000);
        let n = lanes.push(k, &vec![(0.25, -0.25); 10_000]);
        assert_eq!(n as u64, AHEAD, "no further ahead than the render loop can take");
        let got: Vec<_> = lanes.read(k, 10, 4).unwrap().collect();
        assert_eq!(got, vec![(0.25, -0.25); 4]);
        assert!(lanes.read(k, AHEAD as usize - 2, 4).is_none(), "past its head");
        lanes.release(k);
        assert!(lanes.read(k, 0, 4).is_none());
        assert!(lanes.job(k).is_none(), "the worker frees it");
        assert_eq!(Arc::strong_count(&buf), 1);
        assert!(lanes.claim(&buf, 4.0, 0.0).is_some());
    }

    #[test]
    fn all_lanes_taken_is_none() {
        let lanes = Lanes::new();
        let buf = Arc::new(Buf::from_planar(&[vec![0.5; 10]]));
        for _ in 0..LANES {
            assert!(lanes.claim(&buf, 1.0, 0.0).is_some());
        }
        assert!(lanes.claim(&buf, 1.0, 0.0).is_none());
    }
}
