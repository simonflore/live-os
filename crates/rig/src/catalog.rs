// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Plugins from the Open MPC catalog (open-mpc.github.io), installed over the network.
//!
//! Reported (catalog and the Open MPC Plugin Manager's DESIGN.md, 2026-12-08): the catalog is one
//! JSON file listing every plugin with its versions; each version has a zip per architecture
//! (`assets.aarch64` for the Gen2 MPCs) with its sha256, and its manifest names the plugin folder
//! inside the zip (`portable/<Maker> - VST - <Name>`), which is what goes into `VST2 Plugins`.
//!
//! Ours: we do not run the package's `install.sh` (it edits MPC.settings for the MPC app, which we
//! replaced). The zip must match the catalog's sha256, every path must stay inside its folder, links
//! are left out, and the new folder replaces an older one only once it is complete.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The catalog, then the old address that serves the same file.
pub const CATALOG_URLS: [&str; 2] = ["https://open-mpc.github.io/catalog.json", "https://sd88me.github.io/mpc-vst-plugins/catalog.json"];
/// Our build's architecture as the catalog names it (the MPC Key 37 is a Gen2: aarch64).
pub const ARCH: &str = "aarch64";
/// Largest catalog and package accepted, and largest unpacked plugin (the manager's limit).
const MAX_CATALOG: u64 = 16 << 20;
const MAX_ZIP: u64 = 1 << 30;
const MAX_UNPACKED: u64 = 2 << 30;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// "instrument", "effect" or "addin".
    pub kind: String,
    pub author: String,
    pub summary: String,
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// The plugin folder inside the zip, below its top folder.
    pub folder: String,
    /// The folder's name in `VST2 Plugins`.
    pub target: String,
    pub downloads: u64,
    /// The catalog measured a heavy load (its CPU bench verdict is FAIL).
    pub heavy: bool,
    /// Its CPU bench verdict: "OK", "WARN", "FAIL" or "" (not measured).
    pub cpu: String,
    /// Someone reported it working on a Gen2 MPC (the catalog's `verified_on`).
    pub tested: bool,
    /// The version offered is a beta (the plugin has no stable one).
    pub beta: bool,
    /// A picture of its screen (png or jpg), or "".
    pub screenshot: String,
    /// The release notes of the version offered (markdown), the licence and when it was updated.
    pub notes: String,
    pub license: String,
    pub updated: String,
}

/// The file an install leaves in the plugin folder: which catalog plugin and version it is.
pub const MARKER: &str = ".openmpc.json";

