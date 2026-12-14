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

/// The library plugin.json names for this host, as the MPC reads it: `file64` on a 64-bit
/// host, `file32` on a 32-bit one. Only a relative path to a library inside the folder counts.
fn named_by_plugin_json(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("plugin.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let key = if cfg!(target_pointer_width = "64") { "file64" } else { "file32" };
    let rel = Path::new(v.get(key)?.as_str()?);
    let inside = rel.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    let p = dir.join(rel);
    (inside && is_library(&p)).then_some(p)
}

/// A file is returned as is. A folder's plugin.json names its library first, as the MPC reads it
/// (`file64`/`file32`, at any depth inside the folder); without one that names a library here,
/// the folder must hold exactly one `.so`/`.dylib`, directly or one level down. Hidden files
/// (`._x.so` AppleDouble files on exFAT) are ignored.
pub fn library_path(p: &Path) -> Result<PathBuf, PluginError> {
    if p.is_file() {
        return Ok(p.to_path_buf());
    }
    if !p.is_dir() {
        return Err(PluginError::NotFound);
    }
    if let Some(named) = named_by_plugin_json(p) {
        return Ok(named);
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
