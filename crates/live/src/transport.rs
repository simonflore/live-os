// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The song transport: where in the song's bars we are, counted in samples on the render thread.
//!
//! Ours (arp and sequencer designs, 2026-12-09): one transport per song. The MIDI clock, the
//! arpeggiator and the sequencer all read it, and nobody keeps a second clock. A Grid song starts
//! it with PLAY START (after its count-in, which runs as negative bars with `running()` true); in
//! a Free song a part's pad press restarts it there, as bar 1. A tempo change carries the phase
//! over. Stopped, it still holds the position it stopped at, but there is no grid.
//!
//! Positions are in quarter notes ("beats") from bar 1 beat 1, as f64, and in ticks of `PPQN`.
//! Allocation-free.

/// Ticks per quarter note of `tick()`.
pub const PPQN: i64 = 960;

fn bpm_ok(bpm: f64) -> f64 {
    if bpm.is_finite() { bpm.clamp(20.0, 300.0) } else { 120.0 }
}

#[derive(Debug, Clone)]
pub struct Transport {
    sr: f64,
    bpm: f64,
    /// Quarter notes in a bar (6/8 = 3).
    bar_beats: f64,
    running: bool,
    /// Beats from bar 1 at the start of the next block.
    beat: f64,
    /// The song's swing, percent (50 straight).
    swing: f32,
}

impl Transport {
    pub fn new(sample_rate: u32) -> Transport {
        Transport { sr: sample_rate as f64, bpm: 120.0, bar_beats: 4.0, running: false, beat: 0.0, swing: 50.0 }
    }

    /// The meter as beats and unit (4/4, 6/8): sets the bar length in quarter notes.
    pub fn set_meter(&mut self, beats: u8, unit: u8) {
        let unit = if matches!(unit, 1 | 2 | 4 | 8 | 16 | 32) { unit } else { 4 };
        self.bar_beats = beats.max(1) as f64 * 4.0 / unit as f64;
    }

    pub fn set_tempo(&mut self, bpm: f64) {
        self.bpm = bpm_ok(bpm);
    }

    pub fn set_swing(&mut self, pct: f32) {
        self.swing = if pct.is_finite() { pct.clamp(50.0, 75.0) } else { 50.0 };
    }

    /// Start from bar 1, after `count_in` bars that run first as negative bars.
    pub fn start(&mut self, count_in: u8) {
        self.beat = -(count_in as f64) * self.bar_beats;
        self.running = true;
    }

    /// Bar 1 is now (a Free song's restart from a pad press).
    pub fn restart(&mut self) {
        self.start(0);
    }

    /// Bar 1 comes `beats` from now (a pad press that waits for its sample's lead-in).
    pub fn restart_ahead(&mut self, beats: f64) {
        self.start(0);
        if beats.is_finite() && beats > 0.0 {
            self.beat = -beats;
        }
    }

    /// Stop; the position stays where it was.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Jump to the start of `bar` (1-based), keeping the phase inside the beat.
    pub fn jump_to_bar(&mut self, bar: i32) {
        let frac = self.beat - self.beat.floor();
        self.beat = (bar as f64 - 1.0) * self.bar_beats + frac;
    }

    /// Moves the position this many beats, ahead or back (tempo following: onto the drummer's
    /// beat, a little at a time).
    pub fn nudge(&mut self, beats: f64) {
        if beats.is_finite() {
            self.beat += beats.clamp(-0.25, 0.25);
        }
    }

    pub fn running(&self) -> bool {
        self.running
    }

    pub fn bpm(&self) -> f64 {
        self.bpm
    }

    pub fn swing(&self) -> f32 {
        self.swing
    }

    pub fn bar_beats(&self) -> f64 {
        self.bar_beats
    }

    /// Beats from bar 1 at the start of the next block (negative during the count-in).
    pub fn beat(&self) -> f64 {
        self.beat
    }

    /// The same in ticks.
    pub fn tick(&self) -> i64 {
        (self.beat * PPQN as f64).floor() as i64
    }

