// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Unpacks a downloaded package into `update/staged`, refusing anything odd: every entry must sit
//! in the package's one top folder, be a plain file or folder (no links, no devices), and name no
//! `..`. After unpacking, every file must match the package's SHA256SUMS and every file there must
//! be listed, VERSION must be the feed's version, and install.sh and superd must be there. Only
//! then does the folder become `staged` (a rename), so a half-unpacked package is never offered.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::feed::Manifest;
use crate::state::Layout;

/// Files a package must hold to be installable.
pub const REQUIRED: &[&str] = &["install.sh", "VERSION", "SHA256SUMS", "bin/superd", "bin/lived", "bin/mpc-ui", "live/live-start.sh", "live/live-update.sh", "live/stock-check.sh", "live/stock-firmware"];
/// Maximum total unpacked bytes accepted from a package archive.
pub const MAX_UNPACKED: u64 = 512 * 1024 * 1024;
/// Maximum number of entries accepted from a package archive.
const MAX_ENTRIES: usize = 10_000;

/// Unpacks `package` (already checked against `m`) and marks it ready.
pub fn unpack(package: &Path, m: &Manifest, layout: &Layout) -> Result<PathBuf, String> {
    let dir = layout.dir();
    let new = dir.join("staged.new");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(&new).map_err(|e| format!("no room to unpack ({e})"))?;
    let result = extract(package, &new).and_then(|()| verify(&new, m));
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&new);
        return Err(e);
    }
    let staged = layout.staged();
    let old = dir.join("staged.old");
    let _ = std::fs::remove_dir_all(&old);
    let had_old = if staged.exists() {
        std::fs::rename(&staged, &old).map_err(|e| format!("cannot keep the package ({e})"))?;
        true
    } else {
        false
    };
    if let Err(e) = std::fs::rename(&new, &staged) {
        if had_old {
            let _ = std::fs::rename(&old, &staged);
        }
        let _ = std::fs::remove_dir_all(&new);
        return Err(format!("cannot keep the package ({e})"));
    }
    if let Err(e) = layout.mark_ready(m) {
        let _ = std::fs::remove_dir_all(&staged);
        if had_old {
            let _ = std::fs::rename(&old, &staged);
        }
        return Err(format!("cannot keep the package ({e})"));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(staged)
}

/// The path inside the package's top folder, when the entry's path is a plain relative one.
fn inner(path: &Path, top: &mut Option<String>) -> Result<Option<PathBuf>, String> {
    let mut comps = path.components().filter(|c| !matches!(c, Component::CurDir));
    let first = match comps.next() {
        Some(Component::Normal(f)) => f.to_string_lossy().into_owned(),
        _ => return Err(format!("the package holds an odd path: {}", path.display())),
    };
    match top {
        Some(t) if *t != first => return Err("the package has more than one top folder".into()),
        Some(_) => {}
        None => *top = Some(first),
    }
    let mut rest = PathBuf::new();
    for c in comps {
        match c {
            Component::Normal(n) => rest.push(n),
            _ => return Err(format!("the package holds an odd path: {}", path.display())),
        }
    }
    Ok((!rest.as_os_str().is_empty()).then_some(rest))
}

fn extract(package: &Path, into: &Path) -> Result<(), String> {
    extract_limited(package, into, MAX_UNPACKED)
}

fn extract_limited(package: &Path, into: &Path, max_unpacked: u64) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let file = std::fs::File::open(package).map_err(|e| format!("cannot read the download ({e})"))?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    let mut top = None;
    let mut unpacked = 0u64;
    let mut entries = 0usize;
    for entry in archive.entries().map_err(|e| format!("the package does not unpack ({e})"))? {
        entries += 1;
        if entries > MAX_ENTRIES {
            return Err("the package has too many files".into());
        }
        let mut entry = entry.map_err(|e| format!("the package does not unpack ({e})"))?;
        let path = entry.path().map_err(|e| format!("the package does not unpack ({e})"))?.into_owned();
        let kind = entry.header().entry_type();
        // pax and GNU extension headers carry metadata, not files: skipped before their names
        // are judged (a pax global header's name is not inside the package's folder).
        if matches!(kind, tar::EntryType::XGlobalHeader | tar::EntryType::XHeader | tar::EntryType::GNULongName | tar::EntryType::GNULongLink) {
            continue;
        }
        let Some(rel) = inner(&path, &mut top)? else {
            if kind.is_dir() {
                continue;
            }
            return Err(format!("the package holds an odd path: {}", path.display()));
        };
        let dest = into.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| format!("cannot unpack ({e})"))?;
        } else if kind.is_file() {
            let remaining = max_unpacked.saturating_sub(unpacked);
            if entry.size() > remaining {
                return Err("the unpacked package is too large".into());
            }
            if let Some(d) = dest.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("cannot unpack ({e})"))?;
            }
            let mut out = std::fs::File::create(&dest).map_err(|e| format!("cannot unpack ({e})"))?;
            let n = std::io::copy(&mut (&mut entry).take(remaining.saturating_add(1)), &mut out).map_err(|e| format!("the package does not unpack ({e})"))?;
            unpacked = unpacked.saturating_add(n);
            if unpacked > max_unpacked {
                return Err("the unpacked package is too large".into());
            }
            let exec = entry.header().mode().map(|m| m & 0o111 != 0).unwrap_or(false);
            let mode = if exec { 0o755 } else { 0o644 };
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode)).map_err(|e| format!("cannot unpack ({e})"))?;
        } else {
            return Err(format!("the package holds a link or a special file: {}", path.display()));
        }
    }
    if top.is_none() {
        return Err("the package is empty".into());
    }
    Ok(())
}