/// The plugins of a catalog that have a build for `arch`: each at its newest stable version (a
/// beta when it has nothing else), most downloaded first. Addins are left out: they are not sounds.
pub fn parse(catalog: &Value, arch: &str) -> Vec<Entry> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out: Vec<Entry> = Vec::new();
    for p in catalog.get("plugins").and_then(Value::as_array).into_iter().flatten() {
        let kind = s(p, "kind");
        // Addins are not sounds; the Open MPC Plugin Manager installs for the MPC app (this is ours).
        if kind == "addin" || s(p, "id") == "plugin-manager-g2" || s(p, "name").contains("Plugin Manager") {
            continue;
        }
        let versions: Vec<&Value> = p.get("versions").and_then(Value::as_array).into_iter().flatten().filter(|v| v.get("yanked").and_then(Value::as_bool) != Some(true)).filter(|v| v.pointer(&format!("/assets/{arch}/url")).is_some()).collect();
        let stable = versions.iter().find(|v| v.get("channel").and_then(Value::as_str).unwrap_or("stable") == "stable");
        let Some(v) = stable.or(versions.first()) else { continue };
        let asset = &v["assets"][arch];
        let folder = v.pointer("/manifest/folder").and_then(Value::as_str).unwrap_or("").to_string();
        let target = v.pointer("/vst2/folder").and_then(Value::as_str).map(str::to_string).or_else(|| folder.rsplit('/').next().map(str::to_string)).unwrap_or_default();
        if folder.is_empty() || target.is_empty() || target.contains('/') || target.starts_with('.') {
            continue;
        }
        out.push(Entry {
            id: s(p, "id"),
            name: s(p, "name"),
            kind,
            author: s(p, "author"),
            summary: s(p, "summary"),
            version: s(v, "version"),
            url: s(asset, "url"),
            sha256: s(asset, "sha256").to_lowercase(),
            size: asset.get("size").and_then(Value::as_u64).unwrap_or(0),
            folder,
            target,
            downloads: p.get("downloads").and_then(Value::as_u64).unwrap_or(0),
            heavy: v.pointer("/cpu/verdict").and_then(Value::as_str) == Some("FAIL"),
            cpu: v.pointer("/cpu/verdict").and_then(Value::as_str).unwrap_or("").to_string(),
            tested: p.get("verified_on").and_then(Value::as_array).is_some_and(|a| a.iter().any(|d| d.as_str() == Some("gen2"))),
            beta: stable.is_none(),
            screenshot: Some(s(p, "screenshot")).filter(|u| u.starts_with("https://")).unwrap_or_default(),
            notes: s(v, "notes"),
            license: s(p, "license"),
            updated: s(p, "updated"),
        });
    }
    out.sort_by(|a, b| b.downloads.cmp(&a.downloads).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The entries whose name, author, kind or summary hold every word of `query`.
pub fn search<'a>(entries: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    entries
        .iter()
        .filter(|e| {
            let hay = format!("{} {} {} {}", e.name, e.author, e.kind, e.summary).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// The version of `e` installed in `plugins`: the one our install wrote down (`MARKER`), else the
/// folder's own `plugin.json` version, else "" when it is there but says none. None: not installed.
pub fn installed_version(e: &Entry, plugins: &Path) -> Option<String> {
    let dir = plugins.join(&e.target);
    if !dir.is_dir() {
        return None;
    }
    let read = |f: &str| std::fs::read(dir.join(f)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if let Some(m) = read(MARKER).filter(|m| m.get("id").and_then(Value::as_str) == Some(e.id.as_str())) {
        return Some(m.get("version").and_then(Value::as_str).unwrap_or("").to_string());
    }
    Some(read("plugin.json").and_then(|j| j.get("version").and_then(Value::as_str).map(str::to_string)).unwrap_or_default())
}

/// Whether version `a` is newer than `b`, comparing dotted numbers ("1.10" > "1.9"; "1.3.1" >
/// "1.3"). An unknown `b` ("") is never older: a build installed by hand is left alone.
pub fn newer(a: &str, b: &str) -> bool {
    if b.trim().is_empty() {
        return false;
    }
    let nums = |v: &str| -> Vec<u64> { v.trim_start_matches(['v', 'V']).split(['.', '-', '+']).map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect() };
    let (x, y) = (nums(a), nums(b));
    for i in 0..x.len().max(y.len()) {
        let (p, q) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if p != q {
            return p > q;
        }
    }
    false
}

/// Removes an installed catalog plugin's folder from `plugins`. It is renamed out of the list
/// first, so a removal that breaks off leaves no half plugin behind.
pub fn remove(e: &Entry, plugins: &Path) -> Result<(), String> {
    let name = Path::new(&e.target);
    if e.target.is_empty() || name.components().count() != 1 || e.target.starts_with('.') {
        return Err("the catalog names a bad folder".into());
    }
    let dir = plugins.join(name);
    if !dir.is_dir() {
        return Err("it is not installed".into());
    }
    let gone = plugins.join(format!(".{}.removing", e.target));
    let _ = std::fs::remove_dir_all(&gone);
    std::fs::rename(&dir, &gone).map_err(|err| format!("cannot remove it ({err})"))?;
    std::fs::remove_dir_all(&gone).map_err(|err| format!("removed from the list, but its files stay ({err})"))
}

/// The bytes of `e`'s screenshot, from `cache` (a folder) or else downloaded into it. Ours: at
/// most 6 MB; the file is named after the address, so a new picture is fetched again.
pub fn screenshot(e: &Entry, cache: &Path) -> Result<Vec<u8>, String> {
    if e.screenshot.is_empty() {
        return Err("no screenshot".into());
    }
    let key = hex(&Sha256::digest(e.screenshot.as_bytes()));
    let file = cache.join(format!("{}-{}", e.id.replace(['/', '.'], "_"), &key[..16]));
    if let Ok(b) = std::fs::read(&file) {
        return Ok(b);
    }
    let b = get(&e.screenshot, 6 << 20)?;
    let _ = std::fs::create_dir_all(cache);
    let tmp = file.with_extension("part");
    if std::fs::write(&tmp, &b).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
    Ok(b)
}

fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(60)).redirects(8).build();
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => format!("no connection ({t})"),
    })?;
    let mut body = Vec::new();
    resp.into_reader().take(max + 1).read_to_end(&mut body).map_err(|e| format!("download broke off ({e})"))?;
    if body.len() as u64 > max {
        return Err("too large".into());
    }
    Ok(body)
}

