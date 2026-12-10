// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Prints what `rig::skin` reads from a plugin folder: per tab its items, touch zones and banks.
//!     cargo run -p rig --example skin_dump -- "<plugin folder>"
fn main() {
    let dir = std::env::args().nth(1).expect("a plugin folder");
    let Some(s) = rig::skin::load(std::path::Path::new(&dir)) else {
        println!("no skin");
        return;
    };
    for t in &s.tabs {
        println!("{:<20} items {:>4}  zones {:>3}  banks {:?}  params {}", t.name, t.items.len(), t.zones.len(), t.banks, t.params().len());
    }
}
