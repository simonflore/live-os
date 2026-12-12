// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Over-the-air updates (2026-12-11, docs/updates.md).
//!
//! The unit looks at a small signed file, the feed (`update.json` and `update.json.sig`, attached
//! to the latest published release), and when it names a newer version it downloads that release's
//! package, checks it against the feed's sha256 and the package's own SHA256SUMS, and unpacks it
//! into `update/staged`. Nothing more happens until the player presses Update in Settings: then
//! `live-update.sh` (tools/boot) stops Live OS, keeps the installed version in `update/previous`,
//! runs the new package's own `install.sh`, starts Live OS again and waits for superd to say the
//! new version is healthy; if it doesn't, the previous version goes back.
//!
//! This crate is the part before the button: checking, downloading, verifying and staging. It
//! never touches `live/` and never stops or starts anything.

pub mod feed;
pub mod key;
pub mod net;
pub mod sig;
// Unpacking sets Unix file modes: the unit's side only (the installer for Mac and Windows uses
// the feed, the signature and the download).
#[cfg(unix)]
pub mod stage;
pub mod state;
pub mod version;

pub use feed::Manifest;
pub use state::Layout;

/// What one look at the feed came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The feed names this version or an older one.
    UpToDate { latest: String },
    /// The feed's version failed to start here before; a check by hand stages it anyway.
    Skipped { version: String },
    /// Downloaded, verified and unpacked: Update installs it.
    Ready(Manifest),
}

/// The network, so tests can stand in for it.
pub trait Fetch {
    /// At most `max` bytes from `url`.
    fn get(&mut self, url: &str, max: u64) -> Result<Vec<u8>, String>;
    /// The package to `dest`, checked against the manifest (`net::download`).
    fn download(&mut self, m: &Manifest, dest: &std::path::Path, progress: &mut dyn FnMut(u8)) -> Result<(), String>;
    /// Counts one check (best effort).
    fn ping(&mut self, url: &str);
}

/// The real network.
pub struct Net;

impl Fetch for Net {
    fn get(&mut self, url: &str, max: u64) -> Result<Vec<u8>, String> {
        net::get(url, max)
    }
    fn download(&mut self, m: &Manifest, dest: &std::path::Path, progress: &mut dyn FnMut(u8)) -> Result<(), String> {
        net::download(m, dest, progress)
    }
    fn ping(&mut self, url: &str) {
        net::ping(url)
    }
}

