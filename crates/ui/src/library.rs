// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The library sheet's state (ui/library.slint): the three shelves as listed by the setlist source's
//! `setlist::Library`, the A to Z filter for songs, and the pick that sticks between syncs.
//!
//! A pick is kept in a small file beside the cached set (`CHOICE_FILE`), so the SYNC button and a reboot read
//! the same setlist, group or song again. AUTO removes it: the set follows the next upcoming setlist.

use std::path::{Path, PathBuf};

use setlist::{filing_letter, Item, Shelf};

use crate::{App, LibItem};

/// The pick, beside the cached set.
pub const CHOICE_FILE: &str = "setlist-choice";

/// Where the pick for the set cached at `cache_path` is kept.
pub fn choice_path(cache_path: &Path) -> PathBuf {
    cache_path.parent().unwrap_or(Path::new(".")).join(CHOICE_FILE)
}

/// The pick, if one was made: the `wanted` to sync with.
pub fn read_choice(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn write_choice(path: &Path, id: &str) -> std::io::Result<()> {
    setlist::write_atomic(path, format!("{id}\n").as_bytes())
}

pub fn clear_choice(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The shelf a set came from, by its id (`group:…`, `song:…`, else a setlist).
pub fn shelf_of(set_id: &str) -> Shelf {
    if set_id.starts_with("group:") {
        Shelf::Groups
    } else if set_id.starts_with("song:") {
        Shelf::Songs
    } else {
        Shelf::Setlists
    }
}

#[derive(Debug, Default)]
pub struct Shelves {
    pub shelf: usize,
    lists: [Option<Vec<Item>>; 3],
    /// Songs only: the letter picked on the strip.
    pub letter: Option<char>,
    /// Shelves being listed now.
    pub loading: [bool; 3],
    pub error: Option<String>,
}

impl Shelves {
    /// Forgets what was listed, so the next look asks the source again.
    pub fn clear(&mut self) {
        self.lists = Default::default();
        self.letter = None;
        self.error = None;
    }

    pub fn shelf(&self) -> Shelf {
        Shelf::from_index(self.shelf).unwrap_or(Shelf::Setlists)
    }

    /// Shows a shelf. True when it must be listed first.
    pub fn show(&mut self, shelf: Shelf) -> bool {
        if self.shelf != shelf.index() {
            self.letter = None;
        }
        self.shelf = shelf.index();
        self.error = None;
        self.lists[shelf.index()].is_none() && !self.loading[shelf.index()]
    }

    pub fn listed(&mut self, shelf: Shelf, got: Result<Vec<Item>, String>) {
        self.loading[shelf.index()] = false;
        match got {
            Ok(items) => self.lists[shelf.index()] = Some(items),
            Err(e) if shelf.index() == self.shelf => self.error = Some(e),
            Err(_) => {}
        }
    }

    /// The letters on the songs strip: those some song files under, in order.
    pub fn letters(&self) -> Vec<char> {
        if self.shelf() != Shelf::Songs {
            return Vec::new();
        }
        let mut v: Vec<char> = self.lists[self.shelf].iter().flatten().map(|i| filing_letter(&i.name)).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// A tap on a letter: show only its songs, or all again.
    pub fn pick_letter(&mut self, l: char) {
        self.letter = if self.letter == Some(l) { None } else { Some(l) };
    }

    /// The items shown, in order.
    pub fn shown(&self) -> Vec<&Item> {
        let letter = self.letter.filter(|_| self.shelf() == Shelf::Songs);
        self.lists[self.shelf]
            .iter()
            .flatten()
            .filter(|i| letter.map_or(true, |l| filing_letter(&i.name) == l))
            .collect()
    }

    /// The `index`th item shown.
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.shown().get(index).copied()
    }
}

/// Copies the shelves into the sheet. `current` is the id of the set playing (`Set::setlist_id`).
pub fn apply(app: &App, sh: &Shelves, current: &str, auto: bool) {
    let items: Vec<LibItem> = sh
        .shown()
        .into_iter()
        .map(|i| LibItem { name: i.name.as_str().into(), info: i.info.as_str().into(), current: i.id == current })
        .collect();
    let letters: Vec<slint::SharedString> = sh.letters().into_iter().map(|c| c.to_string().into()).collect();
    app.set_library_shelf(sh.shelf as i32);
    app.set_library_items(crate::keep(app.get_library_items(), items));
    app.set_library_letters(crate::keep(app.get_library_letters(), letters));
    app.set_library_letter(sh.letter.map(|c| c.to_string()).unwrap_or_default().into());
    app.set_library_loading(sh.loading[sh.shelf]);
    app.set_library_error(sh.error.clone().unwrap_or_default().into());
    app.set_library_auto(auto);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, name: &str) -> Item {
        Item { id: id.into(), name: name.into(), info: String::new() }
    }

    #[test]
    fn a_shelf_is_listed_once_until_cleared() {
        let mut sh = Shelves::default();
        assert!(sh.show(Shelf::Groups));
        sh.loading[1] = true;
        assert!(!sh.show(Shelf::Groups), "already being listed");
        sh.listed(Shelf::Groups, Ok(vec![item("group:g", "G")]));
        assert!(!sh.show(Shelf::Groups));
        assert_eq!(sh.item(0).unwrap().id, "group:g");
        sh.clear();
        assert!(sh.show(Shelf::Groups));
    }

    #[test]
    fn letters_filter_songs_and_a_second_tap_shows_all() {
        let mut sh = Shelves::default();
        sh.show(Shelf::Songs);
        sh.listed(Shelf::Songs, Ok(vec![item("song:1", "99 Luftballons"), item("song:2", "The Final Countdown"), item("song:3", "Freed From Desire"), item("song:4", "Maria")]));
        assert_eq!(sh.letters(), ['#', 'F', 'M']);
        sh.pick_letter('F');
        let ids: Vec<&str> = sh.shown().iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["song:2", "song:3"]);
        assert_eq!(sh.item(1).unwrap().id, "song:3");
        sh.pick_letter('F');
        assert_eq!(sh.shown().len(), 4);
        // another shelf drops the letter
        sh.pick_letter('M');
        sh.show(Shelf::Setlists);
        assert_eq!(sh.letter, None);
        assert!(sh.letters().is_empty());
    }

    #[test]
    fn an_error_shows_only_on_its_own_shelf() {
        let mut sh = Shelves::default();
        sh.show(Shelf::Songs);
        sh.listed(Shelf::Groups, Err("offline".into()));
        assert_eq!(sh.error, None);
        sh.listed(Shelf::Songs, Err("offline".into()));
        assert_eq!(sh.error.as_deref(), Some("offline"));
    }

    #[test]
    fn the_pick_is_kept_beside_the_cached_set() {
        let dir = std::env::temp_dir().join(format!("ui-choice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = choice_path(&dir.join("set.json"));
        assert_eq!(p, dir.join(CHOICE_FILE));
        assert_eq!(read_choice(&p), None);
        write_choice(&p, "group:g-1").unwrap();
        assert_eq!(read_choice(&p).as_deref(), Some("group:g-1"));
        clear_choice(&p).unwrap();
        clear_choice(&p).unwrap();
        assert_eq!(read_choice(&p), None);
    }

    #[test]
    fn shelf_of_a_set_id() {
        assert_eq!(shelf_of("group:g"), Shelf::Groups);
        assert_eq!(shelf_of("song:s"), Shelf::Songs);
        assert_eq!(shelf_of("set-a"), Shelf::Setlists);
    }
}
