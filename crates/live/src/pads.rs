// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The pad router (`docs/samples.md`): what a pad hit means right now. It runs in the render
//! loop, so a sample pad sounds without a trip through the brain.
//!
//! Roles: Steps (pads pick the song's steps, or sounds on the Sound page: the brain decides),
//! Samples (pads play the kit, PAD BANK A-D pages through 64; SHIFT held hands them to the brain
//! as steps, 2026-12-08), Chop (pad hits go to the brain with the preview's position, to
//! drop a slice there or hear one), Notes (pads play the step's sounds as MPC OS's Pad Perform
//! does on a keygroup or plugin track, by a `PadLayout`; SHIFT held hands them to the brain as
//! steps, as with samples; 2026-12-13). Arps and the sequencer come as more roles.
//!
//! Notes follows MPC OS's Pad Perform (Reported, docs/pads.md): Chromatic (a semitone a pad),
//! Notes (a scale degree a pad) or Chords (a 1-3-5 chord on each scale degree); pad 1 of bank
//! A is the root in octave 0 in MPC OS's naming (C0 = MIDI 24, Akai support "why don't I have
//! access to all the pad banks"), banks Continuous (pad 1 of a bank follows pad 16 of the one
//! before), its own bank apart from the drum bank (MPC 2.11 release notes), starting on bank C
//! (MPC-Tutor, 2.11), SHIFT + PAD BANK for E-H (MPC Key 37 guide). Notes past 127 are silent.
//! Ours: the root and scale are the song's key (major or natural minor), C major without one.

use engine::sampler::Kit;
pub use rig::sounds::PadKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadRole {
    #[default]
    Steps,
    Samples,
    Chop,
    Notes,
}

/// MIDI note 24, C0 in MPC OS's naming (C-2 = 0; Live OS's screen calls it C1): pad 1 of bank A
/// plays the root in this octave.
pub const NOTE_BASE: u8 = 24;

/// The bank the pads start on in Notes: C (in Chromatic on C, notes 56-71, middle C on pad 5).
pub const NOTE_BANK_HOME: u8 = 2;

/// The bank PAD BANK `b` (0..4) picks in Notes, with SHIFT held: E-H (0..8), as in MPC OS.
pub fn note_bank(b: u8, shift: bool) -> u8 {
    b.min(3) + if shift { 4 } else { 0 }
}

/// The most notes one pad plays (a ninth chord).
pub const PAD_NOTES_MAX: usize = 5;

/// The notes one pad plays: one, or a chord of up to five.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadNotes {
    notes: [u8; PAD_NOTES_MAX],
    len: u8,
}

impl PadNotes {
    /// The notes up to 127, without repeats.
    pub fn of(notes: &[u16]) -> PadNotes {
        let mut p = PadNotes::default();
        for &n in notes {
            if n <= 127 && (p.len as usize) < PAD_NOTES_MAX && !p.as_slice().contains(&(n as u8)) {
                p.notes[p.len as usize] = n as u8;
                p.len += 1;
            }
        }
        p
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.notes[..self.len as usize]
    }

    pub fn first(&self) -> Option<u8> {
        self.as_slice().first().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The ones `keep` says yes to.
    fn only(&self, mut keep: impl FnMut(u8) -> bool) -> PadNotes {
        let mut p = PadNotes::default();
        for &n in self.as_slice() {
            if keep(n) {
                p.notes[p.len as usize] = n;
                p.len += 1;
            }
        }
        p
    }
}

/// How the pads lay out notes (Pad Perform's Type, Root Note, Scale, Octave and chord type)
/// and the bank they are on, sent by the brain, which owns them (so the lights and the notes
/// never disagree).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadLayout {
    pub kind: PadKind,
    /// 0..8: A to H.
    pub bank: u8,
    /// The root's pitch class (0 = C).
    pub tonic: u8,
    /// Octaves from MIDI 24's.
    pub octave: i8,
    steps: [u8; 7],
    len: u8,
    /// Chords: scale degrees above the pad's degree, and semitones above its root.
    degrees: [u8; 4],
    n_degrees: u8,
    semis: [u8; 4],
    n_semis: u8,
}

