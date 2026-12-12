// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Sets kept on the MPC itself, for a player without a setlist app. Ours (2026-12-11: the owner, "first
//! use experience or experience without external setlist manager will become as important").
//!
//! - Each set is a file in `sets/` beside the cached set: `<name>.json`, a `Set` as the cache writes it.
//! - The library's Setlists shelf lists them, newest first, after "All my songs" (every song of every
//!   set, A to Z). A `.txt` or `.json` set in `Live OS Sets/` on a USB stick or card is listed too: a
//!   pick copies it in.
//! - The Songs shelf lists every song of the sets and of the set playing; a pick is played next.
//! - Saving the set playing (`save_set`) writes it under a name; the songs added during the gig
//!   become planned songs of it.
//!
//! Ids: a local set is `local:<file name>`, "All my songs" `local:*`, a song `song:<song_id>`, a set
//! on a drive `drive:<path>`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::cache::{write_atomic, Cache};
use crate::extras::{Extras, EXTRA_PREFIX};
use crate::file::{write_text, FileSource};
use crate::library::{filing_name, Item, Library, Shelf};
use crate::model::{Entry, Set, Song};
use crate::source::{Source, SourceError};

/// Beside the cached set.
pub const SETS_DIR: &str = "sets";
/// The folder on a USB stick or card that sets are exported to and imported from.
pub const DRIVE_DIR: &str = "Live OS Sets";
/// The id of "All my songs".
pub const ALL_SONGS: &str = "local:*";

/// The sets on the MPC and the drives plugged in.
#[derive(Debug, Clone)]
pub struct Local {
    cache: PathBuf,
    drives: Vec<PathBuf>,
}

impl Local {
    /// The sets beside the set cached at `cache`; `drives` are the mounted USB sticks and cards.
    pub fn new(cache: impl Into<PathBuf>, drives: Vec<PathBuf>) -> Local {
        Local { cache: cache.into(), drives }
    }

    pub fn dir(&self) -> PathBuf {
        self.cache.parent().unwrap_or(Path::new(".")).join(SETS_DIR)
    }

    /// The local sets, newest first: (id, set).
    pub fn sets(&self) -> Vec<(String, Set)> {
        let mut v: Vec<(std::time::SystemTime, String, Set)> = std::fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| {
                let p = e.path();
                let set = Cache::new(&p).load().ok()?;
                let when = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                Some((when, format!("local:{}", p.file_name()?.to_string_lossy()), set))
            })
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        v.into_iter().map(|(_, id, s)| (id, s)).collect()
    }

    /// Sets on the drives: `Live OS Sets/*.txt` and `*.json`, by name.
    pub fn drive_sets(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self
            .drives
            .iter()
            .flat_map(|d| std::fs::read_dir(d.join(DRIVE_DIR)).into_iter().flatten().flatten())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "txt" || x == "json"))
            .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
            .collect();
        v.sort();
        v
    }

    /// Every song of the local sets and of the set playing, once each (by `song_id`), A to Z.
    pub fn songs(&self) -> Vec<Song> {
        let mut by_id: BTreeMap<String, Song> = BTreeMap::new();
        let playing = Cache::new(&self.cache).load().ok();
        for set in self.sets().into_iter().map(|(_, s)| s).chain(playing) {
            for s in set.songs() {
                by_id.entry(s.song_id.clone()).or_insert_with(|| planned(s.clone()));
            }
        }
        let mut v: Vec<Song> = by_id.into_values().collect();
        v.sort_by_key(|s| filing_name(&s.title));
        v
    }

    /// Writes `set` as a local set called `name` (one of that name is replaced), with the songs added
    /// during the gig as planned songs, and makes it the set playing: the cache holds it, its extras are
    /// done with. Returns it.
    pub fn save_set(&self, set: &Set, name: &str) -> io::Result<Set> {
        let name = name.trim();
        let name = if name.is_empty() { "My set" } else { name };
        let file = format!("{}.json", file_name(name));
        let mut out = set.clone();
        out.name = name.to_string();
        out.setlist_id = format!("local:{file}");
        for e in out.entries.iter_mut() {
            if let Entry::Song(s) = e {
                *s = planned(s.clone());
            }
        }
        Cache::new(self.dir().join(&file)).save(&out)?;
        let _ = std::fs::remove_file(Extras::path_for(&self.cache));
        Cache::new(&self.cache).save(&out)?;
        Ok(out)
    }

    /// Writes the set as text to `Live OS Sets/<name>.txt` on `drive`. Returns the file.
    pub fn export(set: &Set, drive: &Path) -> io::Result<PathBuf> {
        let p = drive.join(DRIVE_DIR).join(format!("{}.txt", file_name(&set.name)));
        write_atomic(&p, write_text(set).as_bytes())?;
        Ok(p)
    }

    fn all_songs(&self) -> Set {
        let mut set = Set::empty("All my songs");
        set.setlist_id = ALL_SONGS.into();
        set.entries = self.songs().into_iter().map(Entry::Song).collect();
        set
    }
}

