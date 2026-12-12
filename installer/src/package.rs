// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The package to install: the latest release, from the same signed feed the MPC updates from
//! (crates/update, docs/updates.md), or a package file the player picked.

use update::feed::{self, Manifest};

/// Where this build looks (set by the release workflow), and the key it trusts.
pub fn feed() -> Option<(String, [u8; 32])> {
    let mut url = update::state::BUILT_FEED?.to_string();
    if !url.ends_with('/') {
        url.push('/');
    }
    Some((url, update::key::public_key()?))
}

/// The latest release's feed, verified.
pub fn latest() -> Result<Manifest, String> {
    let (base, key) = feed().ok_or("This installer has no release address: pick a package file instead.")?;
    let body = update::net::get(&format!("{base}update.json"), feed::MAX_FEED)?;
    let sig = update::net::get(&format!("{base}update.json.sig"), 1024)?;
    feed::verified(&body, &sig, &key)
}

/// Downloads the release's package, checked against the signed size and sha256.
pub fn download(m: &Manifest, progress: &mut dyn FnMut(u8)) -> Result<Vec<u8>, String> {
    let file = std::env::temp_dir().join(format!("liveos-installer-{}-{}", std::process::id(), m.file));
    update::net::download(m, &file, progress)?;
    let data = std::fs::read(&file).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&file);
    data
}

/// Lightweight check for UI drag-and-drop: checks the package file name, that it is a regular
/// file, and reads only the 2-byte gzip magic header so large packages are not loaded into RAM
/// on the UI thread.
pub fn check_file(path: &std::path::Path) -> Result<String, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if crate::steps::package_dir(&name).is_none() {
        return Err(format!("{name} is not a Live OS package (live-os-<version>-aarch64.tar.gz)."));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name} is not a file."));
    }
    if meta.len() < 2 {
        return Err(format!("{name} is not a .tar.gz file."));
    }
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("{name}: {e}"))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic).map_err(|e| format!("{name}: {e}"))?;
    if magic != [0x1f, 0x8b] {
        return Err(format!("{name} is not a .tar.gz file."));
    }
    Ok(name)
}

/// A package file picked by the player: only its name and gzip header are checked (it is their own file).
pub fn from_file(path: &std::path::Path) -> Result<(String, Vec<u8>), String> {
    let name = check_file(path)?;
    let data = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    if data.len() < 2 || data[..2] != [0x1f, 0x8b] {
        return Err(format!("{name} is not a .tar.gz file."));
    }
    Ok((name, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_file_must_be_a_package() {
        let d = std::env::temp_dir().join(format!("installer-pkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let good = d.join("live-os-0.2.0-aarch64.tar.gz");
        std::fs::write(&good, [0x1f, 0x8b, 8, 0]).unwrap();
        assert_eq!(from_file(&good).unwrap().0, "live-os-0.2.0-aarch64.tar.gz");
        let not_gz = d.join("live-os-0.3.0-aarch64.tar.gz");
        std::fs::write(&not_gz, b"PK..").unwrap();
        assert!(from_file(&not_gz).unwrap_err().contains("not a .tar.gz"));
        assert!(from_file(&d.join("song.wav")).unwrap_err().contains("not a Live OS package"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn check_file_validates_header_and_metadata_without_reading_body() {
        let d = std::env::temp_dir().join(format!("installer-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();

        let good = d.join("live-os-0.4.0-aarch64.tar.gz");
        std::fs::write(&good, [0x1f, 0x8b, 0x08, 0x00]).unwrap();
        assert_eq!(check_file(&good).unwrap(), "live-os-0.4.0-aarch64.tar.gz");

        let short = d.join("live-os-0.4.1-aarch64.tar.gz");
        std::fs::write(&short, [0x1f]).unwrap();
        assert!(check_file(&short).unwrap_err().contains("not a .tar.gz"));

        let bad_magic = d.join("live-os-0.4.2-aarch64.tar.gz");
        std::fs::write(&bad_magic, b"not gzip").unwrap();
        assert!(check_file(&bad_magic).unwrap_err().contains("not a .tar.gz"));

        let dir_pkg = d.join("live-os-0.4.3-aarch64.tar.gz");
        std::fs::create_dir_all(&dir_pkg).unwrap();
        assert!(check_file(&dir_pkg).unwrap_err().contains("not a file"));

        assert!(check_file(&d.join("notes.txt")).unwrap_err().contains("not a Live OS package"));
        assert!(check_file(&d.join("live-os-0.4.4-aarch64.tar.gz")).is_err());

        let _ = std::fs::remove_dir_all(&d);
    }
}
