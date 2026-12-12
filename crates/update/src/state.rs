// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Where updates live on the unit, all under `/storage/mpc-live-os/update` (docs/updates.md):
//!
//! - `download/`   the package while it downloads; removed once unpacked
//! - `staged/`     the verified, unpacked package that Update installs, and `ready.json` (its feed)
//! - `previous/`   the version before the last update (`live-update.sh`), put back when the new one
//!                 doesn't start
//! - `last`        what the last update came to, written by `live-update.sh` (key=value lines)
//! - `auto`        "off" when the player turned automatic checks off
//!
//! The feed is the latest published release's: the release workflow builds with
//! `LIVEOS_UPDATE_FEED` set to its repository's `releases/latest/download/` (as it sets the source
//! address), so a fork's builds follow the fork. `live/update-feed` names another base URL (a test
//! feed; it must still be signed with the built-in key).

use std::path::{Path, PathBuf};

use crate::feed::Manifest;

/// Where this build looks: set at build time by the release workflow. Drafts and pre-releases are
/// never "latest" on GitHub, so publishing a release is what sends it to the units.
pub const BUILT_FEED: Option<&str> = option_env!("LIVEOS_UPDATE_FEED");
/// Where each check is counted (docs/updates.md, "Counting units"): set at build time by the
/// release workflow from the repository variable LIVEOS_PING_URL. None: nothing is counted.
pub const BUILT_PING: Option<&str> = option_env!("LIVEOS_PING_URL");

#[derive(Debug, Clone)]
pub struct Layout {
    pub root: PathBuf,
}

/// What `live-update.sh` wrote about the last update.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Last {
    /// "ok", "rolled-back" (the new version did not start; the previous one runs), "failed" (it
    /// did not install; nothing changed) or "stock" (neither started: the stock app was started).
    pub result: String,
    pub from: String,
    pub to: String,
    /// Seconds since 1970 (the unit's clock).
    pub at: u64,
    pub why: String,
}

impl Last {
    pub fn parse(text: &str) -> Last {
        let mut l = Last::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim() {
                "result" => l.result = v,
                "from" => l.from = v,
                "to" => l.to = v,
                "at" => l.at = v.parse().unwrap_or(0),
                "why" => l.why = v,
                _ => {}
            }
        }
        l
    }

    /// `version` was tried here and did not install or did not start: automatic checks skip it.
    pub fn rolled_back_from(&self, version: &str) -> bool {
        matches!(self.result.as_str(), "rolled-back" | "stock" | "failed") && self.to == version
    }
}

impl Layout {
    pub fn new(root: &Path) -> Layout {
        Layout { root: root.to_path_buf() }
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join("update")
    }

    pub fn download_dir(&self) -> PathBuf {
        self.dir().join("download")
    }

    pub fn staged(&self) -> PathBuf {
        self.dir().join("staged")
    }

    fn ready_file(&self) -> PathBuf {
        self.dir().join("ready.json")
    }

    /// The installed version: `live/VERSION`, written by install.sh. Empty when there is none
    /// (a developer's unit).
    pub fn current(&self) -> String {
        std::fs::read_to_string(self.root.join("live/VERSION")).map(|v| v.trim().to_string()).unwrap_or_default()
    }

    /// The feed's base URL (ending in /), or `None` when this build has none.
    pub fn feed_url(&self) -> Option<String> {
        self.feed_url_or(BUILT_FEED)
    }

    fn feed_url_or(&self, built: Option<&str>) -> Option<String> {
        let custom = std::fs::read_to_string(self.root.join("live/update-feed")).ok().map(|s| s.trim().to_string());
        let mut url = custom.or(built.map(str::to_string)).filter(|s| s.starts_with("https://"))?;
        if !url.ends_with('/') {
            url.push('/');
        }
        Some(url)
    }

    /// The counter's URL, when this build has one (https only).
    pub fn ping_url(&self) -> Option<String> {
        BUILT_PING.filter(|u| u.starts_with("https://")).map(str::to_string)
    }

    /// The random id this unit is counted by: 16 random bytes, made on first use, kept in
    /// `update/ping-id`. Not the crash reports' unit id, and nothing else ever sends it.
    pub fn ping_id(&self) -> Option<String> {
        let f = self.dir().join("ping-id");
        if let Some(id) = std::fs::read_to_string(&f).ok().map(|s| s.trim().to_string()).filter(|s| crate::sig::unhex::<16>(s).is_some()) {
            return Some(id);
        }
        let seed = crate::sig::new_seed().ok()?;
        let id = crate::sig::hex(&seed[..16]);
        std::fs::create_dir_all(self.dir()).ok()?;
        std::fs::write(&f, format!("{id}\n")).ok()?;
        Some(id)
    }

    pub fn auto(&self) -> bool {
        std::fs::read_to_string(self.dir().join("auto")).map(|s| s.trim() != "off").unwrap_or(true)
    }

    pub fn set_auto(&self, on: bool) -> std::io::Result<()> {
        std::fs::create_dir_all(self.dir())?;
        std::fs::write(self.dir().join("auto"), if on { "on\n" } else { "off\n" })
    }

    pub fn last(&self) -> Option<Last> {
        std::fs::read_to_string(self.dir().join("last")).ok().map(|t| Last::parse(&t)).filter(|l| !l.result.is_empty())
    }