/// A song added during the gig, as a planned song of a saved set.
fn planned(mut s: Song) -> Song {
    if let Some(rest) = s.entry_id.strip_prefix(EXTRA_PREFIX) {
        s.entry_id = rest.to_string();
    }
    s
}

/// A name as a file name: no path signs or control characters.
fn file_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let n = n.trim().trim_start_matches('.').to_string();
    if n.is_empty() {
        "Set".into()
    } else {
        n
    }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

fn is_single_name(f: &str) -> bool {
    if f.is_empty() || f.contains('/') || f.contains('\\') || f.contains('\0') {
        return false;
    }
    let mut comps = Path::new(f).components();
    matches!((comps.next(), comps.next()), (Some(std::path::Component::Normal(_)), None))
}

impl Source for Local {
    fn name(&self) -> &str {
        "the MPC"
    }

    /// A local set, "All my songs", one song (to play next), or a set on a drive (copied in first).
    /// Without a pick the set playing stays: there is nothing to fetch.
    fn fetch(&self, wanted: Option<&str>, current: Option<&Set>, _today: &str) -> Result<Set, SourceError> {
        let wanted = wanted.unwrap_or_default();
        if wanted == ALL_SONGS {
            return Ok(self.all_songs());
        }
        if let Some(f) = wanted.strip_prefix("local:") {
            if !is_single_name(f) {
                return Err(format!("invalid local set name: {f}").into());
            }
            return Cache::new(self.dir().join(f)).load().map_err(|e| format!("{f}: {e}").into());
        }
        if let Some(id) = wanted.strip_prefix("song:") {
            let song = self.songs().into_iter().find(|s| s.song_id == id).ok_or("that song is in no set on the MPC")?;
            let mut set = Set::empty(&song.title.clone());
            set.setlist_id = wanted.to_string();
            set.entries.push(Entry::Song(song));
            return Ok(set);
        }
        if let Some(p) = wanted.strip_prefix("drive:") {
            let canon = std::fs::canonicalize(Path::new(p)).map_err(|e| format!("{p}: {e}"))?;
            let allowed = self.drives.iter().filter_map(|d| std::fs::canonicalize(d).ok()).any(|d| canon != d && canon.starts_with(&d));
            if !allowed {
                return Err(format!("{p}: not on a connected drive").into());
            }
            let mut set = FileSource::new(&canon).read().map_err(|e| e.to_string())?;
            // A text without a title is called after its file.
            if set.name.is_empty() || set.name == "Setlist" {
                set.name = canon.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            }
            let name = set.name.clone();
            return self.save_set(&set, &name).map_err(|e| e.to_string().into());
        }
        current.cloned().ok_or_else(|| "no set yet: make one with JAM or NEW, or pick one in the library".into())
    }
}

