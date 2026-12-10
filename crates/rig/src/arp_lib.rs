// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Arp patterns to start from, and an arp lane made from a figure in a MIDI file.
//!
//! Ours (design "Live OS arpeggiator", phase 2, 2026-12-10): a pattern sets the arp's mode, rate,
//! gate, octaves and lane, and leaves its switches (on, latch, pedal, velocity) as they were. A
//! MIDI figure becomes a lane relative to its chord: each note is "the nth note of the chord" plus
//! an octave, so the figure follows whatever chord is held, as on the record.

use crate::arp::{Arp, Kind, Mode, OctaveDir, Pick, Rate, Step, MAX_LANE};
use crate::smf::{Note, Smf};

/// A named starting point.
pub struct Pattern {
    pub name: &'static str,
    /// What it is for, one line.
    pub style: &'static str,
    build: fn(&mut Arp),
}

fn lane(a: &mut Arp, s: &str) {
    // One character per step: x play, X accent, s soft, . rest, - tie, digits pick that held note,
    // c the chord, ^ an octave up, v an octave down, r a double ratchet.
    a.lane = s
        .chars()
        .map(|c| {
            let mut st = Step::default();
            match c {
                'X' => st.accent = 1,
                's' => st.accent = -1,
                '.' => st.kind = Kind::Rest,
                '-' => st.kind = Kind::Tie,
                '1'..='4' => st.pick = Pick::Held(c as u8 - b'0'),
                'c' => st.pick = Pick::Chord,
                '^' => st.octave = 1,
                'v' => st.octave = -1,
                'r' => st.ratchet = 2,
                _ => {}
            }
            st
        })
        .collect();
}

fn set(a: &mut Arp, mode: Mode, rate: Rate, gate: f32, octaves: u8) {
    a.mode = mode;
    a.rate = rate;
    a.gate = gate;
    a.octaves = octaves;
    a.octave_dir = OctaveDir::Up;
    a.fill = 0.5;
    a.swing = 0.0;
}

pub const PATTERNS: &[Pattern] = &[
    Pattern { name: "Straight 16ths", style: "Even notes up the chord, the classic synth arp", build: |a| {
        set(a, Mode::Up, Rate::Sixteenth, 0.5, 1);
        lane(a, "Xxxxxxxxxxxxxxxx");
    } },
    Pattern { name: "Up-down 2 oct", style: "Up and back over two octaves, 80s pop", build: |a| {
        set(a, Mode::UpDown, Rate::Sixteenth, 0.45, 2);
        lane(a, "Xxxxxxxxxxxxxxxx");
    } },
    Pattern { name: "Eighths", style: "Calm eighth notes, ballads and intros", build: |a| {
        set(a, Mode::Up, Rate::Eighth, 0.7, 1);
        lane(a, "Xxxxxxxx");
    } },
    Pattern { name: "Broken chord", style: "1-3-2-4 figure, piano and guitar picking", build: |a| {
        set(a, Mode::Up, Rate::Sixteenth, 0.6, 1);
        lane(a, "13241324");
    } },
    Pattern { name: "Waltz picking", style: "Low note then the chord in 3/4", build: |a| {
        set(a, Mode::Up, Rate::Eighth, 0.6, 1);
        lane(a, "1.c.c.");
        a.lane[0].octave = -1;
    } },
    Pattern { name: "Octave bass", style: "Root jumping octaves, Hi-NRG and Italo bass", build: |a| {
        set(a, Mode::Up, Rate::Eighth, 0.4, 1);
        lane(a, "11111111");
        for (i, s) in a.lane.iter_mut().enumerate() {
            s.octave = if i % 2 == 1 { 1 } else { 0 };
            s.accent = if i % 2 == 0 { 1 } else { 0 };
        }
    } },
    Pattern { name: "Gallop", style: "Eighth and two sixteenths, rock and trance drive", build: |a| {
        set(a, Mode::Up, Rate::Sixteenth, 0.45, 1);
        lane(a, "X.xxX.xxX.xxX.xx");
    } },
    Pattern { name: "Trance gate", style: "The whole chord, chopped in the rhythm", build: |a| {
        set(a, Mode::Chord, Rate::Sixteenth, 0.5, 1);
        lane(a, "X.xxX.x.X.xxX.xr");
    } },
    Pattern { name: "Offbeat stabs", style: "Chord on the offbeats, house and dance", build: |a| {
        set(a, Mode::Chord, Rate::Eighth, 0.35, 1);
        lane(a, ".X.X.X.X");
    } },
    Pattern { name: "Thumb pedal", style: "Low note between each of the others", build: |a| {
        set(a, Mode::Thumb, Rate::Sixteenth, 0.5, 1);
        lane(a, "Xxxxxxxxxxxxxxxx");
    } },
    Pattern { name: "Rolling triplets", style: "Triplet eighths up two octaves, ballads and builds", build: |a| {
        set(a, Mode::Up, Rate::EighthT, 0.6, 2);
        lane(a, "Xxxxxx");
    } },
    Pattern { name: "Sparkle", style: "Short random notes high up, pads and breakdowns", build: |a| {
        set(a, Mode::Random, Rate::Sixteenth, 0.25, 2);
        lane(a, "x.xx.x.xx.x.x.xx");
        a.fill = 0.4;
    } },
    Pattern { name: "Ratchet build", style: "Straight then rolling ratchets into the drop", build: |a| {
        set(a, Mode::Up, Rate::Sixteenth, 0.4, 1);
        lane(a, "XxxxXxxxXxrrXrrr");
        for s in a.lane.iter_mut().skip(12) {
            s.ratchet = 3;
        }
    } },
];

