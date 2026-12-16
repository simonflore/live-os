// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! tools/boot/stock-check.sh, hardware-free: a fake MPC app, a list of tested md5s, and the scripts
//! that must run it (live-start.sh before it stops anything) or carry it (install, package, export).

use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("stock-check-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn md5(p: &Path) -> String {
    let out = Command::new("md5sum").arg(p).output().unwrap();
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
}

/// Runs the check on `app` (None: no MPC app there) with `list`; (passed, stdout + stderr).
fn check(d: &Path, app: Option<&str>, list: &str) -> (bool, String) {
    let bin = d.join("MPC");
    if let Some(a) = app {
        std::fs::write(&bin, a).unwrap();
    }
    std::fs::write(d.join("list"), list).unwrap();
    let out = Command::new("sh")
        .arg(Path::new(REPO).join("tools/boot/stock-check.sh"))
        .arg(d.join("list"))
        .env("LIVEOS_STOCK_BIN", &bin)
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn a_tested_mpc_app_passes_and_is_named() {
    let d = dir("known");
    std::fs::write(d.join("probe"), "the stock app 3.10.1").unwrap();
    let sum = md5(&d.join("probe"));
    let (ok, out) = check(&d, Some("the stock app 3.10.1"), &format!("# comment\n0123 3.9.0 Other\n{sum} 3.10.1 MPC Key 37 G2\n"));
    assert!(ok, "{out}");
    assert!(out.contains("3.10.1 MPC Key 37 G2"), "{out}");
}

#[test]
fn an_untested_mpc_app_is_refused_and_says_what_was_tested() {
    let d = dir("unknown");
    let (ok, out) = check(&d, Some("a newer stock app"), "0123456789abcdef0123456789abcdef 3.10.1 MPC Key 37 G2\n");
    assert!(!ok, "{out}");
    assert!(out.contains("keeps running"), "{out}");
    assert!(out.contains("3.10.1 MPC Key 37 G2"), "{out}");
}

#[test]
fn a_hash_in_a_comment_does_not_count() {
    let d = dir("comment");
    std::fs::write(d.join("probe"), "app").unwrap();
    let sum = md5(&d.join("probe"));
    let (ok, out) = check(&d, Some("app"), &format!("# {sum} 3.10.1 MPC Key 37 G2\n"));
    assert!(!ok, "{out}");
}

#[test]
fn no_mpc_app_or_no_list_is_refused() {
    let d = dir("missing");
    let (ok, out) = check(&d, None, "0123 3.10.1 MPC Key 37 G2\n");
    assert!(!ok, "{out}");
    let d = dir("nolist");
    std::fs::write(d.join("MPC"), "app").unwrap();
    let out = Command::new("sh")
        .arg(Path::new(REPO).join("tools/boot/stock-check.sh"))
        .arg(d.join("absent"))
        .env("LIVEOS_STOCK_BIN", d.join("MPC"))
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn the_shipped_list_names_only_real_md5s() {
    let list = std::fs::read_to_string(Path::new(REPO).join("tools/boot/stock-firmware")).unwrap();
    let lines: Vec<&str> = list.lines().filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty()).collect();
    assert!(!lines.is_empty(), "no tested MPC OS: Live OS would start nowhere");
    for l in lines {
        let sum = l.split_whitespace().next().unwrap();
        assert!(sum.len() == 32 && sum.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "not an md5: {l}");
        assert!(l.split_whitespace().count() >= 3, "needs a version and a model: {l}");
    }
}

#[test]
fn live_start_checks_before_it_stops_the_mpc_app() {
    let start = std::fs::read_to_string(Path::new(REPO).join("tools/boot/live-start.sh")).unwrap();
    let check = start.find("stock-check.sh\" \"$LIVE/stock-firmware\"").expect("live-start.sh must run stock-check.sh");
    let stop = start.find("systemctl stop acvs").unwrap();
    let copy = start.find("mkdir -p \"$RUN/bin\"").unwrap();
    assert!(check < stop && check < copy, "the check must come before anything runs or stops");
}

#[test]
fn the_package_and_its_installer_carry_the_check() {
    // Only exported files: this test also runs in the public tree (tools/release/export.sh), which has
    // no export.sh or deploy.sh. Here, export.sh must carry both files into it.
    let exported = ["tools/release/package.sh", "tools/release/install.sh"];
    let private = ["tools/release/export.sh", "tools/boot/deploy.sh"];
    for f in exported.iter().chain(private.iter().filter(|f| Path::new(REPO).join(f).exists())) {
        let s = std::fs::read_to_string(Path::new(REPO).join(f)).unwrap();
        assert!(s.contains("stock-check.sh") && s.contains("stock-firmware"), "{f} must carry stock-check.sh and stock-firmware");
    }
}

#[test]
fn live_start_frees_the_plugin_managers_port() {
    // Open MPC's Plugin Manager daemon holds port 8790, which Live OS's web page needs.
    let start = std::fs::read_to_string(Path::new(REPO).join("tools/boot/live-start.sh")).unwrap();
    let acvs = start.find("systemctl stop acvs").unwrap();
    let pm = start.find("systemctl stop openmpc-pm-daemon").expect("live-start.sh must stop the Plugin Manager daemon");
    assert!(pm > acvs, "after the MPC app, which would start it again");
}
