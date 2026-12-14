// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Builds the vendored Signalsmith Stretch (header-only C++) with our C interface. Always
//! optimised: a debug build of it is far too slow even for tests.

fn main() {
    println!("cargo::rerun-if-changed=cpp");
    cc::Build::new()
        .cpp(true)
        .std("c++14")
        .file("cpp/stretch.cpp")
        .include("cpp")
        .include("cpp/signalsmith-stretch")
        .opt_level(3)
        .debug(false)
        .flag_if_supported("-ffast-math")
        .warnings(false)
        .compile("stretch");
}