impl Library for Local {
    fn list(&self, shelf: Shelf, _today: &str) -> Result<Vec<Item>, SourceError> {
        Ok(match shelf {
            Shelf::Setlists => {
                let mut v = vec![Item { id: ALL_SONGS.into(), name: "All my songs".into(), info: plural(self.songs().len(), "song") }];
                v.extend(self.sets().into_iter().map(|(id, s)| Item { id, info: plural(s.songs().count(), "song"), name: s.name }));
                v.extend(self.drive_sets().into_iter().map(|p| Item {
                    id: format!("drive:{}", p.display()),
                    name: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                    info: "On the USB stick or card: a tap copies it in".into(),
                }));
                v
            }
            Shelf::Groups => Vec::new(),
            Shelf::Songs => self
                .songs()
                .into_iter()
                .map(|s| {
                    let info = [s.key.clone(), s.tempo.map(|t| format!("{t}"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                    Item { id: format!("song:{}", s.song_id), name: s.title, info }
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::add_extra;
    use crate::file::parse_text;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("setlist-local-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn titles(s: &Set) -> Vec<String> {
        s.songs().map(|s| s.title.clone()).collect()
    }

    #[test]
    fn a_set_made_on_the_mpc_is_saved_listed_and_read_back() {
        let d = tmpdir("save");
        let cache = d.join("setlist.json");
        let local = Local::new(&cache, Vec::new());
        // Nothing yet: the library has only "All my songs", empty.
        let shelf = local.list(Shelf::Setlists, "2026-12-11").unwrap();
        assert_eq!((shelf.len(), shelf[0].info.as_str()), (1, "0 songs"));

        let mut set = Set::empty("No set yet");
        add_extra(&Cache::new(&cache), &mut set, false, None, Song::jam("Jam", "t1"), "On the fly").unwrap();
        add_extra(&Cache::new(&cache), &mut set, true, Some(0), Song::jam("Wonderwall", "t2"), "x").unwrap();
        let saved = local.save_set(&set, "Friday").unwrap();
        assert_eq!((saved.name.as_str(), saved.setlist_id.as_str()), ("Friday", "local:Friday.json"));
        assert!(saved.songs().all(|s| !s.is_extra()), "added songs are planned songs of the saved set");
        assert_eq!(Cache::new(&cache).load().unwrap(), saved, "it is the set playing");
        assert!(!Extras::path_for(&cache).exists(), "its extras are done with");

        let shelf = local.list(Shelf::Setlists, "").unwrap();
        assert_eq!(shelf.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["All my songs", "Friday"]);
        assert_eq!(local.fetch(Some("local:Friday.json"), None, "").unwrap(), saved);
        let songs = local.list(Shelf::Songs, "").unwrap();
        assert_eq!(songs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Jam", "Wonderwall"]);
        let one = local.fetch(Some(&songs[1].id), None, "").unwrap();
        assert_eq!(titles(&one), ["Wonderwall"]);
        assert!(one.song(0).unwrap().is_jam(), "the same song, so its sounds come with it");
    }

    #[test]
    fn without_a_pick_the_set_playing_stays() {
        let d = tmpdir("stay");
        let local = Local::new(d.join("setlist.json"), Vec::new());
        assert!(local.fetch(None, None, "").is_err());
        let s = Set::empty("x");
        assert_eq!(local.fetch(None, Some(&s), "").unwrap(), s);
    }

    #[test]
    fn a_set_exported_as_text_comes_back_with_the_same_songs() {
        let d = tmpdir("export");
        let text = "title: Wedding\n== SET 1\nOpening | key=C#m | bpm=128\n    Intro\n    Verse | pc=5\n    Intro\n! Break | 15\n<< 90s | bundle\nOne | meter=6/8\nTwo | end=advance\n>>\n> Speech\n";
        let mut set = parse_text(text).unwrap();
        set.entries.push(Entry::Song(Song::jam("Jam", "t1")));
        let p = Local::export(&set, &d).unwrap();
        assert_eq!(p, d.join(DRIVE_DIR).join("Wedding.txt"));
        let back = FileSource::new(&p).read().unwrap();
        assert_eq!(titles(&back), titles(&set));
        let ids = |s: &Set| s.songs().map(|x| (x.song_id.clone(), x.step_sequence.clone(), x.key.clone(), x.tempo)).collect::<Vec<_>>();
        assert_eq!(ids(&back), ids(&set), "songs and steps keep their ids, so their sounds follow");
        assert_eq!(back.entries.len(), set.entries.len(), "the break and the cue too");
        assert!(back.song(2).unwrap().group.is_some());
    }

    #[test]
    fn a_set_on_a_drive_is_listed_and_a_pick_copies_it_in() {
        let d = tmpdir("drive");
        let stick = d.join("stick");
        std::fs::create_dir_all(stick.join(DRIVE_DIR)).unwrap();
        std::fs::write(stick.join(DRIVE_DIR).join("Gig.txt"), "Song A\nSong B | key=E\n").unwrap();
        let local = Local::new(d.join("setlist.json"), vec![stick.clone()]);
        let shelf = local.list(Shelf::Setlists, "").unwrap();
        let item = shelf.iter().find(|i| i.name == "Gig").expect("listed");
        let set = local.fetch(Some(&item.id), None, "").unwrap();
        assert_eq!(titles(&set), ["Song A", "Song B"]);
        assert_eq!(set.setlist_id, "local:Gig.json", "copied in: it no longer needs the stick");
        assert!(local.dir().join("Gig.json").exists());
    }

    #[test]
    fn odd_names_make_safe_file_names() {
        assert_eq!(file_name("Sat 20/12: wedding?"), "Sat 20-12- wedding-");
        assert_eq!(file_name("../.."), "-..");
        assert_eq!(file_name("  "), "Set");
    }

    #[test]
    fn fetch_rejects_local_traversal_and_paths_outside_drives() {
        let d = tmpdir("traversal");
        let stick = d.join("stick");
        std::fs::create_dir_all(stick.join(DRIVE_DIR)).unwrap();
        let outside = d.join("outside.txt");
        std::fs::write(&outside, "Secret Song\n").unwrap();
        let cache = d.join("setlist.json");
        let local = Local::new(&cache, vec![stick.clone()]);
        local.save_set(&Set::empty("Real"), "Real").unwrap();

        // local: traversal attempts must be rejected, even when target is valid JSON.
        for bad in ["local:../setlist.json", "local:..", "local:.", "local:", "local:/etc/passwd", "local:sub/a.json", "local:..\\a.json"] {
            assert!(local.fetch(Some(bad), None, "").is_err(), "accepted {bad:?}");
        }

        // drive: paths outside connected drives (including /etc/passwd and .. escape) must be rejected.
        assert!(local.fetch(Some("drive:/etc/passwd"), None, "").is_err());
        assert!(local.fetch(Some(&format!("drive:{}", outside.display())), None, "").is_err());
        let escaped = stick.join(DRIVE_DIR).join("../../outside.txt");
        assert!(local.fetch(Some(&format!("drive:{}", escaped.display())), None, "").is_err());

        // Symlink inside a drive pointing outside must also be rejected.
        #[cfg(unix)]
        {
            let link = stick.join(DRIVE_DIR).join("Link.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(local.fetch(Some(&format!("drive:{}", link.display())), None, "").is_err());
        }
    }
}
