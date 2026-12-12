// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Launcher loaded by our own host the way the MPC loads a plugin: it names itself as its
//! folder and skin expect, its text lines are parameters 0 and 1, a button press reaches it and
//! a project's chunk round-trips without pressing anything.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use vst2::abi::flags;
use vst2::Plugin;

fn lib() -> PathBuf {
    let name = if cfg!(target_os = "macos") { "libliveos_launcher.dylib" } else { "libliveos_launcher.so" };
    let exe = std::env::current_exe().unwrap();
    let beside = exe.with_file_name(name);
    if beside.exists() {
        return beside;
    }
    let profile = exe
        .ancestors()
        .find(|a| a.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "target"))
        .or_else(|| exe.ancestors().filter(|a| a.join("build").is_dir()).last())
        .expect("the target profile folder above the test")
        .to_path_buf();
    let mut found = Vec::new();
    walk(&profile, name, &mut found);
    found.sort_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
    found.pop().unwrap_or(beside)
}

fn walk(dir: &std::path::Path, name: &str, found: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, name, found);
        } else if p.file_name().is_some_and(|n| n == name) {
            found.push(p);
        }
    }
}

#[test]
fn it_loads_like_an_mpc_plugin_and_answers_a_press() {
    let root = std::env::temp_dir().join(format!("launcher-host-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("live")).unwrap();
    // A feed nobody answers, so the test does not depend on the build's LIVEOS_UPDATE_FEED.
    std::fs::write(root.join("live/update-feed"), "https://127.0.0.1:9/").unwrap();
    std::env::set_var("LIVEOS_LAUNCHER_ROOT", &root);
    std::env::set_var("LIVEOS_LAUNCHER_RUN", root.join("run"));

    let mut p = Plugin::load(&lib()).expect("load the Launcher");
    p.open_like_mpc(44100.0, 128, None).expect("open");
    let i = p.info();
    assert!(i.flags & flags::IS_SYNTH != 0);
    assert_eq!((i.num_inputs, i.num_outputs, i.num_params), (0, 2, 7));
    assert_eq!(p.name(), "Live OS Launcher");
    let names: Vec<String> = (0..7).map(|i| p.param_name(i)).collect();
    assert_eq!(names, ["Status", "Detail", "Install", "Update", "Start", "Remove", "PowerOn"]);
    assert_eq!(p.param_display(0), "Live OS is not installed");

    // Silent.
    let (mut l, mut r) = (vec![1.0; 128], vec![1.0; 128]);
    p.process(&[], &mut l, &mut r);
    assert!(l.iter().chain(&r).all(|x| *x == 0.0));

    // A project's state is a fixed chunk: restoring it presses nothing.
    let st = p.state();
    assert!(st.chunk.is_some());
    p.apply(&st);
    assert_eq!(p.param_display(0), "Live OS is not installed");

    // The text lines ignore writes (the host nudges parameter 0 on every prepare).
    p.set_parameter(0, 1.0);
    p.set_parameter(0, 0.0);
    assert_eq!(p.param_display(0), "Live OS is not installed");

    // A press reaches the plugin's thread: INSTALL against an unreachable feed fails and says so.
    p.set_parameter(2, 1.0);
    let t = Instant::now();
    while p.param_display(0) != "Install did not work" && t.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(p.param_display(0), "Install did not work");
    assert!(!p.param_display(1).is_empty(), "the reason is shown");
    assert_eq!(p.get_parameter(2), 0.0, "the button springs back");

    // AUTOSTART before an install: refused, and the toggle shows the real state (off).
    std::thread::sleep(Duration::from_millis(400));
    p.set_parameter(6, 1.0);
    let t = Instant::now();
    while !p.param_display(1).contains("INSTALL it first") && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(p.param_display(1).contains("INSTALL it first"), "{}", p.param_display(1));
    assert_eq!(p.get_parameter(6), 0.0);
    assert!(!root.join("live/autostart").exists());
    p.close();
}
