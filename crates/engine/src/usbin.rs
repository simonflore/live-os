// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A USB audio input (a class-compliant USB mic or interface) as a voice for the sounds that take
//! the line in (a vocoder). Ours (2026-12-09).
//!
//! The device runs on its own clock and often its own rate (48 kHz), and it can be unplugged at
//! any moment. So it is never opened from the render loop: a capture thread reads it and pushes
//! stereo float frames into `UsbIn`'s ring, and the render loop pulls exactly one period from
//! `Resampler`, which converts the rate and follows the device's clock by keeping the ring's
//! fill near a target (a slow PI loop on the ratio). A device that stops or vanishes leaves the
//! render loop with silence, never a wait.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Frames the ring holds (about a third of a second at 48 kHz).
pub const RING_FRAMES: usize = 16384;

/// A single-producer, single-consumer ring of stereo float frames.
pub struct FrameRing {
    buf: Box<[UnsafeCell<f32>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// Safety: as `ring::Ring`: the producer writes frames before `head` publishes them, the consumer
// reads them only after it observed that `head`, and hands them back through `tail`.
unsafe impl Sync for FrameRing {}

impl FrameRing {
    fn new() -> FrameRing {
        FrameRing { buf: (0..RING_FRAMES * 2).map(|_| UnsafeCell::new(0.0)).collect(), head: AtomicUsize::new(0), tail: AtomicUsize::new(0) }
    }

    /// Frames waiting.
    pub fn len(&self) -> usize {
        (self.head.load(Ordering::Acquire) + RING_FRAMES - self.tail.load(Ordering::Acquire)) % RING_FRAMES
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Producer: as many frames of `interleaved` (L R L R ...) as fit; returns how many.
    fn push(&self, interleaved: &[f32]) -> usize {
        let h = self.head.load(Ordering::Relaxed);
        let t = self.tail.load(Ordering::Acquire);
        let free = RING_FRAMES - 1 - (h + RING_FRAMES - t) % RING_FRAMES;
        let n = (interleaved.len() / 2).min(free);
        for i in 0..n {
            let at = (h + i) % RING_FRAMES;
            unsafe {
                *self.buf[2 * at].get() = interleaved[2 * i];
                *self.buf[2 * at + 1].get() = interleaved[2 * i + 1];
            }
        }
        self.head.store((h + n) % RING_FRAMES, Ordering::Release);
        n
    }

    /// Consumer: the oldest frame.
    fn pop(&self) -> Option<(f32, f32)> {
        let t = self.tail.load(Ordering::Relaxed);
        if t == self.head.load(Ordering::Acquire) {
            return None;
        }
        let v = unsafe { (*self.buf[2 * t].get(), *self.buf[2 * t + 1].get()) };
        self.tail.store((t + 1) % RING_FRAMES, Ordering::Release);
        Some(v)
    }

    /// Consumer: drops up to `n` of the oldest frames.
    fn skip(&self, n: usize) {
        let n = n.min(self.len());
        let t = self.tail.load(Ordering::Relaxed);
        self.tail.store((t + n) % RING_FRAMES, Ordering::Release);
    }
}

/// What the capture thread and the render loop share.
pub struct UsbIn {
    ring: FrameRing,
    /// The device's rate, 0 while there is none.
    rate: AtomicU32,
    /// Frames the device hands over at a time (its period).
    chunk: AtomicU32,
    /// Counts connects and disconnects, so the render side starts over on each.
    epoch: AtomicU32,
}

impl Default for UsbIn {
    fn default() -> Self {
        UsbIn::new()
    }
}

impl UsbIn {
    pub fn new() -> UsbIn {
        UsbIn { ring: FrameRing::new(), rate: AtomicU32::new(0), chunk: AtomicU32::new(0), epoch: AtomicU32::new(0) }
    }

    /// Capture thread: a device is open at `rate`, handing `chunk` frames at a time.
    pub fn connect(&self, rate: u32, chunk: u32) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.chunk.store(chunk, Ordering::Relaxed);
        self.rate.store(rate, Ordering::Relaxed);
        self.epoch.fetch_add(1, Ordering::Release);
    }

    /// Capture thread: the device is gone.
    pub fn disconnect(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.rate.store(0, Ordering::Relaxed);
        self.chunk.store(0, Ordering::Relaxed);
        self.epoch.fetch_add(1, Ordering::Release);
    }

    /// Capture thread: frames read, interleaved stereo. Those that do not fit are dropped.
    pub fn push(&self, interleaved: &[f32]) -> usize {
        self.ring.push(interleaved)
    }

    /// A device is connected now.
    pub fn connected(&self) -> bool {
        self.rate.load(Ordering::Acquire) != 0
    }

    pub fn ring_len(&self) -> usize {
        self.ring.len()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum State {
    /// No device.
    Off,
    /// Waiting for the ring to reach its target before playing.
    Filling,
    Running,
}

/// The render loop's side: one period at the engine's rate from the ring, at whatever rate the
/// device runs, following its clock. Nothing here blocks or allocates.
pub struct Resampler {
    out_rate: f64,
    state: State,
    epoch: u32,
    /// The last four device frames, oldest first; the output lies between [1] and [2].
    hist: [(f32, f32); 4],
    /// Where the output is between hist[1] and hist[2], 0..1.
    frac: f64,
    /// The ring's fill, smoothed, and the integral term of the ratio's correction.
    avg: f64,
    integral: f64,
    /// The last ratio correction (for tests and the health line).
    corr: f64,
    /// Fades in after a (re)start, so a voice never starts with a click.
    fade: f32,
    underruns: u64,
}

/// The correction never goes past this (clocks are within a fraction of this).
const MAX_CORR: f64 = 0.01;
const KP: f64 = 1e-5;
const KI: f64 = 2e-8;
const AVG_ALPHA: f64 = 0.01;
const FADE_FRAMES: f32 = 256.0;

impl Resampler {
    pub fn new(out_rate: u32) -> Resampler {
        Resampler { out_rate: out_rate.max(1) as f64, state: State::Off, epoch: u32::MAX, hist: [(0.0, 0.0); 4], frac: 0.0, avg: 0.0, integral: 0.0, corr: 0.0, fade: 0.0, underruns: 0 }
    }

    /// The fill the loop keeps the ring at, in device frames: room for a device period and two
    /// of ours, plus a margin. About 6 to 10 ms. Always clamped below `RING_FRAMES - 64` so a
    /// large device period can never deadlock `State::Filling`.
    fn target(&self, rate: u32, chunk: u32, block: usize) -> usize {
        let ours = (2.0 * block as f64 * rate as f64 / self.out_rate).ceil() as usize;
        (chunk as usize).saturating_mul(2).saturating_add(ours).saturating_add(64).clamp(256, RING_FRAMES - 64)
    }

    fn restart(&mut self) {
        self.state = State::Filling;
        self.hist = [(0.0, 0.0); 4];
        self.frac = 0.0;
        self.fade = 0.0;
    }

    /// Fills `l` and `r` (one period). Returns true while a device is connected (its voice may be
    /// silent while the ring fills).
    pub fn pull(&mut self, src: &UsbIn, l: &mut [f32], r: &mut [f32]) -> bool {
        let block = l.len().min(r.len());
        let epoch = src.epoch.load(Ordering::Acquire);
        if epoch & 1 != 0 {
            l.fill(0.0);
            r.fill(0.0);
            return self.state != State::Off;
        }
        let rate = src.rate.load(Ordering::Relaxed);
        let chunk = src.chunk.load(Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Acquire);
        if src.epoch.load(Ordering::Relaxed) != epoch {
            l.fill(0.0);
            r.fill(0.0);
            return self.state != State::Off;
        }
        if epoch != self.epoch {
            self.epoch = epoch;
            src.ring.skip(usize::MAX);
            self.integral = 0.0;
            self.corr = 0.0;
            self.restart();
            self.avg = 0.0;
            if rate == 0 {
                self.state = State::Off;
            }
        }
        if rate == 0 || self.state == State::Off {
            self.state = if rate == 0 { State::Off } else { State::Filling };
            l.fill(0.0);
            r.fill(0.0);
            return rate != 0;
        }
        let target = self.target(rate, chunk, block);
        let len = src.ring.len();
        if self.state == State::Filling {
            l.fill(0.0);
            r.fill(0.0);
            if len >= target {
                // Start at the target exactly, whatever piled up meanwhile.
                src.ring.skip(len - target);
                self.state = State::Running;
                self.avg = target as f64;
            }
            return true;
        }
        // Far too full (the render loop stalled, or the clocks are wildly apart): back to the target.
        if len > target.saturating_mul(4) {
            src.ring.skip(len - target);
            self.avg = target as f64;
        }
        let len = src.ring.len();
        self.avg += (len as f64 - self.avg) * AVG_ALPHA;
        let err = self.avg - target as f64;
        self.integral = (self.integral + KI * err).clamp(-MAX_CORR, MAX_CORR);
        self.corr = (KP * err + self.integral).clamp(-MAX_CORR, MAX_CORR);
        let step = rate as f64 / self.out_rate * (1.0 + self.corr);
        for f in 0..block {
            self.frac += step;
            while self.frac >= 1.0 {
                match src.ring.pop() {
                    Some(v) => {
                        self.hist = [self.hist[1], self.hist[2], self.hist[3], v];
                        self.frac -= 1.0;
                    }
                    None => {
                        // Underrun: silence for the rest, and fill up again.
                        self.underruns += 1;
                        l[f..].fill(0.0);
                        r[f..].fill(0.0);
                        self.restart();
                        return true;
                    }
                }
            }
            let t = self.frac as f32;
            let g = if self.fade < 1.0 {
                self.fade = (self.fade + 1.0 / FADE_FRAMES).min(1.0);
                self.fade
            } else {
                1.0
            };
            let h = &self.hist;
            l[f] = hermite(h[0].0, h[1].0, h[2].0, h[3].0, t) * g;
            r[f] = hermite(h[0].1, h[1].1, h[2].1, h[3].1, t) * g;
        }
        true
    }

    /// The ratio's correction last period (0.001 = the device runs 0.1 % fast).
    pub fn correction(&self) -> f64 {
        self.corr
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    pub fn running(&self) -> bool {
        self.state == State::Running
    }
}

/// 4-point, 3rd-order Hermite between `y1` and `y2`.
fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + y1
}

/// The sample formats a USB device may give.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Format {
    S16,
    /// 24 bits in 3 bytes.
    S24_3,
    /// 24 bits in the low 3 of 4 bytes.
    S24,
    S32,
}

impl Format {
    pub fn bytes(self) -> usize {
        match self {
            Format::S16 => 2,
            Format::S24_3 => 3,
            Format::S24 | Format::S32 => 4,
        }
    }
}

/// Little-endian interleaved frames of `channels` channels to stereo float frames: a mono device
/// is heard on both sides, a device with more channels gives its first two.
pub fn to_stereo(src: &[u8], fmt: Format, channels: usize, out: &mut Vec<f32>) {
    out.clear();
    let w = fmt.bytes();
    let frame = w * channels.max(1);
    let sample = |b: &[u8]| -> f32 {
        match fmt {
            Format::S16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            Format::S24_3 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
            Format::S24 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
            Format::S32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        }
    };
    for f in src.chunks_exact(frame) {
        let a = sample(&f[..w]);
        let b = if channels >= 2 { sample(&f[w..2 * w]) } else { a };
        out.push(a);
        out.push(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: u32 = 44100;
    const BLOCK: usize = 128;

    /// Runs a device at `dev_rate * (1 + drift)` (its clock, as seen from ours) against the
    /// render loop for `secs`, the device handing `chunk` frames at a time of a sine at `hz`.
    /// Returns the output (left) and the resampler.
    fn run(dev_rate: u32, drift: f64, chunk: usize, hz: f64, secs: f64) -> (Vec<f32>, Resampler, UsbIn) {
        let src = UsbIn::new();
        src.connect(dev_rate, chunk as u32);
        let mut rs = Resampler::new(OUT);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        let mut out = Vec::new();
        let real = dev_rate as f64 * (1.0 + drift);
        let mut owed = 0.0f64;
        let mut n = 0u64;
        let mut buf = Vec::new();
        let blocks = (secs * OUT as f64 / BLOCK as f64) as usize;
        for _ in 0..blocks {
            owed += BLOCK as f64 * real / OUT as f64;
            while owed >= chunk as f64 {
                owed -= chunk as f64;
                buf.clear();
                for _ in 0..chunk {
                    let v = (2.0 * std::f64::consts::PI * hz * n as f64 / dev_rate as f64).sin() as f32 * 0.5;
                    buf.push(v);
                    buf.push(-v);
                    n += 1;
                }
                src.push(&buf);
            }
            assert!(rs.pull(&src, &mut l, &mut r));
            out.extend_from_slice(&l);
        }
        (out, rs, src)
    }

    /// Frequency by counting rising zero crossings.
    fn freq(x: &[f32], rate: u32) -> f64 {
        let c = x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        c as f64 * rate as f64 / x.len() as f64
    }

    #[test]
    fn a_48k_mic_comes_out_at_44k1_at_the_same_pitch() {
        let (out, rs, _) = run(48000, 0.0, 128, 1000.0, 3.0);
        let tail = &out[out.len() / 2..];
        let f = freq(tail, OUT);
        assert!((f - 1000.0).abs() < 2.0, "{f} Hz");
        assert_eq!(rs.underruns(), 0);
        let peak = tail.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.02, "level kept: {peak}");
    }

    #[test]
    fn the_loop_follows_a_device_clock_that_runs_fast_or_slow() {
        for drift in [-0.002, -0.0005, 0.0005, 0.002] {
            let (_, rs, src) = run(48000, drift, 96, 440.0, 60.0);
            assert_eq!(rs.underruns(), 0, "drift {drift}");
            assert!(rs.running());
            assert!((rs.correction() - drift).abs() < 0.0003, "drift {drift}: corrected by {}", rs.correction());
            let target = rs.target(48000, 96, BLOCK);
            let len = src.ring_len();
            assert!(len.abs_diff(target) < 200, "drift {drift}: fill {len}, target {target}");
        }
    }

    #[test]
    fn a_44k1_device_needs_no_rate_change_but_still_its_clock_is_followed() {
        let (out, rs, _) = run(44100, 0.001, 64, 500.0, 30.0);
        assert_eq!(rs.underruns(), 0);
        let f = freq(&out[out.len() / 2..], OUT);
        assert!((f - 500.0 * 1.001).abs() < 2.0, "{f} Hz");
    }

    #[test]
    fn no_device_is_silence_and_says_so() {
        let src = UsbIn::new();
        let mut rs = Resampler::new(OUT);
        let (mut l, mut r) = (vec![1.0; BLOCK], vec![1.0; BLOCK]);
        assert!(!rs.pull(&src, &mut l, &mut r));
        assert!(l.iter().chain(&r).all(|&v| v == 0.0));
    }

    #[test]
    fn a_device_that_stops_sending_gives_silence_then_starts_again_without_a_click() {
        let src = UsbIn::new();
        src.connect(48000, 128);
        let mut rs = Resampler::new(OUT);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        let loud = vec![0.8f32; 2 * 128];
        for _ in 0..40 {
            src.push(&loud);
            src.push(&loud);
            rs.pull(&src, &mut l, &mut r);
        }
        assert!(rs.running());
        // It stops (a stalled device): the ring runs dry, silence, no stale samples repeated.
        let mut quiet_blocks = 0;
        for _ in 0..40 {
            rs.pull(&src, &mut l, &mut r);
            if l.iter().all(|&v| v == 0.0) {
                quiet_blocks += 1;
            }
        }
        assert!(quiet_blocks >= 28, "{quiet_blocks} quiet of 40: what was queued plays out, then silence");
        assert!(rs.underruns() >= 1);
        // It comes back: the first played sample starts from silence (the fade).
        let mut first = None;
        for _ in 0..20 {
            src.push(&loud);
            src.push(&loud);
            rs.pull(&src, &mut l, &mut r);
            if first.is_none() {
                first = l.iter().copied().find(|&v| v != 0.0);
            }
        }
        assert!(first.unwrap() < 0.05, "faded in: {first:?}");
        assert!(l.iter().all(|&v| (v - 0.8).abs() < 1e-3), "full level after the fade");
    }

    #[test]
    fn unplugging_drops_what_was_queued_and_the_next_device_starts_fresh() {
        let src = UsbIn::new();
        src.connect(48000, 128);
        let mut rs = Resampler::new(OUT);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        src.push(&vec![0.5f32; 2 * 2000]);
        rs.pull(&src, &mut l, &mut r);
        src.disconnect();
        assert!(!rs.pull(&src, &mut l, &mut r));
        assert!(l.iter().all(|&v| v == 0.0));
        assert_eq!(src.ring_len(), 0, "the old device's audio is dropped");
        src.connect(44100, 64);
        assert!(rs.pull(&src, &mut l, &mut r), "connected again (filling)");
        assert!(l.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn a_stalled_render_loop_does_not_leave_the_voice_late() {
        let src = UsbIn::new();
        src.connect(48000, 128);
        let mut rs = Resampler::new(OUT);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        let chunk = vec![0.1f32; 2 * 128];
        for _ in 0..20 {
            src.push(&chunk);
            rs.pull(&src, &mut l, &mut r);
        }
        for _ in 0..60 {
            src.push(&chunk); // the loop was away for a while
        }
        rs.pull(&src, &mut l, &mut r);
        let target = rs.target(48000, 128, BLOCK);
        assert!(src.ring_len() <= target, "{} queued, target {target}", src.ring_len());
    }

    #[test]
    fn formats_and_channel_counts_become_stereo_floats() {
        let mut out = Vec::new();
        // S16 mono: one sample on both sides.
        to_stereo(&[0x00, 0x40, 0x00, 0xC0], Format::S16, 1, &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5]);
        // S24 in 3 bytes, stereo.
        to_stereo(&[0x00, 0x00, 0x40, 0x00, 0x00, 0xC0], Format::S24_3, 2, &mut out);
        assert_eq!(out, vec![0.5, -0.5]);
        // S24 in 4 bytes (top byte ignored), 4 channels: the first two.
        to_stereo(&[0x00, 0x00, 0x40, 0xFF, 0x00, 0x00, 0xC0, 0x00, 1, 2, 3, 4, 5, 6, 7, 8], Format::S24, 4, &mut out);
        assert_eq!(out, vec![0.5, -0.5]);
        // S32 stereo.
        to_stereo(&[0, 0, 0, 0x40, 0, 0, 0, 0xC0], Format::S32, 2, &mut out);
        assert_eq!(out, vec![0.5, -0.5]);
        // A partial frame at the end is left.
        to_stereo(&[0x00, 0x40, 0x00], Format::S16, 1, &mut out);
        assert_eq!(out, vec![0.5, 0.5]);
    }

    #[test]
    fn a_full_ring_drops_what_does_not_fit() {
        let src = UsbIn::new();
        let big = vec![0.0f32; 2 * (RING_FRAMES + 100)];
        assert_eq!(src.push(&big), RING_FRAMES - 1);
        assert_eq!(src.push(&big), 0);
    }

    #[test]
    fn large_usb_chunk_never_deadlocks_filling() {
        let src = UsbIn::new();
        // A USB period larger than half the ring would previously make target > RING_FRAMES - 1.
        src.connect(48000, RING_FRAMES as u32);
        let mut rs = Resampler::new(OUT);
        let target = rs.target(48000, RING_FRAMES as u32, BLOCK);
        assert!(target <= RING_FRAMES - 64, "target {target} exceeds ring capacity");
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        // First pull observes the connect epoch and enters Filling.
        assert!(rs.pull(&src, &mut l, &mut r));
        let fill = vec![0.25f32; 2 * RING_FRAMES];
        src.push(&fill);
        assert!(rs.pull(&src, &mut l, &mut r));
        assert!(rs.running(), "resampler entered Running instead of deadlocking in Filling");
    }
}