    /// The staged package's feed, when the package is there, intact, and is the version it names.
    pub fn ready(&self) -> Option<Manifest> {
        let m: Manifest = serde_json::from_slice(&std::fs::read(self.ready_file()).ok()?).ok()?;
        #[cfg(unix)]
        {
            crate::stage::verify(&self.staged(), &m).ok()?;
            Some(m)
        }
        #[cfg(not(unix))]
        {
            let v = std::fs::read_to_string(self.staged().join("VERSION")).ok()?;
            (v.trim() == m.version && self.staged().join("install.sh").is_file()).then_some(m)
        }
    }

    /// The staged package, if it is still newer than what runs (else it is cleared).
    pub fn pending(&self) -> Option<Manifest> {
        let m = self.ready()?;
        if crate::version::newer(&m.version, &self.current()) {
            Some(m)
        } else {
            self.clear_staged();
            None
        }
    }

    pub(crate) fn mark_ready(&self, m: &Manifest) -> std::io::Result<()> {
        use std::io::Write;
        let tmp = self.dir().join(".ready.json.new");
        let body = serde_json::to_vec_pretty(m).unwrap_or_default();
        let res = (|| -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&body)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, self.ready_file())
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res
    }

    pub fn clear_staged(&self) {
        let _ = std::fs::remove_file(self.ready_file());
        let _ = std::fs::remove_dir_all(self.staged());
        let _ = std::fs::remove_dir_all(self.download_dir());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> Layout {
        let d = std::env::temp_dir().join(format!("update-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("live")).unwrap();
        Layout::new(&d)
    }

    #[test]
    fn last_reads_what_the_script_writes() {
        let l = Last::parse("result=rolled-back\nfrom=0.2.0\nto=0.3.0\nat=1765400000\nwhy=not healthy after 120 s\njunk\n");
        assert_eq!(l, Last { result: "rolled-back".into(), from: "0.2.0".into(), to: "0.3.0".into(), at: 1765400000, why: "not healthy after 120 s".into() });
        assert!(l.rolled_back_from("0.3.0"));
        assert!(!l.rolled_back_from("0.3.1"));
        assert!(!Last::parse("result=ok\nto=0.3.0").rolled_back_from("0.3.0"));
        assert!(Last::parse("result=failed\nto=0.3.0").rolled_back_from("0.3.0"), "a failed install is not offered again by itself");
    }

    #[test]
    fn the_feed_url_is_the_built_one_unless_a_test_feed_is_named() {
        let l = tmp("feed");
        let built = Some("https://example.org/releases/latest/download/");
        assert_eq!(l.feed_url_or(built).as_deref(), built);
        assert_eq!(l.feed_url_or(None), None, "a build without a feed");
        std::fs::write(l.root.join("live/update-feed"), "https://test.example/feed\n").unwrap();
        assert_eq!(l.feed_url_or(built).as_deref(), Some("https://test.example/feed/"));
        std::fs::write(l.root.join("live/update-feed"), "http://plain.example/").unwrap();
        assert_eq!(l.feed_url_or(built), None, "never plain http");
    }

    #[test]
    fn the_ping_id_is_random_and_kept() {
        let l = tmp("ping");
        let id = l.ping_id().unwrap();
        assert_eq!(id.len(), 32);
        assert_eq!(l.ping_id().unwrap(), id);
        assert_ne!(tmp("ping2").ping_id().unwrap(), id);
    }

    #[test]
    fn auto_is_on_until_turned_off() {
        let l = tmp("auto");
        assert!(l.auto());
        l.set_auto(false).unwrap();
        assert!(!l.auto());
        l.set_auto(true).unwrap();
        assert!(l.auto());
    }

    #[cfg(unix)]
    #[test]
    fn a_staged_package_counts_only_while_it_is_newer() {
        let l = tmp("ready");
        std::fs::write(l.root.join("live/VERSION"), "0.2.0\n").unwrap();
        assert_eq!(l.current(), "0.2.0");
        let pkg = crate::stage::tests::package("0.3.0", &[]);
        let m = crate::stage::tests::manifest("0.3.0", &pkg);
        std::fs::create_dir_all(l.dir()).unwrap();
        let p = l.dir().join("p.tar.gz");
        std::fs::write(&p, &pkg).unwrap();
        crate::stage::unpack(&p, &m, &l).unwrap();
        assert_eq!(l.pending(), Some(m.clone()));
        std::fs::write(l.root.join("live/VERSION"), "0.3.0\n").unwrap();
        assert_eq!(l.pending(), None, "installed meanwhile");
        assert!(!l.staged().exists(), "and cleared");
    }

    #[cfg(unix)]
    #[test]
    fn tampered_staged_package_is_refused_by_ready() {
        let l = tmp("tampered");
        std::fs::write(l.root.join("live/VERSION"), "0.2.0\n").unwrap();
        let pkg = crate::stage::tests::package("0.3.0", &[]);
        let m = crate::stage::tests::manifest("0.3.0", &pkg);
        std::fs::create_dir_all(l.dir()).unwrap();
        let p = l.dir().join("p.tar.gz");
        std::fs::write(&p, &pkg).unwrap();
        crate::stage::unpack(&p, &m, &l).unwrap();
        assert_eq!(l.ready(), Some(m));

        // Tamper with install.sh after staging: ready() must reject it.
        std::fs::write(l.staged().join("install.sh"), "#!/bin/sh\necho pwned\n").unwrap();
        assert_eq!(l.ready(), None);
        assert_eq!(l.pending(), None);
    }
}
