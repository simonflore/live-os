// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A library to choose a set from: whole setlists, song groups and single songs. A source that has one (a
//! `library` extension) lists what it holds; the screen shows the lists and loads a pick with `sync`, passing
//! the item's `id` as `wanted`. So an item's id is whatever the source's `fetch` understands as `wanted`.

use crate::source::{Source, SourceError};

/// `wanted` for the next upcoming set, whatever is cached: a library's source must take it (the screen's AUTO).
pub const WANT_UPCOMING: &str = "upcoming:";

/// The three shelves of a library, in the order the screen shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shelf {
    Setlists,
    Groups,
    Songs,
}

impl Shelf {
    pub const ALL: [Shelf; 3] = [Shelf::Setlists, Shelf::Groups, Shelf::Songs];

    pub fn index(self) -> usize {
        match self {
            Shelf::Setlists => 0,
            Shelf::Groups => 1,
            Shelf::Songs => 2,
        }
    }

    pub fn from_index(i: usize) -> Option<Shelf> {
        Shelf::ALL.get(i).copied()
    }

    /// The shelf's word in the extension contract (`list setlists`).
    pub fn word(self) -> &'static str {
        match self {
            Shelf::Setlists => "setlists",
            Shelf::Groups => "groups",
            Shelf::Songs => "songs",
        }
    }

    pub fn from_word(w: &str) -> Option<Shelf> {
        Shelf::ALL.into_iter().find(|s| s.word() == w)
    }
}

/// One thing on a shelf.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    /// Passed to `Source::fetch` as `wanted` to load it.
    pub id: String,
    pub name: String,
    /// One short line under the name: a date, an artist, "Medley · 9".
    #[serde(default)]
    pub info: String,
}

/// A source with a library. Listing is read-only and may go to the network: call it off the UI thread.
pub trait Library: Source {
    /// The shelf's items, in the order to show them. `today` is "YYYY-MM-DD".
    fn list(&self, shelf: Shelf, today: &str) -> Result<Vec<Item>, SourceError>;
}

impl<L: Library + ?Sized> Library for Box<L> {
    fn list(&self, shelf: Shelf, today: &str) -> Result<Vec<Item>, SourceError> {
        (**self).list(shelf, today)
    }
}

impl<L: Library + ?Sized> Library for &L {
    fn list(&self, shelf: Shelf, today: &str) -> Result<Vec<Item>, SourceError> {
        (**self).list(shelf, today)
    }
}

/// A title as a record shop files it: "The", "De", "Het" and "A" in front moved out of the way, lowercase.
pub fn filing_name(title: &str) -> String {
    let lower = title.trim().to_lowercase();
    ["the ", "de ", "het ", "a "]
        .iter()
        .find_map(|p| lower.strip_prefix(p))
        .unwrap_or(&lower)
        .trim_start()
        .to_string()
}

/// The first letter a title files under, for an A to Z strip: an uppercase ASCII letter, '#' for anything else.
pub fn filing_letter(title: &str) -> char {
    match filing_name(title).chars().next() {
        Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase(),
        _ => '#',
    }
}
