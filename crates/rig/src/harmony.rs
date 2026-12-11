// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Keys, scales and chords: what a song's key says, which chord the held keys make, which key
//! the notes played suggest, and the scale lock that moves a sound's wrong notes onto the right
//! ones before they sound. Pure and allocation-free where the render thread uses it.
//!
//! Ours (2026-12-11, design doc "tempo volgen, akkoordherkenning en toonladder-slot"): a
//! keyboard needs no autotune, the note is chosen before it sounds; the key comes from the
//! setlist (as played) or from what was played; the chord from the keys held.

use serde::{Deserialize, Serialize};

/// Pitch-class names, sharps (the screen's spelling).
pub const NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

/// A key: its tonic (pitch class 0 = C .. 11 = B) and major or minor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub tonic: u8,
    pub minor: bool,
}

impl Key {
    /// "E", "F#m", "Bb minor", "Ebm", "C# Major", "Dmin", "a" (lower case = minor, as some
    /// charts write it). None for text that names no key.
    pub fn parse(s: &str) -> Option<Key> {
        let s = s.trim();
        let mut ch = s.chars();
        let first = ch.next()?;
        let base = match first.to_ascii_uppercase() {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return None,
        };
        let rest: String = ch.collect();
        let mut rest = rest.trim_start();
        let mut tonic = base as i8;
        if let Some(r) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('♯')) {
            tonic += 1;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('b').or_else(|| rest.strip_prefix('♭')) {
            // Right after the letter a b is always a flat ("Bb", "Ebm").
            tonic -= 1;
            rest = r;
        }
        let r = rest.trim().to_ascii_lowercase();
        let minor = match r.as_str() {
            "" => first.is_ascii_lowercase(),
            "m" | "min" | "minor" | "mi" | "-" | "moll" | "mineur" => true,
            "maj" | "major" | "dur" | "majeur" | "ma" => false,
            _ if rest.trim() == "M" => false,
            _ if r.starts_with("min") || r.starts_with("mineur") => true,
            _ if r.starts_with("maj") || r.starts_with("majeur") => false,
            // Anything else ("m7", a chord) is not a key we read.
            _ => return None,
        };
        Some(Key { tonic: tonic.rem_euclid(12) as u8, minor })
    }

    /// "E", "F#m".
    pub fn name(&self) -> String {
        format!("{}{}", NAMES[self.tonic as usize % 12], if self.minor { "m" } else { "" })
    }

    /// Moved by `semitones` (a song's transpose).
    pub fn moved(self, semitones: i8) -> Key {
        Key { tonic: (self.tonic as i16 + semitones as i16).rem_euclid(12) as u8, minor: self.minor }
    }

    /// Its own scale (major or natural minor).
    pub fn scale(&self) -> Scale {
        if self.minor {
            Scale::Minor
        } else {
            Scale::Major
        }
    }
}

/// A scale, as steps from its tonic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scale {
    /// The key's own: major or natural minor.
    #[default]
    Key,
    Major,
    Minor,
    Dorian,
    Mixolydian,
    HarmonicMinor,
    PentaMajor,
    PentaMinor,
    Blues,
}

impl Scale {
    pub const ALL: [Scale; 9] =
        [Scale::Key, Scale::Major, Scale::Minor, Scale::Dorian, Scale::Mixolydian, Scale::HarmonicMinor, Scale::PentaMajor, Scale::PentaMinor, Scale::Blues];

