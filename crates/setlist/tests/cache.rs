// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
// The on-device cache: atomic writes, offline loads, last good copy.

use std::fs;
use std::path::PathBuf;

use setlist::{write_atomic, Cache, CacheError, Set};

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("setlist-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The set-a fixture.
fn set_a() -> Set {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/set-a.json");
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap()
}

#[test]
fn save_then_load_round_trips() {
    let d = tmpdir("roundtrip");
    let cache = Cache::new(d.join("setlist.json"));
    let s = set_a();
    cache.save(&s).unwrap();
    assert_eq!(cache.load().unwrap(), s);
}

#[test]
fn save_leaves_no_temp_file_and_keeps_the_previous_as_bak() {
    let d = tmpdir("bak");
    let cache = Cache::new(d.join("setlist.json"));
    let mut s = set_a();
    cache.save(&s).unwrap();
    s.name = "Second".into();
    cache.save(&s).unwrap();
    let names: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(names.iter().all(|n| !n.contains(".tmp")), "{names:?}");
    assert_eq!(cache.load().unwrap().name, "Second");
    let bak: Set = serde_json::from_str(&fs::read_to_string(d.join("setlist.json.bak")).unwrap()).unwrap();
    assert_eq!(bak.name, set_a().name);
}

#[test]
fn a_half_written_file_falls_back_to_the_bak() {
    let d = tmpdir("half");
    let cache = Cache::new(d.join("setlist.json"));
    let s = set_a();
    cache.save(&s).unwrap();
    cache.save(&s).unwrap(); // now a .bak exists too
    let full = fs::read_to_string(d.join("setlist.json")).unwrap();
    fs::write(d.join("setlist.json"), &full[..full.len() / 2]).unwrap();
    assert_eq!(cache.load().unwrap(), s);
}

#[test]
fn missing_cache_is_reported() {
    let d = tmpdir("missing");
    let cache = Cache::new(d.join("setlist.json"));
    assert!(matches!(cache.load(), Err(CacheError::Missing)));
}

#[test]
fn a_newer_format_is_refused() {
    let d = tmpdir("format");
    let cache = Cache::new(d.join("setlist.json"));
    let mut v = serde_json::to_value(set_a()).unwrap();
    v["format"] = serde_json::json!(setlist::FORMAT + 1);
    fs::write(d.join("setlist.json"), v.to_string()).unwrap();
    assert!(matches!(cache.load(), Err(CacheError::Format(_))));
}

#[test]
fn write_atomic_replaces_whole_and_creates_dirs() {
    let d = tmpdir("atomic");
    let p = d.join("sub/dir/file.json");
    write_atomic(&p, b"one").unwrap();
    write_atomic(&p, b"two two").unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"two two");
    let left: Vec<_> = fs::read_dir(p.parent().unwrap()).unwrap().collect();
    assert_eq!(left.len(), 1);
}

#[test]
fn concurrent_write_atomic_calls_do_not_collide() {
    let d = tmpdir("concurrent");
    let p = d.join("shared.json");
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let p = p.clone();
            std::thread::spawn(move || {
                for i in 0..20 {
                    write_atomic(&p, format!("{t}:{i}").as_bytes()).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let left: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(left, vec!["shared.json"]);
}

