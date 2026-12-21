// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sound library shared by Live OS's plugins: kits got from catalogs live in one folder,
//! a subfolder per plugin that plays them (`sampler/`, `piano/`), so every Live Sampler and
//! Live Piano sees them, and Live OS's Get sounds screen lists, gets and removes them.
//!
//! Catalogs are JSON files at addresses (`sources`); the one Live OS ships is built in, so the
//! list shows without a network, and the same file on the site brings new kits without a release.
//! Ours (2026-12-20).

use std::io;
use std::path::{Path, PathBuf};

use crate::catalog::{Catalog, CatalogKit};
use crate::pack::Pack;

/// The catalog built into Live OS (`tools/sounds`, the same file the site serves).
pub const BUILT_IN: &str = include_str!("../catalog/sounds.json");

/// Where the latest copy of the built-in catalog is kept (the site's `/sounds/catalog.json`), set
/// when a release is built (`LIVEOS_SOUNDS_CATALOG`, docs/release/release.yml); a build without it
/// has the built-in catalog and `sources.txt`.
pub const SITE_CATALOG: Option<&str> = option_env!("LIVEOS_SOUNDS_CATALOG");

/// The library folder: `LIVE_OS_SOUNDS`, else Live OS's own place on the MPC.
pub fn root() -> PathBuf {
    std::env::var_os("LIVE_OS_SOUNDS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/storage/mpc-live-os/sounds"))
}

/// Where kits a plugin plays are kept: `root/sampler`, `root/piano`.
pub fn kind_dir(root: &Path, kind: &str) -> PathBuf {
    root.join(if kind == "piano" { "piano" } else { "sampler" })
}

/// The catalogs to read: the site's, then one address per line of `root/sources.txt` (`#` starts a
/// comment), for anyone who keeps a catalog of their own.
pub fn sources(root: &Path) -> Vec<String> {
    sources_with(root, SITE_CATALOG)
}

fn sources_with(root: &Path, site: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = site.filter(|s| s.starts_with("https://")).map(str::to_string).into_iter().collect();
    if let Ok(text) = std::fs::read_to_string(root.join("sources.txt")) {
        for line in text.lines().map(|l| l.split('#').next().unwrap_or("").trim()) {
            if (line.starts_with("https://") || line.starts_with("http://")) && !out.iter().any(|o| o == line) {
                out.push(line.to_string());
            }
        }
    }
    out
}

/// Kits from several catalogs as one list: the first catalog to name an id wins, so a later
/// catalog can't take over a kit the built-in one has. Each kit keeps its order.
pub fn merge(catalogs: &[Catalog]) -> Vec<CatalogKit> {
    let mut out: Vec<CatalogKit> = Vec::new();
    for c in catalogs {
        for k in &c.kits {
            // Kits are kept as files named after them, so two with one file name can't both be.
            let file = crate::catalog::file_name(&k.name);
            let taken = out.iter().any(|o| o.key() == k.key() || (o.plays_in() == k.plays_in() && crate::catalog::file_name(&o.name) == file));
            if !file.trim().is_empty() && !taken {
                out.push(k.clone());
            }
        }
    }
    out
}

/// The built-in catalog, then each source that answers (`get` fetches an address); a source
/// that fails is left out and named in the second value.
pub fn catalogs(root: &Path, get: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>) -> (Vec<CatalogKit>, Vec<String>) {
    catalogs_with(root, SITE_CATALOG, get)
}

fn catalogs_with(root: &Path, site: Option<&str>, get: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>) -> (Vec<CatalogKit>, Vec<String>) {
    let mut failed = Vec::new();
    let mut fetch = |url: &str| match get(url).and_then(|b| Catalog::parse(&String::from_utf8_lossy(&b))) {
        Ok(c) => Some(c),
        Err(e) => {
            failed.push(format!("{url}: {e}"));
            None
        }
    };
    // The site's copy (when it came) is the newer of the two, so it goes before the built-in one;
    // other people's catalogs come after both.
    let site = site.filter(|s| s.starts_with("https://"));
    let mut all: Vec<Catalog> = site.and_then(&mut fetch).into_iter().collect();
    all.extend(Catalog::parse(BUILT_IN).ok());
    for url in sources_with(root, None) {
        if Some(url.as_str()) != site {
            all.extend(fetch(&url));
        }
    }
    (merge(&all), failed)
}

/// A kit in the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    /// "sampler" or "piano".
    pub kind: String,
    pub category: String,
    pub credit: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// The kits in the library, by kind then name.
