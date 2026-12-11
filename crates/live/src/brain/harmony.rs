// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The music now: the song's key, the key heard and the chord held (Settings > Chord detection),
//! and each locked sound's scale lock as its zone gets it (`rig::harmony`). Ours (2026-12-11).

use super::*;
use rig::harmony::{Chord, Key, KeyFrom, LockMode, Snap};

/// What the brain knows of the harmony now.
#[derive(Default)]
pub(super) struct Harmony {
    /// The key heard, learnt from the notes played in this song.
    pub finder: rig::harmony::KeyFinder,
    /// The chord last held (kept after the keys go up), from the keys no chord-locked sound takes.
    pub chord: Option<Chord>,
    /// The song the finder learnt in (a new song starts it again).
    pub song: Option<String>,
    /// The locks last sent with the zones, per slot.
    pub sent: Vec<(usize, Snap)>,
}

impl Brain {
    /// Chord detection on or off (Settings), saved.
    pub fn set_chord_detect(&mut self, on: bool, o: &mut dyn Out) {
        self.chord_detect = on;
        if !on {
            self.harmony.finder.reset();
            self.harmony.chord = None;
        }
        self.save_global();
        self.harmony_tick(o);
        self.message = if on { "Chord detection on: key and chord from the notes you play".into() } else { "Chord detection off".into() };
        self.changed = true;
    }

    /// The song's key as played (the setlist's), if it names one.
    pub(super) fn song_key(&self) -> Option<Key> {
        self.song().and_then(|s| s.key.as_deref()).and_then(Key::parse)
    }

    /// The key heard from the notes played, while detection is on.
    pub(super) fn heard_key(&self) -> Option<Key> {
        self.chord_detect.then(|| self.harmony.finder.key()).flatten()
    }

    /// The chord held now (or last), while detection is on or a sound locks to chords.
    pub(super) fn held_chord(&self) -> Option<Chord> {
        self.harmony.chord
    }

    /// The key a lock follows now, if any.
    pub(super) fn lock_key(&self, lock: &rig::harmony::ScaleLock) -> Option<Key> {
        match lock.key_from {
            KeyFrom::Fixed => Some(Key { tonic: lock.tonic % 12, minor: lock.minor }),
            KeyFrom::Song => self.song_key().or_else(|| self.heard_key()),
            KeyFrom::Detected => self.heard_key().or_else(|| self.song_key()),
        }
    }

    /// Layer `l`'s lock as its zone gets it now; off without a lock or a key.
    pub(super) fn snap_of(&self, l: &Layer) -> Snap {
        l.scale.as_ref().map_or(Snap::default(), |k| self.snap_for(k))
    }

    fn snap_for(&self, lock: &rig::harmony::ScaleLock) -> Snap {
        let Some(key) = self.lock_key(lock) else { return Snap::default() };
        let (tonic, scale) = lock.scale_of(key);
        let chord = (lock.mode != LockMode::Scale).then(|| self.held_chord()).flatten().map(|c| c.mask());
        let (allowed, passing) = match (lock.mode, chord) {
            (LockMode::Chord, Some(c)) => (c, 0),
            (LockMode::ChordScale, Some(c)) => (c, scale & !c),
            _ => (scale, 0),
        };
        Snap { allowed, passing, tonic, scale, wrong: lock.wrong, white_keys: lock.white_keys }
    }

    /// A key played (a note-on from a keyboard): the key heard learns from it, the bass (the
    /// lowest key held) twice as much.
    pub(super) fn harmony_note(&mut self, n: u8) {
        if !self.chord_detect {
            return;
        }
        self.harmony_song();
        let lowest = crate::zone::notes_of(self.keys_down).first().copied();
        let before = self.harmony.finder.key();
        self.harmony.finder.note(n, if lowest.is_none_or(|l| n <= l) { 2.0 } else { 1.0 });
        if self.harmony.finder.key() != before {
            self.changed = true;
        }
    }

    /// A new song: the key heard starts again.
    fn harmony_song(&mut self) {
        let song = self.song().map(|s| s.song_id.clone());
        if song != self.harmony.song {
            self.harmony.song = song;
            self.harmony.finder.reset();
            self.harmony.chord = None;
        }
    }

    /// Every few milliseconds: the chord from the keys held, and the locked sounds' zones again
    /// when their lock changed (a new chord, a new key heard).
    pub fn harmony_tick(&mut self, o: &mut dyn Out) {
        self.harmony_song();
        let locked: Vec<(usize, rig::harmony::ScaleLock, u8, u8)> = self
            .cur_layers()
            .map(|(ls, ss)| ls.iter().zip(ss.iter().copied()).filter(|(_, s)| *s != NO_SLOT).filter_map(|(l, s)| l.scale.map(|k| (s, k, l.lo.min(l.hi), l.lo.max(l.hi)))).collect())
            .unwrap_or_default();
        let chord_locked = |k: &rig::harmony::ScaleLock| k.mode != LockMode::Scale;
        if self.chord_detect || locked.iter().any(|(_, k, _, _)| chord_locked(k)) {
            // A chord-locked sound's own keys (a lead over a left-hand chord) make no chord.
            let notes: Vec<u8> =
                crate::zone::notes_of(self.keys_down).into_iter().filter(|n| !locked.iter().any(|(_, k, lo, hi)| chord_locked(k) && (lo..=hi).contains(&n))).collect();
            if let Some(c) = Chord::of_notes(&notes) {
                if self.harmony.chord != Some(c) {
                    self.harmony.chord = Some(c);
                    self.changed = true;
                }
            }
        }
        let snaps: Vec<(usize, Snap)> = locked.iter().map(|(s, k, _, _)| (*s, self.snap_for(k))).collect();
        if snaps != self.harmony.sent {
            let had = !self.harmony.sent.is_empty();
            self.harmony.sent = snaps;
            if had || !self.harmony.sent.is_empty() {
                self.refresh_midi(o);
            }
        }
    }

