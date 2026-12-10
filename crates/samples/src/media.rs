// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Removable drives and their audio files, for the Samples page's USB and SD tiles. Finding the
//! drives is `common::drives`; Ours: Live OS only reads from them; import copies into `/storage`.

use std::path::{Path, PathBuf};

pub use common::drives::{drives, drives_in, Drive, Kind, MEDIA};

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub bytes: u64,
}

/// Folders, then audio files, in a folder, by name; hidden files (and macOS `._` twins) left out.
pub fn list(dir: &Path) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Entry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let md = e.metadata().ok()?;
            let path = e.path();
            if md.is_dir() {
                Some(Entry { path, name, folder: true, bytes: 0 })
            } else if crate::decode::is_audio(&path) {
                Some(Entry { path, name, folder: false, bytes: md.len() })
            } else {
                None
            }
        })
        .collect();
    v.sort_by(|a, b| b.folder.cmp(&a.folder).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_then_audio() {
        let d = std::env::temp_dir().join(format!("samples-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Breaks")).unwrap();
        for f in ["b.wav", "A.mp3", "notes.txt", "._b.wav"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let names: Vec<String> = list(&d).into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["Breaks", "A.mp3", "b.wav"]);
    }
}
