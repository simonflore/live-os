// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! "Get plugins": the Open MPC catalog (`rig::catalog`) on the screen, a page of cards at a time:
//! Discover, Installed and Updates, a details page per plugin, and what is installing or being
//! removed now. The same store answers the web page (`web.rs`).

use rig::catalog::{self, Entry};
use std::collections::HashMap;
use std::path::Path;

pub const PER_PAGE: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Instruments,
    Effects,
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
    /// Install all: the plugins still to install after the one busy now, in order.
    pub queue: Vec<String>,
}

/// How a card shows a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Get,
    Installed,
    Installing,
    Failed,
    Update,
    Removing,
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
            .collect::<Vec<_>>();
        // For stage: in the list's order (pianos first, then synths, then effects).
        if self.tab == Tab::Stage {
            v.sort_by_key(|e| catalog::RECOMMENDED.iter().position(|id| *id == e.id));
        }
        v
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
        let mut missing = self.stage_missing();
        missing.retain(|id| self.busy.as_ref().is_none_or(|(b, _)| b != id) && !self.queue.contains(id));
        if missing.is_empty() {
            return None;
        }
        // Another plugin is working: all of them wait behind it.
        if self.busy.is_some() {
            self.queue.extend(missing);
            return None;
        }
        let first = missing.remove(0);
        self.queue.extend(missing);
        Some(first)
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
}