/// Fetches the catalog (the second address when the first fails).
pub fn fetch(arch: &str) -> Result<Vec<Entry>, String> {
    let mut last = String::new();
    for url in CATALOG_URLS {
        match get(url, MAX_CATALOG).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| format!("not a catalog ({e})"))) {
            Ok(v) => return Ok(parse(&v, arch)),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Downloads and installs one plugin into `plugins` (`VST2 Plugins`). Returns its folder.
pub fn download_and_install(e: &Entry, plugins: &Path) -> Result<PathBuf, String> {
    let zip = get(&e.url, MAX_ZIP.max(e.size + 1024))?;
    install(&zip, e, plugins)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A path inside the zip as a relative path with no way out of its folder.
fn safe(rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Installs a downloaded package: checks it against the catalog entry, unpacks its plugin folder
/// beside the others, then swaps it in.
pub fn install(zip: &[u8], e: &Entry, plugins: &Path) -> Result<PathBuf, String> {
    let got = hex(&Sha256::digest(zip));
    if got != e.sha256 {
        return Err(format!("the download does not match the catalog (sha256 {got})"));
    }
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|err| format!("not a zip ({err})"))?;
    let folder = safe(&e.folder).filter(|f| f.components().count() > 0).ok_or("the catalog names a bad folder")?;
    let dest = plugins.join(&e.target);
    let part = plugins.join(format!(".{}.part", e.target));
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|err| format!("cannot write {} ({err})", plugins.display()))?;
    let result = (|| -> Result<usize, String> {
        let mut files = 0;
        let mut total: u64 = 0;
        for i in 0..ar.len() {
            let mut f = ar.by_index(i).map_err(|err| format!("broken zip ({err})"))?;
            let name = f.name().to_string();
            let path = safe(&name).ok_or_else(|| format!("the zip has a path that leaves it: {name}"))?;
            // Below the top folder ("6W6-1.3.1/"), then below the plugin folder.
            let mut parts = path.components();
            parts.next();
            let Ok(rel) = parts.as_path().strip_prefix(&folder) else { continue };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out = part.join(rel);
            if f.is_dir() {
                std::fs::create_dir_all(&out).map_err(|err| err.to_string())?;
                continue;
            }
            let mode = f.unix_mode().unwrap_or(0o644);
            if mode & 0o170000 == 0o120000 {
                // A link: left out.
                continue;
            }
            total += f.size();
            if total > MAX_UNPACKED {
                return Err("the plugin unpacks to more than 2 GB".into());
            }
            if let Some(d) = out.parent() {
                std::fs::create_dir_all(d).map_err(|err| err.to_string())?;
            }
            let mut w = std::fs::File::create(&out).map_err(|err| format!("cannot write {} ({err})", out.display()))?;
            std::io::copy(&mut f, &mut w).map_err(|err| format!("unpacking failed ({err})"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 }));
            }
            files += 1;
        }
        Ok(files)
    })();
    match result {
        Ok(0) => {
            let _ = std::fs::remove_dir_all(&part);
            Err(format!("the zip has no {}", e.folder))
        }
        Ok(_) => {
            let old = plugins.join(format!(".{}.old", e.target));
            let _ = std::fs::remove_dir_all(&old);
            if dest.exists() {
                std::fs::rename(&dest, &old).map_err(|err| err.to_string())?;
            }
            if let Err(err) = std::fs::rename(&part, &dest) {
                let _ = std::fs::rename(&old, &dest);
                return Err(err.to_string());
            }
            let _ = std::fs::remove_dir_all(&old);
            let _ = std::fs::write(dest.join(MARKER), serde_json::json!({"id": e.id, "version": e.version}).to_string());
            Ok(dest)
        }
        Err(err) => {
            let _ = std::fs::remove_dir_all(&part);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn package(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            for (name, data, mode) in files {
                let o = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
                z.start_file(*name, o).unwrap();
                z.write_all(data).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    fn entry(zip: &[u8]) -> Entry {
        Entry { id: "tr-6w6".into(), name: "6W6".into(), version: "1.3.1".into(), sha256: hex(&Sha256::digest(zip)), folder: "portable/Maker - VST - 6W6".into(), target: "Maker - VST - 6W6".into(), ..Default::default() }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catalog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_catalog_gives_each_plugins_newest_build_for_this_arch() {
        let c = json!({"plugins": [
            {"id": "a", "name": "Alpha", "kind": "instrument", "downloads": 10, "verified_on": ["gen1", "gen2"], "screenshot": "https://x/a.png", "versions": [
                {"version": "2.0", "channel": "beta", "assets": {"aarch64": {"url": "u2", "sha256": "AA", "size": 5}}, "manifest": {"folder": "portable/M - VST - Alpha"}},
                {"version": "1.0", "channel": "stable", "assets": {"aarch64": {"url": "u1", "sha256": "BB", "size": 4}}, "manifest": {"folder": "portable/M - VST - Alpha"}, "vst2": {"folder": "M - VST - Alpha"}}
            ]},
            {"id": "b", "name": "Beta", "kind": "effect", "downloads": 50, "versions": [
                {"version": "1.0", "assets": {"armv7": {"url": "x"}}, "manifest": {"folder": "portable/B"}}
            ]},
            {"id": "c", "name": "Gamma", "kind": "effect", "downloads": 99, "versions": [
                {"version": "3.0", "yanked": true, "assets": {"aarch64": {"url": "y"}}, "manifest": {"folder": "portable/C"}},
                {"version": "2.9", "assets": {"aarch64": {"url": "z", "sha256": "cc"}}, "manifest": {"folder": "portable/M - VST - Gamma"}, "cpu": {"verdict": "FAIL"}}
            ]},
            {"id": "plugin-manager-g2", "name": "Open MPC Plugin Manager", "kind": "instrument", "versions": [{"version": "2.3", "assets": {"aarch64": {"url": "m"}}, "manifest": {"folder": "portable/PM"}}]},
            {"id": "d", "name": "Tool", "kind": "addin", "versions": [{"version": "1", "assets": {"aarch64": {"url": "t"}}, "manifest": {"folder": "x/T"}}]}
        ]});
        let e = parse(&c, "aarch64");
        assert_eq!(e.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["c", "a"], "most downloaded first; no aarch64 build, addins and the plugin manager left out");
        assert_eq!((e[1].version.as_str(), e[1].url.as_str(), e[1].sha256.as_str(), e[1].target.as_str()), ("1.0", "u1", "bb", "M - VST - Alpha"));
        assert_eq!((e[0].version.as_str(), e[0].target.as_str(), e[0].heavy), ("2.9", "M - VST - Gamma", true));
        assert_eq!((e[1].tested, e[1].beta, e[1].screenshot.as_str()), (true, false, "https://x/a.png"));
        assert_eq!((e[0].tested, e[0].cpu.as_str(), e[0].screenshot.as_str()), (false, "FAIL", ""));
        assert_eq!(search(&e, "alp").len(), 1);
        assert_eq!(search(&e, "effect gam").len(), 1);
        assert_eq!(search(&e, "").len(), 2);
    }

    #[test]
    fn a_package_puts_its_plugin_folder_beside_the_others() {
        let zip = package(&[
            ("6W6-1.3.1/install.sh", b"#!/bin/sh", 0o755),
            ("6W6-1.3.1/portable/Maker - VST - 6W6/tr6w6.so", b"ELF", 0o755),
            ("6W6-1.3.1/portable/Maker - VST - 6W6/Plugin Skins/TUI.json", b"{}", 0o644),
        ]);
        let d = dir("ok");
        std::fs::create_dir_all(d.join("Maker - VST - 6W6")).unwrap();
        std::fs::write(d.join("Maker - VST - 6W6/old.so"), b"old").unwrap();
        let got = install(&zip, &entry(&zip), &d).unwrap();
        assert_eq!(got, d.join("Maker - VST - 6W6"));
        assert_eq!(std::fs::read(got.join("tr6w6.so")).unwrap(), b"ELF");
        assert!(got.join("Plugin Skins/TUI.json").is_file());
        assert!(!got.join("old.so").exists(), "the older version is replaced whole");
        assert!(!d.join("install.sh").exists());
        assert_eq!(installed_version(&entry(&zip), &d).as_deref(), Some("1.3.1"), "the install writes down its version");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(got.join("tr6w6.so")).unwrap().permissions().mode() & 0o777, 0o755);
        }
        let names: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["Maker - VST - 6W6"], "nothing half-done left behind");
        remove(&entry(&zip), &d).unwrap();
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "removed whole");
        assert!(remove(&entry(&zip), &d).unwrap_err().contains("not installed"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_update_is_a_newer_version_than_the_one_installed() {
        let d = dir("ver");
        let e = Entry { id: "a".into(), target: "M - VST - A".into(), version: "1.10".into(), ..Default::default() };
        assert_eq!(installed_version(&e, &d), None);
        std::fs::create_dir_all(d.join(&e.target)).unwrap();
        assert_eq!(installed_version(&e, &d).as_deref(), Some(""), "there, by hand, with no version");
        std::fs::write(d.join("M - VST - A/plugin.json"), r#"{"version": "1.9"}"#).unwrap();
        assert_eq!(installed_version(&e, &d).as_deref(), Some("1.9"));
        std::fs::write(d.join("M - VST - A").join(MARKER), r#"{"id": "other", "version": "0.1"}"#).unwrap();
        assert_eq!(installed_version(&e, &d).as_deref(), Some("1.9"), "another plugin's marker is not ours");
        assert!(newer("1.10", "1.9") && newer("1.3.1", "1.3") && newer("v2", "1.9.9"));
        assert!(!newer("1.3", "1.3.0") && !newer("1.2", "1.3") && !newer("2.0", ""));
        let bad = Entry { target: "../x".into(), ..e.clone() };
        assert!(remove(&bad, &d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_package_that_does_not_match_or_leaves_its_folder_is_refused() {
        let d = dir("bad");
        let zip = package(&[("P-1/portable/Maker - VST - 6W6/x.so", b"ELF", 0o755)]);
        let mut e = entry(&zip);
        e.sha256 = "00".into();
        assert!(install(&zip, &e, &d).unwrap_err().contains("does not match"));

        let evil = package(&[("P-1/portable/Maker - VST - 6W6/../../../escape.so", b"x", 0o644)]);
        assert!(install(&evil, &entry(&evil), &d).unwrap_err().contains("leaves"));

        let empty = package(&[("P-1/other/y.so", b"x", 0o644)]);
        assert!(install(&empty, &entry(&empty), &d).unwrap_err().contains("has no"));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
