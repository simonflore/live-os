// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use vst2::abi::opcodes::*;
use vst2::testing::{opcode_log, testplug_path};
use vst2::{MidiEvent, Plugin};

fn opened_testplug() -> Plugin {
    let mut p = Plugin::load(&testplug_path()).unwrap();
    p.open_like_mpc(44100.0, 128, None).unwrap();
    p
}

#[test]
fn note_sounds_and_stops() {
    let mut p = opened_testplug();
    let (mut l, mut r) = (vec![0.0f32; 64], vec![0.0f32; 64]);
    p.process(&[MidiEvent { delta_frames: 16, data: [0x90, 69, 100] }], &mut l, &mut r);
    assert!(l[..16].iter().all(|s| *s == 0.0));
    assert!(l[16..].iter().any(|s| s.abs() > 0.01));
    assert_eq!(l, r);
    p.process(&[MidiEvent { delta_frames: 0, data: [0x80, 69, 0] }], &mut l, &mut r);
    p.process(&[], &mut l, &mut r);
    assert!(l.iter().all(|s| s.abs() < 1e-6));
}

#[test]
fn smaller_blocks_than_announced_work() {
    let mut p = opened_testplug();
    p.process(&[MidiEvent { delta_frames: 0, data: [0x90, 60, 100] }], &mut [0.0; 32], &mut [0.0; 32]);
    let (mut l, mut r) = (vec![9.0f32; 32], vec![9.0f32; 32]);
    p.process(&[], &mut l, &mut r);
    assert!(l.iter().all(|s| *s != 9.0), "all 32 frames written");
    assert!(l.iter().any(|s| s.abs() > 0.01));
}

#[test]
fn events_sent_even_when_empty() {
    let mut p = opened_testplug();
    let before = opcode_log(&p).len();
    for _ in 0..3 {
        p.process(&[], &mut [0.0; 64], &mut [0.0; 64]);
    }
    let ops = opcode_log(&p)[before..].to_vec();
    // testplug logs processReplacing as -1.
    assert_eq!(ops, [EFF_PROCESS_EVENTS, -1].repeat(3));
}

#[test]
fn oversized_and_mismatched_buffers_are_clamped_safely() {
    let mut p = opened_testplug(); // max_block = 128
    p.process(&[MidiEvent { delta_frames: 0, data: [0x90, 69, 100] }], &mut [0.0; 64], &mut [0.0; 64]);
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 200]);
    p.process(&[], &mut l, &mut r);
    // Clamped to max_block (128): audio written in first 128 frames, trailing frames remain silent.
    assert!(l[..128].iter().any(|s| s.abs() > 0.01));
    assert!(l[128..].iter().all(|&s| s == 0.0));
    assert!(r[128..].iter().all(|&s| s == 0.0));

    // Mismatched lengths smaller than max_block clamp to min(out_l.len(), out_r.len()).
    let (mut l2, mut r2) = (vec![0.0f32; 80], vec![0.0f32; 32]);
    p.process(&[], &mut l2, &mut r2);
    assert!(l2[32..].iter().all(|&s| s == 0.0));
}