impl Pattern {
    /// Sets `a`'s mode, rate, gate, octaves and lane; its switches stay as they were.
    pub fn apply(&self, a: &mut Arp) {
        (self.build)(a);
    }
}

/// What came out of a MIDI figure, for the message on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Learned {
    pub steps: usize,
    pub rate: Rate,
    /// Notes that fell between the steps, and steps cut past the lane's 32.
    pub off_grid: usize,
    pub cut: bool,
}

/// The grids a figure may be on, coarsest first: the first one every note fits wins.
const GRIDS: [Rate; 5] = [Rate::Eighth, Rate::EighthT, Rate::Sixteenth, Rate::SixteenthT, Rate::ThirtySecond];

/// Makes `a`'s lane from `notes` (one track's, or a range of them): the rate is the coarsest grid
/// the notes sit on; each step plays the chord note the figure played there, relative to the
/// figure's own chord, with its octave, accent and length. The lane starts on the bar of the first
/// note. Returns None when there are no notes.
pub fn from_notes(a: &mut Arp, ppq: u16, beats_per_bar: u8, notes: &[Note]) -> Option<Learned> {
    let first = notes.iter().map(|n| n.start).min()?;
    let ppq = ppq.max(1) as f64;
    let bar = ppq * beats_per_bar.max(1) as f64;
    let origin = ((first as f64 / bar).floor() * bar) as u32;
    // The grid: the coarsest one with every onset within a 1/64 of a step line.
    let fits = |r: Rate| {
        let step = r.beats() * ppq;
        notes.iter().filter(|n| {
            let p = (n.start - origin) as f64 / step;
            (p - p.round()).abs() * step > ppq / 16.0
        }).count()
    };
    let rate = GRIDS.iter().copied().find(|&r| fits(r) == 0).unwrap_or_else(|| GRIDS.iter().copied().min_by_key(|&r| fits(r)).unwrap());
    let off_grid = fits(rate);
    let step = rate.beats() * ppq;
    // The figure's chord: its pitch classes, counted up from its lowest note.
    let base = notes.iter().map(|n| n.key).min()?;
    let mut classes: Vec<u8> = notes.iter().map(|n| (n.key - base) % 12).collect();
    classes.sort_unstable();
    classes.dedup();
    let total = notes.iter().map(|n| ((n.start - origin) as f64 / step).round() as usize + 1).max().unwrap_or(1);
    // Whole bars when the figure is short of one, so it loops in time.
    let per_bar = (bar / step).round().max(1.0) as usize;
    let len = total.div_ceil(per_bar).max(1) * per_bar;
    let cut = len > MAX_LANE;
    let len = len.min(MAX_LANE);
    let mut lane = vec![Step { kind: Kind::Rest, ..Step::default() }; len];
    let mean = notes.iter().map(|n| n.vel as f32).sum::<f32>() / notes.len() as f32;
    let mut lens: Vec<f64> = Vec::new();
    // Where the last note ends, in steps, to mark ties over the steps it rings through.
    let mut ring_to = 0.0f64;
    for i in 0..len {
        let here: Vec<&Note> = notes.iter().filter(|n| ((n.start - origin) as f64 / step).round() as usize == i).collect();
        if here.is_empty() {
            if (i as f64) + 0.5 < ring_to {
                lane[i].kind = Kind::Tie;
            }
            continue;
        }
        let low = here.iter().min_by_key(|n| n.key).unwrap();
        let st = &mut lane[i];
        st.kind = Kind::Play;
        if here.len() > 1 {
            st.pick = Pick::Chord;
            st.octave = 0;
        } else {
            let rel = low.key - base;
            let rank = classes.iter().position(|&c| c == rel % 12).unwrap_or(0);
            st.pick = Pick::Held(rank as u8 + 1);
            st.octave = ((rel / 12) as i8).clamp(-2, 2);
        }
        let vel = here.iter().map(|n| n.vel as f32).fold(0.0, f32::max);
        st.accent = if vel >= mean + 12.0 { 1 } else if vel <= mean - 12.0 { -1 } else { 0 };
        let longest = here.iter().map(|n| n.len).max().unwrap_or(0) as f64 / step;
        lens.push(longest.min(1.0));
        ring_to = i as f64 + longest;
        if longest >= 0.95 && longest < 1.5 {
            st.long = true;
        }
    }
    lens.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let gate = lens.get(lens.len() / 2).copied().unwrap_or(0.5) as f32;
    a.mode = Mode::Up;
    a.rate = rate;
    a.gate = gate.clamp(0.05, 1.0);
    a.octaves = 1;
    a.fill = 0.5;
    a.lane = lane;
    Some(Learned { steps: len, rate, off_grid, cut })
}