#[cfg(unix)]
/// Looks at the feed and, when it names a newer version, downloads and stages it. `progress`
/// gets the downloaded share (0..=100). `by_hand`: the player pressed Check, so a version that
/// failed here before is fetched again.
pub fn check(layout: &Layout, current: &str, public_key: &[u8; 32], by_hand: bool, net: &mut dyn Fetch, progress: &mut dyn FnMut(u8)) -> Result<Outcome, String> {
    let base = layout.feed_url().ok_or("this build has no update address")?;
    // Counted only while automatic checks are on: a player who turned them off sends nothing
    // but the looks they ask for (help/updates.md).
    if layout.auto() {
        if let Some(p) = layout.ping_url() {
            if let Some(id) = layout.ping_id() {
                net.ping(&net::ping_url(&p, current, &id));
            }
        }
    }
    let body = net.get(&format!("{base}update.json"), feed::MAX_FEED)?;
    let signature = net.get(&format!("{base}update.json.sig"), 1024)?;
    let manifest = feed::verified(&body, &signature, public_key)?;
    if !version::newer(&manifest.version, current) {
        layout.clear_staged();
        return Ok(Outcome::UpToDate { latest: manifest.version });
    }
    if !by_hand && layout.last().is_some_and(|l| l.rolled_back_from(&manifest.version)) {
        return Ok(Outcome::Skipped { version: manifest.version });
    }
    if layout.ready().as_ref() == Some(&manifest) {
        return Ok(Outcome::Ready(manifest));
    }
    let _ = std::fs::remove_dir_all(layout.download_dir());
    let file = layout.download_dir().join(&manifest.file);
    if let Err(e) = net.download(&manifest, &file, progress) {
        let _ = std::fs::remove_dir_all(layout.download_dir());
        return Err(e);
    }
    let staged = stage::unpack(&file, &manifest, layout);
    let _ = std::fs::remove_dir_all(layout.download_dir());
    staged?;
    Ok(Outcome::Ready(manifest))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::Path;

    const SEED: [u8; 32] = [9; 32];

    /// A feed and a package served from memory, counting downloads.
    struct Fake {
        feed: Vec<u8>,
        sig: Vec<u8>,
        pkg: Vec<u8>,
        downloads: usize,
        online: bool,
        fail_download: bool,
    }

    impl Fake {
        fn new(version: &str) -> Fake {
            let pkg = stage::tests::package(version, &[]);
            let m = stage::tests::manifest(version, &pkg);
            let feed = serde_json::to_vec(&m).unwrap();
            let sig = sig::sign(&SEED, &feed).into_bytes();
            Fake { feed, sig, pkg, downloads: 0, online: true, fail_download: false }
        }
    }

    impl Fetch for Fake {
        fn get(&mut self, url: &str, _max: u64) -> Result<Vec<u8>, String> {
            if !self.online {
                return Err("no connection".into());
            }
            Ok(if url.ends_with(".sig") { self.sig.clone() } else { self.feed.clone() })
        }
        fn download(&mut self, m: &Manifest, dest: &Path, progress: &mut dyn FnMut(u8)) -> Result<(), String> {
            self.downloads += 1;
            if self.fail_download {
                return Err("download broke off".into());
            }
            net::save(&self.pkg[..], m, dest, progress)
        }
        fn ping(&mut self, _url: &str) {}
    }

    fn layout(name: &str) -> Layout {
        let d = std::env::temp_dir().join(format!("update-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("live")).unwrap();
        std::fs::write(d.join("live/update-feed"), "https://feed.test/\n").unwrap();
        Layout::new(&d)
    }

    fn key() -> [u8; 32] {
        sig::unhex(&sig::public_key(&SEED)).unwrap()
    }

    #[test]
    fn a_newer_release_is_downloaded_once_and_staged() {
        let l = layout("newer");
        let mut f = Fake::new("0.3.0");
        let r = check(&l, "0.2.0", &key(), false, &mut f, &mut |_| {}).unwrap();
        assert!(matches!(r, Outcome::Ready(ref m) if m.version == "0.3.0"));
        assert_eq!(l.ready().map(|m| m.version), Some("0.3.0".into()));
        assert!(!l.download_dir().exists(), "the download goes once unpacked");
        // The next look finds it staged already.
        assert!(matches!(check(&l, "0.2.0", &key(), false, &mut f, &mut |_| {}).unwrap(), Outcome::Ready(_)));
        assert_eq!(f.downloads, 1);
    }

    #[test]
    fn the_same_or_an_older_release_is_up_to_date() {
        let l = layout("same");
        for current in ["0.3.0", "0.4.0"] {
            let r = check(&l, current, &key(), false, &mut Fake::new("0.3.0"), &mut |_| {}).unwrap();
            assert_eq!(r, Outcome::UpToDate { latest: "0.3.0".into() });
        }
    }

    #[test]
    fn a_feed_signed_with_another_key_downloads_nothing() {
        let l = layout("key");
        let mut f = Fake::new("0.3.0");
        f.sig = sig::sign(&[1; 32], &f.feed).into_bytes();
        assert!(check(&l, "0.2.0", &key(), true, &mut f, &mut |_| {}).is_err());
        assert_eq!(f.downloads, 0);
        assert!(l.ready().is_none());
    }

    #[test]
    fn a_version_that_did_not_start_is_only_fetched_again_by_hand() {
        let l = layout("skip");
        std::fs::create_dir_all(l.dir()).unwrap();
        std::fs::write(l.dir().join("last"), "result=rolled-back\nfrom=0.2.0\nto=0.3.0\n").unwrap();
        let mut f = Fake::new("0.3.0");
        assert_eq!(check(&l, "0.2.0", &key(), false, &mut f, &mut |_| {}).unwrap(), Outcome::Skipped { version: "0.3.0".into() });
        assert_eq!(f.downloads, 0);
        assert!(matches!(check(&l, "0.2.0", &key(), true, &mut f, &mut |_| {}).unwrap(), Outcome::Ready(_)));
        // A newer fix is fetched as usual.
        assert!(matches!(check(&l, "0.2.0", &key(), false, &mut Fake::new("0.3.1"), &mut |_| {}).unwrap(), Outcome::Ready(_)));
    }

    #[test]
    fn offline_is_an_error_and_keeps_what_is_staged() {
        let l = layout("offline");
        let mut f = Fake::new("0.3.0");
        check(&l, "0.2.0", &key(), false, &mut f, &mut |_| {}).unwrap();
        f.online = false;
        assert!(check(&l, "0.2.0", &key(), false, &mut f, &mut |_| {}).is_err());
        assert!(l.ready().is_some());
    }

    #[test]
    fn failed_newer_download_preserves_existing_staged_package() {
        let l = layout("keep-staged");
        let mut f3 = Fake::new("0.3.0");
        check(&l, "0.2.0", &key(), false, &mut f3, &mut |_| {}).unwrap();
        assert_eq!(l.ready().map(|m| m.version), Some("0.3.0".into()));

        let mut f4 = Fake::new("0.4.0");
        f4.fail_download = true;
        assert!(check(&l, "0.2.0", &key(), false, &mut f4, &mut |_| {}).is_err());
        assert_eq!(l.ready().map(|m| m.version), Some("0.3.0".into()), "previously staged update must remain intact");
        assert!(!l.download_dir().exists());
    }
}
