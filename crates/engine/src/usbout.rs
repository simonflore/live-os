// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The mix out over USB, to a computer plugged into the MPC's USB port (the UAC2 gadget, "MPC
//! Key 37 Audio" on the computer, 24 channels at 44.1 kHz): channels 1-2 carry what the codec
//! plays, and each further pair one strip of the mixer (`PAIRS`), for recording a session as
//! tracks. Ours (2026-12-09).
//!
//! The gadget runs on the computer's clock and only takes audio while the computer records, so
//! it is never written from the render loop: the render loop pushes each frame into `UsbOut`'s
//! ring (dropping what does not fit), and a writer thread hands it to the gadget, padding with
//! silence when the ring runs dry and dropping the oldest frames when it lags (`take`). A drift
//! between the two clocks shows as a rare dropped or doubled bit of audio on the recording,
//! never on the codec.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The gadget's channels.
pub const CHANNELS: usize = 24;
/// Stereo pairs after the main mix: mixer strips 1..=11 on channels 3-4 .. 23-24.
pub const PAIRS: usize = CHANNELS / 2 - 1;
/// Frames the ring holds.
const RING: usize = 8192;
/// Frames kept in hand at most: more than this and the oldest go (about 46 ms).
pub const MAX_LAG: usize = 2048;

pub struct UsbOut {
    buf: Box<[UnsafeCell<f32>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    /// A writer has the gadget open: the render loop only pushes while it does.
    open: AtomicBool,
}

// Safety: single producer (the render loop) and single consumer (the writer thread), as
// `usbin::FrameRing`: a frame is written before `head` publishes it and read only after.
unsafe impl Sync for UsbOut {}

impl Default for UsbOut {
    fn default() -> Self {
        UsbOut::new()
    }
}

impl UsbOut {
    pub fn new() -> UsbOut {
        UsbOut { buf: (0..RING * CHANNELS).map(|_| UnsafeCell::new(0.0)).collect(), head: AtomicUsize::new(0), tail: AtomicUsize::new(0), open: AtomicBool::new(false) }
    }

    fn len(&self) -> usize {
        (self.head.load(Ordering::Acquire) + RING - self.tail.load(Ordering::Acquire)) % RING
    }

    fn skip(&self, n: usize) {
        let n = n.min(self.len());
        let t = self.tail.load(Ordering::Relaxed);
        self.tail.store((t + n) % RING, Ordering::Release);
    }

    /// Writer thread: the gadget is open (true) or closed.
    pub fn set_open(&self, open: bool) {
        if open {
            self.skip(RING);
        }
        self.open.store(open, Ordering::Release);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    /// Render loop: one period. `main` is the mix the codec plays; `pairs[p]` the strip on pair
    /// `p` with its gain (empty slices: silent). Never blocks or allocates.
    pub fn push(&self, main: (&[f32], &[f32]), pairs: &[(&[f32], &[f32], f32)]) {
        if !self.is_open() {
            return;
        }
        let frames = main.0.len().min(main.1.len());
        let h = self.head.load(Ordering::Relaxed);
        let t = self.tail.load(Ordering::Acquire);
        let free = RING - 1 - (h + RING - t) % RING;
        let n = frames.min(free);
        for f in 0..n {
            let at = (h + f) % RING * CHANNELS;
            let put = |c: usize, v: f32| unsafe { *self.buf[at + c].get() = v };
            put(0, main.0[f]);
            put(1, main.1[f]);
            for p in 0..PAIRS {
                let (l, r, g) = pairs.get(p).copied().unwrap_or((&[], &[], 0.0));
                put(2 + 2 * p, l.get(f).map_or(0.0, |x| x * g));
                put(3 + 2 * p, r.get(f).map_or(0.0, |x| x * g));
            }
        }
        self.head.store((h + n) % RING, Ordering::Release);
    }

    /// Writer thread: `frames` frames of `CHANNELS` interleaved S32 samples into `out`. Drops the
    /// oldest frames past `MAX_LAG` first; pads with silence when the ring runs dry. Returns the
    /// frames that were real audio.
    pub fn take(&self, frames: usize, out: &mut [i32]) -> usize {
        let len = self.len();
        if len > MAX_LAG + frames {
            self.skip(len - MAX_LAG);
        }
        let mut real = 0;
        for f in 0..frames {
            let row = &mut out[f * CHANNELS..(f + 1) * CHANNELS];
            let t = self.tail.load(Ordering::Relaxed);
            if t == self.head.load(Ordering::Acquire) {
                row.fill(0);
                continue;
            }
            for (c, s) in row.iter_mut().enumerate() {
                *s = to_s32(unsafe { *self.buf[t * CHANNELS + c].get() });
            }
            self.tail.store((t + 1) % RING, Ordering::Release);
            real += 1;
        }
        real
    }
}

fn to_s32(x: f32) -> i32 {
    (x.clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_kept_while_no_writer_has_the_gadget() {
        let u = UsbOut::new();
        u.push((&[0.5; 4], &[0.25; 4]), &[]);
        let mut out = vec![7; 4 * CHANNELS];
        assert_eq!(u.take(4, &mut out), 0);
        assert!(out.iter().all(|&s| s == 0));
    }

    #[test]
    fn the_mix_on_one_and_two_each_strip_on_its_pair_and_a_dry_ring_pads_with_silence() {
        let u = UsbOut::new();
        u.set_open(true);
        let (a, b) = ([0.1f32, 0.2], [0.3f32, 0.4]);
        u.push((&[0.5, -0.5], &[0.25, 1.5]), &[(&a, &b, 0.5), (&[], &[], 1.0), (&b, &a, 0.5)]);
        let mut out = vec![7; 3 * CHANNELS];
        assert_eq!(u.take(3, &mut out), 2);
        assert_eq!(out[0], to_s32(0.5));
        assert_eq!(out[1], to_s32(0.25));
        assert_eq!(&out[2..4], &[to_s32(0.05), to_s32(0.15)], "strip 1 on 3-4, at the pair gain");
        assert_eq!(&out[4..6], &[0, 0], "an empty strip is silent");
        assert_eq!(&out[6..8], &[to_s32(0.15), to_s32(0.05)]);
        assert!(out[8..CHANNELS].iter().all(|&s| s == 0));
        assert_eq!(out[CHANNELS + 1], i32::MAX, "clipped, not wrapped");
        assert!(out[2 * CHANNELS..].iter().all(|&s| s == 0), "the third frame is silence");
    }

    #[test]
    fn a_lagging_writer_drops_the_oldest_frames() {
        let u = UsbOut::new();
        u.set_open(true);
        let block = 64;
        for i in 0..100 {
            let v = i as f32 / 1000.0;
            u.push((&vec![v; block], &vec![v; block]), &[]);
        }
        let mut out = vec![0; 16 * CHANNELS];
        u.take(16, &mut out);
        // 6400 frames pushed, only the newest MAX_LAG read: the first is from period 68.
        assert_eq!(out[0], to_s32(68.0 / 1000.0));
    }
}