impl Default for PadLayout {
    fn default() -> PadLayout {
        PadLayout::new(PadKind::Chromatic, 0, &[0, 2, 4, 5, 7, 9, 11])
    }
}

impl PadLayout {
    /// `steps`: the scale's steps from its tonic, 1 to 7 of them (`rig::harmony::Scale::steps`).
    /// Chords start as 1-3-5, Chromatic chords as Major.
    pub fn new(kind: PadKind, tonic: u8, steps: &[u8]) -> PadLayout {
        let mut s = [0u8; 7];
        let len = steps.len().clamp(1, 7);
        s[..len].copy_from_slice(&steps[..len]);
        let mut l = PadLayout { kind, bank: NOTE_BANK_HOME, tonic: tonic % 12, octave: 0, steps: s, len: len as u8, degrees: [0; 4], n_degrees: 0, semis: [0; 4], n_semis: 0 };
        l.set_chord(rig::sounds::PadChord::Triad, rig::sounds::ChromaticChord::Major);
        l
    }

    /// The chord types: `chord` for Chords, `chromatic` for Chromatic chords.
    pub fn set_chord(&mut self, chord: rig::sounds::PadChord, chromatic: rig::sounds::ChromaticChord) {
        let (degrees, semis): (&[u8], &[u8]) = match self.kind {
            PadKind::Chords => chord.shape(),
            PadKind::ChromaticChords => (&[0], chromatic.semitones()),
            _ => (&[0], &[]),
        };
        self.n_degrees = degrees.len().min(4) as u8;
        self.degrees[..self.n_degrees as usize].copy_from_slice(&degrees[..self.n_degrees as usize]);
        self.n_semis = semis.len().min(4) as u8;
        self.semis[..self.n_semis as usize].copy_from_slice(&semis[..self.n_semis as usize]);
    }

    /// The root under pad 1 of bank A (never below 0: the octave stops there).
    fn root(&self) -> i32 {
        (NOTE_BASE as i32 + 12 * self.octave as i32 + self.tonic as i32).max(self.tonic as i32)
    }

    /// Scale degree `d` from the root (0 = the root itself).
    fn degree(&self, d: u16) -> i32 {
        let len = self.len as u16;
        self.root() + 12 * (d / len) as i32 + self.steps[(d % len) as usize] as i32
    }

    /// What pad `pad` (1..=16) of bank `bank` (0..8) plays; empty past 127.
    pub fn notes(&self, bank: u8, pad: u8) -> PadNotes {
        let d = bank.min(7) as u16 * 16 + pad.clamp(1, 16) as u16 - 1;
        let u = |n: i32| n.clamp(0, 999) as u16;
        match self.kind {
            PadKind::Chromatic => PadNotes::of(&[u(self.root() + d as i32)]),
            PadKind::Notes => PadNotes::of(&[u(self.degree(d))]),
            // A chord whose root is past 127 is silent; its notes past 127 drop.
            _ if self.degree(d) > 127 => PadNotes::default(),
            _ => {
                let root = self.degree(d);
                // No allocation: this runs on the audio thread.
                let (mut v, mut n) = ([0u16; 8], 0);
                for &g in &self.degrees[..self.n_degrees as usize] {
                    v[n] = u(self.degree(d + g as u16));
                    n += 1;
                }
                for &x in &self.semis[..self.n_semis as usize] {
                    v[n] = u(root + x as i32);
                    n += 1;
                }
                PadNotes::of(&v[..n])
            }
        }
    }

    /// `note` is in the scale.
    pub fn in_scale(&self, note: u8) -> bool {
        let pc = (note as u16 + 12 - self.tonic as u16) % 12;
        self.steps[..self.len as usize].contains(&(pc as u8))
    }