    /// Layer `l`'s lock as the screen names it: "E major", "Am7 chord", "C major, white keys",
    /// "no key"; empty without a lock.
    pub(super) fn lock_label(&self, l: &Layer) -> String {
        let Some(lock) = &l.scale else { return String::new() };
        let Some(key) = self.lock_key(lock) else { return "no key".into() };
        let scale = if lock.scale == rig::harmony::Scale::Key { key.scale() } else { lock.scale };
        let base = format!("{} {}", rig::harmony::NAMES[key.tonic as usize], scale.label().to_lowercase());
        let mut s = match (lock.mode, self.held_chord()) {
            (LockMode::Scale, _) | (_, None) => base,
            (LockMode::Chord, Some(c)) => format!("{} chord", c.name()),
            (LockMode::ChordScale, Some(c)) => format!("{} in {}", c.name(), base),
        };
        if lock.white_keys {
            s.push_str(", white keys");
        }
        s
    }

    /// The selected sound's scale lock (`Cmd::ScaleEdit`).
    pub(super) fn scale_edit(&mut self, field: &str, delta: i32, o: &mut dyn Out) {
        use rig::harmony::{Scale, ScaleLock, Wrong};
        let Some(layer) = self.sel_layer() else { return };
        let step = |i: usize, n: usize| ((i as i32 + delta.signum()).rem_euclid(n as i32)) as usize;
        let song_key = self.song_key();
        let mut lock = match (field, layer.scale) {
            ("add", None) => {
                // A new lock starts on the song's key; a song without one locks to C major, fixed.
                let mut k = ScaleLock::default();
                if song_key.is_none() && !self.chord_detect {
                    k.key_from = KeyFrom::Fixed;
                }
                k
            }
            ("add", Some(_)) => return,
            ("remove", _) => {
                self.edit_layer(o, |l| l.scale = None);
                self.harmony.sent.clear();
                self.message = "Scale lock off: every key plays as it is".into();
                return;
            }
            (_, Some(k)) => k,
            (_, None) => return,
        };
        match field {
            "add" => {}
            "mode" => {
                let all = [LockMode::Scale, LockMode::Chord, LockMode::ChordScale];
                lock.mode = all[step(all.iter().position(|&m| m == lock.mode).unwrap_or(0), all.len())];
            }
            "key_from" => {
                let all = [KeyFrom::Song, KeyFrom::Detected, KeyFrom::Fixed];
                let was = lock.key_from;
                lock.key_from = all[step(all.iter().position(|&m| m == lock.key_from).unwrap_or(0), all.len())];
                if lock.key_from == KeyFrom::Fixed && was != KeyFrom::Fixed {
                    // Fixed starts on the key it followed.
                    if let Some(k) = self.lock_key(&ScaleLock { key_from: was, ..lock }) {
                        (lock.tonic, lock.minor) = (k.tonic, k.minor);
                    }
                }
            }
            "tonic" => {
                lock.key_from = KeyFrom::Fixed;
                lock.tonic = ((lock.tonic as i32 + delta).rem_euclid(12)) as u8;
            }
            "minor" => {
                lock.key_from = KeyFrom::Fixed;
                lock.minor = !lock.minor;
            }
            "scale" => lock.scale = Scale::ALL[step(Scale::ALL.iter().position(|&s| s == lock.scale).unwrap_or(0), Scale::ALL.len())],
            "wrong" => {
                let all = [Wrong::Nearest, Wrong::Up, Wrong::Mute];
                lock.wrong = all[step(all.iter().position(|&w| w == lock.wrong).unwrap_or(0), all.len())];
            }
            "white_keys" => lock.white_keys = !lock.white_keys,
            _ => return,
        }
        self.edit_layer(o, |l| l.scale = Some(lock));
        self.harmony.sent.clear();
        let name = self.sel_layer().map(|l| self.lock_label(l)).unwrap_or_default();
        self.message = format!("Scale lock: {name}");
    }

    /// The key and chord for the screen: (song key, key heard, chord), names or empty.
    pub(super) fn harmony_view(&self) -> (String, String, String) {
        let name = |k: Option<Key>| k.map(|k| k.name()).unwrap_or_default();
        let chord = if self.chord_detect { self.held_chord().map(|c| c.name()).unwrap_or_default() } else { String::new() };
        (name(self.song_key()), name(self.heard_key()), chord)
    }
}
