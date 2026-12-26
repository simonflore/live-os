// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! "Get plugins": the Open MPC catalog (`rig::catalog`) on the screen, a page of cards at a time:
//! Discover, Installed and Updates, a details page per plugin, and what is installing or being
//! removed now. The same store answers the web page (`web.rs`).

use rig::catalog::{self, Entry};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

pub const PER_PAGE: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Instruments,
    Effects,
}

/// The order of the list (not For stage, which keeps its own). Ours (2026-12-16), as Open MPC's
/// Plugin Manager sorts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    /// Most downloaded first (the catalog's order).
    #[default]
    Popular,
    /// Most recently updated first.
    Updated,
    /// A to Z.
    Name,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Popular => Sort::Updated,
            Sort::Updated => Sort::Name,
            Sort::Name => Sort::Popular,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sort::Popular => "Popular",
            Sort::Updated => "Updated",
            Sort::Name => "A to Z",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Discover,
    Installed,
    Updates,
    /// Recommended for stage (`catalog::RECOMMENDED`), with Install all.
    Stage,
}

/// What the plugin being worked on is having done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Install,
    Remove,
}

#[derive(Debug, Default)]
pub struct Store {
    pub entries: Vec<Entry>,
    pub filter: Filter,
    pub tab: Tab,
    pub page: usize,
    /// Fetching the catalog.
    pub loading: bool,
    /// The plugin being installed, updated or removed now (its id).
    pub busy: Option<(String, Job)>,
    /// A line under the title: what went wrong or what just happened.
    pub status: String,
    pub failed: HashMap<String, String>,
    /// Installed catalog plugins: id → version ("" when it says none). `refresh_installed`.
    pub installed: HashMap<String, String>,
    /// The plugin whose details are open, and whether Remove asked "sure?".
    pub open: Option<String>,
    pub confirm_remove: bool,
    /// Install all, Update all, or Install tapped while another was busy: the plugins still to
    /// install after the one busy now, in order.
    pub queue: Vec<String>,
    /// Words the list must hold (name, maker, kind or summary); "" shows all.
    pub query: String,
    pub sort: Sort,
    /// Free space where plugins go, in bytes (None: not known).
    pub free: Option<u64>,
    /// When the catalog last came (`stale`).
    pub fetched: Option<Instant>,
}

/// How long a fetched catalog is shown before Get plugins asks again (a package published since
/// shows up without a restart).
pub const CATALOG_FRESH: Duration = Duration::from_secs(10 * 60);

/// How a card shows a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Get,
    Installed,
    Installing,
    Failed,
    Update,
    Removing,
    /// Waiting behind the plugin being worked on now.
    Queued,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub id: String,
    pub name: String,
    pub maker: String,
    pub detail: String,
    pub state: State,
    pub tested: bool,
    /// "High CPU" (bench FAIL), "Busy CPU" (WARN) or "".
    pub cpu: &'static str,
    pub beta: bool,
}

/// The details page of one plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    pub card: Card,
    /// Facts in one line: kind, version (and the one installed), size, downloads, updated, licence.
    pub facts: String,
    pub summary: String,
    /// The release notes as plain text, cut short.
    pub notes: String,
    pub installed: bool,
    pub confirm_remove: bool,
}

/// A download size: "8 MB", "0.4 MB".
pub fn mb_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb < 1.0 { format!("{:.1} MB", mb.max(0.1)) } else { format!("{mb:.0} MB") }
}

/// Free space for the status line: "77.2 GB free", "850 MB free".
pub fn free_text(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 { format!("{gb:.1} GB free") } else { format!("{:.0} MB free", bytes as f64 / 1e6) }
}

/// Whether `e` holds every word of `query` in its name, maker, kind or summary (any case).
pub fn matches(e: &Entry, query: &str) -> bool {
    words_match(&format!("{} {} {} {}", e.name, e.author, e.kind, e.summary), query)
}

/// Whether `hay` holds every word of `query` (any case).
pub fn words_match(hay: &str, query: &str) -> bool {
    let hay = hay.to_lowercase();
    query.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

pub fn cpu_label(cpu: &str) -> &'static str {
    match cpu {
        "FAIL" => "High CPU",
        "WARN" => "Busy CPU",
        _ => "",
    }
}