    /// Bar (1-based; 0 and below in the count-in) and beat in it (0-based).
    pub fn bar_and_beat(&self) -> (i32, f64) {
        let bars = (self.beat / self.bar_beats).floor();
        (bars as i32 + 1, self.beat - bars * self.bar_beats)
    }

    /// Samples a beat lasts.
    pub fn samples_per_beat(&self) -> f64 {
        self.sr * 60.0 / self.bpm
    }

    /// The grid now: the beat at the next block's start, or None when stopped.
    pub fn grid(&self) -> Option<f64> {
        self.running.then_some(self.beat)
    }

    /// Sample offset in a block of `frames`, from its start, of the next multiple of `every`
    /// beats (a beat 1.0, a bar `bar_beats()`); None when stopped or not inside the block.
    pub fn next_boundary(&self, every: f64, frames: usize) -> Option<usize> {
        if !self.running || every <= 0.0 {
            return None;
        }
        let next = (self.beat / every).ceil() * every;
        let off = ((next - self.beat) * self.samples_per_beat()).round();
        (off < frames as f64).then_some(off.max(0.0) as usize)
    }

    /// The end of a block of `frames`: moves on when running.
    pub fn advance(&mut self, frames: usize) {
        if self.running {
            self.beat += frames as f64 / self.samples_per_beat();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48000;

    #[test]
    fn it_counts_beats_and_bars_in_samples() {
        let mut t = Transport::new(SR);
        t.set_tempo(120.0); // a beat is 24000 samples
        t.start(0);
        for _ in 0..375 {
            t.advance(256); // 96000 samples = 4 beats
        }
        assert!((t.beat() - 4.0).abs() < 1e-9);
        assert_eq!(t.bar_and_beat().0, 2);
        assert_eq!(t.tick(), 4 * PPQN);
    }

    #[test]
    fn the_count_in_runs_as_negative_bars() {
        let mut t = Transport::new(SR);
        t.set_meter(3, 4);
        t.start(2);
        assert!(t.running());
        assert_eq!(t.beat(), -6.0);
        assert_eq!(t.bar_and_beat().0, -1);
    }

    #[test]
    fn a_tempo_change_keeps_the_position() {
        let mut t = Transport::new(SR);
        t.set_tempo(120.0);
        t.start(0);
        t.advance(12000); // half a beat
        t.set_tempo(60.0);
        assert!((t.beat() - 0.5).abs() < 1e-9);
        t.advance(24000); // half a beat at 60
        assert!((t.beat() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn stopped_it_keeps_its_place_but_has_no_grid() {
        let mut t = Transport::new(SR);
        t.start(0);
        t.advance(1000);
        let b = t.beat();
        t.stop();
        t.advance(1000);
        assert_eq!(t.beat(), b);
        assert_eq!(t.grid(), None);
        assert_eq!(t.next_boundary(1.0, 512), None);
    }

    #[test]
    fn the_next_boundary_is_found_inside_a_block() {
        let mut t = Transport::new(SR);
        t.set_tempo(120.0);
        t.start(0);
        t.advance(23900);
        assert_eq!(t.next_boundary(1.0, 256), Some(100));
        assert_eq!(t.next_boundary(4.0, 256), None);
    }

    #[test]
    fn a_jump_keeps_the_phase_in_the_beat() {
        let mut t = Transport::new(SR);
        t.set_tempo(120.0);
        t.start(0);
        t.advance(6000); // a quarter of a beat
        t.jump_to_bar(9);
        assert!((t.beat() - 32.25).abs() < 1e-9);
    }

    #[test]
    fn a_nudge_moves_the_position_a_little() {
        let mut t = Transport::new(SR);
        t.start(0);
        t.nudge(0.02);
        assert!((t.beat() - 0.02).abs() < 1e-9);
        t.nudge(-5.0);
        assert!((t.beat() + 0.23).abs() < 1e-9, "at most a quarter beat at a time");
        t.nudge(f64::NAN);
        assert!((t.beat() + 0.23).abs() < 1e-9);
    }
}
