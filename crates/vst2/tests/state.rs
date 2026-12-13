// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use vst2::abi::opcodes::*;
use vst2::testing::{opcode_log, testplug_path};
use vst2::{Plugin, PluginState};

fn opened() -> Plugin {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    p
}

#[test]
fn chunk_round_trips() {
    let mut a = opened();
    a.set_parameter(0, 0.25);
    let chunk = a.get_chunk().unwrap();
    let mut b = Plugin::load(&testplug_path()).unwrap();
    let state = PluginState { program: 1, chunk: Some(chunk), params: vec![] };
    b.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    assert_eq!(b.get_parameter(0), 0.25);
}

#[test]
fn state_is_applied_before_prepare() {
    let a = opened();
    let chunk = a.get_chunk().unwrap();
    let mut b = Plugin::load(&testplug_path()).unwrap();
    let state = PluginState { program: 1, chunk: Some(chunk), params: vec![] };
    b.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    let ops = opcode_log(&b);
    let second_open = ops.iter().enumerate().filter(|(_, o)| **o == EFF_OPEN).map(|(i, _)| i).nth(1).unwrap();
    let set_chunk = ops.iter().position(|o| *o == EFF_SET_CHUNK).expect("no effSetChunk");
    let mains = ops.iter().position(|o| *o == EFF_MAINS_CHANGED).unwrap();
    assert!(second_open < set_chunk && set_chunk < mains, "{ops:?}");
}

#[test]
fn the_chunk_is_the_sound_and_no_parameter_is_set_after_it() {
    // As the MPC and DAWs restore a VST2: the parameters saved beside a chunk are not replayed.
    let mut a = opened();
    a.set_parameter(0, 0.25);
    let chunk = a.get_chunk().unwrap();
    let mut b = Plugin::load(&testplug_path()).unwrap();
    let state = PluginState { program: 0, chunk: Some(chunk), params: vec![(0, 0.5)] };
    b.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    assert_eq!(b.get_parameter(0), 0.25);
}

#[test]
fn a_state_without_a_chunk_is_its_parameters() {
    let mut b = Plugin::load(&testplug_path()).unwrap();
    let state = PluginState { program: 0, chunk: None, params: vec![(0, 0.5)] };
    b.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    assert_eq!(b.get_parameter(0), 0.5);
}

#[test]
fn program_is_restored() {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    let state = PluginState { program: 1, chunk: None, params: vec![] };
    p.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    let ops = opcode_log(&p);
    assert!(ops.iter().filter(|o| **o == EFF_SET_PROGRAM).count() >= 2, "{ops:?}");
}