fn files(dir: &Path, base: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let ft = e.file_type()?;
        if ft.is_symlink() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "symlink in staged package"));
        }
        if ft.is_dir() {
            files(&p, base, out)?;
        } else if ft.is_file() {
            out.push(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().into_owned());
        } else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "special file in staged package"));
        }
    }
    Ok(())
}

fn sha256(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(crate::sig::hex(&h.finalize()))
}

/// The unpacked package is whole, unchanged and the version the feed named.
pub fn verify(dir: &Path, m: &Manifest) -> Result<(), String> {
    if !std::fs::symlink_metadata(dir).is_ok_and(|md| md.file_type().is_dir()) {
        return Err("staged package directory is missing".into());
    }
    let mut all = Vec::new();
    files(dir, dir, &mut all).map_err(|e| format!("cannot read the package ({e})"))?;
    for r in REQUIRED {
        if !dir.join(r).symlink_metadata().is_ok_and(|md| md.file_type().is_file()) {
            return Err(format!("the package has no {r}"));
        }
    }
    let version = std::fs::read_to_string(dir.join("VERSION")).unwrap_or_default();
    if version.trim() != m.version {
        return Err(format!("the package is version {}, the feed said {}", version.trim(), m.version));
    }
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).map_err(|e| format!("cannot read SHA256SUMS ({e})"))?;
    let mut listed = std::collections::BTreeSet::new();
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (hash, name) = line.split_once(char::is_whitespace).ok_or("SHA256SUMS does not read")?;
        let name = name.trim_start().trim_start_matches('*');
        let name = name.strip_prefix("./").unwrap_or(name).to_string();
        if name.contains('\\') || name.split('/').any(|c| c == ".." || c == "." || c.is_empty()) {
            return Err(format!("SHA256SUMS names an odd path: {name}"));
        }
        let path = dir.join(&name);
        if !path.symlink_metadata().is_ok_and(|md| md.file_type().is_file()) {
            return Err(format!("the package has no {name}"));
        }
        let got = sha256(&path).map_err(|_| format!("the package has no {name}"))?;
        if got != hash.to_ascii_lowercase() {
            return Err(format!("{name} does not match SHA256SUMS"));
        }
        listed.insert(name);
    }
    if let Some(extra) = all.iter().find(|f| f.as_str() != "SHA256SUMS" && !listed.contains(f.as_str())) {
        return Err(format!("{extra} is not in SHA256SUMS"));
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A package as package.sh makes it: `top/` with the required files and SHA256SUMS.
    pub fn package(version: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let top = format!("live-os-{version}-aarch64");
        let mut files: Vec<(String, Vec<u8>, u32)> = REQUIRED.iter().filter(|f| **f != "SHA256SUMS").map(|f| (f.to_string(), format!("{f}\n").into_bytes(), if f.ends_with(".sh") || f.starts_with("bin/") { 0o755 } else { 0o644 })).collect();
        files.retain(|(n, _, _)| n != "VERSION");
        files.push(("VERSION".into(), format!("{version}\n").into_bytes(), 0o644));
        for (n, b) in extra {
            files.push((n.to_string(), b.to_vec(), 0o644));
        }
        let sums: String = files.iter().map(|(n, b, _)| format!("{}  ./{n}\n", crate::sig::hex(&Sha256::digest(b)))).collect();
        files.push(("SHA256SUMS".into(), sums.into_bytes(), 0o644));
        let mut tar = tar::Builder::new(Vec::new());
        for (n, b, mode) in &files {
            let mut h = tar::Header::new_gnu();
            h.set_size(b.len() as u64);
            h.set_mode(*mode);
            h.set_cksum();
            tar.append_data(&mut h, format!("{top}/{n}"), &b[..]).unwrap();
        }
        gz(tar.into_inner().unwrap())
    }

    pub fn gz(tar: Vec<u8>) -> Vec<u8> {
        use std::io::Write;
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&tar).unwrap();
        z.finish().unwrap()
    }

    pub fn manifest(version: &str, pkg: &[u8]) -> Manifest {
        Manifest { format: 1, version: version.into(), file: format!("live-os-{version}-aarch64.tar.gz"), url: "https://x/p".into(), sha256: crate::sig::hex(&Sha256::digest(pkg)), size: pkg.len() as u64, notes: String::new() }
    }

    fn layout(name: &str) -> Layout {
        let d = std::env::temp_dir().join(format!("update-stage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("update")).unwrap();
        Layout::new(&d)
    }

    fn try_unpack(name: &str, version: &str, pkg: &[u8]) -> (Layout, Result<PathBuf, String>) {
        let l = layout(name);
        let f = l.dir().join("p.tar.gz");
        std::fs::write(&f, pkg).unwrap();
        let r = unpack(&f, &manifest(version, pkg), &l);
        (l, r)
    }

    #[test]
    fn a_whole_package_is_staged_with_its_modes() {
        use std::os::unix::fs::PermissionsExt;
        let pkg = package("0.3.0", &[("plugins/Basic Keys/plugin.json", b"{}")]);
        let (l, r) = try_unpack("ok", "0.3.0", &pkg);
        let staged = r.unwrap();
        assert_eq!(std::fs::read_to_string(staged.join("VERSION")).unwrap(), "0.3.0\n");
        assert!(staged.join("plugins/Basic Keys/plugin.json").is_file());
        assert_eq!(std::fs::metadata(staged.join("bin/superd")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::metadata(staged.join("VERSION")).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(l.ready().map(|m| m.version), Some("0.3.0".into()));
        assert!(!l.dir().join("staged.new").exists());
    }

    #[test]
    fn a_package_of_another_version_is_refused() {
        let pkg = package("0.3.0", &[]);
        let (l, r) = try_unpack("ver", "0.4.0", &pkg);
        assert!(r.unwrap_err().contains("version 0.3.0"));
        assert!(!l.staged().exists() && !l.dir().join("staged.new").exists());
    }

    #[test]
    fn a_file_changed_or_added_after_the_sums_is_refused() {
        // Rebuild a package whose SHA256SUMS no longer covers a file.
        let pkg = package("0.3.0", &[("extra", b"a")]);
        let mut a = tar::Archive::new(flate2::read::GzDecoder::new(&pkg[..]));
        let mut b = tar::Builder::new(Vec::new());
        for e in a.entries().unwrap() {
            let mut e = e.unwrap();
            let p = e.path().unwrap().into_owned();
            let mut data = Vec::new();
            e.read_to_end(&mut data).unwrap();
            if p.ends_with("extra") {
                data = b"b".to_vec();
            }
            let mut h = e.header().clone();
            h.set_size(data.len() as u64);
            h.set_cksum();
            b.append_data(&mut h, p, &data[..]).unwrap();
        }
        let mut h = tar::Header::new_gnu();
        h.set_size(1);
        h.set_cksum();
        b.append_data(&mut h, "live-os-0.3.0-aarch64/unlisted", &b"z"[..]).unwrap();
        let changed = gz(b.into_inner().unwrap());
        let (_, r) = try_unpack("sums", "0.3.0", &changed);
        assert!(r.unwrap_err().contains("extra does not match"));
    }

    fn raw_tar(entries: &[(&str, tar::EntryType, &str)]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (path, kind, link) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_size(if kind.is_file() { 1 } else { 0 });
            {
                // Write names as is: tar::Builder would refuse "..", which is the point here.
                let name = &mut h.as_old_mut().name;
                name[..path.len()].copy_from_slice(path.as_bytes());
            }
            if !link.is_empty() {
                h.set_link_name(link).unwrap();
            }
            h.set_cksum();
            let data: &[u8] = if kind.is_file() { b"x" } else { b"" };
            b.append(&h, data).unwrap();
        }
        gz(b.into_inner().unwrap())
    }

    #[test]
    fn escapes_links_and_two_top_folders_are_refused() {
        use tar::EntryType as T;
        let cases: [(&[(&str, T, &str)], &str); 5] = [
            (&[("top/../../etc/passwd", T::Regular, "")], "odd path"),
            (&[("/etc/passwd", T::Regular, "")], "odd path"),
            (&[("top/bin", T::Symlink, "/usr/bin")], "link"),
            (&[("top/a", T::Regular, ""), ("other/b", T::Regular, "")], "more than one top"),
            (&[("top/x", T::Char, "")], "special"),
        ];
        for (i, (entries, why)) in cases.iter().enumerate() {
            let (l, r) = try_unpack(&format!("odd{i}"), "0.3.0", &raw_tar(entries));
            let e = r.unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
            assert!(!l.staged().exists());
        }
    }

    #[test]
    fn oversized_unpacked_package_is_refused() {
        let l = layout("bomb");
        let pkg = package("0.3.0", &[("big.bin", &[0u8; 4096])]);
        let f = l.dir().join("p.tar.gz");
        std::fs::write(&f, &pkg).unwrap();
        let out = l.dir().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let e = extract_limited(&f, &out, 1024).unwrap_err();
        assert!(e.contains("too large"), "{e}");
    }
}