/// Markdown release notes as plain lines for the screen, at most `max` characters.
pub fn plain(md: &str, max: usize) -> String {
    // Lines of one paragraph or bullet are joined (markdown wraps them); a blank line or a new
    // bullet starts a new line.
    let mut out = String::new();
    let mut open = false;
    for line in md.lines() {
        let t = line.trim().trim_start_matches('#').trim_start();
        let bullet = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "));
        let t = bullet.map_or(t.to_string(), |rest| format!("• {rest}")).replace("**", "").replace('`', "");
        if t.is_empty() {
            if open {
                out.push_str("\n\n");
            }
            open = false;
            continue;
        }
        if open && bullet.is_none() {
            out.push(' ');
        } else if open {
            out.push('\n');
        }
        out.push_str(&t);
        open = true;
    }
    let out = out.trim().to_string();
    if out.chars().count() > max {
        let cut: String = out.chars().take(max).collect();
        format!("{}…", cut.trim_end())
    } else {
        out
    }
}

impl Store {
    /// The catalog should be fetched (again): none yet, or older than `CATALOG_FRESH` with
    /// nothing being installed or waiting (a new list under a running install could drop its
    /// entry). Not while a fetch is under way.
    pub fn wants_catalog(&self, now: Instant) -> bool {
        if self.loading {
            return false;
        }
        if self.entries.is_empty() {
            return true;
        }
        let old = self.fetched.is_none_or(|t| now.saturating_duration_since(t) >= CATALOG_FRESH);
        old && self.busy.is_none() && self.queue.is_empty()
    }

    /// Reads which catalog plugins are in `plugins`, and their versions.
    pub fn refresh_installed(&mut self, plugins: &Path) {
        self.installed = self.entries.iter().filter_map(|e| catalog::installed_version(e, plugins).map(|v| (e.id.clone(), v))).collect();
    }

    fn has_update(&self, e: &Entry) -> bool {
        self.installed.get(&e.id).is_some_and(|v| catalog::newer(&e.version, v))
    }

    pub fn updates(&self) -> usize {
        self.entries.iter().filter(|e| self.has_update(e)).count()
    }

