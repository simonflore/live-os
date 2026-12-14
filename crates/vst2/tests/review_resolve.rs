// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! plugin.json is read first, as the MPC reads it: the library it names for this architecture
//! wins even when the folder's layout alone would find another one, or none.
use std::path::PathBuf;
use vst2::resolve::library_path;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vst2-review-resolve-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn arch_key() -> &'static str {
    if cfg!(target_pointer_width = "64") { "file64" } else { "file32" }
}

/// A library two folders down, named by plugin.json: found, not "no library in the folder".
#[test]
fn plugin_json_names_a_library_deeper_than_one_level() {
    let d = temp_dir("deep");
    std::fs::create_dir_all(d.join("VST/arm")).unwrap();
    std::fs::write(d.join("VST/arm/p.so"), "").unwrap();
    std::fs::write(d.join("plugin.json"), format!(r#"{{"{}":"VST/arm/p.so"}}"#, arch_key())).unwrap();
    assert_eq!(library_path(&d).unwrap(), d.join("VST/arm/p.so"));
}

/// One library at the top of the folder (the other architecture's) and this architecture's one
/// further down, as plugin.json says: plugin.json's wins.
#[test]
fn plugin_json_wins_over_a_single_library_of_the_other_architecture() {
    let d = temp_dir("other-arch");
    std::fs::create_dir_all(d.join("VST/arm/x")).unwrap();
    std::fs::write(d.join("p-other.so"), "").unwrap();
    std::fs::write(d.join("VST/arm/x/p.so"), "").unwrap();
    std::fs::write(d.join("plugin.json"), format!(r#"{{"{}":"VST/arm/x/p.so"}}"#, arch_key())).unwrap();
    assert_eq!(library_path(&d).unwrap(), d.join("VST/arm/x/p.so"));
}
