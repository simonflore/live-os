// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Live OS tile for Akai's Launchers (tools/launchers/live-os), hardware-free: the folder against
//! the rules of Akai's launcher format (mpc-sdk features/code/launchers/docs/launcher-format.md, 3.11),
//! start.sh with a fake systemctl and systemd-run, and the scripts that must carry the folder.

use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn tile() -> PathBuf {
    Path::new(REPO).join("tools/launchers/live-os")
}

#[test]
fn the_folder_follows_akais_launcher_format() {
    let raw = std::fs::read_to_string(tile().join("launcher.json")).unwrap();
    let j: serde_json::Value = serde_json::from_str(&raw).expect("launcher.json must be strict JSON (comments make the MPC ignore it)");
    let o = j.as_object().expect("the top level must be an object");
    assert!(!o["name"].as_str().unwrap().trim().is_empty(), "name must not be empty");
    // Live OS runs on the 64-bit MPCs only: with file64 and no file, a 32-bit MPC shows no tile.
    assert!(o.get("file").is_none() && o.get("file32").is_none(), "only file64: Live OS is arm64 only");
    let f = o["file64"].as_str().unwrap();
    assert!(!f.is_empty() && !f.starts_with('/') && !f.split('/').any(|p| p == ".."), "file64 must stay inside the folder: {f}");
    let run = tile().join(f);
    assert!(run.is_file() && !std::fs::symlink_metadata(&run).unwrap().file_type().is_symlink(), "{f} must be a real file in the folder");
    assert!(f.to_ascii_lowercase().ends_with(".sh"), "a .sh needs no execute bit (exFAT, SD cards)");

    let png = std::fs::read(tile().join("button.png")).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "button.png must be a PNG");
    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!((w, h), (70, 70), "70 x 70, the size of the MPC's own mode icons");
}

#[test]
fn start_sh_is_plain_sh() {
    // The MPC runs it with BusyBox ash.
    let s = std::fs::read_to_string(tile().join("start.sh")).unwrap();
    for bad in ["[[", "function ", "$'", "<<<", "pushd", "${!"] {
        assert!(!s.contains(bad), "start.sh uses a bash feature ({bad}); the MPC runs it with BusyBox sh");
    }
    let out = Command::new("sh").arg("-n").arg(tile().join("start.sh")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// Runs start.sh in a copy of the tile with fake systemctl, systemd-run and sync. `active`: units
/// systemctl says run. `installed`: whether live-start.sh is there. (exit ok, calls log, last-start.log)
fn run(name: &str, active: &[&str], installed: bool) -> (bool, String, String) {
    let d = std::env::temp_dir().join(format!("launchers-tile-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let (bin, live, t) = (d.join("bin"), d.join("live"), d.join("tile"));
    for p in [&bin, &live, &t] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::copy(tile().join("start.sh"), t.join("start.sh")).unwrap();
    if installed {
        std::fs::write(live.join("live-start.sh"), "").unwrap();
    } else if name == "live3" {
        std::fs::create_dir_all(d.join("data/mpc-live-os/live")).unwrap();
        std::fs::write(d.join("data/mpc-live-os/live/live-start.sh"), "").unwrap();
    }
    let calls = d.join("calls");
    let fake = |n: &str, body: &str| {
        let p = bin.join(n);
        std::fs::write(&p, format!("#!/bin/sh\necho \"{n} $*\" >> '{}'\n{body}\n", calls.display())).unwrap();
        Command::new("chmod").arg("+x").arg(&p).status().unwrap();
    };
    let is_active = active.iter().map(|u| format!("[ \"$3\" = {u} ] && exit 0")).collect::<Vec<_>>().join("\n");
    fake("systemctl", &format!("[ \"$1\" = is-active ] || exit 0\n{is_active}\nexit 3"));
    fake("systemd-run", "exit 0");
    fake("sync", "exit 0");
    let out = Command::new("/bin/sh")
        .arg(t.join("start.sh"))
        .current_dir(&t)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("AZ0X_SCRIPT_SRCDIR", &t)
        .env("LIVEOS_LIVE", &live)
        .env("LIVEOS_DATA", d.join("data"))
        .output()
        .unwrap();
    let c = std::fs::read_to_string(&calls).unwrap_or_default();
    let log = std::fs::read_to_string(t.join("last-start.log")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&d);
    (out.status.success(), c, log)
}

#[test]
fn a_press_hands_live_start_to_its_own_unit_after_a_sync() {
    let (ok, calls, log) = run("press", &[], true);
    assert!(ok, "{calls}");
    let sync = calls.find("sync").expect("sync first");
    let start = calls.find("systemd-run --quiet --unit=mpc-live-launch --collect /bin/sh ").expect("live-start.sh in its own unit");
    assert!(sync < start && calls[start..].contains("live-start.sh"), "{calls}");
    assert!(log.contains("started live-start.sh"), "{log}");
}

#[test]
fn a_second_press_while_live_os_runs_does_nothing() {
    for unit in ["mpc-live", "mpc-live-launch"] {
        let (ok, calls, log) = run(unit, &[unit], true);
        assert!(ok && !calls.contains("systemd-run"), "{calls}");
        assert!(log.contains("already running"), "{log}");
    }
}

#[test]
fn without_live_os_installed_it_says_so_and_starts_nothing() {
    let (ok, calls, log) = run("missing", &[], false);
    assert!(!ok && !calls.contains("systemd-run") && !calls.contains("sync"), "{calls}");
    assert!(log.contains("not installed"), "{log}");
}

#[test]
fn on_a_live_iii_after_a_restart_it_starts_the_one_in_data() {
    let (ok, calls, log) = run("live3", &[], false);
    assert!(ok && calls.contains("data/mpc-live-os/live/live-start.sh"), "{calls}{log}");
}

#[test]
fn start_sh_has_unix_line_endings_and_logs_elsewhere_on_a_read_only_drive() {
    let s = std::fs::read_to_string(tile().join("start.sh")).unwrap();
    assert!(!s.contains('\r'), "LF line endings only (Akai's launcher checklist)");
    assert!(s.contains("|| LOG=/tmp/"), "a read-only drive must not lose the log");
}

#[test]
fn the_package_installer_and_uninstaller_carry_the_tile() {
    let read = |f: &str| std::fs::read_to_string(Path::new(REPO).join(f)).unwrap();
    assert!(read("tools/release/package.sh").contains("tools/launchers/live-os \"$OUT/Launchers/live-os\""));
    assert!(read("tools/release/install.sh").contains("/storage/Launchers/live-os"));
    assert!(read("tools/release/uninstall.sh").contains("rm -rf /storage/Launchers/live-os"));
    // export.sh is not in the public tree; here it must carry the folder there.
    let export = Path::new(REPO).join("tools/release/export.sh");
    if export.exists() {
        assert!(std::fs::read_to_string(export).unwrap().lines().any(|l| l.starts_with("DIRS=") && l.contains("tools/launchers")));
    }
}
