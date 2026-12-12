// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Export, list, restore and undo, on temp folders standing in for /storage and a card.

use std::fs;
use std::path::{Path, PathBuf};

use setup::*;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("setup-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn text(root: &Path, rel: &str) -> Option<String> {
    fs::read_to_string(root.join(rel)).ok()
}

/// A unit with band A's setup, Live OS itself and an extension with a key.
fn band_a(root: &Path) {
    put(root, "global.json", r#"{"line_db": -3.0}"#);
    put(root, "global.json.bak", r#"{"line_db": -2.0}"#);
    put(root, "devices.json", r#"{"devices": [{"name": "Piano", "plugin": "Acme - VST - Stage Piano"}]}"#);
    put(root, "setlist.json", r#"{"name": "Band A set"}"#);
    put(root, "sounds/song-1.json", r#"{"steps": {"a": {"layers": [{"plugin": "TAL - VST - U-NO-62"}]}}}"#);
    put(root, "sounds/song-1.json.bak", "old");
    put(root, "sounds/song-2.json.tmp99", "half");
    put(root, "library/sounds/pad.json", r#"{"layer": {"plugin": "OB-Xd"}}"#);
    put(root, "library/trash/sounds/gone.json", "{}");
    put(root, "samples/amen/sample.json", "{}");
    put(root, "samples/amen/audio.wav", "RIFF....");
    put(root, "samples/trash/old/sample.json", "{}");
    put(root, "live/live.conf", "unit settings");
    put(root, "live/position", "3 1");
    put(root, "extensions/myservice/key", "SECRET");
}

fn opts() -> ExportOptions {
    ExportOptions { with_samples: true, made_by: "test".into() }
}

fn none(_: u64, _: u64, _: &str) {}

#[test]
fn export_holds_the_players_files_and_nothing_of_the_unit() {
    let (root, card) = (tmp("exp-root"), tmp("exp-card"));
    band_a(&root);
    let dir = export(&root, &card, "Band A", &opts(), &mut none).unwrap();
    assert_eq!(dir, card.join("Band A"));
    let m = read(&dir).unwrap();
    let paths: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        ["devices.json", "global.json", "library/sounds/pad.json", "samples/amen/audio.wav", "samples/amen/sample.json", "setlist.json", "sounds/song-1.json"]
    );
    assert!(m.files.iter().all(|f| f.sha256.as_ref().is_some_and(|s| s.len() == 64)));
    assert_eq!(m.plugins, ["Acme - VST - Stage Piano", "OB-Xd", "TAL - VST - U-NO-62"]);
    assert_eq!(m.extensions, ["myservice"]);
    assert_eq!((m.songs, m.presets, m.samples), (1, 1, 1));
    assert_eq!(text(&dir, "files/sounds/song-1.json"), text(&root, "sounds/song-1.json"));
    // No key, no unit settings anywhere in it.
    let all = fs::read_dir(dir.join("files")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
    assert!(!all.contains(&"live".to_string()) && !all.contains(&"extensions".to_string()));
}

#[test]
fn without_samples_the_setup_does_not_cover_them() {
    let (root, card) = (tmp("nos-root"), tmp("nos-card"));
    band_a(&root);
    let dir = export(&root, &card, "Lean", &ExportOptions { with_samples: false, made_by: String::new() }, &mut none).unwrap();
    let m = read(&dir).unwrap();
    assert!(!m.has_samples());
    assert!(m.files.iter().all(|f| !f.path.starts_with("samples/")));
    // Restoring it keeps the unit's samples.
    let other = tmp("nos-other");
    put(&other, "samples/kick/sample.json", "{}");
    request(&other, &dir).unwrap();
    resume(&other, &mut none).unwrap().unwrap();
    assert!(other.join("samples/kick/sample.json").exists());
}

#[test]
fn exporting_again_under_the_same_name_replaces_it_whole() {
    let (root, card) = (tmp("again-root"), tmp("again-card"));
    band_a(&root);
    export(&root, &card, "Band A", &opts(), &mut none).unwrap();
    fs::remove_file(root.join("library/sounds/pad.json")).unwrap();
    let dir = export(&root, &card, "Band A", &opts(), &mut none).unwrap();
    assert!(!dir.join("files/library/sounds/pad.json").exists());
    assert_eq!(list(&card).len(), 1);
    assert!(!card.join("Band A.old").exists() && !card.join("Band A.partial").exists());
}

#[test]
fn swapping_bands_leaves_nothing_of_the_other_and_keeps_it_as_a_backup() {
    let (a, b, card) = (tmp("swap-a"), tmp("swap-b"), tmp("swap-card"));
    band_a(&a);
    put(&b, "global.json", r#"{"line_db": 0.0}"#);
    put(&b, "sounds/hit.json", "{}");
    let band_b = export(&b, &card, "Band B", &opts(), &mut none).unwrap();

    request(&a, &band_b).unwrap();
    assert!(pending(&a));
    let done = resume(&a, &mut none).unwrap().unwrap();
    assert!(!pending(&a));
    assert_eq!(done.name, "Band B");
    assert_eq!(text(&a, "global.json").unwrap(), r#"{"line_db": 0.0}"#);
    assert!(a.join("sounds/hit.json").exists());
    // Band A's songs, presets, samples, set and even the .bak copies are gone from the unit...
    for gone in ["sounds/song-1.json", "sounds/song-1.json.bak", "library/sounds/pad.json", "samples/amen/sample.json", "setlist.json", "global.json.bak", "devices.json"] {
        assert!(!a.join(gone).exists(), "{gone} left behind");
    }
    // ...but Live OS, its unit settings and the extensions are untouched.
    assert_eq!(text(&a, "live/live.conf").unwrap(), "unit settings");
    assert_eq!(text(&a, "extensions/myservice/key").unwrap(), "SECRET");
    // The backup is a setup of band A and restores it.
    let backs = backups(&a);
    assert_eq!(backs.len(), 1);
    assert_eq!(backs[0].folder, done.backup);
    assert_eq!(backs[0].manifest.name, "Before Band B");
    assert_eq!(backs[0].manifest.plugins.len(), 3);
    request(&a, &done.backup).unwrap();
    resume(&a, &mut none).unwrap().unwrap();
    assert_eq!(text(&a, "global.json").unwrap(), r#"{"line_db": -3.0}"#);
    assert!(a.join("sounds/song-1.json").exists() && a.join("samples/amen/audio.wav").exists() && !a.join("sounds/hit.json").exists());
    assert!(!a.join(STAGING).exists());
}

#[test]
fn a_damaged_or_pulled_card_changes_nothing() {
    let (a, card) = (tmp("dmg-a"), tmp("dmg-card"));
    band_a(&a);
    let mut b = tmp("dmg-b");
    put(&b, "sounds/hit.json", "{}");
    put(&b, "global.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    fs::write(dir.join("files/sounds/hit.json"), "{ changed }").unwrap();
    request(&a, &dir).unwrap();
    let e = resume(&a, &mut none).unwrap_err();
    assert!(e.contains("nothing changed") && e.contains("sounds/hit.json"), "{e}");
    assert!(!pending(&a) && !a.join(STAGING).exists());
    assert!(a.join("sounds/song-1.json").exists());
    assert!(backups(&a).is_empty());

    // Pulled before the restart.
    b = export(&b, &card, "B2", &opts(), &mut none).unwrap();
    request(&a, &b).unwrap();
    fs::remove_dir_all(&b).unwrap();
    assert!(resume(&a, &mut none).unwrap_err().contains("nothing changed"));
    assert_eq!(text(&a, "global.json").unwrap(), r#"{"line_db": -3.0}"#);
}

#[test]
fn a_power_cut_in_the_middle_of_the_swap_finishes_on_the_next_start() {
    let (a, b, card) = (tmp("cut-a"), tmp("cut-b"), tmp("cut-card"));
    band_a(&a);
    put(&b, "global.json", "{}");
    put(&b, "sounds/hit.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    request(&a, &dir).unwrap();
    // Copy and check, then stop as if the power went after `sounds` was swapped only.
    let pend: serde_json::Value = serde_json::from_slice(&fs::read(a.join(PENDING)).unwrap()).unwrap();
    let backup = a.join(BACKUPS).join(pend["backup"].as_str().unwrap()).join(FILES);
    let staged = a.join(STAGING).join(FILES);
    for (n, f) in read(&dir).unwrap().files.iter().enumerate() {
        put(&staged, &f.path, &text(&dir.join(FILES), &f.path).unwrap());
        let _ = n;
    }
    fs::copy(dir.join(MANIFEST), a.join(STAGING).join(MANIFEST)).unwrap();
    let mut p = pend.clone();
    p["stage"] = "swap".into();
    fs::write(a.join(PENDING), p.to_string()).unwrap();
    fs::create_dir_all(&backup).unwrap();
    fs::rename(a.join("sounds"), backup.join("sounds")).unwrap();
    fs::rename(staged.join("sounds"), a.join("sounds")).unwrap();

    let done = resume(&a, &mut none).unwrap().unwrap();
    assert!(a.join("sounds/hit.json").exists() && !a.join("sounds/song-1.json").exists());
    assert_eq!(text(&a, "global.json").unwrap(), "{}");
    assert!(done.backup.join("files/sounds/song-1.json").exists());
    assert!(done.backup.join("files/global.json").exists());
    assert!(!pending(&a));
}

#[test]
fn a_power_cut_after_a_file_the_unit_did_not_have_was_put_in_keeps_it_on_the_unit() {
    let (a, b, card) = (tmp("cutnew-a"), tmp("cutnew-b"), tmp("cutnew-card"));
    put(&a, "sounds/song-1.json", "{}"); // a unit with songs but no global settings yet
    put(&b, "global.json", r#"{"line_db": -6.0}"#);
    put(&b, "sounds/hit.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    request(&a, &dir).unwrap();
    // Copy and check, then stop as if the power went right after the first item, `global.json`
    // (which the unit had none of, so nothing went into the backup), was put in.
    let pend: serde_json::Value = serde_json::from_slice(&fs::read(a.join(PENDING)).unwrap()).unwrap();
    let staged = a.join(STAGING).join(FILES);
    for f in &read(&dir).unwrap().files {
        put(&staged, &f.path, &text(&dir.join(FILES), &f.path).unwrap());
    }
    fs::copy(dir.join(MANIFEST), a.join(STAGING).join(MANIFEST)).unwrap();
    let mut p = pend.clone();
    p["stage"] = "swap".into();
    fs::write(a.join(PENDING), p.to_string()).unwrap();
    fs::rename(staged.join("global.json"), a.join("global.json")).unwrap();

    let done = resume(&a, &mut none).unwrap().unwrap();
    assert_eq!(text(&a, "global.json").as_deref(), Some(r#"{"line_db": -6.0}"#), "the restored settings stay on the unit");
    assert!(!done.backup.join("files/global.json").exists(), "the unit had no settings to keep");
    assert!(a.join("sounds/hit.json").exists() && !a.join("sounds/song-1.json").exists());
    assert!(done.backup.join("files/sounds/song-1.json").exists());
    assert!(!pending(&a));
}

#[test]
fn only_the_newest_backups_are_kept() {
    let (a, b, card) = (tmp("keep-a"), tmp("keep-b"), tmp("keep-card"));
    put(&b, "global.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    for i in 0..5 {
        fs::create_dir_all(a.join(BACKUPS).join(format!("{BACKUP_PREFIX}2026010{i}-000000"))).unwrap();
    }
    fs::create_dir_all(a.join(BACKUPS).join("stage-arm64.so.20261120")).unwrap();
    request(&a, &dir).unwrap();
    resume(&a, &mut none).unwrap().unwrap();
    let mut left: Vec<String> = fs::read_dir(a.join(BACKUPS)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left.len(), KEEP_BACKUPS + 1, "{left:?}");
    assert!(left.contains(&"stage-arm64.so.20261120".to_string()), "other backups are not ours to remove");
    assert!(!left.contains(&format!("{BACKUP_PREFIX}20260100-000000")));
}

#[test]
fn a_restore_waits_alone_and_can_be_called_off_before_it_starts() {
    let (a, b, card) = (tmp("one-a"), tmp("one-b"), tmp("one-card"));
    band_a(&a);
    put(&b, "global.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    request(&a, &dir).unwrap();
    assert!(request(&a, &dir).unwrap_err().contains("already waiting"));
    assert!(cancel(&a).unwrap());
    assert!(!pending(&a));
    assert!(resume(&a, &mut none).unwrap().is_none());
    assert_eq!(text(&a, "global.json").unwrap(), r#"{"line_db": -3.0}"#);
}

#[test]
fn a_manifest_that_reaches_outside_its_items_is_refused() {
    let (b, card) = (tmp("evil-b"), tmp("evil-card"));
    put(&b, "global.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    let mut m: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(MANIFEST)).unwrap()).unwrap();
    m["files"][0]["path"] = "../live/live.conf".into();
    fs::write(dir.join(MANIFEST), m.to_string()).unwrap();
    assert!(read(&dir).is_err());
    m["files"][0]["path"] = "live/live.conf".into();
    fs::write(dir.join(MANIFEST), m.to_string()).unwrap();
    assert!(read(&dir).is_err());
    m["format"] = (FORMAT + 1).into();
    m["files"][0]["path"] = "global.json".into();
    fs::write(dir.join(MANIFEST), m.to_string()).unwrap();
    assert!(read(&dir).unwrap_err().contains("newer Live OS"));
}

#[test]
fn names_fit_a_fat_card_and_missing_plugins_are_named() {
    assert_eq!(folder_name("Band: A/B?"), "Band- A-B-");
    assert_eq!(folder_name("  ..  "), "Setup");
    let plugins = tmp("plug");
    fs::create_dir_all(plugins.join("OB-Xd")).unwrap();
    let m = Manifest {
        format: 1,
        name: "x".into(),
        created: "2026-12-10T13:30:00Z".into(),
        made_by: String::new(),
        items: vec![],
        files: vec![],
        plugins: vec!["OB-Xd".into(), "JN-106".into()],
        extensions: vec![],
        songs: 0,
        presets: 0,
        samples: 0,
    };
    assert_eq!(missing_plugins(&m, &plugins), ["JN-106"]);
    assert_eq!(size_text(1500), "2 KB");
    assert_eq!(size_text(12 * 1024 * 1024), "12 MB");
    assert!(stamp().len() == 15 && !stamp().contains(':'));
    std::env::set_var("TZ", "UTC");
    assert_eq!(when_text("2026-12-10T13:30:00Z"), "10 Dec 2026 13:30");
}

#[test]
fn format_zero_is_refused() {
    let (b, card) = (tmp("fmt0-b"), tmp("fmt0-card"));
    put(&b, "global.json", "{}");
    let dir = export(&b, &card, "B", &opts(), &mut none).unwrap();
    let mut m: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(MANIFEST)).unwrap()).unwrap();
    m["format"] = 0.into();
    fs::write(dir.join(MANIFEST), m.to_string()).unwrap();
    assert!(read(&dir).is_err());
}

#[test]
fn long_folder_names_do_not_end_in_dots_or_spaces() {
    let dotted = format!("{}...tail", "a".repeat(63));
    let out = folder_name(&dotted);
    assert_eq!(out, "a".repeat(63));
    assert!(!out.ends_with('.') && !out.ends_with(' '));

    let spaced = format!("{}   tail", "b".repeat(62));
    let out = folder_name(&spaced);
    assert_eq!(out, "b".repeat(62));
    assert!(!out.ends_with('.') && !out.ends_with(' '));

    let only_dots_after_prefix = format!("{}....", ".".repeat(70));
    assert_eq!(folder_name(&only_dots_after_prefix), "Setup");
}

#[test]
fn manifest_bytes_saturates_and_request_rejects_overflowing_sizes() {
    let m = Manifest {
        format: FORMAT,
        name: "Huge".into(),
        created: "2026-12-10T13:30:00Z".into(),
        made_by: String::new(),
        items: vec!["global.json".into(), "devices.json".into()],
        files: vec![
            Entry { path: "global.json".into(), size: u64::MAX - 10, sha256: None },
            Entry { path: "devices.json".into(), size: 100, sha256: None },
        ],
        plugins: vec![],
        extensions: vec![],
        songs: 0,
        presets: 0,
        samples: 0,
    };
    assert_eq!(m.bytes(), u64::MAX);

    let (root, card) = (tmp("ovf-root"), tmp("ovf-card"));
    let dir = card.join("Huge");
    fs::create_dir_all(dir.join(FILES)).unwrap();
    fs::write(dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
    let err = request(&root, &dir).unwrap_err();
    assert!(err.contains("Not enough room"), "{err}");
    assert!(!pending(&root));
}

#[cfg(unix)]
#[test]
fn restore_rejects_symlinks_in_setup_folder() {
    use std::os::unix::fs::symlink;

    // 1. Leaf file replaced by a symlink pointing outside the setup folder.
    let (a, b, card) = (tmp("sym-a"), tmp("sym-b"), tmp("sym-card"));
    band_a(&a);
    let secret = tmp("sym-secret").join("secret.txt");
    fs::write(&secret, "TOPSECRET").unwrap();
    put(&b, "global.json", "TOPSECRET");
    let dir = export(&b, &card, "Sym", &opts(), &mut none).unwrap();
    let target = dir.join(FILES).join("global.json");
    fs::remove_file(&target).unwrap();
    symlink(&secret, &target).unwrap();

    request(&a, &dir).unwrap();
    let err = resume(&a, &mut none).unwrap_err();
    assert!(err.contains("nothing changed"), "{err}");
    assert_eq!(text(&a, "global.json").unwrap(), r#"{"line_db": -3.0}"#);
    assert!(!pending(&a));

    // 2. Intermediate directory replaced by a symlink.
    let (a2, b2, card2) = (tmp("symdir-a"), tmp("symdir-b"), tmp("symdir-card"));
    band_a(&a2);
    let ext_dir = tmp("symdir-ext");
    fs::write(ext_dir.join("hit.json"), "{}").unwrap();
    put(&b2, "sounds/hit.json", "{}");
    let dir2 = export(&b2, &card2, "SymDir", &opts(), &mut none).unwrap();
    fs::remove_dir_all(dir2.join(FILES).join("sounds")).unwrap();
    symlink(&ext_dir, dir2.join(FILES).join("sounds")).unwrap();

    request(&a2, &dir2).unwrap();
    let err2 = resume(&a2, &mut none).unwrap_err();
    assert!(err2.contains("nothing changed"), "{err2}");
    assert!(a2.join("sounds/song-1.json").exists());
    assert!(!pending(&a2));
}
