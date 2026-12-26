// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! "Get sounds": the sound library's catalogs (`live_kit::library`) on the screen, a page of cards
//! at a time, like Get plugins (`store.rs`): Discover (every kit the catalogs name, by category
//! or words), My sounds (the kits in the library, with what they take on disk), a kit to hear
//! before it is got, gets one at a time with the rest queued behind it, and Remove that asks
//! once. Ours (2026-12-20).

use live_kit::catalog::CatalogKit;
use live_kit::library::Installed;
use std::collections::HashMap;
use std::time::Instant;

pub use crate::store::{free_text, mb_text, CATALOG_FRESH, PER_PAGE};
use crate::store::words_match;

/// Categories in the order the filter steps through them; others a catalog brings come after.
pub const CATEGORIES: [&str; 9] = ["Keys", "Organ", "Strings", "Brass", "Winds", "Mallets", "Plucked", "Pad", "Percussion"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Discover,
    Mine,
}

/// How a card shows a kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Get = 0,
    Installed = 1,
    Getting = 2,
    Failed = 3,
    Queued = 4,
    Removing = 5,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// The catalog key, or `my:<kind>/<name>` for a kit in the library no catalog names.
    pub id: String,
    pub name: String,
    /// "KEYS · C1-C7": category and range.
    pub kind: String,
    /// "66 notes · CC0 · VCSL".
    pub detail: String,
    /// "68 MB".
    pub size: String,
    pub state: State,
    /// 0..1 while it is being got.
    pub progress: f32,
    pub can_hear: bool,
    pub hearing: bool,
    /// Remove asked "sure?" on this card.
    pub confirm: bool,
    /// Plays in Live Piano rather than Live Sampler.
    pub piano: bool,
}

#[derive(Debug, Default)]
pub struct Sounds {
    pub kits: Vec<CatalogKit>,
    /// The library's kits (`refresh_installed`).
    pub installed: Vec<Installed>,
    pub tab: Tab,
    /// The category shown; "" every one. By name, so a new catalog can't shift it.
    pub category: String,
    pub query: String,
    pub page: usize,
    pub loading: bool,
    pub fetched: Option<Instant>,
    /// The kit being got now and how far (0..1).
    pub busy: Option<(String, f32)>,
    /// The kit being removed now.
    pub removing: Option<String>,
    pub queue: Vec<String>,
    pub failed: HashMap<String, String>,
    pub status: String,
    pub free: Option<u64>,
    /// The card whose Remove asked "sure?".
    pub confirm: Option<String>,
    /// The kit whose preview is playing (or being fetched to play).
    pub hearing: Option<String>,
}

/// Whether `k` holds every word of `query` in its name, category, tags, source or range.
pub fn matches(k: &CatalogKit, query: &str) -> bool {
    words_match(&format!("{} {} {} {} {}", k.name, k.category, k.tags.join(" "), k.source, k.range), query)
}

/// "CC0-1.0" → "CC0", "CC-BY-4.0" → "CC BY 4.0": short enough for a card.
pub fn licence_short(l: &str) -> String {
    match l {
        "CC0-1.0" => "CC0".into(),
        "" => String::new(),
        _ => l.replace('-', " "),
    }
}

impl Sounds {
    pub fn wants_catalog(&self, now: Instant) -> bool {
        if self.loading {
            return false;
        }
        if self.kits.is_empty() {
            return true;
        }
        let old = self.fetched.is_none_or(|t| now.saturating_duration_since(t) >= CATALOG_FRESH);
        old && self.busy.is_none() && self.queue.is_empty()
    }

    /// The categories the catalogs hold, in `CATEGORIES` order, then any others by name.
    pub fn categories(&self) -> Vec<String> {
        let mut out: Vec<String> = CATEGORIES.iter().filter(|c| self.kits.iter().any(|k| k.category == **c)).map(|c| c.to_string()).collect();
        let mut more: Vec<String> = self.kits.iter().map(|k| k.category.clone()).filter(|c| !c.is_empty() && !CATEGORIES.contains(&c.as_str())).collect();
        more.sort();
        more.dedup();
        out.extend(more);
        out
    }

