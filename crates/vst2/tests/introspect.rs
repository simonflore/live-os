// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the sound editor reads from a plugin: names, values as text, programs, the whole state.
use vst2::testing::testplug_path;
use vst2::Plugin;

fn opened() -> Plugin {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    p
}

#[test]
fn parameters_have_names_labels_and_display_text() {
    let mut p = opened();
    p.set_parameter(1, 0.5);
    assert_eq!(p.param_name(0), "Level");
    assert_eq!(p.param_name(1), "Tone");
    assert_eq!(p.param_label(1), "%");
    assert_eq!(p.param_display(1), "50");
}

#[test]
fn programs_are_listed_and_the_current_one_named() {
    let mut p = opened();
    assert_eq!(p.program_names(), vec!["Init".to_string(), "Bright".to_string()]);
    p.set_program(1);
    assert_eq!(p.program(), 1);
    assert_eq!(p.program_name(), "Bright");
}

#[test]
fn state_captures_program_chunk_and_params_and_applies_live() {
    let mut a = opened();
    a.set_program(1);
    a.set_parameter(0, 0.25);
    a.set_parameter(1, 0.75);
    let st = a.state();
    assert_eq!(st.program, 1);
    assert!(st.chunk.is_some());
    assert_eq!(st.params, vec![(0, 0.25), (1, 0.75)]);
    let mut b = opened();
    b.apply(&st);
    assert_eq!((b.program(), b.get_parameter(0), b.get_parameter(1)), (1, 0.25, 0.75));
}