    /// `note` is the root, in any octave.
    pub fn is_root(&self, note: u8) -> bool {
        note % 12 == self.tonic
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadAction {
    /// Play kit pad `pad` (0..64) at `velocity` (0 = released).
    Play { pad: usize, velocity: u8 },
    /// Hand to the brain as before (1..=16).
    Forward { pad: u8, velocity: u8 },
    /// Hand to the brain as a chop tap (1..=16).
    Tap { pad: u8, velocity: u8 },
    /// Play `notes` on the keys' path, as the keybed would (0 = released); `pad` (1..=16) is
    /// the pad, for its light.
    Notes { pad: u8, notes: PadNotes, velocity: u8 },
    /// Nothing (a Notes pad past note 127).
    Silent,
}

/// What a pad that is down is sounding, so its release goes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Kit(u8),
    Notes(PadNotes),
}

#[derive(Debug, Clone, Copy)]
pub struct PadRouter {
    pub role: PadRole,
    /// 0..4: A to D (Samples).
    pub bank: u8,
    /// What the Notes pads play, and on which bank.
    pub layout: PadLayout,
    /// How many held pads sound each note (Notes), so that a note two chord pads share starts
    /// once and ends with the last of them.
    sounding: [u8; 128],
    pub shift: bool,
    /// The kit pad or note each of the 16 pads plays while it is down, so that its release goes
    /// there whatever SHIFT, the bank or the page did in between (a Hold pad sounds until its
    /// release, a note must never hang).
    playing: [Option<Held>; 16],
}

impl Default for PadRouter {
    fn default() -> PadRouter {
        PadRouter { role: PadRole::Steps, bank: 0, layout: PadLayout::default(), sounding: [0; 128], shift: false, playing: [None; 16] }
    }
}

impl PadRouter {
    /// A pad event, PAD 1..=16.
    pub fn pad(&mut self, pad: u8, velocity: u8) -> PadAction {
        let pad = pad.clamp(1, 16);
        let i = pad as usize - 1;
        if velocity == 0 {
            match self.playing[i].take() {
                Some(Held::Kit(kit_pad)) => return PadAction::Play { pad: kit_pad as usize, velocity },
                Some(Held::Notes(notes)) => {
                    // Only the notes no other held pad still sounds end.
                    let sounding = &mut self.sounding;
                    let notes = notes.only(|n| {
                        let c = &mut sounding[n as usize];
                        *c = c.saturating_sub(1);
                        *c == 0
                    });
                    return PadAction::Notes { pad, notes, velocity };
                }
                None => {}
            }
        }
        let action = match self.role {
            PadRole::Samples if !self.shift => Self::play(self.bank, pad, velocity),
            PadRole::Notes if !self.shift && velocity > 0 => {
                let all = self.layout.notes(self.layout.bank, pad);
                if all.is_empty() {
                    return PadAction::Silent;
                }
                self.playing[i] = Some(Held::Notes(all));
                // Only the notes no other held pad sounds yet start.
                let sounding = &mut self.sounding;
                let notes = all.only(|n| {
                    let c = &mut sounding[n as usize];
                    *c = c.saturating_add(1);
                    *c == 1
                });
                return PadAction::Notes { pad, notes, velocity };
            }
            PadRole::Chop => PadAction::Tap { pad, velocity },
            _ => PadAction::Forward { pad, velocity },
        };
        self.playing[i] = match action {
            PadAction::Play { pad: kit_pad, velocity } if velocity > 0 => Some(Held::Kit(kit_pad as u8)),
            _ => None,
        };
        action
    }

    /// Pressure on a pad (1..=16): the notes it holds, for polyphonic aftertouch.
    pub fn pressure(&self, pad: u8) -> Option<PadNotes> {
        match self.playing[pad.clamp(1, 16) as usize - 1] {
            Some(Held::Notes(n)) => Some(n),
            _ => None,
        }
    }

    fn play(bank: u8, pad: u8, velocity: u8) -> PadAction {
        PadAction::Play { pad: bank as usize * 16 + pad.clamp(1, 16) as usize - 1, velocity }
    }

