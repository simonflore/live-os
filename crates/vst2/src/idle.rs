// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! When a plugin host may skip a block. Seen 2026-12-13 on Domino: each device layer took
//! 13-15% of a block doing nothing (no note, no sound), six of them most of a core, while the
//! song needed every bit of it once played. A host whose plugin has been silent a while, with no
//! note or sustain held and no MIDI or audio coming in, publishes silence instead of calling it.
//! Anything coming in (a note, a controller, a morph, sound into an FX) wakes it in that same
//! block, before the plugin is called; parameter changes arrive on the control line, not here,
//! and need no processing to stick.

use crate::MidiEvent;

/// Below this the plugin's output is silence (-90 dBFS): cutting a tail here makes no click.
pub const SILENT: f32 = 3.2e-5;

/// How long a plugin stays silent, with nothing held or coming in, before it idles. Ours: long
/// enough for a delay's echo after silence (up to a bar at 60 bpm, or a 4-second pre-delay),
/// short beside the minutes a layer of another part of the song sits unplayed.
pub const WAIT_SECS: u32 = 4;

/// `WAIT_SECS` in blocks of `block` frames at `rate`.
pub fn wait_blocks(block: usize, rate: u32) -> u32 {
    (WAIT_SECS * rate / block.max(1) as u32).max(1)
}

/// Tracks one host's notes, sustain and silence; `should_process` says, block by block, whether
/// to call the plugin.
pub struct Idle {
    held: [u128; 16],
    sustain: u16,
    silent_blocks: u32,
    after_blocks: u32,
}

impl Idle {
    /// Idles after `after_blocks` silent blocks in a row with nothing held.
    pub fn new(after_blocks: u32) -> Idle {
        Idle { held: [0; 16], sustain: 0, silent_blocks: 0, after_blocks }
    }

    /// Takes this block's events and whether audio came in above silence; true when the plugin
    /// must run this block.
    pub fn should_process(&mut self, events: &[MidiEvent], input_heard: bool) -> bool {
        for e in events {
            let [s, a, b] = e.data;
            let ch = (s & 0x0F) as usize;
            let bit = 1u128 << (a & 0x7F);
            match s & 0xF0 {
                0x90 if b > 0 => self.held[ch] |= bit,
                0x80 | 0x90 => self.held[ch] &= !bit,
                0xB0 if a == 64 => {
                    if b >= 64 {
                        self.sustain |= 1 << ch;
                    } else {
                        self.sustain &= !(1 << ch);
                    }
                }
                0xB0 if a == 120 || a == 123 => self.held[ch] = 0,
                _ => {}
            }
        }
        if !events.is_empty() || input_heard || self.busy() {
            self.silent_blocks = 0;
        }
        self.silent_blocks < self.after_blocks
    }

    /// After a processed block: its output's peak.
    pub fn processed(&mut self, peak: f32) {
        if peak < SILENT && !self.busy() {
            self.silent_blocks = self.silent_blocks.saturating_add(1);
        } else {
            self.silent_blocks = 0;
        }
    }

    /// Notes or a sustain pedal held: the plugin keeps running even when it sounds silent (a
    /// slow attack, a swell pedal down).
    fn busy(&self) -> bool {
        self.sustain != 0 || self.held.iter().any(|&h| h != 0)
    }
}

/// The peak of a block of audio.
pub fn peak(l: &[f32], r: &[f32]) -> f32 {
    l.iter().chain(r).fold(0.0f32, |m, &x| m.max(x.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(data: [u8; 3]) -> MidiEvent {
        MidiEvent { delta_frames: 0, data }
    }

    /// Runs `n` processed blocks of the given peak with no events.
    fn quiet(i: &mut Idle, n: u32, peak: f32) {
        for _ in 0..n {
            if i.should_process(&[], false) {
                i.processed(peak);
            }
        }
    }

    #[test]
    fn idles_after_enough_silent_blocks() {
        let mut i = Idle::new(4);
        quiet(&mut i, 3, 0.0);
        assert!(i.should_process(&[], false), "not yet");
        i.processed(0.0);
        assert!(!i.should_process(&[], false), "four silent blocks: idle");
    }

    #[test]
    fn a_tail_keeps_it_running() {
        let mut i = Idle::new(4);
        quiet(&mut i, 10, 0.01);
        assert!(i.should_process(&[], false));
    }

    #[test]
    fn a_note_wakes_it_in_the_same_block() {
        let mut i = Idle::new(4);
        quiet(&mut i, 8, 0.0);
        assert!(!i.should_process(&[], false));
        assert!(i.should_process(&[ev([0x90, 60, 100])], false));
    }

    #[test]
    fn any_event_wakes_it_a_controller_too() {
        let mut i = Idle::new(4);
        quiet(&mut i, 8, 0.0);
        assert!(i.should_process(&[ev([0xB0, 11, 30])], false), "an expression pedal");
        i.processed(0.0);
        quiet(&mut i, 4, 0.0);
        assert!(i.should_process(&[ev([0xE0, 0, 70])], false), "pitch bend");
    }

    #[test]
    fn sound_coming_in_wakes_an_fx() {
        let mut i = Idle::new(4);
        quiet(&mut i, 8, 0.0);
        assert!(i.should_process(&[], true));
    }

    /// A held note sounding silent (slow attack, swell pedal down) never idles.
    #[test]
    fn a_held_note_or_sustain_never_idles() {
        let mut i = Idle::new(4);
        assert!(i.should_process(&[ev([0x91, 60, 100])], false));
        i.processed(0.0);
        quiet(&mut i, 20, 0.0);
        assert!(i.should_process(&[], false), "note held");
        assert!(i.should_process(&[ev([0x81, 60, 0]), ev([0xB1, 64, 127])], false));
        i.processed(0.0);
        quiet(&mut i, 20, 0.0);
        assert!(i.should_process(&[], false), "sustain held");
        assert!(i.should_process(&[ev([0xB1, 64, 0])], false));
        i.processed(0.0);
        quiet(&mut i, 4, 0.0);
        assert!(!i.should_process(&[], false), "released: idles");
    }

    /// A delay's echo comes a while after the sound that went in, with silence between: a
    /// 2-second delay (a half note at 60 bpm) must still be running when its echo is due.
    #[test]
    fn a_long_delay_keeps_its_echo() {
        let block = 128;
        let mut i = Idle::new(wait_blocks(block, 44100));
        assert!(i.should_process(&[], true), "a hit goes in");
        i.processed(0.0);
        let gap = 2 * 44100 / block;
        for b in 0..gap {
            assert!(i.should_process(&[], false), "still running {b} blocks after the hit");
            i.processed(0.0);
        }
    }

    #[test]
    fn note_on_with_velocity_0_and_all_notes_off_release() {
        let mut i = Idle::new(2);
        i.should_process(&[ev([0x90, 60, 100]), ev([0x90, 61, 100])], false);
        i.processed(0.0);
        i.should_process(&[ev([0x90, 60, 0]), ev([0xB0, 123, 0])], false);
        i.processed(0.0);
        quiet(&mut i, 2, 0.0);
        assert!(!i.should_process(&[], false));
    }
}