    pub fn category_label(&self) -> String {
        if self.category.is_empty() { "All sounds".into() } else { self.category.clone() }
    }

    /// The next category, after the last one every category again.
    pub fn next_category(&mut self) {
        let cats = self.categories();
        let at = cats.iter().position(|c| *c == self.category);
        self.category = match at {
            Some(i) => cats.get(i + 1).cloned().unwrap_or_default(),
            None if self.category.is_empty() => cats.first().cloned().unwrap_or_default(),
            None => String::new(),
        };
        self.page = 0;
    }

    fn category_ok(&self, category: &str) -> bool {
        self.category.is_empty() || self.category == category
    }

    /// A new list of kits (a catalog fetched): the page stays in range.
    /// A kit being got or waiting stays until it is done, even when the new list drops it.
    pub fn set_kits(&mut self, mut kits: Vec<CatalogKit>) {
        let keep: Vec<CatalogKit> = self
            .kits
            .iter()
            .filter(|k| self.busy.as_ref().is_some_and(|(b, _)| b == k.key()) || self.queue.iter().any(|q| q == k.key()))
            .filter(|k| !kits.iter().any(|n| n.key() == k.key()))
            .cloned()
            .collect();
        kits.extend(keep);
        self.kits = kits;
        if !self.category.is_empty() && !self.kits.iter().any(|k| k.category == self.category) {
            self.category.clear();
        }
        let pages = self.pages();
        self.page = self.page.min(pages - 1);
    }

    pub fn kit(&self, id: &str) -> Option<&CatalogKit> {
        self.kits.iter().find(|k| k.key() == id)
    }

    /// The library kit a catalog kit is installed as.
    pub fn installed_of(&self, k: &CatalogKit) -> Option<&Installed> {
        let file = live_kit::catalog::file_name(&k.name);
        self.installed.iter().find(|i| i.kind == k.plays_in() && i.name == file)
    }

    /// A library kit no catalog names, by its card id.
    fn local(&self, id: &str) -> Option<&Installed> {
        let rest = id.strip_prefix("my:")?;
        let (kind, name) = rest.split_once('/')?;
        self.installed.iter().find(|i| i.kind == kind && i.name == name)
    }

    pub fn state(&self, id: &str, installed: bool) -> State {
        match () {
            _ if self.busy.as_ref().is_some_and(|(b, _)| b == id) => State::Getting,
            _ if self.removing.as_deref() == Some(id) => State::Removing,
            _ if self.queue.iter().any(|q| q == id) => State::Queued,
            _ if installed => State::Installed,
            _ if self.failed.contains_key(id) => State::Failed,
            _ => State::Get,
        }
    }

    fn kit_card(&self, k: &CatalogKit) -> Card {
        let inst = self.installed_of(k);
        let id = k.key().to_string();
        let mut kind = k.category.to_uppercase();
        if !k.range.is_empty() {
            kind = format!("{kind} · {}", k.range);
        }
        let mut detail = Vec::new();
        if k.samples > 0 {
            detail.push(format!("{} notes", k.samples));
        }
        if k.plays_in() == "piano" {
            detail.push("Live Piano".into());
        }
        let lic = licence_short(&k.licence);
        if !lic.is_empty() {
            detail.push(lic);
        }
        if !k.source.is_empty() {
            detail.push(k.source.clone());
        }
        let size = match inst {
            Some(i) => mb_text(i.bytes),
            None if k.mb > 0.0 => format!("{} download", mb_text((k.mb * 1e6) as u64)),
            None => String::new(),
        };
        Card {
            state: self.state(&id, inst.is_some()),
            progress: self.busy.as_ref().filter(|(b, _)| *b == id).map_or(0.0, |b| b.1),
            can_hear: k.preview.is_some(),
            hearing: self.hearing.as_deref() == Some(id.as_str()),
            confirm: self.confirm.as_deref() == Some(id.as_str()),
            piano: k.plays_in() == "piano",
            id,
            name: k.name.clone(),
            kind,
            detail: detail.join(" · "),
            size,
        }
    }