    /// Steps from the tonic; `Key` reads as major (resolve it with `Key::scale` first).
    pub fn steps(self) -> &'static [u8] {
        match self {
            Scale::Key | Scale::Major => &[0, 2, 4, 5, 7, 9, 11],
            Scale::Minor => &[0, 2, 3, 5, 7, 8, 10],
            Scale::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Scale::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            Scale::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            Scale::PentaMajor => &[0, 2, 4, 7, 9],
            Scale::PentaMinor => &[0, 3, 5, 7, 10],
            Scale::Blues => &[0, 3, 5, 6, 7, 10],
        }
    }

    /// The pitch classes it holds on `tonic`, as bits (bit 0 = C).
    pub fn mask(self, tonic: u8) -> u16 {
        self.steps().iter().fold(0u16, |m, &s| m | 1 << ((tonic + s) % 12))
    }

    pub fn label(self) -> &'static str {
        match self {
            Scale::Key => "Key's own",
            Scale::Major => "Major",
            Scale::Minor => "Minor",
            Scale::Dorian => "Dorian",
            Scale::Mixolydian => "Mixolydian",
            Scale::HarmonicMinor => "Harmonic minor",
            Scale::PentaMajor => "Pentatonic major",
            Scale::PentaMinor => "Pentatonic minor",
            Scale::Blues => "Blues",
        }
    }
}

/// What a locked sound lets through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockMode {
    /// The scale's notes.
    #[default]
    Scale,
    /// Only the notes of the chord held now (on other sounds); the scale while none is held.
    Chord,
    /// Chord notes, and scale notes in between; a note in neither goes to the nearest chord note.
    ChordScale,
}

/// Where a locked sound's key comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyFrom {
    /// The song's key as played (the setlist), else the key heard, if detection is on.
    #[default]
    Song,
    /// The key heard from the notes played (Settings > Chord detection).
    Detected,
    /// Its own key (`ScaleLock::tonic`, `ScaleLock::minor`).
    Fixed,
}

/// What a note outside the allowed ones does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wrong {
    /// Plays the nearest allowed note (a tie goes the way the last note went, else up).
    #[default]
    Nearest,
    /// Plays the next allowed note up.
    Up,
    /// Plays nothing.
    Mute,
}

/// A sound's scale lock (`sounds::Layer::scale`). Ours (2026-12-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScaleLock {
    #[serde(default)]
    pub mode: LockMode,
    #[serde(default)]
    pub key_from: KeyFrom,
    /// `KeyFrom::Fixed`'s tonic (0 = C) and major/minor.
    #[serde(default)]
    pub tonic: u8,
    #[serde(default)]
    pub minor: bool,
    #[serde(default)]
    pub scale: Scale,
    #[serde(default)]
    pub wrong: Wrong,
    /// The white keys play the scale from its tonic (C = tonic), the black keys nothing.
    #[serde(default)]
    pub white_keys: bool,
}

impl Default for ScaleLock {
    fn default() -> Self {
        ScaleLock { mode: LockMode::Scale, key_from: KeyFrom::Song, tonic: 0, minor: false, scale: Scale::Key, wrong: Wrong::Nearest, white_keys: false }
    }
}

impl ScaleLock {
    /// The scale's tonic and pitch classes for `key` (the key this lock follows now).
    pub fn scale_of(&self, key: Key) -> (u8, u16) {
        let scale = if self.scale == Scale::Key { key.scale() } else { self.scale };
        (key.tonic, scale.mask(key.tonic))
    }
}

/// What the render thread needs of a lock: copied into a sound's zone. `allowed` == 0 is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Snap {
    /// Pitch classes that play as they are (bit 0 = C).
    pub allowed: u16,
    /// Pitch classes a note may also stay on (`LockMode::ChordScale`'s scale notes); 0 none.
    pub passing: u16,
    pub tonic: u8,
    /// The scale, for the white keys (bit 0 = C).
    pub scale: u16,
    pub wrong: Wrong,
    pub white_keys: bool,
}

impl Snap {
    pub fn is_on(&self) -> bool {
        self.allowed != 0
    }

