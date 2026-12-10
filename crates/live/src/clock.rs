// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! MIDI clock to MIDI OUT: 24 ticks per beat at the current song's tempo.
//!
//! Ours: the clock is counted in samples on the render thread, so its ticks lie on the audio's
//! own time line (each within half a sample of the exact grid, no drift), never on a sleeping
//! thread's idea of time. Each tick's sample offset in its block becomes a wall-clock deadline
//! (`Anchor`), and the DIN thread sends the byte at that deadline.
//!
//! A song becoming current sends Start (Stop first if the clock already ran); a tempo change
//! inside a song (a tap) only changes the spacing from the tick in progress on, carrying its
//! phase over, so an instrument's arpeggios and LFOs never restart mid-song. Panic and leaving the
//! live OS send Stop.

/// MIDI Timing Clock, Start and Stop (system real-time, one byte each).
pub const CLOCK: u8 = 0xF8;
pub const START: u8 = 0xFA;
pub const STOP: u8 = 0xFC;
/// Ticks per quarter note.
pub const PPQN: f64 = 24.0;

fn bpm_ok(bpm: f64) -> f64 {
    if bpm.is_finite() { bpm.clamp(20.0, 300.0) } else { 120.0 }
}

/// The tick generator. Allocation-free; meant for the audio thread.
#[derive(Debug, Clone)]
pub struct MidiClock {
    sr: f64,
    /// Samples between ticks.
    spacing: f64,
    /// Samples from the start of the next block to the next tick (may be just below 0: rounds to 0).
    next: f64,
    running: bool,
    start_pending: bool,
    stop_pending: bool,
}

impl MidiClock {
    pub fn new(sample_rate: u32) -> MidiClock {
        let sr = sample_rate as f64;
        MidiClock { sr, spacing: sr * 60.0 / (120.0 * PPQN), next: 0.0, running: false, start_pending: false, stop_pending: false }
    }

    fn spacing_for(&self, bpm: f64) -> f64 {
        self.sr * 60.0 / (bpm_ok(bpm) * PPQN)
    }

    /// Start (again) at `bpm` from the next block's first sample; Stop first if it was running.
    pub fn start(&mut self, bpm: f64) {
        self.spacing = self.spacing_for(bpm);
        self.stop_pending = self.running || self.stop_pending;
        self.start_pending = true;
    }

    /// A new tempo without a restart: the tick in progress keeps its phase.
    pub fn set_tempo(&mut self, bpm: f64) {
        let s = self.spacing_for(bpm);
        if s != self.spacing {
            self.next *= s / self.spacing;
            self.spacing = s;
        }
    }

    /// Stop at the next block's first sample (nothing when already stopped).
    pub fn stop(&mut self) {
        self.start_pending = false;
        self.stop_pending = self.running || self.stop_pending;
    }

    pub fn running(&self) -> bool {
        (self.running && !self.stop_pending) || self.start_pending
    }

    /// One block of `frames`: every byte due in it with its sample offset (0..frames).
    pub fn render(&mut self, frames: usize, emit: &mut impl FnMut(usize, u8)) {
        if std::mem::take(&mut self.stop_pending) {
            if self.running {
                emit(0, STOP);
            }
            self.running = false;
        }
        if std::mem::take(&mut self.start_pending) {
            emit(0, START);
            self.running = true;
            self.next = 0.0;
        }
        if !self.running {
            return;
        }
        while (self.next.round() as i64) < frames as i64 {
            emit(self.next.round().max(0.0) as usize, CLOCK);
            self.next += self.spacing;
        }
        self.next -= frames as f64;
    }
}

/// Maps a block's samples to wall-clock time (CLOCK_MONOTONIC, ns): the render loop's wakeups
/// jitter, so the block times are smoothed onto a steady grid that follows the wall clock slowly
/// (the audio crystal and the system clock drift apart by parts per million).
#[derive(Debug, Clone)]
pub struct Anchor {
    sr: f64,
    period_ns: f64,
    t: Option<f64>,
}

impl Anchor {
    /// How far a block time is pulled toward its wakeup each block.
    const GAIN: f64 = 0.02;
    /// A wakeup this many periods off the grid (a stall, a stop): start over from it.
    const RESET_PERIODS: f64 = 4.0;

    pub fn new(sample_rate: u32, block: usize) -> Anchor {
        let sr = sample_rate as f64;
        Anchor { sr, period_ns: block as f64 * 1e9 / sr, t: None }
    }

    /// The smoothed wall time of the block that starts now (`now_ns`: when its render began).
    pub fn block(&mut self, now_ns: u64) -> u64 {
        let now = now_ns as f64;
        let t = match self.t {
            None => now,
            Some(prev) => {
                let expected = prev + self.period_ns;
                let err = now - expected;
                if err.abs() > Self::RESET_PERIODS * self.period_ns { now } else { expected + err * Self::GAIN }
            }
        };
        self.t = Some(t);
        t as u64
    }

    /// When a byte at `offset` samples into the block timed `block_ns` is sent: one block later
    /// than its place, so every deadline lies ahead of the DIN thread.
    pub fn deadline(&self, block_ns: u64, offset: usize) -> u64 {
        block_ns + (offset as f64 * 1e9 / self.sr + self.period_ns) as u64
    }
}
