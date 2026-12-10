// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
// The extension contract: a folder with extension.toml whose command answers `fetch` and `list` with JSON.
// The extensions here are small shell scripts, so these tests need sh and nothing else.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use setlist::{discover, find_extension, CommandSource, Library, Shelf, Source};

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("setlist-ext-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn set_a_json() -> String {
    fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/set-a.json")).unwrap()
}

/// An extension folder `name` under `root` with this manifest and a `run` script.
fn extension(root: &Path, name: &str, manifest: &str, script: &str) -> PathBuf {
    let d = root.join(name);
    fs::create_dir_all(d.join("bin")).unwrap();
    fs::write(d.join("extension.toml"), manifest).unwrap();
    let run = d.join("bin/run");
    fs::write(&run, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

const SETLIST: &str = "name = \"Band app\"\nversion = \"1.0\"\napi = 1\nprovides = [\"setlist\", \"library\"]\ncommand = \"bin/run\"\n";

#[test]
fn discover_lists_extensions_by_folder_and_skips_other_api_versions() {
    let root = tmpdir("discover");
    extension(&root, "b-band", SETLIST, "exit 0");
    extension(&root, "a-old", "name = \"Old\"\napi = 2\nprovides = [\"setlist\"]\ncommand = \"bin/run\"\n", "exit 0");
    extension(&root, "c-presets", "name = \"Importer\"\napi = 1\nprovides = [\"presets\"]\ncommand = \"bin/run\"\n", "exit 0");
    fs::create_dir_all(root.join("d-broken")).unwrap();
    fs::write(root.join("d-broken/extension.toml"), "this is not toml [").unwrap();
    let names: Vec<String> = discover(&root).iter().map(|e| e.manifest.name.clone()).collect();
    assert_eq!(names, ["Band app", "Importer"]);
    assert_eq!(find_extension(&root, "setlist").map(|e| e.manifest.name), Some("Band app".into()));
    assert!(find_extension(&root, "nothing").is_none());
    assert!(discover(&root.join("missing")).is_empty(), "no folder: no extensions");
}

#[test]
fn fetch_passes_today_wanted_and_the_cached_set_and_reads_the_set_back() {
    let root = tmpdir("fetch");
    // Echoes its arguments and stdin into files, then prints set-a.
    let out = root.join("seen");
    let script = format!(
        "echo \"$@\" > '{o}.args'\ncat > '{o}.stdin'\necho \"$LIVEOS_EXTENSION_DIR\" > '{o}.dir'\ncat '{set}'",
        o = out.display(),
        set = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/set-a.json").display()
    );
    let dir = extension(&root, "band", SETLIST, &script);
    let src = CommandSource::new(find_extension(&root, "setlist").unwrap());
    assert_eq!(src.name(), "Band app");
    let current: setlist::Set = serde_json::from_str(&set_a_json()).unwrap();
    let set = src.fetch(Some("set-a"), Some(&current), "2026-12-12").unwrap();
    assert_eq!(set, current);
    assert_eq!(fs::read_to_string(root.join("seen.args")).unwrap().trim(), "fetch --today 2026-12-12 --wanted set-a");
    let stdin: setlist::Set = serde_json::from_str(&fs::read_to_string(root.join("seen.stdin")).unwrap()).unwrap();
    assert_eq!(stdin, current, "the cached set on stdin");
    assert_eq!(fs::read_to_string(root.join("seen.dir")).unwrap().trim(), dir.display().to_string());
    src.fetch(None, None, "2026-12-12").unwrap();
    assert_eq!(fs::read_to_string(root.join("seen.args")).unwrap().trim(), "fetch --today 2026-12-12");
    assert_eq!(fs::read_to_string(root.join("seen.stdin")).unwrap(), "", "no cached set: empty stdin");
}

#[test]
fn a_failing_command_gives_its_last_stderr_line() {
    let root = tmpdir("fail");
    extension(&root, "band", SETLIST, "echo 'connecting' >&2\necho 'no key file' >&2\nexit 3");
    let src = CommandSource::new(find_extension(&root, "setlist").unwrap());
    let e = src.fetch(None, None, "2026-12-12").unwrap_err().to_string();
    assert_eq!(e, "Band app: no key file");
    extension(&root, "band", SETLIST, "exit 4");
    let e = src.fetch(None, None, "2026-12-12").unwrap_err().to_string();
    assert_eq!(e, "Band app: stopped with exit code 4");
    extension(&root, "band", SETLIST, "echo 'not json'");
    let e = src.fetch(None, None, "2026-12-12").unwrap_err().to_string();
    assert!(e.starts_with("Band app: did not print a set:"), "{e}");
}

#[test]
fn a_command_that_hangs_is_stopped_after_the_timeout() {
    let root = tmpdir("hang");
    extension(&root, "band", SETLIST, "sleep 10");
    let src = CommandSource::new(find_extension(&root, "setlist").unwrap()).with_timeout(Duration::from_millis(300));
    let t = std::time::Instant::now();
    let e = src.fetch(None, None, "2026-12-12").unwrap_err().to_string();
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert_eq!(e, "Band app: no answer in 0.3 s");
}

#[test]
fn list_asks_for_a_shelf_and_reads_items() {
    let root = tmpdir("list");
    let out = root.join("args");
    let script = format!(
        "echo \"$@\" > '{}'\necho '[{{\"id\":\"group:g-1\",\"name\":\"90s Medley\",\"info\":\"Medley · 9\"}}]'",
        out.display()
    );
    extension(&root, "band", SETLIST, &script);
    let src = CommandSource::new(find_extension(&root, "library").unwrap());
    let items = src.list(Shelf::Groups, "2026-12-12").unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].id.as_str(), items[0].name.as_str(), items[0].info.as_str()), ("group:g-1", "90s Medley", "Medley · 9"));
    assert_eq!(fs::read_to_string(&out).unwrap().trim(), "list groups --today 2026-12-12");
}
