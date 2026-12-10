// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Writes the tile's static pictures into DIR: `page.png` (1280×800, shown before the app draws)
//! and `icon.png` (70×70, the MENU tile). `cargo run -p livetile --example statics DIR`
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: statics DIR"));
    let page = livetile::render_png(livetile::View { autostart: false, starting: false }, (1280, 800)).unwrap();
    std::fs::write(dir.join("page.png"), page).unwrap();
    std::fs::write(dir.join("icon.png"), livetile::render_icon_png().unwrap()).unwrap();
}