    /// PAD BANK A-D (0..4) pressed: true when the router took it (Samples role). The Notes
    /// bank is the brain's (`PadLayout::bank`).
    pub fn bank_button(&mut self, bank: u8) -> bool {
        if self.role == PadRole::Samples && bank < 4 {
            self.bank = bank;
            return true;
        }
        false
    }

}

impl PadRole {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> PadRole {
        match c {
            1 => PadRole::Samples,
            2 => PadRole::Chop,
            3 => PadRole::Notes,
            _ => PadRole::Steps,
        }
    }
}

/// A kit on its way to the render loop: the `Box` as an address, so it can ride in `ToRender`.
pub fn kit_to_addr(k: Box<Kit>) -> usize {
    Box::into_raw(k) as usize
}

/// Take back a kit sent with `kit_to_addr`.
///
/// # Safety
/// `addr` must come from `kit_to_addr` and be taken back exactly once.
pub unsafe fn kit_from_addr(addr: usize) -> Box<Kit> {
    Box::from_raw(addr as *mut Kit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_play_by_bank_and_shift_gives_steps() {
        let mut r = PadRouter { role: PadRole::Samples, ..Default::default() };
        assert_eq!(r.pad(1, 100), PadAction::Play { pad: 0, velocity: 100 });
        assert!(r.bank_button(2));
        assert_eq!(r.pad(16, 0), PadAction::Play { pad: 47, velocity: 0 });
        r.shift = true;
        assert_eq!(r.pad(3, 90), PadAction::Forward { pad: 3, velocity: 90 });
    }

    #[test]
    fn a_release_goes_to_the_kit_pad_its_press_played() {
        // A Hold pad sounds until its release: SHIFT, another bank or another page in between
        // must not send that release somewhere else.
        let mut r = PadRouter { role: PadRole::Samples, ..Default::default() };
        assert_eq!(r.pad(1, 100), PadAction::Play { pad: 0, velocity: 100 });
        assert!(r.bank_button(1));
        assert_eq!(r.pad(1, 0), PadAction::Play { pad: 0, velocity: 0 }, "the bank changed while it was held");
        assert_eq!(r.pad(1, 0), PadAction::Play { pad: 16, velocity: 0 }, "a release with no press goes as before");
        assert_eq!(r.pad(2, 100), PadAction::Play { pad: 17, velocity: 100 });
        r.shift = true;
        assert_eq!(r.pad(2, 0), PadAction::Play { pad: 17, velocity: 0 }, "SHIFT came down while it was held");
        r.shift = false;
        assert_eq!(r.pad(3, 100), PadAction::Play { pad: 18, velocity: 100 });
        r.role = PadRole::Steps;
        assert_eq!(r.pad(3, 0), PadAction::Play { pad: 18, velocity: 0 }, "the page left Samples while it was held");
        assert_eq!(r.pad(3, 90), PadAction::Forward { pad: 3, velocity: 90 });
        assert_eq!(r.pad(3, 0), PadAction::Forward { pad: 3, velocity: 0 });
    }

    #[test]
    fn steps_and_chop_go_to_the_brain() {
        let mut r = PadRouter::default();
        assert_eq!(r.pad(5, 80), PadAction::Forward { pad: 5, velocity: 80 });
        assert!(!r.bank_button(1), "banks stay the brain's outside Samples");
        r.role = PadRole::Chop;
        assert_eq!(r.pad(5, 80), PadAction::Tap { pad: 5, velocity: 80 });
    }

    fn one(n: u8, velocity: u8, pad: u8) -> PadAction {
        PadAction::Notes { pad, notes: PadNotes::of(&[n as u16]), velocity }
    }

    #[test]
    fn notes_play_chromatically_by_bank_as_mpc_os() {
        // Pad Perform Chromatic on C from C0 (24), a semitone per pad, 16 per bank, A-H.
        let mut r = PadRouter { role: PadRole::Notes, ..Default::default() };
        assert_eq!(r.layout.bank, 2, "starts on bank C, as MPC OS");
        assert_eq!(r.pad(1, 100), one(56, 100, 1));
        assert_eq!(r.pad(5, 100), one(60, 100, 5), "middle C on pad 5");
        assert_eq!(r.pad(16, 90), one(71, 90, 16));
        assert!(!r.bank_button(0), "the Notes bank is the brain's");
        r.layout.bank = note_bank(0, false);
        assert_eq!(r.pad(2, 80), one(25, 80, 2));
        r.layout.bank = note_bank(2, true);
        assert_eq!(r.layout.bank, 6, "SHIFT + BANK C is bank G");
        assert_eq!(r.pad(8, 70), one(127, 70, 8));
        assert_eq!(r.pad(9, 70), PadAction::Silent, "past 127");
        assert_eq!(r.pad(9, 0), PadAction::Forward { pad: 9, velocity: 0 }, "a release nothing holds: the brain's, which ignores it");
        assert_eq!(PadRole::from_code(PadRole::Notes.code()), PadRole::Notes);
    }

    #[test]
    fn the_root_is_pad_1_of_bank_a_in_octave_0() {
        // E minor: Chromatic starts on E0 (28); Notes walks the scale, an octave every 7 pads.
        let minor = [0, 2, 3, 5, 7, 8, 10];
        let c = PadLayout::new(PadKind::Chromatic, 4, &minor);
        assert_eq!(c.notes(0, 1).as_slice(), &[28]);
        assert!(c.is_root(40) && c.in_scale(31) && !c.in_scale(32), "G in E minor, G# not");
        let n = PadLayout::new(PadKind::Notes, 4, &minor);
        let bank_a: Vec<u8> = (1..=16).map(|p| n.notes(0, p).first().unwrap()).collect();
        assert_eq!(bank_a, [28, 30, 31, 33, 35, 36, 38, 40, 42, 43, 45, 47, 48, 50, 52, 54]);
        assert_eq!(n.notes(1, 1).first(), Some(55), "Continuous: bank B goes on from bank A");
        // Pentatonic: 5 a octave.
        let p = PadLayout::new(PadKind::Notes, 0, &[0, 2, 4, 7, 9]);
        assert_eq!(p.notes(0, 6).first(), Some(36));
    }

    #[test]
    fn chords_are_1_3_5_on_each_degree() {
        // C major: I = C E G, ii = D F A, vii = B D F (an octave up), as Pad Perform's Chords.
        let l = PadLayout::new(PadKind::Chords, 0, &[0, 2, 4, 5, 7, 9, 11]);
        assert_eq!(l.notes(0, 1).as_slice(), &[24, 28, 31]);
        assert_eq!(l.notes(0, 2).as_slice(), &[26, 29, 33]);
        assert_eq!(l.notes(0, 7).as_slice(), &[35, 38, 41]);
        // High up a chord loses its notes past 127, then the pad goes silent.
        assert_eq!(l.notes(3, 10).as_slice(), &[122, 125], "D F, its A past 127");
        assert!(l.notes(7, 16).is_empty());
        // The other chord types: 1-3-5-7 on ii is Dm7, 1-3-5-7b on IV is F7, sus2 and sus4.
        let mut l7 = l;
        l7.set_chord(rig::sounds::PadChord::Seventh, rig::sounds::ChromaticChord::Major);
        assert_eq!(l7.notes(0, 2).as_slice(), &[26, 29, 33, 36]);
        l7.set_chord(rig::sounds::PadChord::Dominant, rig::sounds::ChromaticChord::Major);
        assert_eq!(l7.notes(0, 4).as_slice(), &[29, 33, 36, 39]);
        l7.set_chord(rig::sounds::PadChord::Sus4, rig::sounds::ChromaticChord::Major);
        assert_eq!(l7.notes(0, 1).as_slice(), &[24, 29, 31]);
        l7.set_chord(rig::sounds::PadChord::Sus2, rig::sounds::ChromaticChord::Major);
        assert_eq!(l7.notes(0, 1).as_slice(), &[24, 26, 31]);
        // A pad's whole chord ends on its release, and pressure reaches every note.
        let mut r = PadRouter { role: PadRole::Notes, layout: l, ..Default::default() };
        let PadAction::Notes { notes, .. } = r.pad(1, 100) else { panic!() };
        assert_eq!(r.pressure(1), Some(notes));
        r.layout = PadLayout::default();
        assert_eq!(r.pad(1, 0), PadAction::Notes { pad: 1, notes, velocity: 0 }, "the layout changed while it was held");
    }

    #[test]
    fn a_note_two_chord_pads_share_ends_with_the_last_of_them() {
        // C major bank A: pad 1 is C E G, pad 3 is E G B. E and G start once and end with the
        // pad let go last, so pad 3 keeps its whole chord after pad 1 goes up.
        let mut l = PadLayout::new(PadKind::Chords, 0, &[0, 2, 4, 5, 7, 9, 11]);
        l.bank = 0;
        let mut r = PadRouter { role: PadRole::Notes, layout: l, ..Default::default() };
        let notes = |a: PadAction| if let PadAction::Notes { notes, .. } = a { notes.as_slice().to_vec() } else { panic!("{a:?}") };
        assert_eq!(notes(r.pad(1, 100)), [24, 28, 31]);
        assert_eq!(notes(r.pad(3, 100)), [35], "E and G already sound");
        assert_eq!(notes(r.pad(1, 0)), [24], "pad 3 still holds E and G");
        assert_eq!(notes(r.pad(3, 0)), [28, 31, 35]);
        assert_eq!(notes(r.pad(1, 100)), [24, 28, 31], "all clear again");
    }

    #[test]
    fn chromatic_chords_put_one_shape_on_each_degree() {
        // Pad Perform's Chromatic Chords: the roots walk the scale, the shape stays (a major
        // chord on D in C major, out of the key).
        let mut l = PadLayout::new(PadKind::ChromaticChords, 0, &[0, 2, 4, 5, 7, 9, 11]);
        assert_eq!(l.notes(0, 2).as_slice(), &[26, 30, 33]);
        l.set_chord(rig::sounds::PadChord::Triad, rig::sounds::ChromaticChord::Minor9);
        assert_eq!(l.notes(0, 1).as_slice(), &[24, 27, 31, 34, 38], "five notes");
    }

    #[test]
    fn the_octave_moves_the_root() {
        let mut l = PadLayout::default();
        l.octave = 1;
        assert_eq!(l.notes(0, 1).first(), Some(36));
        l.octave = -2;
        assert_eq!(l.notes(0, 1).first(), Some(0));
        l.octave = -3;
        assert_eq!(l.notes(0, 1).first(), Some(0), "never below note 0");
    }

    #[test]
    fn a_note_ends_where_it_started() {
        // A held pad's release ends its own note, whatever the bank, SHIFT or the role did.
        let mut r = PadRouter { role: PadRole::Notes, ..Default::default() };
        assert_eq!(r.pad(5, 100), one(60, 100, 5));
        assert_eq!(r.pressure(5).and_then(|n| n.first()), Some(60));
        r.layout.bank = 1;
        r.shift = true;
        assert_eq!(r.pad(5, 0), one(60, 0, 5));
        assert_eq!(r.pressure(5), None);
        r.shift = false;
        assert_eq!(r.pad(6, 100), one(45, 100, 6));
        r.role = PadRole::Steps;
        assert_eq!(r.pad(6, 0), one(45, 0, 6), "the role changed while it was held");
    }

    #[test]
    fn shift_hands_note_pads_to_the_brain() {
        let mut r = PadRouter { role: PadRole::Notes, ..Default::default() };
        r.shift = true;
        assert_eq!(r.pad(3, 90), PadAction::Forward { pad: 3, velocity: 90 });
        r.shift = false;
        assert_eq!(r.pad(3, 0), PadAction::Forward { pad: 3, velocity: 0 }, "its release follows it");
    }

    #[test]
    fn a_kit_survives_the_trip() {
        let mut k = Kit::default();
        k.gain = 0.5;
        let back = unsafe { kit_from_addr(kit_to_addr(Box::new(k))) };
        assert_eq!(back.gain, 0.5);
    }
}
