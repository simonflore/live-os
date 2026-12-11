// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Songs added to the set on the MPC during the gig: a Jam, or a song from the library played next.
//! Ours (2026-12-11, the owner: "quickly adding a song during a set, how would you do it?").
//!
//! An extra goes in right after the song playing, so NEXT then goes on to the planned song. The
//! extras are kept beside the cached set (`EXTRAS_FILE`) and put back after every sync, so a
//! re-sync from the band app does not lose them. They belong to one set: placing an extra in
//! another set starts the list again.
//!
//! An extra's `entry_id` starts with `EXTRA_PREFIX`, which is how the screen and the engine tell it
//! from a planned song. A Jam has a `song_id` of its own (`JAM_PREFIX` and the time), so the sounds
//! saved for it are its own.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::cache::{write_atomic, Cache};
use crate::model::{EndRule, Entry, Set, Song};

/// Beside the cached set.
pub const EXTRAS_FILE: &str = "setlist-extras.json";
/// An extra's `entry_id` starts with it.
pub const EXTRA_PREFIX: &str = "extra:";
/// A Jam's `song_id` starts with it.
pub const JAM_PREFIX: &str = "jam-";
/// The set made when there is no real set to add to (the demo, or nothing cached).
pub const ON_THE_FLY_ID: &str = "on-the-fly";

/// One song added on the MPC, and the row it follows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Extra {
    /// The `entry_id` of the row it comes after; None at the very start.
    pub after: Option<String>,
    pub song: Song,
}

/// The songs added to one set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Extras {
    pub setlist_id: String,
    #[serde(default)]
    pub songs: Vec<Extra>,
}

impl Song {
    /// Added on the MPC during the gig, not planned in the set.
    pub fn is_extra(&self) -> bool {
        self.entry_id.starts_with(EXTRA_PREFIX)
    }

    /// A Jam: a blank song made on the MPC.
    pub fn is_jam(&self) -> bool {
        self.song_id.starts_with(JAM_PREFIX)
    }

    /// A blank song to play anything on: no steps, no key or tempo. `stamp` makes its ids its own
    /// ("20261211T194500Z").
    pub fn jam(title: &str, stamp: &str) -> Song {
        Song {
            entry_id: format!("{EXTRA_PREFIX}{JAM_PREFIX}{stamp}"),
            song_id: format!("{JAM_PREFIX}{stamp}"),
            title: title.into(),
            key: None,
            tempo: None,
            meter: None,
            count_in_bars: None,
            end_rule: EndRule::Stop,
            steps: Vec::new(),
            step_sequence: Vec::new(),
            program: None,
            chords: None,
            section_marker: None,
            group: None,
            medley_override: Some(false),
        }
    }

    /// A new song with a name, made on the MPC: a Jam with a title, whose sounds are saved under
    /// the title as a hand-written set would (`file:<title>`), so it is the same song in a set written
    /// on a computer.
    pub fn named(title: &str, stamp: &str) -> Song {
        let mut s = Song::jam(title.trim(), stamp);
        s.song_id = format!("file:{}", crate::file::slug(title));
        s.entry_id = format!("{EXTRA_PREFIX}new-{stamp}");
        s
    }

    /// This song as an extra: an `entry_id` of its own (one song can be added twice), and it
    /// stops at its end, whatever group it came from.
    pub fn into_extra(mut self, stamp: &str) -> Song {
        if !self.is_extra() {
            self.entry_id = format!("{EXTRA_PREFIX}{stamp}:{}", self.entry_id);
        }
        self.group = None;
        self.medley_override = Some(false);
        self
    }
}

impl Set {
    /// Puts `song` right after song `after` (an index among the songs), before any note row that
    /// follows it; at the start when None or past the end. Returns the new song's index.
    pub fn insert_song_after(&mut self, after: Option<usize>, song: Song) -> usize {
        let at = after.and_then(|i| self.song_entry(i)).map_or(0, |e| e + 1);
        self.entries.insert(at, Entry::Song(song));
        self.entries[..at]
            .iter()
            .filter(|e| matches!(e, Entry::Song(_)))
            .count()
    }