    fn local_card(&self, i: &Installed) -> Card {
        let id = format!("my:{}/{}", i.kind, i.name);
        let mut detail = vec!["Your own".to_string()];
        if i.kind == "piano" {
            detail.push("Live Piano".into());
        }
        if !i.credit.is_empty() {
            detail.push(i.credit.clone());
        }
        Card {
            state: self.state(&id, true),
            progress: 0.0,
            can_hear: false,
            hearing: false,
            confirm: self.confirm.as_deref() == Some(id.as_str()),
            piano: i.kind == "piano",
            name: i.name.clone(),
            kind: if i.category.is_empty() { "KIT".into() } else { i.category.to_uppercase() },
            detail: detail.join(" · "),
            size: mb_text(i.bytes),
            id,
        }
    }

    /// Every card the tab, category and words show, in order.
    pub fn shown(&self) -> Vec<Card> {
        let kits = self.kits.iter().filter(|k| self.category_ok(&k.category) && matches(k, &self.query));
        match self.tab {
            Tab::Discover => kits.map(|k| self.kit_card(k)).collect(),
            Tab::Mine => {
                let mut v: Vec<Card> = kits.filter(|k| self.installed_of(k).is_some()).map(|k| self.kit_card(k)).collect();
                let named = |i: &Installed| self.kits.iter().any(|k| k.plays_in() == i.kind && live_kit::catalog::file_name(&k.name) == i.name);
                v.extend(
                    self.installed
                        .iter()
                        .filter(|i| !named(i) && self.category_ok(&i.category))
                        .filter(|i| words_match(&format!("{} {}", i.name, i.category), &self.query))
                        .map(|i| self.local_card(i)),
                );
                v.sort_by_key(|c| c.name.to_lowercase());
                v
            }
        }
    }

    pub fn pages(&self) -> usize {
        self.shown().len().div_ceil(PER_PAGE).max(1)
    }

    pub fn cards(&self) -> Vec<Card> {
        self.shown().into_iter().skip(self.page * PER_PAGE).take(PER_PAGE).collect()
    }

    pub fn turn(&mut self, delta: i32) {
        self.page = (self.page as i32 + delta).clamp(0, self.pages() as i32 - 1) as usize;
        self.confirm = None;
    }

    pub fn set_tab(&mut self, t: Tab) {
        self.tab = t;
        self.page = 0;
        self.confirm = None;
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
        self.page = 0;
    }

    /// The kits in the library and the bytes they take.
    pub fn library_bytes(&self) -> u64 {
        self.installed.iter().map(|i| i.bytes).sum()
    }

    /// Get tapped: returns the kit to start now, or None when it waits behind the one being got
    /// (or is already got, being got or waiting).
    pub fn get_or_queue(&mut self, id: &str) -> Option<String> {
        let k = self.kit(id)?;
        if self.installed_of(k).is_some() || self.busy.as_ref().is_some_and(|(b, _)| b == id) || self.queue.iter().any(|q| q == id) {
            return None;
        }
        if self.busy.is_some() || self.removing.is_some() {
            self.queue.push(id.to_string());
            return None;
        }
        Some(id.to_string())
    }

    /// Several at once (First setup): the first to start now, the rest wait behind it.
    pub fn get_all(&mut self, ids: Vec<String>) -> Option<String> {
        let mut first = None;
        for id in ids {
            match self.get_or_queue(&id) {
                Some(id) if first.is_none() => first = Some(id),
                Some(id) => self.queue.push(id),
                None => {}
            }
        }
        first
    }

    /// The next queued kit once the one before is done.
    pub fn next_queued(&mut self) -> Option<String> {
        while !self.queue.is_empty() {
            let id = self.queue.remove(0);
            if self.kit(&id).is_some_and(|k| self.installed_of(k).is_none()) {
                return Some(id);
            }
        }
        None
    }

