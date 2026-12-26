// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Synth in our own host, as Live OS loads it: keys in, stereo out, presets and controls
//! kept in its state, and the Live OS panel's questions answered.

use std::path::PathBuf;

use vst2::abi::flags;
use vst2::{MidiEvent, Plugin, PluginState};

/// The cdylib cargo built with this test (see basic-keys' host test).
fn lib() -> PathBuf {
    let name = if cfg!(target_os = "macos") { "liblive_synth.dylib" } else { "liblive_synth.so" };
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
    let mut p = Plugin::load(&lib()).expect("load Live Synth");
    p.open_like_mpc(48000.0, 128, state).expect("open");
    p
}

fn play(p: &mut Plugin, key: u8, blocks: usize) -> Vec<f32> {
    let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
    let mut out = Vec::new();
    p.process(&[MidiEvent { delta_frames: 0, data: [0x90, key, 100] }], &mut l, &mut r);
    out.extend_from_slice(&l);
    for _ in 1..blocks {
        p.process(&[], &mut l, &mut r);
        out.extend_from_slice(&l);
    }
    p.process(&[MidiEvent { delta_frames: 0, data: [0x80, key, 0] }], &mut l, &mut r);
    out
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn index(p: &Plugin, name: &str) -> i32 {
    (0..p.info().num_params).find(|&i| p.param_name(i) == name).unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn it_plays_and_keeps_its_controls_in_its_state() {
    let mut a = opened(None);
    let i = a.info();
    assert!(i.flags & flags::IS_SYNTH != 0);
    assert_eq!((i.num_inputs, i.num_outputs), (0, 2));
    assert!(rms(&play(&mut a, 60, 40)[2000..]) > 0.01);
    let cutoff = index(&a, "Cutoff");
    a.set_parameter(cutoff, 0.3);
    let st = a.state();
    let text = String::from_utf8_lossy(st.chunk.as_deref().unwrap()).into_owned();
    assert!(text.starts_with("live-synth 1"), "{text}");
    let b = opened(Some(&st));
    assert!((b.get_parameter(cutoff) - 0.3).abs() < 1e-6);
}

/// The Live OS panel's questions (docs/EXTENSIONS.md): who it is, its settings, its presets by
/// category and a pick that loads one, and the oscillator's names.
#[test]
fn it_answers_the_live_os_panel() {
    let mut p = opened(None);
    let ask = |p: &mut Plugin, q: &str| -> serde_json::Value { serde_json::from_str(&p.query(q).expect("an answer")).unwrap() };
    let h = ask(&mut p, r#"{"q":"hello"}"#);
    assert_eq!((h["ok"].as_bool(), h["device"].as_str()), (Some(true), Some("Live Synth")));
    let ps = ask(&mut p, r#"{"q":"params","prefix":""}"#);
    let find = |ps: &serde_json::Value, f: &str| ps["params"].as_array().unwrap().iter().find(|x| x["field"] == f).cloned().unwrap();
    assert_eq!(find(&ps, "Osc Wave")["choices"].as_array().unwrap().len(), 5, "Analog Pure's waves");
    let cats = ask(&mut p, r#"{"q":"catalog","kind":"preset"}"#);
    assert!(cats["categories"].as_array().unwrap().iter().any(|c| c["name"] == "Pad"));
    let pads = ask(&mut p, r#"{"q":"catalog","kind":"preset","category":"Pad"}"#);
    assert_eq!(pads["items"][0]["pick"], "Midnight Super Pad");
    assert_eq!(pads["items"][0]["variants"][0]["label"], "Super · Saw");
    assert_eq!(ask(&mut p, r#"{"q":"pick","kind":"preset","layer":"","id":"Midnight Super Pad"}"#)["ok"], true);
    let ps = ask(&mut p, r#"{"q":"params","prefix":""}"#);
    assert_eq!(find(&ps, "Osc Type")["display"], "Super");
    assert_eq!(ask(&mut p, r#"{"q":"catalog","kind":"preset"}"#)["current"][""]["name"], "Midnight Super Pad");
    // A new type starts at its first category and wave.
    let ty = index(&p, "Osc Type");
    p.set_parameter(ty, 1.0);
    let ps = ask(&mut p, r#"{"q":"params","prefix":""}"#);
    assert_eq!((find(&ps, "Osc Category")["display"].as_str(), find(&ps, "Osc Wave")["display"].as_str()), (Some("2-op"), Some("×0.5")));
    let osc = ask(&mut p, r#"{"q":"osc"}"#);
    assert_eq!(osc["types"][3]["name"], "FM");
    assert_eq!(ask(&mut p, r#"{"q":"pick","kind":"preset","id":"Nope"}"#)["ok"], false);
}

#[test]
fn its_programs_are_the_presets() {
    let mut p = opened(None);
    assert!(p.info().num_programs >= 20);
    p.set_program(1);
    assert_eq!(p.program_name(), "Chameleon Funk");
    assert!(rms(&play(&mut p, 36, 40)[2000..]) > 0.01);
}