    /// The entry index of song `index`.
    fn song_entry(&self, index: usize) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, Entry::Song(_)))
            .nth(index)
            .map(|(i, _)| i)
    }

    fn entry_index(&self, entry_id: &str) -> Option<usize> {
        self.entries.iter().position(|e| match e {
            Entry::Song(s) => s.entry_id == entry_id,
            Entry::Note(n) => n.note_id == entry_id,
        })
    }

    /// "Jam", or "Jam 2", "Jam 3"... when the set has one.
    pub fn next_jam_title(&self) -> String {
        let n = self.songs().filter(|s| s.is_jam()).count();
        if n == 0 {
            "Jam".into()
        } else {
            format!("Jam {}", n + 1)
        }
    }
}

impl Extras {
    /// Where the extras of the set cached at `cache_path` are kept.
    pub fn path_for(cache_path: &Path) -> PathBuf {
        cache_path
            .parent()
            .unwrap_or(Path::new("."))
            .join(EXTRAS_FILE)
    }

    /// The extras at `path`; none when the file is missing or unreadable (they are a convenience:
    /// a damaged file must not stop the set).
    pub fn load(path: &Path) -> Extras {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_atomic(path, &text)
    }

    /// Puts the extras back into a fresh copy of their set, each after the row it followed (at the
    /// end when that row is gone). Extras of another set, or already there, are left out.
    pub fn apply(&self, set: &mut Set) {
        if self.setlist_id != set.setlist_id {
            return;
        }
        for x in &self.songs {
            if set.entry_index(&x.song.entry_id).is_some() {
                continue;
            }
            let at = match &x.after {
                None => 0,
                Some(id) => set.entry_index(id).map_or(set.entries.len(), |i| i + 1),
            };
            set.entries.insert(at, Entry::Song(x.song.clone()));
        }
    }
}

/// Puts back the extras kept beside `cache` into `set` (after a sync).
pub fn apply_beside(cache: &Cache, set: &mut Set) {
    Extras::load(&Extras::path_for(cache.path())).apply(set);
}