/// The notes of `track` (None: the track with the most notes), from bar `from_bar` (1-based) on.
pub fn figure(smf: &Smf, track: Option<u16>, from_bar: u32) -> Vec<Note> {
    let t = track.or_else(|| smf.tracks().into_iter().max_by_key(|t| t.2).map(|t| t.0));
    let beats = smf.meter.map_or(4, |m| m.0.max(1)) as u32;
    let from = from_bar.saturating_sub(1).saturating_mul(beats).saturating_mul(smf.ppq as u32);
    smf.notes.iter().filter(|n| Some(n.track) == t && n.start >= from).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(key: u8, start: u32, len: u32, vel: u8) -> Note {
        Note { track: 0, channel: 0, key, vel, start, len }
    }

    #[test]
    fn every_pattern_applies_and_keeps_the_switches() {
        for p in PATTERNS {
            let mut a = Arp { latch: true, on: false, ..Arp::default() };
            p.apply(&mut a);
            assert!(!a.lane.is_empty() && a.lane.len() <= MAX_LANE, "{}", p.name);
            assert!(a.latch && !a.on, "{}", p.name);
            let _ = a.settings();
        }
        let names: std::collections::HashSet<_> = PATTERNS.iter().map(|p| p.name).collect();
        assert_eq!(names.len(), PATTERNS.len());
    }

    #[test]
    fn a_broken_chord_in_sixteenths_becomes_held_note_picks() {
        // C E G C' as 1-3-2-4 at 1/16 (ppq 96: a sixteenth is 24 ticks), from bar 2.
        let bar = 4 * 96;
        let keys = [60, 67, 64, 72, 60, 67, 64, 72];
        let notes: Vec<Note> = keys.iter().enumerate().map(|(i, &k)| n(k, bar + i as u32 * 24, 12, if i == 0 { 120 } else { 90 })).collect();
        let mut a = Arp::default();
        let l = from_notes(&mut a, 96, 4, &notes).unwrap();
        assert_eq!(l.rate, Rate::Sixteenth);
        assert_eq!(l.steps, 16, "a whole bar");
        let picks: Vec<_> = a.lane[..4].iter().map(|s| (s.pick, s.octave)).collect();
        assert_eq!(picks, vec![(Pick::Held(1), 0), (Pick::Held(3), 0), (Pick::Held(2), 0), (Pick::Held(1), 1)]);
        assert_eq!(a.lane[0].accent, 1);
        assert!(a.lane[8..].iter().all(|s| s.kind == Kind::Rest));
        assert!((a.gate - 0.5).abs() < 0.01);
    }

    #[test]
    fn eighths_ties_chords_and_off_grid_notes() {
        // Eighths (48 ticks at ppq 96): a long note ringing two steps, a chord, then a stray note.
        let mut notes = vec![n(48, 0, 96, 100), n(55, 96, 40, 100), n(60, 96, 40, 100), n(52, 144, 40, 100)];
        let mut a = Arp::default();
        let l = from_notes(&mut a, 96, 4, &notes).unwrap();
        assert_eq!((l.rate, l.steps, l.off_grid), (Rate::Eighth, 8, 0));
        assert_eq!(a.lane[0].kind, Kind::Play);
        assert!(a.lane[0].long || a.lane[1].kind == Kind::Tie, "rings over two steps");
        assert_eq!(a.lane[1].kind, Kind::Tie);
        assert_eq!(a.lane[2].pick, Pick::Chord);
        assert_eq!((a.lane[3].pick, a.lane[3].octave), (Pick::Held(2), 0), "E over the C: the chord's second note");
        // A note between the eighths: a finer grid takes it.
        notes.push(n(50, 168, 10, 100));
        let l = from_notes(&mut a, 96, 4, &notes).unwrap();
        assert_eq!((l.rate, l.off_grid), (Rate::Sixteenth, 0));
        assert!(from_notes(&mut a, 96, 4, &[]).is_none());
    }

    #[test]
    fn the_busiest_track_is_the_figure() {
        let smf = Smf {
            ppq: 96,
            meter: Some((4, 4)),
            names: vec!["Drums".into(), "Arp".into()],
            notes: vec![
                Note { track: 0, channel: 9, key: 36, vel: 100, start: 0, len: 10 },
                Note { track: 1, channel: 0, key: 60, vel: 100, start: 0, len: 10 },
                Note { track: 1, channel: 0, key: 64, vel: 100, start: 400, len: 10 },
            ],
            ..Default::default()
        };
        assert_eq!(figure(&smf, None, 1).len(), 2);
        assert_eq!(figure(&smf, None, 2).len(), 1);
        assert_eq!(figure(&smf, Some(0), 1).len(), 1);
    }

    #[test]
    fn a_bar_past_the_end_of_time_is_no_figure_not_a_panic() {
        let smf = Smf { ppq: u16::MAX, meter: Some((255, 4)), names: vec!["Arp".into()], notes: vec![Note { track: 0, channel: 0, key: 60, vel: 100, start: u32::MAX - 1, len: 1 }], ..Default::default() };
        assert!(figure(&smf, None, u32::MAX).is_empty());
        assert_eq!(figure(&smf, None, 1).len(), 1);
        let mut a = Arp::default();
        let _ = from_notes(&mut a, u16::MAX, 255, &smf.notes);
    }
}