    /// The note key `key` plays, or None when it plays nothing. `last` is the note this sound
    /// played before, for a tie. Allocation-free.
    pub fn note(&self, key: u8, last: Option<u8>) -> Option<u8> {
        if !self.is_on() {
            return Some(key);
        }
        let key = if self.white_keys { self.white(key)? } else { key };
        let ok = self.allowed | self.passing;
        if ok >> (key % 12) & 1 == 1 {
            return Some(key);
        }
        let allowed = self.allowed;
        let has = |n: i16| (0..=127).contains(&n) && allowed >> (n.rem_euclid(12)) & 1 == 1;
        let k = key as i16;
        match self.wrong {
            Wrong::Mute => None,
            Wrong::Up => (1..12).map(|d| k + d).find(|&n| has(n)).map(|n| n as u8),
            Wrong::Nearest => {
                for d in 1..12 {
                    let (dn, up) = (has(k - d), has(k + d));
                    match (dn, up) {
                        (true, true) => {
                            let go_down = last.is_some_and(|l| (l as i16) > k);
                            return Some(if go_down { (k - d) as u8 } else { (k + d) as u8 });
                        }
                        (true, false) => return Some((k - d) as u8),
                        (false, true) => return Some((k + d) as u8),
                        _ => {}
                    }
                }
                None
            }
        }
    }

    /// A white key as the scale degree it stands for: C is the tonic of the octave C is in,
    /// D the second degree, and so on (a five-note scale goes on into the next octave).
    fn white(&self, key: u8) -> Option<u8> {
        const WHITE: [i8; 12] = [0, -1, 1, -1, 2, 3, -1, 4, -1, 5, -1, 6];
        let w = WHITE[key as usize % 12];
        if w < 0 || self.scale == 0 {
            return None;
        }
        let steps: [u8; 12] = {
            let mut s = [0u8; 12];
            let mut n = 0;
            for i in 0..12u8 {
                if self.scale >> ((self.tonic + i) % 12) & 1 == 1 {
                    s[n] = i;
                    n += 1;
                }
            }
            s
        };
        let len = (0..12u16).filter(|&i| self.scale >> i & 1 == 1).count();
        let w = w as usize;
        // Each octave of white keys plays one octave of the scale from its tonic; a scale of
        // fewer than seven notes goes on into the next octave within those seven keys.
        let n = (key / 12) as i16 * 12 + self.tonic as i16 + 12 * (w / len) as i16 + steps[w % len] as i16;
        (0..=127).contains(&n).then_some(n as u8)
    }
}

/// A chord's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Major,
    Minor,
    Seventh,
    Maj7,
    Min7,
    Sus2,
    Sus4,
    Dim,
    Aug,
    Add9,
    Min7b5,
    Five,
}

impl Quality {
    /// Its notes above the root, the quality's suffix, and how much a match is preferred
    /// (a triad beats a sus or a power chord that fits the same notes).
    const ALL: [(Quality, &'static [u8], &'static str, i32); 12] = [
        (Quality::Major, &[0, 4, 7], "", 30),
        (Quality::Minor, &[0, 3, 7], "m", 30),
        (Quality::Seventh, &[0, 4, 7, 10], "7", 28),
        (Quality::Maj7, &[0, 4, 7, 11], "maj7", 28),
        (Quality::Min7, &[0, 3, 7, 10], "m7", 28),
        (Quality::Min7b5, &[0, 3, 6, 10], "m7b5", 27),
        (Quality::Add9, &[0, 2, 4, 7], "add9", 26),
        (Quality::Sus4, &[0, 5, 7], "sus4", 24),
        (Quality::Sus2, &[0, 2, 7], "sus2", 23),
        (Quality::Dim, &[0, 3, 6], "dim", 22),
        (Quality::Aug, &[0, 4, 8], "aug", 22),
        (Quality::Five, &[0, 7], "5", 10),
    ];

    fn steps(self) -> &'static [u8] {
        Quality::ALL.iter().find(|q| q.0 == self).map(|q| q.1).unwrap_or(&[0])
    }

    fn suffix(self) -> &'static str {
        Quality::ALL.iter().find(|q| q.0 == self).map(|q| q.2).unwrap_or("")
    }
}

/// A chord: root, kind, and the bass when it is not the root (C/E).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chord {
    pub root: u8,
    pub quality: Quality,
    pub bass: u8,
}

impl Chord {
    /// Its pitch classes as bits.
    pub fn mask(&self) -> u16 {
        self.quality.steps().iter().fold(1u16 << (self.bass % 12), |m, &s| m | 1 << ((self.root + s) % 12))
    }

