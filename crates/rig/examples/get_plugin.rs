// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Installs one plugin from the Open MPC catalog into a plugins folder, as Get plugins does.
//!     cargo run -p rig --example get_plugin -- <catalog id or name> "<VST2 Plugins folder>"
fn main() {
    let mut a = std::env::args().skip(1);
    let (want, dir) = (a.next().expect("a plugin id or name"), a.next().expect("a plugins folder"));
    let all = rig::catalog::fetch(rig::catalog::ARCH).expect("catalog");
    println!("{} plugins for {}", all.len(), rig::catalog::ARCH);
    let e = all.iter().find(|e| e.id == want || e.name.eq_ignore_ascii_case(&want)).expect("no such plugin");
    println!("{} {} ({} bytes) -> {}", e.name, e.version, e.size, e.target);
    match rig::catalog::download_and_install(e, std::path::Path::new(&dir)) {
        Ok(p) => println!("installed in {}", p.display()),
        Err(err) => println!("failed: {err}"),
    }
}
