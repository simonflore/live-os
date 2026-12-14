// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use std::path::PathBuf;
use vst2::abi::opcodes::*;
use vst2::resolve::library_path;
use vst2::testing::{host_answers, opcode_log, testplug_path};
use vst2::{Plugin, PluginError};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vst2-life-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn follows_the_mpc_order() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    let ops = opcode_log(&p);
    let open_at: Vec<_> = ops.iter().enumerate().filter(|(_, o)| **o == EFF_OPEN).map(|(i, _)| i).collect();
    assert_eq!(open_at.len(), 2, "{ops:?}");
    assert!(ops[..open_at[0]].starts_with(&[EFF_SET_SAMPLE_RATE, EFF_SET_BLOCK_SIZE]), "{ops:?}");
    assert!(ops.contains(&EFF_CAN_BE_AUTOMATED));
    assert!(ops.contains(&EFF_SET_PROGRAM) && ops.contains(&EFF_GET_PROGRAM_NAME_INDEXED));
    let tail = &ops[ops.len() - 2..];
    assert_eq!(tail, &[EFF_MAINS_CHANGED, EFF_START_PROCESS], "{ops:?}");
}

#[test]
fn param0_nudge_restores_value() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    let before = p.get_parameter(0);
    p.open_like_mpc(44100.0, 128, None).unwrap();
    assert_eq!(p.get_parameter(0), before);
}

#[test]
fn folder_resolves_to_its_library() {
    let one = temp_dir("one");
    std::fs::write(one.join("x.so"), "").unwrap();
    std::fs::write(one.join("._x.so"), "").unwrap(); // exFAT AppleDouble file: ignored
    std::fs::write(one.join("skin.json"), "").unwrap();
    assert_eq!(library_path(&one).unwrap(), one.join("x.so"));

    let none = temp_dir("none");
    assert!(matches!(library_path(&none), Err(PluginError::NoLibraryInFolder)));

    let two = temp_dir("two");
    std::fs::write(two.join("a.so"), "").unwrap();
    std::fs::write(two.join("b.dylib"), "").unwrap();
    assert!(matches!(library_path(&two), Err(PluginError::AmbiguousFolder(v)) if v.len() == 2));

    let nested = temp_dir("nested");
    std::fs::create_dir_all(nested.join("bin")).unwrap();
    std::fs::write(nested.join("bin/x.so"), "").unwrap();
    assert_eq!(library_path(&nested).unwrap(), nested.join("bin/x.so"));

    let file = one.join("x.so");
    assert_eq!(library_path(&file).unwrap(), file);
    assert!(matches!(library_path(&one.join("missing.so")), Err(PluginError::NotFound)));
}

/// As on the MPC, plugin.json's `file64` (`file32` on a 32-bit host) names the library when a
/// folder ships one per architecture (The Sample Network's Mini D: VST/mini-d-arm32.so +
/// VST/mini-d-arm64.so).
#[test]
fn plugin_json_names_the_library_of_a_two_architecture_folder() {
    let both = temp_dir("both");
    std::fs::create_dir_all(both.join("VST")).unwrap();
    std::fs::write(both.join("VST/p-arm32.so"), "").unwrap();
    std::fs::write(both.join("VST/p-arm64.so"), "").unwrap();
    std::fs::write(
        both.join("plugin.json"),
        r#"{"name":"P","file32":"VST/p-arm32.so","file64":"VST/p-arm64.so"}"#,
    )
    .unwrap();
    let want = if cfg!(target_pointer_width = "64") { "VST/p-arm64.so" } else { "VST/p-arm32.so" };
    assert_eq!(library_path(&both).unwrap(), both.join(want));

    // A plugin.json naming a missing file, or one outside the folder, is not followed.
    for bad in [r#"{"file64":"VST/gone.so","file32":"VST/gone.so"}"#, r#"{"file64":"../x.so","file32":"../x.so"}"#] {
        let d = temp_dir("bad");
        std::fs::create_dir_all(d.join("VST")).unwrap();
        std::fs::write(d.join("VST/a.so"), "").unwrap();
        std::fs::write(d.join("VST/b.so"), "").unwrap();
        std::fs::write(d.join("plugin.json"), bad).unwrap();
        assert!(matches!(library_path(&d), Err(PluginError::AmbiguousFolder(v)) if v.len() == 2), "{bad}");
    }

    // With a single library, plugin.json is not needed (and an unreadable one changes nothing).
    let one = temp_dir("one-json");
    std::fs::write(one.join("x.so"), "").unwrap();
    std::fs::write(one.join("plugin.json"), "not json").unwrap();
    assert_eq!(library_path(&one).unwrap(), one.join("x.so"));
}

#[test]
fn host_answers_like_the_mpc() {
    let p = Plugin::load(&testplug_path()).unwrap();
    let a = host_answers(&p);
    assert_eq!(a.version, 2400);
    assert_eq!(a.product, "MPC 3");
    assert_eq!(a.vendor, "Akai");
    assert_eq!(a.can_receive_events, 1);
}

#[test]
fn name_comes_from_the_effect() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    assert_eq!(p.name(), "TestPlug");
    p.close();
}

#[test]
fn no_inputs_means_an_empty_input_arrangement() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    let f: unsafe extern "C" fn(*mut vst2::abi::AEffect, *mut i32) = unsafe {
        let lib = libloading::Library::new(p.path()).unwrap();
        let f = *lib.get(b"testplug_speaker_arrangement\0").unwrap();
        std::mem::forget(lib);
        f
    };
    let mut got = [0i32; 4]; // in type, in channels, out type, out channels
    unsafe { f(p.effect_ptr(), got.as_mut_ptr()) };
    assert_eq!(got, [vst2::abi::SPEAKER_ARR_EMPTY, 0, vst2::abi::SPEAKER_ARR_STEREO, 2]);
}

#[test]
fn ctl_outlives_plugin_safely() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    let ctl = p.ctl();
    drop(p);
    assert_eq!(ctl.name(), "TestPlug");
    assert_eq!(ctl.info().num_outputs, 2);
    ctl.set_parameter(0, 0.25);
    assert!((ctl.get_parameter(0) - 0.25).abs() < 1e-6);
}

#[test]
fn rejects_non_positive_block_size_or_sample_rate() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    assert!(matches!(p.open_like_mpc(44100.0, 0, None), Err(PluginError::InvalidConfig(_))));
    assert!(matches!(p.open_like_mpc(44100.0, -64, None), Err(PluginError::InvalidConfig(_))));
    assert!(matches!(p.open_like_mpc(0.0, 128, None), Err(PluginError::InvalidConfig(_))));
    assert!(matches!(p.open_like_mpc(f32::NAN, 128, None), Err(PluginError::InvalidConfig(_))));
}
