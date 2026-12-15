// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Installs every plugin of a local catalog.json from the zips beside it, through the same parse and
//! install code as Get plugins (sha256 and folder checks included). Used to try Live OS's own
//! packages (tools/lv2/catalog.sh) before they are uploaded.
//!     cargo run -p rig --example install_local -- <release dir> "<VST2 Plugins folder>" [arch]
fn main() {
    let mut a = std::env::args().skip(1);
    let (dir, plugins) = (a.next().expect("a release dir"), a.next().expect("a plugins folder"));
    let arch = a.next().unwrap_or_else(|| rig::catalog::ARCH.to_string());
    let dir = std::path::Path::new(&dir);
    let text = std::fs::read_to_string(dir.join("catalog.json")).expect("catalog.json");
    let v: serde_json::Value = serde_json::from_str(&text).expect("catalog.json is not JSON");
    let all = rig::catalog::parse(&v, &arch);
    println!("{} plugins for {arch}", all.len());
    for e in &all {
        let file = e.url.rsplit('/').next().unwrap_or_default();
        let zip = std::fs::read(dir.join(file)).expect("zip beside catalog.json");
        match rig::catalog::install(&zip, e, std::path::Path::new(&plugins)) {
            Ok(p) => println!("{} {} installed in {}", e.name, e.version, p.display()),
            Err(err) => println!("{}: failed: {err}", e.name),
        }
    }
}