    /// A queued kit tapped again: it leaves the queue.
    pub fn unqueue(&mut self, id: &str) -> bool {
        let n = self.queue.len();
        self.queue.retain(|q| q != id);
        self.queue.len() != n
    }

    /// Remove tapped: the first tap asks, the second returns (kind, file name) to remove.
    pub fn remove_ask(&mut self, id: &str) -> Option<(String, String)> {
        if self.confirm.as_deref() != Some(id) {
            self.confirm = Some(id.to_string());
            return None;
        }
        self.confirm = None;
        if self.busy.is_some() || self.removing.is_some() {
            self.status = "Wait until the kit being got is done".into();
            return None;
        }
        let (kind, name) = match self.kit(id) {
            Some(k) => {
                let i = self.installed_of(k)?;
                (i.kind.clone(), i.name.clone())
            }
            None => {
                let i = self.local(id)?;
                (i.kind.clone(), i.name.clone())
            }
        };
        self.removing = Some(id.to_string());
        Some((kind, name))
    }

    /// The name a card shows, for status lines.
    pub fn name_of(&self, id: &str) -> String {
        self.kit(id).map(|k| k.name.clone()).or_else(|| self.local(id).map(|i| i.name.clone())).unwrap_or_else(|| id.to_string())
    }

    /// The line under the title when nothing else is said.
    pub fn summary(&self) -> String {
        if self.loading && self.kits.is_empty() {
            return "Fetching the catalogs…".into();
        }
        let n = self.shown().len();
        let what = match self.tab {
            Tab::Discover if self.query.trim().is_empty() => format!("{n} sounds"),
            Tab::Discover => format!("{n} found"),
            Tab::Mine => format!("{n} in your library, {}", mb_text(self.library_bytes())),
        };
        match self.free {
            Some(f) => format!("{what} · {}", free_text(f)),
            None => what,
        }
    }
}

