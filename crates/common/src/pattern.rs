// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The fixed test pattern: a chord every 0.5 s, held 0.4 s.
use vst2::MidiEvent;

pub struct Pattern {
    notes: Vec<u8>,
    period: u64,
    hold: u64,
}

impl Pattern {
    /// `voices` notes from C3 (48), stacked in alternating major and minor thirds.
    pub fn new(voices: usize, sample_rate: u32) -> Pattern {
        let mut notes = Vec::with_capacity(voices);
        let mut n = 48u8;
        for i in 0..voices {
            notes.push(n);
            n = n.saturating_add(if i % 2 == 0 { 4 } else { 3 });
        }
        Pattern { notes, period: sample_rate as u64 / 2, hold: sample_rate as u64 * 2 / 5 }
    }

    /// The events falling in `[start_frame, start_frame + frames)`, note-offs before note-ons.
    /// `out` is cleared and filled without growing past its capacity.
    pub fn events_for(&mut self, start_frame: u64, frames: u32, out: &mut Vec<MidiEvent>) {
        out.clear();
        if self.notes.is_empty() {
            return;
        }
        let end = start_frame + frames as u64;
        let mut k = start_frame.saturating_sub(self.hold) / self.period;
        loop {
            let on = k * self.period;
            if on >= end {
                break;
            }
            for (at, status, vel) in [(on + self.hold, 0x80u8, 0u8), (on, 0x90, 100)] {
                if at >= start_frame && at < end {
                    for &n in &self.notes {
                        if out.len() < out.capacity() {
                            out.push(MidiEvent { delta_frames: (at - start_frame) as i32, data: [status, n, vel] });
                        }
                    }
                }
            }
            k += 1;
        }
        out.sort_by_key(|e| (e.delta_frames, e.data[0] == 0x90));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_on_and_off_at_the_right_frames() {
        let mut p = Pattern::new(3, 44100);
        let mut ev = Vec::with_capacity(256);
        p.events_for(0, 64, &mut ev);
        assert_eq!(ev.iter().filter(|e| e.data[0] == 0x90).count(), 3);
        assert_eq!(ev.iter().map(|e| e.data[1]).collect::<Vec<_>>(), vec![48, 52, 55]);
        assert!(ev.iter().all(|e| e.data[2] == 100 && e.delta_frames == 0));
        p.events_for(17640 - 10, 64, &mut ev); // 0.4 s = 17640 frames
        assert_eq!(ev.len(), 3);
        assert!(ev.iter().all(|e| e.data[0] == 0x80 && e.delta_frames == 10));
    }

    #[test]
    fn next_chord_after_half_a_second() {
        let mut p = Pattern::new(4, 44100);
        let mut ev = Vec::with_capacity(256);
        p.events_for(22050 - 5, 64, &mut ev);
        assert_eq!(ev.iter().map(|e| (e.delta_frames, e.data[1])).collect::<Vec<_>>(), vec![(5, 48), (5, 52), (5, 55), (5, 59)]);
        p.events_for(100, 64, &mut ev);
        assert!(ev.is_empty());
    }

    #[test]
    fn no_voices_no_events() {
        let mut p = Pattern::new(0, 44100);
        let mut ev = Vec::with_capacity(256);
        p.events_for(0, 64, &mut ev);
        assert!(ev.is_empty());
    }

    #[test]
    fn buffer_never_grows() {
        let mut p = Pattern::new(8, 44100);
        let mut ev = Vec::with_capacity(256);
        let cap = ev.capacity();
        for b in 0..2000u64 {
            p.events_for(b * 64, 64, &mut ev);
        }
        assert_eq!(ev.capacity(), cap);
    }
}
