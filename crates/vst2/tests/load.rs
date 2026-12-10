// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use std::path::{Path, PathBuf};
use vst2::abi::flags;
use vst2::testing::testplug_path;
use vst2::{Plugin, PluginError};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vst2-test-{}-{}", name, std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn system_lib() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/usr/lib/libSystem.B.dylib")
    } else {
        ["/lib/aarch64-linux-gnu/libc.so.6", "/lib/x86_64-linux-gnu/libc.so.6", "/lib/libc.so.6", "/usr/lib/libc.so.6"]
            .iter().map(PathBuf::from).find(|p| p.exists()).expect("libc")
    }
}

#[test]
fn loads_testplug() {
    let p = Plugin::load(&testplug_path()).unwrap();
    let i = p.info();
    assert_eq!((i.num_inputs, i.num_outputs, i.num_params, i.num_programs), (0, 2, 2, 2));
    assert!(i.flags & flags::IS_SYNTH != 0);
}

#[test]
fn missing_file_is_not_found() {
    assert!(matches!(Plugin::load(Path::new("/nope/x.so")), Err(PluginError::NotFound)));
}

#[test]
fn non_library_is_rejected() {
    let text_file = temp_dir("text").join("not a plugin.so");
    std::fs::write(&text_file, "hello").unwrap();
    let r = Plugin::load(&text_file);
    assert!(matches!(r, Err(PluginError::NotALibrary(_))), "{:?}", r.err());
}

#[test]
fn library_without_entry_is_rejected() {
    assert!(matches!(Plugin::load(&system_lib()), Err(PluginError::NoEntryPoint)));
}
