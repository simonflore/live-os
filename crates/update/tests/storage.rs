// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! tools/boot/storage.sh, hardware-free. The Live III's drives (a read-only system with an empty
//! /storage, a writable /data and /nvme) are real mounts in a mount namespace of the test's own;
//! where the machine allows none, those tests say so and pass.

use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

struct Unit {
    d: PathBuf,
}

impl Unit {
    fn new(name: &str) -> Unit {
        let d = std::env::temp_dir().join(format!("storage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in ["bin", "storage", "data", "nvme"] {
            std::fs::create_dir_all(d.join(f)).unwrap();
        }
        let u = Unit { d };
        u.tool("systemd-run", "echo \"$*\" >> \"$U/calls\"\nwhile [ \"$1\" != mount ]; do shift; done\nexec \"$@\"");
        u
    }

    fn tool(&self, name: &str, body: &str) {
        let p = self.d.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        Command::new("chmod").arg("+x").arg(&p).status().unwrap();
    }

    fn run(&self, storage: &str) -> (bool, String) {
        let out = Command::new("sh")
            .arg(Path::new(REPO).join("tools/boot/storage.sh"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.d.join("bin").display()))
            .env("U", &self.d)
            .env("LIVEOS_STORAGE", self.d.join(storage))
            .env("LIVEOS_DATA", self.d.join("data"))
            .env("LIVEOS_NVME", self.d.join("nvme"))
            .output()
            .unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    /// Runs `script` with `$S` the storage script, `$U/storage` empty and read-only, and the data and
    /// nvme folders writable. None: no mount namespaces here.
    fn live3(&self, script: &str) -> Option<(bool, String)> {
        if !Command::new("unshare").args(["-rm", "true"]).status().is_ok_and(|s| s.success()) {
            eprintln!("skipped: no mount namespace on this machine");
            return None;
        }
        let full = format!("mount -t tmpfs none \"$U/storage\" && mount -o remount,ro \"$U/storage\" || exit 90\n{script}");
        let out = Command::new("unshare")
            .args(["-rm", "sh", "-c", &full])
            .env("PATH", format!("{}:/usr/sbin:/usr/bin:/sbin:/bin", self.d.join("bin").display()))
            .env("U", &self.d)
            .env("S", Path::new(REPO).join("tools/boot/storage.sh"))
            .env("LIVEOS_STORAGE", self.d.join("storage"))
            .env("LIVEOS_DATA", self.d.join("data"))
            .env("LIVEOS_NVME", self.d.join("nvme"))
            .output()
            .unwrap();
        Some((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))))
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.d.join("calls")).unwrap_or_default()
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.d);
    }
}

#[test]
fn a_writable_storage_is_left_alone() {
    let u = Unit::new("key37");
    std::fs::write(u.d.join("storage/song"), "x").unwrap();
    let (ok, out) = u.run("storage");
    assert!(ok && out.is_empty() && u.calls().is_empty(), "{out}{}", u.calls());
    assert_eq!(std::fs::read_dir(u.d.join("storage")).unwrap().count(), 1, "no test file left");
    assert_eq!(std::fs::read_dir(u.d.join("nvme")).unwrap().count(), 0);
}

#[test]
fn a_live_iii_gets_its_internal_drive_and_the_players_folders() {
    let u = Unit::new("live3");
    std::fs::create_dir_all(u.d.join("nvme/VST2 Plugins/Theirs")).unwrap();
    std::fs::create_dir_all(u.d.join("nvme/MPC Documents")).unwrap();
    std::fs::create_dir_all(u.d.join("data/mpc-live-os/live")).unwrap();
    let Some((ok, out)) = u.live3(
        "sh \"$S\" && sh \"$S\" && [ -d \"$U/storage/mpc-live-os/live\" ] && [ -d \"$U/storage/VST2 Plugins/Theirs\" ] \
         && mkdir \"$U/storage/VST2 Plugins/Ours\" \"$U/storage/Launchers/live-os\"",
    ) else { return };
    assert!(ok, "{out}");
    assert_eq!(out.lines().count(), 1, "the second run finds it done: {out}");
    assert!(u.calls().starts_with("--quiet --wait --collect mount --bind"), "in a unit of its own: {}", u.calls());
    for made in ["nvme/VST2 Plugins/Ours", "nvme/Launchers/live-os"] {
        assert!(u.d.join(made).is_dir(), "the MPC app finds {made}");
    }
    assert!(!u.d.join("data/.liveos-write-test").exists());
}

#[test]
fn a_real_folder_in_data_is_kept_and_a_failing_systemd_run_does_not_matter() {
    let u = Unit::new("own");
    u.tool("systemd-run", "exit 1");
    std::fs::create_dir_all(u.d.join("data/VST2 Plugins/Mine")).unwrap();
    let Some((ok, out)) = u.live3("sh \"$S\" && [ -d \"$U/storage/VST2 Plugins/Mine\" ]") else { return };
    assert!(ok, "{out}");
    assert!(!u.d.join("data/VST2 Plugins").is_symlink());
}

#[test]
fn a_read_only_drive_with_files_on_it_is_not_covered() {
    let u = Unit::new("broken");
    let Some((ok, out)) = u.live3("mount -o remount,rw \"$U/storage\" && touch \"$U/storage/song\" && mount -o remount,ro \"$U/storage\" && sh \"$S\"") else { return };
    assert!(!ok && out.contains("cannot write") && u.calls().is_empty(), "{out}");
}

#[test]
fn no_storage_folder_is_an_error_and_binds_nothing() {
    let u = Unit::new("none");
    let (ok, out) = u.run("nowhere");
    assert!(!ok && out.contains("cannot write") && u.calls().is_empty(), "{out}");
}

#[test]
fn the_scripts_that_need_it_carry_and_run_it() {
    let read = |f: &str| std::fs::read_to_string(Path::new(REPO).join(f)).unwrap();
    assert!(read("tools/release/package.sh").contains("tools/boot/storage.sh"));
    let install = read("tools/release/install.sh");
    assert!(install.find("live/storage.sh\" || exit 1").unwrap() < install.find("mkdir -p").unwrap(), "before anything is written");
    assert!(install.contains("cp \"$HERE\"/live/storage.sh"));
    // A Key 37's start must not depend on it: only where Live OS is not in /storage.
    assert!(read("tools/boot/live-start.sh").contains("[ -d \"$LIVE/bin\" ] || sh \"$(dirname \"$0\")/storage.sh\""));
    for f in ["tools/boot/live-update.sh", "tools/release/uninstall.sh"] {
        assert!(read(f).contains("storage.sh"), "{f}");
    }
    let export = Path::new(REPO).join("tools/release/export.sh");
    if export.exists() {
        assert!(std::fs::read_to_string(export).unwrap().contains("\ntools/boot/storage.sh "));
    }
}