    /// "Am7", "C/E".
    pub fn name(&self) -> String {
        let mut s = format!("{}{}", NAMES[self.root as usize % 12], self.quality.suffix());
        if self.bass != self.root {
            s.push('/');
            s.push_str(NAMES[self.bass as usize % 12]);
        }
        s
    }

    /// The chord the notes in `notes` (MIDI notes held, any order) make, or None for fewer than
    /// two pitch classes or notes no chord shape explains. The lowest note is the bass.
    pub fn of_notes(notes: &[u8]) -> Option<Chord> {
        let bass = notes.iter().min()? % 12;
        let pcs = notes.iter().fold(0u16, |m, &n| m | 1 << (n % 12));
        Chord::of_mask(pcs, bass)
    }

    /// `of_notes` for pitch classes `pcs` (bits) with `bass` the lowest.
    pub fn of_mask(pcs: u16, bass: u8) -> Option<Chord> {
        let count = pcs.count_ones() as i32;
        if count < 2 {
            return None;
        }
        let mut best: Option<(i32, Chord)> = None;
        for root in 0..12u8 {
            for &(q, steps, _, pref) in Quality::ALL.iter() {
                let shape = steps.iter().fold(0u16, |m, &s| m | 1 << ((root + s) % 12));
                let hit = (shape & pcs).count_ones() as i32;
                let missing = (shape & !pcs).count_ones() as i32;
                let extra = (pcs & !shape).count_ones() as i32;
                // Every chord tone but the fifth must be there (the third tells major from minor).
                let fifth = 1u16 << ((root + 7) % 12);
                let need_missing = (shape & !pcs & !fifth).count_ones() as i32;
                if need_missing > 0 || pcs >> root & 1 == 0 || hit < 2 {
                    continue;
                }
                let score = hit * 10 - missing * 6 - extra * 12 + pref + if root == bass { 8 } else { 0 };
                if best.as_ref().is_none_or(|b| score > b.0) {
                    best = Some((score, Chord { root, quality: q, bass }));
                }
            }
        }
        // A two-note shape only when the notes are a fifth (C + G); a lone third is no chord.
        best.filter(|(_, c)| count > 2 || c.quality == Quality::Five).map(|(_, c)| c)
    }
}

/// Finds the key from the notes played: a pitch-class histogram that fades, matched against
/// the Krumhansl-Kessler key profiles, with a margin before it changes its mind.
#[derive(Debug, Clone)]
pub struct KeyFinder {
    weights: [f32; 12],
    key: Option<Key>,
    /// How sure it is of `key`, 0..1.
    pub sure: f32,
}

impl Default for KeyFinder {
    fn default() -> Self {
        KeyFinder { weights: [0.0; 12], key: None, sure: 0.0 }
    }
}

const MAJOR_PROFILE: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR_PROFILE: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
/// Each note played keeps this much of what was heard before: about 60 notes of memory.
const FADE: f32 = 0.985;
/// Notes heard before a key is named.
const MIN_WEIGHT: f32 = 16.0;
/// How much better (correlation) a new key must fit before it replaces the one named.
const MARGIN: f32 = 0.08;

impl KeyFinder {
    /// A note played (a note-on), with how much it counts (a bass note or a long one more).
    pub fn note(&mut self, note: u8, weight: f32) {
        for w in self.weights.iter_mut() {
            *w *= FADE;
        }
        self.weights[note as usize % 12] += weight;
        self.update();
    }

    /// Forgets everything (a new song).
    pub fn reset(&mut self) {
        *self = KeyFinder::default();
    }

    pub fn key(&self) -> Option<Key> {
        self.key
    }