    pub fn shown(&self) -> Vec<&Entry> {
        let mut v = self
            .entries
            .iter()
            .filter(|e| match self.filter {
                Filter::All => true,
                Filter::Instruments => e.kind == "instrument",
                Filter::Effects => e.kind == "effect",
            })
            .filter(|e| match self.tab {
                Tab::Discover => true,
                Tab::Installed => self.installed.contains_key(&e.id),
                Tab::Updates => self.has_update(e),
                Tab::Stage => catalog::RECOMMENDED.contains(&e.id.as_str()),
            })
            .filter(|e| matches(e, &self.query))
            .collect::<Vec<_>>();
        match (self.tab, self.sort) {
            // For stage: in the list's order (pianos first, then synths, then effects).
            (Tab::Stage, _) => v.sort_by_key(|e| catalog::RECOMMENDED.iter().position(|id| *id == e.id)),
            // The catalog comes most downloaded first.
            (_, Sort::Popular) => {}
            // ISO dates sort as text; a plugin with no date goes last.
            (_, Sort::Updated) => v.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))),
            (_, Sort::Name) => v.sort_by_key(|e| e.name.to_lowercase()),
        }
        v
    }

    /// The installed plugins with a newer version in the catalog.
    pub fn update_ids(&self) -> Vec<String> {
        self.entries.iter().filter(|e| self.has_update(e)).map(|e| e.id.clone()).collect()
    }

    /// Update all: like Install all, for every plugin with an update.
    pub fn update_all(&mut self) -> Option<String> {
        let ids = self.update_ids();
        self.enqueue(ids)
    }

    /// Install tapped while another plugin is being worked on: it waits its turn. Returns the id to
    /// start now when nothing is busy.
    pub fn get_or_queue(&mut self, id: &str) -> Option<String> {
        self.enqueue(vec![id.to_string()])
    }

    /// Several at once (First setup): as `get_or_queue` for each, in order.
    pub fn get_all(&mut self, ids: Vec<String>) -> Option<String> {
        self.enqueue(ids)
    }

    /// Queues `ids` (none twice, not the busy one) and returns the first to start now, when
    /// nothing is being worked on.
    fn enqueue(&mut self, mut ids: Vec<String>) -> Option<String> {
        ids.retain(|id| self.busy.as_ref().is_none_or(|(b, _)| b != id) && !self.queue.contains(id));
        ids.dedup();
        if ids.is_empty() {
            return None;
        }
        if self.busy.is_some() {
            self.queue.extend(ids);
            return None;
        }
        let first = ids.remove(0);
        self.queue.extend(ids);
        Some(first)
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
        self.page = 0;
    }

    pub fn set_sort(&mut self, s: Sort) {
        self.sort = s;
        self.page = 0;
    }

    /// The recommended plugins this MPC can get that aren't installed (or have an update).
    pub fn stage_missing(&self) -> Vec<String> {
        catalog::RECOMMENDED
            .iter()
            .filter_map(|id| self.entry(id))
            .filter(|e| !self.installed.contains_key(&e.id) || self.has_update(e))
            .map(|e| e.id.clone())
            .collect()
    }

    /// Install all: queues every missing recommended plugin and returns the first, to start now
    /// (none while another plugin is being worked on: they all wait behind it).
    pub fn install_all(&mut self) -> Option<String> {
        let missing = self.stage_missing();
        self.enqueue(missing)
    }

    /// The next queued install, once the one before has finished.
    pub fn next_queued(&mut self) -> Option<String> {
        while !self.queue.is_empty() {
            let id = self.queue.remove(0);
            if self.entry(&id).is_some() {
                return Some(id);
            }
        }
        None
    }

    pub fn pages(&self) -> usize {
        self.shown().len().div_ceil(PER_PAGE).max(1)
    }

    pub fn turn(&mut self, delta: i32) {
        self.page = (self.page as i32 + delta).clamp(0, self.pages() as i32 - 1) as usize;
    }

    pub fn set_filter(&mut self, f: Filter) {
        self.filter = f;
        self.page = 0;
    }

    pub fn set_tab(&mut self, t: Tab) {
        self.tab = t;
        self.page = 0;
    }

    pub fn state(&self, e: &Entry) -> State {
        match &self.busy {
            Some((id, Job::Install)) if *id == e.id => State::Installing,
            Some((id, Job::Remove)) if *id == e.id => State::Removing,
            _ if self.queue.contains(&e.id) => State::Queued,
            _ if self.has_update(e) => State::Update,
            _ if self.installed.contains_key(&e.id) => State::Installed,
            _ if self.failed.contains_key(&e.id) => State::Failed,
            _ => State::Get,
        }
    }

    fn card(&self, e: &Entry) -> Card {
        let kind = if e.kind == "effect" { "Effect" } else { "Instrument" };
        let mb = mb_text(e.size);
        let detail = match self.installed.get(&e.id) {
            Some(v) if self.has_update(e) => format!("{kind} · {v} → {} · {mb}", e.version),
            _ => format!("{kind} · {} · {mb}", e.version),
        };
        Card { id: e.id.clone(), name: e.name.clone(), maker: e.author.clone(), detail, state: self.state(e), tested: e.tested, cpu: cpu_label(&e.cpu), beta: e.beta }
    }

    /// The cards of the page.
    pub fn cards(&self) -> Vec<Card> {
        self.shown().into_iter().skip(self.page * PER_PAGE).take(PER_PAGE).map(|e| self.card(e)).collect()
    }

    /// The entries on the page (for their screenshots).
    pub fn page_entries(&self) -> Vec<Entry> {
        self.shown().into_iter().skip(self.page * PER_PAGE).take(PER_PAGE).cloned().collect()
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The open details page.
    pub fn details(&self) -> Option<Details> {
        let e = self.entry(self.open.as_deref()?)?;
        let kind = if e.kind == "effect" { "Effect" } else { "Instrument" };
        let mut facts = vec![kind.to_string()];
        match self.installed.get(&e.id) {
            Some(v) if self.has_update(e) => facts.push(format!("{v} installed, {} new", e.version)),
            Some(v) if !v.is_empty() => facts.push(format!("{v} installed")),
            _ => facts.push(format!("version {}", e.version)),
        }
        facts.push(mb_text(e.size));
        facts.push(format!("{} downloads", e.downloads));
        if !e.updated.is_empty() {
            facts.push(format!("updated {}", e.updated));
        }
        if !e.license.is_empty() {
            facts.push(e.license.clone());
        }
        Some(Details {
            card: self.card(e),
            facts: facts.join(" · "),
            summary: e.summary.clone(),
            notes: plain(&e.notes, 900),
            installed: self.installed.contains_key(&e.id),
            confirm_remove: self.confirm_remove,
        })
    }

    pub fn open_details(&mut self, id: Option<String>) {
        self.open = id;
        self.confirm_remove = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, kind: &str) -> Entry {
        Entry { id: id.into(), name: id.to_uppercase(), kind: kind.into(), target: format!("M - VST - {id}"), version: "1.0".into(), size: 8_000_000, ..Default::default() }
    }

    #[test]
    fn the_catalog_shows_a_page_of_cards_with_what_is_installed() {
        let d = std::env::temp_dir().join(format!("store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("M - VST - i1")).unwrap();
        let mut s = Store { entries: (0..20).map(|i| e(&format!("i{i}"), if i % 2 == 0 { "instrument" } else { "effect" })).collect(), ..Default::default() };
        s.refresh_installed(&d);
        assert_eq!(s.pages(), 3);
        s.busy = Some(("i2".into(), Job::Install));
        s.failed.insert("i3".into(), "no connection".into());
        let c = s.cards();
        assert_eq!(c.len(), PER_PAGE);
        assert_eq!(c.iter().take(4).map(|c| c.state).collect::<Vec<_>>(), [State::Get, State::Installed, State::Installing, State::Failed]);
        assert_eq!(c[0].detail, "Instrument · 1.0 · 8 MB");
        s.turn(5);
        assert_eq!((s.page, s.cards().len()), (2, 2));
        s.set_filter(Filter::Effects);
        assert_eq!((s.page, s.pages(), s.cards()[0].id.as_str()), (0, 2, "i1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_catalog_is_fetched_again_once_old_but_not_under_an_install() {
        // Ours (2026-12-16): a package published while Live OS runs shows up without a restart.
        let now = Instant::now();
        let mut s = Store::default();
        assert!(s.wants_catalog(now), "none yet");
        s.loading = true;
        assert!(!s.wants_catalog(now), "one fetch at a time");
        s.loading = false;
        s.entries = vec![e("a", "instrument")];
        s.fetched = Some(now);
        assert!(!s.wants_catalog(now + Duration::from_secs(60)), "fresh");
        let later = now + CATALOG_FRESH;
        assert!(s.wants_catalog(later), "old");
        s.busy = Some(("a".into(), Job::Install));
        assert!(!s.wants_catalog(later), "not under a running install");
        s.busy = None;
        s.queue = vec!["a".into()];
        assert!(!s.wants_catalog(later), "nor with installs waiting");
    }

    #[test]
    fn installed_and_updates_list_what_is_here_and_what_is_newer() {
        let mut s = Store { entries: vec![e("a", "instrument"), e("b", "effect"), e("c", "effect")], ..Default::default() };
        s.entries[1].version = "2.0".into();
        s.entries[1].cpu = "FAIL".into();
        s.entries[1].tested = true;
        s.installed = HashMap::from([("a".to_string(), "1.0".to_string()), ("b".to_string(), "1.5".to_string())]);
        assert_eq!(s.updates(), 1);
        s.set_tab(Tab::Installed);
        assert_eq!(s.cards().iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        s.set_tab(Tab::Updates);
        let c = s.cards();
        assert_eq!((c.len(), c[0].state, c[0].detail.as_str()), (1, State::Update, "Effect · 1.5 → 2.0 · 8 MB"));
        assert_eq!((c[0].tested, c[0].cpu), (true, "High CPU"));
        s.busy = Some(("b".into(), Job::Remove));
        assert_eq!(s.cards()[0].state, State::Removing);

        s.open_details(Some("b".into()));
        let d = s.details().unwrap();
        assert!(d.installed);
        assert_eq!(d.facts, "Effect · 1.5 installed, 2.0 new · 8 MB · 0 downloads");
    }

    #[test]
    fn release_notes_read_as_plain_text() {
        let md = "**MPC OS 3.10.1 folder format.** Same plugin,\nwrapped here.\n\n\n## Fixes\n- one `thing`\n  that wraps\n* another\n";
        assert_eq!(plain(md, 500), "MPC OS 3.10.1 folder format. Same plugin, wrapped here.\n\nFixes\n• one thing that wraps\n• another");
        assert_eq!(plain("abcdef", 3), "abc…");
    }

    #[test]
    fn for_stage_lists_the_recommended_plugins_in_order_and_install_all_queues_the_missing() {
        let mut s = Store {
            entries: vec![e("tal-noize", "instrument"), e("dragonfly-hall", "effect"), e("frodhes", "instrument"), e("sonix", "instrument")],
            ..Default::default()
        };
        s.installed.insert("sonix".into(), "1.0".into());
        s.set_tab(Tab::Stage);
        let ids: Vec<&str> = s.shown().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["frodhes", "sonix", "dragonfly-hall"], "only recommended ones, pianos first");
        assert_eq!(s.stage_missing(), ["frodhes", "dragonfly-hall"]);
        assert_eq!(s.install_all().as_deref(), Some("frodhes"));
        s.busy = Some(("frodhes".into(), Job::Install));
        assert_eq!(s.install_all(), None, "a second tap queues nothing twice");
        assert_eq!(s.queue, ["dragonfly-hall"]);
        assert_eq!(s.next_queued().as_deref(), Some("dragonfly-hall"));
        assert_eq!(s.next_queued(), None);
        s.installed.insert("frodhes".into(), "1.0".into());
        s.installed.insert("dragonfly-hall".into(), "1.0".into());
        s.busy = None;
        assert!(s.stage_missing().is_empty());
        assert_eq!(s.install_all(), None);
    }

    #[test]
    fn search_and_sort_narrow_and_order_the_list() {
        let mut a = e("alpha", "instrument");
        a.updated = "2026-12-01".into();
        a.summary = "A warm piano".into();
        let mut b = e("bravo", "effect");
        b.updated = "2026-12-15".into();
        b.author = "gmorb".into();
        let c = e("charlie", "effect");
        // The catalog's own order: most downloaded first.
        let mut st = Store { entries: vec![c.clone(), a.clone(), b.clone()], ..Default::default() };
        let ids = |st: &Store| st.shown().iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&st), ["charlie", "alpha", "bravo"]);
        st.set_sort(Sort::Updated);
        assert_eq!(ids(&st), ["bravo", "alpha", "charlie"], "newest first, no date last");
        st.set_sort(Sort::Name);
        assert_eq!(ids(&st), ["alpha", "bravo", "charlie"]);
        st.set_query("PIANO");
        assert_eq!(ids(&st), ["alpha"], "the summary counts, in any case");
        st.set_query("gmorb effect");
        assert_eq!(ids(&st), ["bravo"], "every word must be there");
        st.set_query("  ");
        assert_eq!(ids(&st).len(), 3);
        st.page = 1;
        st.set_query("x");
        assert_eq!(st.page, 0, "a new search starts at the first page");
        assert_eq!(Sort::Popular.next().next().next(), Sort::Popular);
    }

    #[test]
    fn install_while_busy_queues_and_update_all_queues_every_update() {
        let mut st = Store { entries: vec![e("a", "effect"), e("b", "effect"), e("c", "effect")], ..Default::default() };
        assert_eq!(st.get_or_queue("a").as_deref(), Some("a"), "nothing busy: it starts now");
        st.busy = Some(("a".into(), Job::Install));
        assert_eq!(st.get_or_queue("b"), None);
        assert_eq!(st.get_or_queue("b"), None, "not twice");
        assert_eq!(st.get_or_queue("a"), None, "not the busy one");
        assert_eq!(st.queue, ["b"]);
        assert_eq!(st.state(&st.entries[1]), State::Queued);
        assert_eq!(st.next_queued().as_deref(), Some("b"));

        st.busy = None;
        st.installed.insert("a".into(), "0.9".into());
        st.installed.insert("c".into(), "0.5".into());
        st.installed.insert("b".into(), "1.0".into());
        assert_eq!(st.update_ids(), ["a", "c"]);
        assert_eq!(st.update_all().as_deref(), Some("a"));
        assert_eq!(st.queue, ["c"]);
    }

    #[test]
    fn free_space_reads_in_gb_or_mb() {
        assert_eq!(free_text(77_200_000_000), "77.2 GB free");
        assert_eq!(free_text(850_000_000), "850 MB free");
    }
}
