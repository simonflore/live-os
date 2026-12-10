// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The preset sheet's list: one tab (steps or sounds), filtered to a letter, one page at a time.
//! Ours (2026-12-08): with ~370 imported programs a flick ran to the bottom, so the
//! sheet pages instead of scrolling and an A to Z strip narrows it to one letter.

use rig::proto::PresetView;
use setlist::filing_letter;

/// Cards on one page: four columns, four rows.
pub const PAGE: usize = 16;

#[derive(Debug, Default, PartialEq)]
pub struct Sheet {
    /// The letters some preset of the tab files under, in order ('#' first).
    pub letters: Vec<char>,
    /// This page's presets.
    pub shown: Vec<PresetView>,
    pub pages: usize,
    /// The page shown, kept inside 0..pages.
    pub page: usize,
}

pub fn kind_of(tab: i32) -> &'static str {
    if tab == 0 { "step" } else { "sound" }
}

pub fn sheet(lib: &[PresetView], tab: i32, letter: Option<char>, page: usize) -> Sheet {
    let kind = kind_of(tab);
    let all: Vec<&PresetView> = lib.iter().filter(|p| p.kind == kind).collect();
    let mut letters: Vec<char> = all.iter().map(|p| filing_letter(&p.name)).collect();
    letters.sort();
    letters.dedup();
    let mut picked: Vec<&PresetView> = all.into_iter().filter(|p| letter.map_or(true, |l| filing_letter(&p.name) == l)).collect();
    picked.sort_by_key(|p| p.name.to_lowercase());
    let pages = picked.len().div_ceil(PAGE).max(1);
    let page = page.min(pages - 1);
    let shown = picked.into_iter().skip(page * PAGE).take(PAGE).cloned().collect();
    Sheet { letters, shown, pages, page }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pv(kind: &str, name: &str) -> PresetView {
        PresetView { kind: kind.into(), name: name.into(), from: String::new(), sounds: vec![], tags: vec![] }
    }

    #[test]
    fn letters_narrow_and_pages_split() {
        let mut lib: Vec<PresetView> = (0..40).map(|i| pv("step", &format!("Bass {i:02}"))).collect();
        lib.push(pv("step", "Iris"));
        lib.push(pv("step", "80s Brass"));
        lib.push(pv("sound", "Zither"));
        let s = sheet(&lib, 0, None, 0);
        assert_eq!(s.letters, ['#', 'B', 'I']);
        assert_eq!((s.pages, s.shown.len()), (3, PAGE));
        assert_eq!(s.shown[0].name, "80s Brass");
        // the last page holds the rest; a page past the end shows the last one
        let s = sheet(&lib, 0, None, 9);
        assert_eq!((s.page, s.shown.len()), (2, 42 - 2 * PAGE));
        let s = sheet(&lib, 0, Some('I'), 2);
        assert_eq!((s.page, s.pages), (0, 1));
        assert_eq!(s.shown[0].name, "Iris");
        let s = sheet(&lib, 1, None, 0);
        assert_eq!(s.letters, ['Z']);
        assert_eq!(sheet(&[], 0, None, 0).pages, 1);
    }
}
