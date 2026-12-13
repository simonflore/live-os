// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A plugin whose later parameter reloads a patch when set, as OB-Xd's patch browser parameters
//! (89 and up) do: restoring a saved state must still leave every saved value in place.
//! Its own test binary, because the testplug hook is read from the environment.
use vst2::testing::testplug_path;
use vst2::{Plugin, PluginState};

/// The hooks are process-wide environment variables: one test loads at a time.
static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn saved_values_survive_a_patch_selector_parameter() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("TESTPLUG_PARAM1_RELOADS", "1");
    let mut p = Plugin::load(&testplug_path()).unwrap();
    std::env::remove_var("TESTPLUG_PARAM1_RELOADS");
    let state = PluginState { program: 0, chunk: None, params: vec![(0, 0.3), (1, 0.6)] };
    p.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    assert_eq!((p.get_parameter(0), p.get_parameter(1)), (0.3, 0.6));
    // And on a running instance (a preset load).
    let state = PluginState { program: 0, chunk: None, params: vec![(0, 0.1), (1, 0.7)] };
    p.apply(&state);
    assert_eq!((p.get_parameter(0), p.get_parameter(1)), (0.1, 0.7));
}

#[test]
fn an_action_parameter_is_set_only_once() {
    // Param 1 acts like a sample browser parameter: it never reads back its value, and each set
    // fires (counted at index 1000).
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("TESTPLUG_PARAM1_ACTION", "1");
    let mut p = Plugin::load(&testplug_path()).unwrap();
    std::env::remove_var("TESTPLUG_PARAM1_ACTION");
    p.open_like_mpc(44100.0, 128, None).unwrap();
    let before = p.get_parameter(1000);
    p.apply(&PluginState { program: 0, chunk: None, params: vec![(0, 0.3), (1, 0.6)] });
    assert_eq!(p.get_parameter(1000) - before, 1.0);
    assert_eq!(p.get_parameter(0), 0.3);
}

/// testplug's chunk: both parameters as little-endian f32.
fn chunk(p0: f32, p1: f32) -> Vec<u8> {
    [p0.to_le_bytes(), p1.to_le_bytes()].concat()
}

#[test]
fn a_state_with_a_chunk_is_restored_from_the_chunk_alone() {
    // As the MPC and DAWs do: the chunk holds the whole sound, so no parameter is set again
    // after it. Param 1 is a select button (M-One's Slot 1-20): pressing it on restore would
    // load another program over the saved one.
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("TESTPLUG_PARAM1_SELECT", "1");
    let mut p = Plugin::load(&testplug_path()).unwrap();
    std::env::remove_var("TESTPLUG_PARAM1_SELECT");
    let state = PluginState { program: 0, chunk: Some(chunk(0.36, 0.0)), params: vec![(0, 0.36), (1, 0.0)] };
    p.open_like_mpc(44100.0, 128, Some(&state)).unwrap();
    assert_eq!((p.get_parameter(0), p.get_parameter(1001)), (0.36, 0.0));
    // And on a running instance (a preset load).
    let state = PluginState { program: 0, chunk: Some(chunk(0.27, 0.0)), params: vec![(0, 0.27), (1, 0.0)] };
    p.apply(&state);
    assert_eq!((p.get_parameter(0), p.get_parameter(1001)), (0.27, 0.0));
}

#[test]
fn an_action_parameter_is_not_fired_when_a_chunk_is_restored() {
    // A sample browser parameter: restoring a sound must not pick a sample.
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("TESTPLUG_PARAM1_ACTION", "1");
    let mut p = Plugin::load(&testplug_path()).unwrap();
    std::env::remove_var("TESTPLUG_PARAM1_ACTION");
    p.open_like_mpc(44100.0, 128, None).unwrap();
    let before = p.get_parameter(1000);
    p.apply(&PluginState { program: 0, chunk: Some(chunk(0.3, 0.0)), params: vec![(0, 0.3), (1, 0.6)] });
    assert_eq!(p.get_parameter(1000) - before, 0.0);
    assert_eq!(p.get_parameter(0), 0.3);
}
