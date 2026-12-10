// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Basic Keys in our own host, as Live OS loads it: an instrument with keys in and stereo out,
//! whose state round-trips.

use std::path::PathBuf;

use vst2::abi::flags;
use vst2::{MidiEvent, Plugin, PluginState};

/// The cdylib cargo built with this test. Older cargo puts it beside the test in
/// target/<profile>/deps/; newer cargo gives every unit its own folder under target/<profile>/build/,
/// so look from the profile folder down and take the newest.
fn lib() -> PathBuf {
    let name = if cfg!(target_os = "macos") { "libbasic_keys.dylib" } else { "libbasic_keys.so" };
    let exe = std::env::current_exe().unwrap();
    let beside = exe.with_file_name(name);
    if beside.exists() {
        return beside;
    }
    let profile = exe
        .ancestors()
        .find(|a| a.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "target"))
        .or_else(|| exe.ancestors().filter(|a| a.join("build").is_dir()).last())
        .expect("the target profile folder above the test")
        .to_path_buf();
    let mut found = Vec::new();
    walk(&profile, name, &mut found);
    found.sort_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
    found.pop().unwrap_or(beside)
}

fn walk(dir: &std::path::Path, name: &str, found: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, name, found);
        } else if p.file_name().is_some_and(|n| n == name) {
            found.push(p);
        }
    }
}

fn opened(state: Option<&PluginState>) -> Plugin {
    let mut p = Plugin::load(&lib()).expect("load Basic Keys");
    p.open_like_mpc(44100.0, 128, state).expect("open");
    p
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn it_is_an_instrument_that_plays_the_keys() {
    let mut p = opened(None);
    let i = p.info();
    assert!(i.flags & flags::IS_SYNTH != 0);
    assert_eq!((i.num_inputs, i.num_outputs, i.num_params), (0, 2, 5));
    assert_eq!(p.param_name(1), "Tone");
    let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
    p.process(&[], &mut l, &mut r);
    assert_eq!(rms(&l), 0.0, "silent without keys");
    p.process(&[MidiEvent { delta_frames: 64, data: [0x90, 60, 110] }], &mut l, &mut r);
    assert!(l[..64].iter().all(|x| *x == 0.0), "the note starts on its frame");
    let mut sum = 0.0;
    for _ in 0..20 {
        p.process(&[], &mut l, &mut r);
        sum += rms(&l) + rms(&r);
    }
    assert!(sum > 0.5, "it sounds: {sum}");
}

#[test]
fn its_state_round_trips() {
    let mut a = opened(None);
    a.set_parameter(2, 0.9);
    let st = a.state();
    assert!(st.chunk.is_some());
    let b = opened(Some(&st));
    assert!((b.get_parameter(2) - 0.9).abs() < 1e-6);
}
