// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! tools/release/leak-check.sh and export.sh's refusal of a wrong DEST, hardware-free.

use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("release-tools-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs leak-check.sh on `tree` with the pattern and allow files in `d`; (passed, output).
fn leak_check(d: &Path, patterns: &str, allow: Option<&str>, tree: &Path) -> (bool, String) {
    std::fs::write(d.join("leak-patterns"), patterns).unwrap();
    if let Some(a) = allow {
        std::fs::write(d.join("leak-allow"), a).unwrap();
    }
    let out = Command::new("sh")
        .arg(Path::new(REPO).join("tools/release/leak-check.sh"))
        .arg(tree)
        .env("LIVEOS_LEAK_PATTERNS", d.join("leak-patterns"))
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn a_forbidden_name_is_found() {
    let d = dir("found");
    let t = d.join("tree");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("a.rs"), "// made by Somebody\n").unwrap();
    let (ok, out) = leak_check(&d, "# a comment\nsomebody\n", None, &t);
    assert!(!ok, "{out}");
    assert!(out.contains("a.rs") && out.contains("somebody"), "{out}");
}

#[test]
fn a_clean_tree_passes() {
    let d = dir("clean");
    let t = d.join("tree");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("a.rs"), "fn main() {}\n").unwrap();
    let (ok, out) = leak_check(&d, "somebody\n", None, &t);
    assert!(ok, "{out}");
}

#[test]
fn an_empty_pattern_file_fails_instead_of_passing_everything() {
    let d = dir("empty");
    let t = d.join("tree");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("a.rs"), "// made by Somebody\n").unwrap();
    let (ok, out) = leak_check(&d, "# only comments\n\n", None, &t);
    assert!(!ok, "{out}");
    assert!(out.contains("no patterns"), "{out}");
}

#[test]
fn an_allowed_phrase_passes_on_its_own() {
    let d = dir("allowed");
    let t = d.join("tree");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("a.rs"), "// Copyright (C) 2026 Acme\n").unwrap();
    let (ok, out) = leak_check(&d, "acme\n", Some("# allowed\nCopyright \\(C\\) 2026 Acme\n"), &t);
    assert!(ok, "{out}");
}

#[test]
fn a_forbidden_name_beside_an_allowed_phrase_still_counts() {
    let d = dir("beside");
    let t = d.join("tree");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("a.rs"), "// Copyright (C) 2026 Acme, tuned by Somebody\n").unwrap();
    let (ok, out) = leak_check(&d, "acme\nsomebody\n", Some("Copyright \\(C\\) 2026 Acme\n"), &t);
    assert!(!ok, "{out}");
    assert!(out.contains("somebody"), "{out}");
    assert!(!out.contains("acme"), "the allowed name is not reported: {out}");
}

/// export.sh runs from the development repository only; the exported tree (which has no extensions/
/// and no git history of its own while its tests run) skips the export tests.
fn dev_repo() -> bool {
    let here = Path::new(REPO);
    let yes = here.join("extensions").is_dir() && here.join(".git").exists();
    if !yes {
        eprintln!("skipped: export.sh is tested in the development repository only");
    }
    yes
}

/// Runs export.sh with DEST from `cwd`; (passed, output). The DEST checks come before any copy or build.
fn export(cwd: &Path, dest: &str) -> (bool, String) {
    let d = dir("export-patterns");
    std::fs::write(d.join("leak-patterns"), "somebody\n").unwrap();
    let out = Command::new("sh")
        .arg(Path::new(REPO).join("tools/release/export.sh"))
        .arg(dest)
        .arg("0.0.0")
        .arg("--no-test")
        .current_dir(cwd)
        .env("LIVEOS_LEAK_PATTERNS", d.join("leak-patterns"))
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn export_refuses_this_repository_as_dest() {
    if !dev_repo() {
        return;
    }
    let (ok, out) = export(Path::new(REPO), ".");
    assert!(!ok, "{out}");
    assert!(out.contains("inside this repository"), "{out}");
}

#[test]
fn export_refuses_a_folder_inside_this_repository() {
    if !dev_repo() {
        return;
    }
    let (ok, out) = export(Path::new(REPO), "target/not-yet-made/export");
    assert!(!ok, "{out}");
    assert!(out.contains("inside this repository"), "{out}");
    assert!(!Path::new(REPO).join("target/not-yet-made").exists(), "nothing was made");
}

#[test]
fn export_takes_a_relative_dest_from_the_callers_folder() {
    if !dev_repo() {
        return;
    }
    // From a folder outside the repository, "out" is that folder's, not the repository's: it passes
    // the checks (a folder with files and no git refuses, so the run stops before any copy).
    let d = dir("relative");
    std::fs::create_dir_all(d.join("out")).unwrap();
    std::fs::write(d.join("out/file"), "x").unwrap();
    let (ok, out) = export(&d, "out");
    assert!(!ok, "{out}");
    assert!(out.contains("files but no git"), "{out}");
    assert!(out.contains(&d.join("out").display().to_string()), "{out}");
}

#[test]
fn export_refuses_a_clone_of_this_repository() {
    if !dev_repo() {
        return;
    }
    let d = dir("clone");
    let c = d.join("clone");
    let st = Command::new("git").args(["clone", "-q", "--no-checkout", REPO]).arg(&c).status().unwrap();
    assert!(st.success());
    let (ok, out) = export(&d, c.to_str().unwrap());
    assert!(!ok, "{out}");
    assert!(out.contains("this repository's history"), "{out}");
}

#[test]
fn a_forbidden_name_after_a_nul_byte_in_a_binary_is_found() {
    let d = dir("binary");
    let t = d.join("tree");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("lib.so"), b"\x7fELF\x00\x01\x02 Copyright (C) 2026 Acme\x00 built by Somebody\x00").unwrap();
    let (ok, out) = leak_check(&d, "acme\nsomebody\n", Some("Copyright \\(C\\) 2026 Acme\n"), &t);
    assert!(!ok, "{out}");
    assert!(out.contains("lib.so") && out.contains("somebody"), "{out}");
}