/// Adds `song` right after song `after` of `set`, keeps it among the extras and writes the set to
/// the cache. A set with no real source (`real` false: the demo) is replaced by a set of its own
/// first, holding only this song. Returns the song's index in the set.
pub fn add_extra(
    cache: &Cache,
    set: &mut Set,
    real: bool,
    after: Option<usize>,
    song: Song,
    name: &str,
) -> io::Result<usize> {
    if !real {
        *set = Set::empty(name);
        set.setlist_id = ON_THE_FLY_ID.into();
    }
    let path = Extras::path_for(cache.path());
    let mut extras = Extras::load(&path);
    if extras.setlist_id != set.setlist_id {
        extras = Extras {
            setlist_id: set.setlist_id.clone(),
            songs: Vec::new(),
        };
    }
    let after = after.filter(|&i| i < set.songs().count());
    let anchor = after
        .and_then(|i| set.song_entry(i))
        .map(|e| match &set.entries[e] {
            Entry::Song(s) => s.entry_id.clone(),
            Entry::Note(n) => n.note_id.clone(),
        });
    let index = set.insert_song_after(after, song.clone());
    extras.songs.push(Extra {
        after: anchor,
        song,
    });
    extras.save(&path)?;
    cache.save(set)?;
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Note, NoteKind};

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("setlist-extras-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn song(id: &str) -> Song {
        let mut s = Song::jam(id, id);
        s.entry_id = format!("e-{id}");
        s.song_id = id.into();
        s
    }

    fn set() -> Set {
        let mut s = Set::empty("Gig");
        s.setlist_id = "gig".into();
        s.entries = vec![
            Entry::Song(song("a")),
            Entry::Note(Note {
                note_id: "n1".into(),
                text: "Break".into(),
                kind: NoteKind::Break,
                break_seconds: Some(900),
            }),
            Entry::Song(song("b")),
            Entry::Song(song("c")),
        ];
        s
    }

    fn titles(s: &Set) -> Vec<String> {
        s.songs().map(|s| s.title.clone()).collect()
    }

    #[test]
    fn an_extra_comes_right_after_the_song_playing_before_its_break() {
        let mut s = set();
        let i = s.insert_song_after(Some(0), Song::jam("Jam", "t1"));
        assert_eq!(i, 1);
        assert_eq!(titles(&s), ["a", "Jam", "b", "c"]);
        assert!(matches!(&s.entries[1], Entry::Song(x) if x.is_jam() && x.is_extra()));
        assert!(
            matches!(&s.entries[2], Entry::Note(_)),
            "the break stays after it"
        );
    }

    #[test]
    fn the_last_song_played_next_goes_first() {
        let mut s = set();
        s.insert_song_after(Some(2), song("x").into_extra("t1"));
        s.insert_song_after(Some(2), song("y").into_extra("t2"));
        assert_eq!(titles(&s), ["a", "b", "c", "y", "x"]);
    }

    #[test]
    fn extras_survive_a_resync_and_follow_their_song() {
        let dir = tmpdir("resync");
        let cache = Cache::new(dir.join("setlist.json"));
        let mut s = set();
        let i = add_extra(&cache, &mut s, true, Some(1), Song::jam("Jam", "t1"), "x").unwrap();
        assert_eq!(i, 2);
        add_extra(
            &cache,
            &mut s,
            true,
            Some(0),
            song("z").into_extra("t2"),
            "x",
        )
        .unwrap();
        assert_eq!(
            cache.load().unwrap(),
            s,
            "the cache holds the set with its extras"
        );

        // The band app moved c before b.
        let mut fresh = set();
        fresh.entries.swap(2, 3);
        apply_beside(&cache, &mut fresh);
        assert_eq!(titles(&fresh), ["a", "z", "c", "b", "Jam"]);
        // Put back twice is still once.
        apply_beside(&cache, &mut fresh);
        assert_eq!(titles(&fresh).len(), 5);
    }

    #[test]
    fn an_extra_whose_song_is_gone_goes_to_the_end() {
        let dir = tmpdir("gone");
        let cache = Cache::new(dir.join("setlist.json"));
        let mut s = set();
        add_extra(&cache, &mut s, true, Some(0), Song::jam("Jam", "t1"), "x").unwrap();
        let mut fresh = set();
        fresh.entries.remove(0);
        apply_beside(&cache, &mut fresh);
        assert_eq!(titles(&fresh), ["b", "c", "Jam"]);
    }

    #[test]
    fn extras_belong_to_their_set() {
        let dir = tmpdir("theirs");
        let cache = Cache::new(dir.join("setlist.json"));
        let mut s = set();
        add_extra(&cache, &mut s, true, Some(0), Song::jam("Jam", "t1"), "x").unwrap();
        let mut other = set();
        other.setlist_id = "other".into();
        apply_beside(&cache, &mut other);
        assert_eq!(titles(&other), ["a", "b", "c"]);
        // An extra in the other set starts its list again.
        add_extra(&cache, &mut other, true, None, Song::jam("Jam", "t2"), "x").unwrap();
        let kept = Extras::load(&Extras::path_for(cache.path()));
        assert_eq!((kept.setlist_id.as_str(), kept.songs.len()), ("other", 1));
    }

    #[test]
    fn a_jam_without_a_real_set_starts_a_set_of_its_own() {
        let dir = tmpdir("fly");
        let cache = Cache::new(dir.join("setlist.json"));
        let mut demo = set();
        let i = add_extra(
            &cache,
            &mut demo,
            false,
            Some(1),
            Song::jam("Jam", "t1"),
            "Tonight",
        )
        .unwrap();
        assert_eq!(i, 0);
        assert_eq!(titles(&demo), ["Jam"]);
        assert_eq!(
            (demo.setlist_id.as_str(), demo.name.as_str()),
            (ON_THE_FLY_ID, "Tonight")
        );
        assert_eq!(cache.load().unwrap(), demo);
    }

    #[test]
    fn a_named_song_is_keyed_by_its_title_and_is_no_jam() {
        let s = Song::named(" Wonderwall ", "t1");
        assert_eq!((s.title.as_str(), s.song_id.as_str()), ("Wonderwall", "file:wonderwall"));
        assert!(s.is_extra() && !s.is_jam());
    }

    #[test]
    fn jams_are_numbered() {
        let mut s = set();
        assert_eq!(s.next_jam_title(), "Jam");
        s.insert_song_after(Some(0), Song::jam("Jam", "t1"));
        assert_eq!(s.next_jam_title(), "Jam 2");
    }

    #[test]
    fn a_damaged_extras_file_is_no_extras() {
        let dir = tmpdir("damaged");
        let p = dir.join(EXTRAS_FILE);
        std::fs::write(&p, b"{ not json").unwrap();
        assert_eq!(Extras::load(&p), Extras::default());
    }
}