    fn fit(&self, k: Key) -> f32 {
        let p = if k.minor { &MINOR_PROFILE } else { &MAJOR_PROFILE };
        let mw = self.weights.iter().sum::<f32>() / 12.0;
        let mp = p.iter().sum::<f32>() / 12.0;
        let (mut num, mut dw, mut dp) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let a = self.weights[i] - mw;
            let b = p[(i + 12 - k.tonic as usize) % 12] - mp;
            num += a * b;
            dw += a * a;
            dp += b * b;
        }
        if dw <= 0.0 || dp <= 0.0 {
            0.0
        } else {
            num / (dw * dp).sqrt()
        }
    }

    fn update(&mut self) {
        if self.weights.iter().sum::<f32>() < MIN_WEIGHT {
            return;
        }
        let mut best = (f32::MIN, Key { tonic: 0, minor: false });
        for t in 0..12u8 {
            for minor in [false, true] {
                let k = Key { tonic: t, minor };
                let f = self.fit(k);
                if f > best.0 {
                    best = (f, k);
                }
            }
        }
        let now = self.key.map(|k| self.fit(k)).unwrap_or(f32::MIN);
        if self.key.is_none() || best.0 > now + MARGIN {
            self.key = Some(best.1);
            self.sure = best.0.max(0.0);
        } else {
            self.sure = now.max(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_charts_write_them() {
        assert_eq!(Key::parse("E"), Some(Key { tonic: 4, minor: false }));
        assert_eq!(Key::parse("F#m"), Some(Key { tonic: 6, minor: true }));
        assert_eq!(Key::parse("Bb"), Some(Key { tonic: 10, minor: false }));
        assert_eq!(Key::parse("Bbm"), Some(Key { tonic: 10, minor: true }));
        assert_eq!(Key::parse("Ebm"), Some(Key { tonic: 3, minor: true }));
        assert_eq!(Key::parse("B"), Some(Key { tonic: 11, minor: false }));
        assert_eq!(Key::parse("Bm"), Some(Key { tonic: 11, minor: true }));
        assert_eq!(Key::parse("C# minor"), Some(Key { tonic: 1, minor: true }));
        assert_eq!(Key::parse("A major"), Some(Key { tonic: 9, minor: false }));
        assert_eq!(Key::parse("Dmin"), Some(Key { tonic: 2, minor: true }));
        assert_eq!(Key::parse("a"), Some(Key { tonic: 9, minor: true }));
        assert_eq!(Key::parse("Cb"), Some(Key { tonic: 11, minor: false }));
        assert_eq!(Key::parse(""), None);
        assert_eq!(Key::parse("Am7"), None);
        assert_eq!(Key::parse("H"), None);
        assert_eq!(Key { tonic: 6, minor: true }.name(), "F#m");
        assert_eq!(Key::parse("E").unwrap().moved(-5).name(), "B");
    }

    fn snap(lock: ScaleLock, key: Key) -> Snap {
        let (tonic, scale) = lock.scale_of(key);
        Snap { allowed: scale, passing: 0, tonic, scale, wrong: lock.wrong, white_keys: lock.white_keys }
    }

    #[test]
    fn a_wrong_note_plays_the_nearest_scale_note() {
        let s = snap(ScaleLock::default(), Key::parse("C").unwrap());
        assert_eq!(s.note(60, None), Some(60), "C is in C major");
        assert_eq!(s.note(61, None), Some(62), "C# is a tie between C and D: up without a last note");
        assert_eq!(s.note(61, Some(64)), Some(60), "coming down from E it goes down");
        assert_eq!(s.note(66, Some(60)), Some(67), "F# coming up goes to G");
        let e = snap(ScaleLock::default(), Key::parse("E").unwrap());
        assert_eq!(e.note(60, None), Some(61), "C in E major: C# (B is further)");
    }

    #[test]
    fn up_and_mute_rules() {
        let c = Key::parse("C").unwrap();
        let up = snap(ScaleLock { wrong: Wrong::Up, ..ScaleLock::default() }, c);
        assert_eq!(up.note(61, Some(70)), Some(62));
        let mute = snap(ScaleLock { wrong: Wrong::Mute, ..ScaleLock::default() }, c);
        assert_eq!(mute.note(61, None), None);
        assert_eq!(mute.note(62, None), Some(62));
        assert_eq!(Snap::default().note(61, None), Some(61), "off: as played");
    }

    #[test]
    fn a_minor_key_locks_to_its_natural_minor_unless_a_scale_is_picked() {
        let am = Key::parse("Am").unwrap();
        let s = snap(ScaleLock::default(), am);
        assert_eq!(s.allowed, Scale::Major.mask(0), "A minor has C major's notes");
        let blues = snap(ScaleLock { scale: Scale::Blues, ..ScaleLock::default() }, am);
        assert_eq!(blues.note(9 + 60, None), Some(69));
        assert_eq!(blues.note(60 + 3, None), Some(63), "Eb is the blue note of A");
        assert_eq!(blues.note(61, Some(50)), Some(62), "C# goes up to D");
    }

    #[test]
    fn white_keys_play_the_scale_from_its_tonic() {
        let s = snap(ScaleLock { white_keys: true, ..ScaleLock::default() }, Key::parse("E").unwrap());
        // C4 D4 E4 F4 G4 A4 B4 C5 -> E4 F#4 G#4 A4 B4 C#5 D#5 E5
        let got: Vec<_> = [60, 62, 64, 65, 67, 69, 71, 72].iter().map(|&k| s.note(k, None)).collect();
        assert_eq!(got, [64, 66, 68, 69, 71, 73, 75, 76].map(Some));
        assert_eq!(s.note(61, None), None, "black keys play nothing");
        let pent = snap(ScaleLock { white_keys: true, scale: Scale::PentaMinor, ..ScaleLock::default() }, Key::parse("Am").unwrap());
        assert_eq!(pent.note(60, None).map(|n| n % 12), Some(9), "C plays the tonic A");
    }

    #[test]
    fn chords_from_held_keys() {
        let name = |n: &[u8]| Chord::of_notes(n).map(|c| c.name());
        assert_eq!(name(&[60, 64, 67]), Some("C".into()));
        assert_eq!(name(&[57, 60, 64]), Some("Am".into()));
        assert_eq!(name(&[52, 60, 67]), Some("C/E".into()));
        assert_eq!(name(&[57, 60, 64, 67]), Some("Am7".into()));
        assert_eq!(name(&[55, 59, 62, 65]), Some("G7".into()));
        assert_eq!(name(&[48, 52, 55, 59]), Some("Cmaj7".into()));
        assert_eq!(name(&[50, 55, 57]), Some("Dsus4".into()));
        assert_eq!(name(&[48, 55]), Some("C5".into()));
        assert_eq!(name(&[60, 64]), None, "a third alone");
        assert_eq!(name(&[60]), None);
        assert_eq!(name(&[48, 52, 58]), Some("C7".into()), "a seventh chord without its fifth");
        assert_eq!(name(&[60, 63, 67]), Some("Cm".into()));
        let c = Chord::of_notes(&[52, 60, 67]).unwrap();
        assert_eq!(c.mask(), 1 | 1 << 4 | 1 << 7);
    }

    #[test]
    fn the_key_found_from_a_progression() {
        let mut f = KeyFinder::default();
        assert_eq!(f.key(), None);
        // I - IV - V - I in G, a few times, the bass first.
        for _ in 0..4 {
            for chord in [[43, 59, 62, 67], [48, 60, 64, 67], [50, 57, 62, 66], [43, 59, 62, 67]] {
                // The bass (the lowest key held) counts double, as the brain counts it.
                for (i, n) in chord.into_iter().enumerate() {
                    f.note(n, if i == 0 { 2.0 } else { 1.0 });
                }
            }
        }
        assert_eq!(f.key().map(|k| k.name()), Some("G".into()));
        // One borrowed chord (Bb major) does not change it.
        for n in [58, 62, 65] {
            f.note(n, 1.0);
        }
        assert_eq!(f.key().map(|k| k.name()), Some("G".into()));
        // A long stretch in E minor (i - iv - v) does.
        for _ in 0..12 {
            for chord in [[40, 55, 59, 64], [45, 60, 64, 69], [47, 62, 66, 71]] {
                for (i, n) in chord.into_iter().enumerate() {
                    f.note(n, if i == 0 { 2.0 } else { 1.0 });
                }
            }
        }
        assert_eq!(f.key().map(|k| k.name()), Some("Em".into()));
    }
}