/// The file a preview is kept as: `<root>/.previews/<hash of id and address>.<ext>`, so two kits
/// never share one and a preview moved to a new address is fetched again.
pub fn preview_path(root: &std::path::Path, k: &CatalogKit) -> Option<std::path::PathBuf> {
    let url = k.preview.as_deref()?;
    let ext = url.rsplit('.').next().filter(|e| e.len() <= 4 && e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("m4a");
    // FNV-1a, 64 bit: stable across builds (std's hasher is not).
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in k.key().bytes().chain([0u8]).chain(url.bytes()) {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    Some(root.join(".previews").join(format!("{h:016x}.{}", ext.to_ascii_lowercase())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn kit(id: &str, name: &str, cat: &str) -> CatalogKit {
        CatalogKit { id: id.into(), name: name.into(), category: cat.into(), licence: "CC0-1.0".into(), source: "VCSL".into(), samples: 12, range: "C2-C6".into(), mb: 20.0, preview: Some(format!("https://x.org/{name}.m4a")), ..Default::default() }
    }

    fn inst(name: &str, kind: &str) -> Installed {
        Installed { name: name.into(), kind: kind.into(), category: "Pad".into(), credit: String::new(), path: PathBuf::from(format!("/x/{name}.lpk")), bytes: 5_000_000 }
    }

    fn sounds() -> Sounds {
        Sounds {
            kits: vec![kit("v/vibes", "Vibes", "Mallets"), kit("v/organ", "Pipe Organ", "Organ"), kit("v/harp", "Harp", "Plucked"), kit("v/other", "Theremin", "Weird")],
            installed: vec![inst("Vibes", "sampler"), inst("My Pad", "sampler")],
            ..Default::default()
        }
    }

    #[test]
    fn categories_follow_the_fixed_order_then_the_rest() {
        let mut s = sounds();
        assert_eq!(s.categories(), vec!["Organ", "Mallets", "Plucked", "Weird"]);
        s.next_category();
        assert_eq!(s.category_label(), "Organ");
        assert_eq!(s.shown().len(), 1);
        for _ in 0..4 {
            s.next_category();
        }
        assert_eq!(s.category_label(), "All sounds");
        assert_eq!(s.shown().len(), 4);
    }

    #[test]
    fn cards_say_what_a_kit_is_and_whether_it_is_got() {
        let s = sounds();
        let c = s.shown();
        let vibes = c.iter().find(|c| c.name == "Vibes").unwrap();
        assert_eq!(vibes.state, State::Installed);
        assert_eq!(vibes.kind, "MALLETS · C2-C6");
        assert_eq!(vibes.detail, "12 notes · CC0 · VCSL");
        assert_eq!(vibes.size, "5 MB");
        let harp = c.iter().find(|c| c.name == "Harp").unwrap();
        assert_eq!((harp.state, harp.size.as_str()), (State::Get, "20 MB download"));
        assert!(harp.can_hear);
    }

    #[test]
    fn my_sounds_holds_catalog_kits_got_and_my_own() {
        let mut s = sounds();
        s.set_tab(Tab::Mine);
        let names: Vec<String> = s.shown().into_iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["My Pad", "Vibes"]);
        assert!(s.summary().starts_with("2 in your library, 10 MB"), "{}", s.summary());
        s.set_query("vib");
        assert_eq!(s.shown().len(), 1);
    }

    #[test]
    fn gets_queue_behind_the_one_being_got() {
        let mut s = sounds();
        assert_eq!(s.get_or_queue("v/vibes"), None, "already got");
        assert_eq!(s.get_all(vec!["v/vibes".into(), "v/harp".into(), "v/organ".into()]).as_deref(), Some("v/harp"));
        assert_eq!(s.queue, vec!["v/organ"], "the rest wait");
        s.queue.clear();
        assert_eq!(s.get_or_queue("v/harp").as_deref(), Some("v/harp"));
        s.busy = Some(("v/harp".into(), 0.3));
        assert_eq!(s.get_or_queue("v/organ"), None);
        assert_eq!(s.get_or_queue("v/organ"), None, "not twice");
        assert_eq!(s.queue, vec!["v/organ"]);
        assert_eq!(s.state("v/organ", false), State::Queued);
        let harp = s.shown().into_iter().find(|c| c.name == "Harp").unwrap();
        assert_eq!((harp.state, harp.progress), (State::Getting, 0.3));
        s.busy = None;
        assert_eq!(s.next_queued().as_deref(), Some("v/organ"));
        assert!(s.next_queued().is_none());
        s.queue.push("v/other".into());
        assert!(s.unqueue("v/other"));
        assert!(s.queue.is_empty());
    }

    #[test]
    fn remove_asks_once() {
        let mut s = sounds();
        assert_eq!(s.remove_ask("v/vibes"), None);
        assert!(s.shown().iter().find(|c| c.name == "Vibes").unwrap().confirm);
        assert_eq!(s.remove_ask("v/vibes"), Some(("sampler".into(), "Vibes".into())));
        assert_eq!(s.removing.as_deref(), Some("v/vibes"));
        s.removing = None;
        s.remove_ask("my:sampler/My Pad");
        assert_eq!(s.remove_ask("my:sampler/My Pad"), Some(("sampler".into(), "My Pad".into())));
        s.removing = None;
        s.remove_ask("v/harp");
        assert_eq!(s.remove_ask("v/harp"), None, "not got: nothing to remove");
    }

    #[test]
    fn previews_are_kept_in_the_previews_folder() {
        let k = kit("vcsl/a-b", "Harp", "Plucked");
        let p = preview_path(std::path::Path::new("/lib"), &k).unwrap();
        assert_eq!(p.parent().unwrap(), std::path::Path::new("/lib/.previews"));
        assert!(p.to_string_lossy().ends_with(".m4a"));
        let other = kit("vcsl/a_b", "Harp", "Plucked");
        assert_ne!(preview_path(std::path::Path::new("/lib"), &other).unwrap(), p, "keys that clean up alike still differ");
    }
}