pub fn installed(root: &Path) -> Vec<Installed> {
    let mut out = Vec::new();
    for kind in ["sampler", "piano"] {
        out.extend(kits_in(&kind_dir(root, kind)).into_iter().map(|mut k| {
            k.kind = kind.to_string();
            k
        }));
    }
    out
}

/// The kits (`.lpk`) in one folder, by name; a file that is not a kit is left out.
pub fn kits_in(dir: &Path) -> Vec<Installed> {
    let mut out: Vec<Installed> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "lpk"))
        .filter_map(|p| {
            let m = Pack::peek(&p).ok()?;
            Some(Installed {
                name: p.file_stem()?.to_string_lossy().into_owned(),
                kind: String::new(),
                category: m.category,
                credit: m.credit,
                bytes: std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0),
                path: p,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Takes a kit out of the library.
pub fn remove(root: &Path, kind: &str, name: &str) -> io::Result<()> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a kit name"));
    }
    std::fs::remove_file(kind_dir(root, kind).join(format!("{name}.lpk")))
}

/// Gets kit `kit` into the library (see [`crate::catalog::install`]).
pub fn get(root: &Path, kit: &CatalogKit, fetch: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>, progress: &mut dyn FnMut(f32)) -> io::Result<PathBuf> {
    let dir = kind_dir(root, kit.plays_in());
    std::fs::create_dir_all(&dir)?;
    crate::catalog::install(kit, &dir, fetch, progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_catalog_reads() {
        let c = Catalog::parse(BUILT_IN).unwrap();
        assert!(c.kits.len() >= 18, "{}", c.kits.len());
        let mut ids: Vec<&str> = c.kits.iter().map(|k| k.key()).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "ids are unique");
        assert!(c.kits.iter().all(|k| !k.licence.is_empty() && !k.credit.is_empty()), "every kit says its licence");
    }

    #[test]
    fn catalogs_merge_and_sources_are_read() {
        let dir = std::env::temp_dir().join(format!("live-kit-library-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sources.txt"), "# mine\nhttps://me.org/kits.json\nnot an address\n").unwrap();
        let site = "https://site.example/sounds/catalog.json";
        assert_eq!(sources_with(&dir, Some(site)), vec![site.to_string(), "https://me.org/kits.json".to_string()]);
        assert_eq!(sources_with(&dir, None), vec!["https://me.org/kits.json".to_string()]);
        let mut get = |u: &str| -> io::Result<Vec<u8>> {
            if u == "https://me.org/kits.json" {
                Ok(br#"{"kits":[{"name":"Mine","category":"Pad","files":["a_C4.wav"],"base":"https://me.org/"},
                               {"id":"vcsl/idiophones-struck-idiophones-vibraphone-soft-mallets","name":"Fake Vibes","category":"X"}]}"#.to_vec())
            } else {
                Err(io::Error::new(io::ErrorKind::NotFound, "offline"))
            }
        };
        let (kits, failed) = catalogs_with(&dir, Some(site), &mut get);
        assert_eq!(failed.len(), 1, "the site is down: {failed:?}");
        assert!(kits.iter().any(|k| k.name == "Mine"));
        assert!(!kits.iter().any(|k| k.name == "Fake Vibes"), "a later catalog can't take a built-in id");
        let first = Catalog::parse(BUILT_IN).unwrap().kits[0].name.clone();
        let twin = Catalog { version: 2, kits: vec![CatalogKit { id: "me/twin".into(), name: first.clone(), ..Default::default() }] };
        let merged = merge(&[Catalog::parse(BUILT_IN).unwrap(), twin]);
        assert_eq!(merged.iter().filter(|k| k.name == first).count(), 1, "one file name, one kit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installed_kits_are_listed_by_kind_and_removed() {
        let dir = std::env::temp_dir().join(format!("live-kit-installed-{}", std::process::id()));
        let s = kind_dir(&dir, "sampler");
        std::fs::create_dir_all(&s).unwrap();
        let bytes = crate::pack::write_pack("Bell", "me", "Mallets", &[], vec![]);
        std::fs::write(s.join("Bell.lpk"), &bytes).unwrap();
        std::fs::write(s.join("junk.lpk"), b"nope").unwrap();
        let got = installed(&dir);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].name.as_str(), got[0].kind.as_str(), got[0].category.as_str()), ("Bell", "sampler", "Mallets"));
        assert!(remove(&dir, "sampler", "../x").is_err());
        remove(&dir, "sampler", "Bell").unwrap();
        assert!(installed(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
