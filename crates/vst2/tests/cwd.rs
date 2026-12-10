// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
// Its own test binary: the working directory is process-wide.
use vst2::testing::{cwd_at_main, lib_name, testplug_path};
use vst2::Plugin;

#[test]
fn cwd_is_plugin_dir_only_during_main() {
    let here = std::env::current_dir().unwrap();
    let dir = std::env::temp_dir().join(format!("vst2 cwd {}/dir with spaces", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(testplug_path(), dir.join(lib_name())).unwrap();
    let p = Plugin::load(&dir.join(lib_name())).unwrap();
    assert_eq!(cwd_at_main(&p), dir.canonicalize().unwrap());
    assert_eq!(std::env::current_dir().unwrap(), here);
}
