// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The core asks the device profile, never the model (docs/DEVICES.md, "Rules for the core").

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            if !p.ends_with("target") {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_model_checks_outside_the_device_module() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    let crates = here.parent().unwrap().to_path_buf();
    let device = here.join("src/device");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    assert!(files.len() > 50, "found {} files under {}", files.len(), crates.display());
    // Reports may name the model (`/proc/device-tree/model`); deciding by it is the profile's.
    // `Model` is the device module's own way in; the rest asks the profile it picks.
    let banned = ["device::Model", ".keyless()", "model.tested()", "raw.contains("];
    let mut bad = Vec::new();
    for f in files.iter().filter(|f| !f.starts_with(&device) && !f.ends_with("device_rules.rs")) {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        for (i, line) in text.lines().enumerate() {
            if let Some(b) = banned.iter().find(|b| line.contains(*b)) {
                bad.push(format!("{}:{}: {b} (ask common::device::Profile::here())", f.display(), i + 1));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
