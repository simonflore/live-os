// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Test helpers: locate (and build) the `testplug` test instrument.
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

pub fn lib_name() -> &'static str {
    if cfg!(target_os = "macos") { "libtestplug.dylib" } else { "libtestplug.so" }
}

/// The built testplug cdylib. Built once per test process into its own target dir, so it is
/// always current and never waits on the lock of the cargo run that started the tests.
pub fn testplug_path() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let target = root.join("target/testplug");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "testplug", "--target-dir"])
            .arg(&target)
            .current_dir(&root)
            .status()
            .expect("run cargo build -p testplug");
        assert!(status.success(), "building testplug failed");
        target.join("debug").join(lib_name())
    })
    .clone()
}

use crate::abi::AEffect;
use crate::Plugin;

/// What testplug heard from the host during VSTPluginMain. Shared layout with testplug.
#[repr(C)]
pub struct RawHostAnswers {
    pub version: isize,
    pub can_receive_events: isize,
    pub product: [u8; 64],
    pub vendor: [u8; 64],
}

pub struct HostAnswers {
    pub version: isize,
    pub can_receive_events: isize,
    pub product: String,
    pub vendor: String,
}

fn sym<T: Copy>(p: &Plugin, name: &[u8]) -> T {
    // Opening the same path again returns the already loaded image.
    let lib = unsafe { libloading::Library::new(p.path()) }.unwrap();
    let f = unsafe { *lib.get::<T>(name).unwrap() };
    std::mem::forget(lib); // keep the refcount; the plugin holds the image anyway
    f
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// testplug's dispatcher opcodes for this instance, in call order.
pub fn opcode_log(p: &Plugin) -> Vec<i32> {
    let f: unsafe extern "C" fn(*mut AEffect, *mut i32, usize) -> usize = sym(p, b"testplug_opcodes\0");
    let mut v = vec![0i32; 4096];
    let n = unsafe { f(p.effect_ptr(), v.as_mut_ptr(), v.len()) };
    v.truncate(n);
    v
}

/// The working directory testplug saw inside VSTPluginMain.
pub fn cwd_at_main(p: &Plugin) -> PathBuf {
    let f: unsafe extern "C" fn(*mut AEffect, *mut u8, usize) -> usize = sym(p, b"testplug_cwd_at_main\0");
    let mut v = vec![0u8; 4096];
    let n = unsafe { f(p.effect_ptr(), v.as_mut_ptr(), v.len()) };
    PathBuf::from(String::from_utf8_lossy(&v[..n]).into_owned())
}

pub fn host_answers(p: &Plugin) -> HostAnswers {
    let f: unsafe extern "C" fn(*mut AEffect, *mut RawHostAnswers) = sym(p, b"testplug_host_answers\0");
    let mut raw: RawHostAnswers = unsafe { std::mem::zeroed() };
    unsafe { f(p.effect_ptr(), &mut raw) };
    HostAnswers {
        version: raw.version,
        can_receive_events: raw.can_receive_events,
        product: cstr(&raw.product),
        vendor: cstr(&raw.vendor),
    }
}
