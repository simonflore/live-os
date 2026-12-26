// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The preset sheet's list: one tab (steps or sounds), filtered by source and letter, one page at
//! a time. Ours (2026-12-08, updated 2026-12-21): source pills narrow Factory / Mine / Imported,
//! an A to Z strip narrows further, and pages keep 16 cards on screen without runaway scrolling.

use rig::library::Source;
use rig::proto::PresetView;
use setlist::filing_letter;

/// Cards on one page: four columns, four rows.
pub const PAGE: usize = 16;

#[derive(Debug, Default, PartialEq)]
pub struct Sheet {
    /// Source pills that apply to this tab: All first (when more than one source exists), then
    /// each source with at least one preset, with its count.
    pub sources: Vec<(Source, usize)>,
    /// The letters some preset of the tab + source files under, in order ('#' first).
    pub letters: Vec<char>,
    /// This page's presets.
    pub shown: Vec<PresetView>,
    pub pages: usize,
    /// The page shown, kept inside 0..pages.
    pub page: usize,
    /// Total matching presets for this tab + source + letter.
    pub total: usize,
}

pub fn kind_of(tab: i32) -> &'static str {
    if tab == 0 { "step" } else { "sound" }
}

fn filtered<'a>(lib: &'a [PresetView], tab: i32, source: Source, letter: Option<char>) -> Vec<&'a PresetView> {
    let kind = kind_of(tab);
    let mut picked: Vec<&PresetView> = lib
        .iter()
        .filter(|p| p.kind == kind && source.matches(&p.tags, &p.from))
        .filter(|p| letter.map_or(true, |l| filing_letter(&p.name) == l))
        .collect();
    picked.sort_by_key(|p| p.name.to_lowercase());
    picked
}

pub fn sheet(lib: &[PresetView], tab: i32, source: Source, letter: Option<char>, page: usize) -> Sheet {
    let kind = kind_of(tab);
    let of_kind: Vec<&PresetView> = lib.iter().filter(|p| p.kind == kind).collect();
    let mut sources: Vec<(Source, usize)> = Vec::new();
    let non_all: Vec<(Source, usize)> = [Source::Factory, Source::Mine, Source::Imported]
        .into_iter()
        .map(|s| (s, of_kind.iter().filter(|p| s.matches(&p.tags, &p.from)).count()))
        .filter(|(_, n)| *n > 0)
        .collect();
    if non_all.len() > 1 {
        sources.push((Source::All, of_kind.len()));
    }
    sources.extend(non_all);

    let of_source: Vec<&PresetView> = of_kind.into_iter().filter(|p| source.matches(&p.tags, &p.from)).collect();
    let mut letters: Vec<char> = of_source.iter().map(|p| filing_letter(&p.name)).collect();
    letters.sort();
    letters.dedup();

    let picked = filtered(lib, tab, source, letter);
    let total = picked.len();
    let pages = total.div_ceil(PAGE).max(1);
    let page = page.min(pages - 1);
    let shown = picked.into_iter().skip(page * PAGE).take(PAGE).cloned().collect();
    Sheet { sources, letters, shown, pages, page, total }
}

/// The 0-based page holding `name` in the active tab/source/letter view, if present.
pub fn page_of(lib: &[PresetView], tab: i32, source: Source, letter: Option<char>, name: &str) -> Option<usize> {
    let picked = filtered(lib, tab, source, letter);
    picked.iter().position(|p| p.name.eq_ignore_ascii_case(name)).map(|i| i / PAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pv(kind: &str, name: &str, tags: &[&str]) -> PresetView {
        PresetView { kind: kind.into(), name: name.into(), from: String::new(), sounds: vec![], tags: tags.iter().map(|t| (*t).into()).collect() }
    }

    #[test]
    fn letters_sources_and_pages_split() {
        let mut lib: Vec<PresetView> = (0..40).map(|i| pv("step", &format!("Bass {i:02}"), &["import"])).collect();
        lib.push(pv("step", "Iris", &["factory"]));
        lib.push(pv("step", "80s Brass", &["factory"]));
        lib.push(pv("sound", "Zither", &[]));
        let s = sheet(&lib, 0, Source::All, None, 0);
        assert_eq!(s.sources, vec![(Source::All, 42), (Source::Factory, 2), (Source::Imported, 40)]);
        assert_eq!(s.letters, ['#', 'B', 'I']);
        assert_eq!((s.pages, s.shown.len()), (3, PAGE));
        assert_eq!(s.shown[0].name, "80s Brass");
        // Filter to Factory only
        let f = sheet(&lib, 0, Source::Factory, None, 0);
        assert_eq!(f.total, 2);
        assert_eq!(f.letters, ['#', 'I']);
        assert_eq!(f.pages, 1);
        assert_eq!(page_of(&lib, 0, Source::All, None, "Iris"), Some(2));
        assert_eq!(page_of(&lib, 0, Source::Factory, None, "Iris"), Some(0));
        // the last page holds the rest; a page past the end shows the last one
        let s = sheet(&lib, 0, Source::All, None, 9);
        assert_eq!((s.page, s.shown.len()), (2, 42 - 2 * PAGE));
        let s = sheet(&lib, 0, Source::All, Some('I'), 2);
        assert_eq!((s.page, s.pages), (0, 1));
        assert_eq!(s.shown[0].name, "Iris");
        let s = sheet(&lib, 1, Source::All, None, 0);
        assert_eq!(s.sources, vec![(Source::Mine, 1)]);
        assert_eq!(s.letters, ['Z']);
        assert_eq!(sheet(&[], 0, Source::All, None, 0).pages, 1);
    }
}
