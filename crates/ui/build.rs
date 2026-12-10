// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
fn main() {
    // The glyphs of the fonts the .slint file uses are pre-rendered into the binary, so the unit needs
    // no font files and no fontconfig. Sizes given only at run time (the chord chart, src/chords.rs) are
    // embedded through SLINT_FONT_SIZES: the chord sizes and their comment sizes.
    std::env::set_var("SLINT_FONT_SIZES", "44,38,33,32,29,28,24,21,20,18,17,15,13");
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedForSoftwareRenderer);
    slint_build::compile_with_config("ui/app.slint", config).expect("slint compile");
    println!("cargo:rerun-if-changed=ui");
}
