// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Voxcoder Keys (plugins/voxcoder) in our host: the voice comes in as audio, the keys play the
//! carrier. Needs a build of it for this machine in `VOXCODER_KEYS_SO`; skips, saying so, without.
//! Set `VOXCODER_KEYS_WAV` to also write what it played (voice, then chord, then voice alone).

use std::path::PathBuf;

use vst2::abi::flags;
use vst2::{MidiEvent, Plugin};

const SR: f32 = 44100.0;
const BLOCK: usize = 128;

fn plugin() -> Option<Plugin> {
    let Some(path) = std::env::var_os("VOXCODER_KEYS_SO").map(PathBuf::from) else {
        eprintln!("skipped: set VOXCODER_KEYS_SO to a native build of Voxcoder Keys");
        return None;
    };
    let mut p = Plugin::load(&path).expect("load Voxcoder Keys");
    p.open_like_mpc(SR, BLOCK as i32, None).expect("open");
    Some(p)
}

/// A stand-in voice: a 140 Hz buzz whose brightness moves like vowels changing.
fn voice(n: usize) -> f32 {
    let t = n as f32 / SR;
    let saw = 2.0 * ((t * 140.0) % 1.0) - 1.0;
    let vowel = 0.5 + 0.5 * (t * 3.0 * std::f32::consts::TAU).sin();
    0.3 * (saw * vowel + (t * 700.0 * std::f32::consts::TAU).sin() * (1.0 - vowel))
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn the_keys_play_the_voice_and_silence_without_them() {
    let Some(mut p) = plugin() else { return };
    let i = p.info();
    assert!(i.flags & flags::IS_SYNTH != 0, "an instrument: it takes the keys");
    assert_eq!((i.num_inputs, i.num_outputs), (2, 2), "and audio in, the voice");

    let blocks = |secs: f32| (secs * SR / BLOCK as f32) as usize;
    let mut n = 0usize;
    let mut out = Vec::new();
    let mut run = |p: &mut Plugin, events: &[MidiEvent], count: usize, out: &mut Vec<f32>| -> f32 {
        let mut heard = Vec::new();
        for b in 0..count {
            let (mut l, mut r) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
            for f in 0..BLOCK {
                l[f] = voice(n + f);
                r[f] = l[f];
            }
            n += BLOCK;
            p.process_in_place(if b == 0 { events } else { &[] }, &mut l, &mut r);
            heard.extend_from_slice(&l);
            for f in 0..BLOCK {
                out.push(l[f]);
                out.push(r[f]);
            }
        }
        rms(&heard[heard.len() / 2..])
    };
    let note = |status: u8, key: u8| MidiEvent { delta_frames: 0, data: [status, key, 100] };

    let alone = run(&mut p, &[], blocks(0.5), &mut out);
    let chord = run(&mut p, &[note(0x90, 48), note(0x90, 52), note(0x90, 55)], blocks(1.0), &mut out);
    let after = run(&mut p, &[note(0x80, 48), note(0x80, 52), note(0x80, 55)], blocks(0.5), &mut out);
    eprintln!("rms: voice alone {alone:.5}, with a chord {chord:.5}, after the keys {after:.5}");
    assert!(chord > 0.02, "a chord with the voice sings: {chord}");
    assert!(alone < chord * 0.05, "the voice alone is silent (no carrier): {alone}");
    assert!(after < chord * 0.05, "and silent again once the keys are up: {after}");

    if let Some(wav) = std::env::var_os("VOXCODER_KEYS_WAV") {
        write_wav(&PathBuf::from(wav), &out);
    }
}

fn write_wav(path: &PathBuf, interleaved: &[f32]) {
    let data: Vec<u8> = interleaved.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&(SR as u32).to_le_bytes());
    w.extend_from_slice(&(SR as u32 * 4).to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    std::fs::write(path, w).unwrap();
}
