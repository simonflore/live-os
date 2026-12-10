// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A plugin folder (as in `/storage/VST2 Plugins/<name>`) or a library file -> the library path.
use crate::PluginError;
use std::path::{Path, PathBuf};

fn is_library(p: &Path) -> bool {
    let hidden = p.file_name().and_then(|n| n.to_str()).map_or(true, |n| n.starts_with('.'));
    let ext = p.extension().and_then(|e| e.to_str());
    !hidden && p.is_file() && matches!(ext, Some("so") | Some("dylib"))
}

fn libraries_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| is_library(p)).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// A file is returned as is. A folder must hold exactly one `.so`/`.dylib`, directly or one
/// level down. Hidden files (`._x.so` AppleDouble files on exFAT) are ignored.
pub fn library_path(p: &Path) -> Result<PathBuf, PluginError> {
    if p.is_file() {
        return Ok(p.to_path_buf());
    }
    if !p.is_dir() {
        return Err(PluginError::NotFound);
    }
    let mut found = libraries_in(p);
    if found.is_empty() {
        if let Ok(rd) = std::fs::read_dir(p) {
            let mut subdirs: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|d| d.is_dir()).collect();
            subdirs.sort();
            for d in subdirs {
                found.extend(libraries_in(&d));
            }
        }
    }
    match found.len() {
        0 => Err(PluginError::NoLibraryInFolder),
        1 => Ok(found.remove(0)),
        _ => Err(PluginError::AmbiguousFolder(found)),
    }
}
