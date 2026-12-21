// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Plays a short phrase on each kit given and writes it as one 48 kHz stereo WAV, to hear the
//! kits without an MPC: `demo out.wav kit.lpk [kit.lpk..] [--tape] [--flat] [--mid] [--key=69]`.

use std::path::Path;
use std::sync::Arc;

use live_kit::pack::Pack;
use live_sampler_dsp::engine::Engine;
use live_sampler_dsp::params::{self, from_plain, HISS, TAPE};

const SR: f32 = 48000.0;

/// (beat, key, beats held): a chord, then a line over it.
const PHRASE: &[(f32, u8, f32)] = &[
    (0.0, 48, 3.5), (0.0, 55, 3.5), (0.0, 64, 3.5),
    (0.0, 72, 0.9), (1.0, 74, 0.9), (2.0, 76, 0.9), (3.0, 79, 2.0),
    (4.0, 53, 3.5), (4.0, 60, 3.5), (4.0, 69, 3.5),
    (4.0, 77, 1.4), (5.5, 76, 0.4), (6.0, 74, 0.9), (7.0, 72, 2.5),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tape = args.iter().any(|a| a == "--tape");
    // `--flat`: the controls as they start, not the kit category's envelopes (to compare levels).
    let flat = args.iter().any(|a| a == "--flat");
    // `--mid`: each kit's middle key alone, at velocity 100 (to compare kits' levels).
    let mid = args.iter().any(|a| a == "--mid");
    // `--key=69`: that key alone, to check the kits' tuning.
    let one = args.iter().find_map(|a| a.strip_prefix("--key=")).and_then(|k| k.parse::<u8>().ok()).map(|k| [(0.0, k, 4.0)]);
    let phrase: &[(f32, u8, f32)] = one.as_ref().map_or(PHRASE, |o| &o[..]);
    let mut it = args.iter().filter(|a| !a.starts_with("--"));
    let out = it.next().expect("demo out.wav kit.lpk..");
    let beat = 0.5; // 120 bpm
    let mut all: Vec<f32> = Vec::new();
    for kit in it {
        let pack = Arc::new(Pack::open(Path::new(kit)).expect("a kit"));
        let rs = &pack.manifest.regions;
        let (lo, hi) = (rs.iter().map(|r| r.region.lokey).min().unwrap_or(60), rs.iter().map(|r| r.region.hikey).max().unwrap_or(60));
        let middle = [(0.0, ((lo + hi) / 2).clamp(0, 127) as u8, 4.0)];
        let phrase: &[(f32, u8, f32)] = if mid { &middle } else { phrase };
        let cat = Pack::peek(Path::new(kit)).map(|m| m.category).unwrap_or_default();
        let holds = pack.manifest.holds();
        let mut e = Engine::new(Some(pack), SR);
        for &(i, plain) in if flat { &[][..] } else { params::kit_defaults(&cat, holds) } {
            e.params[i] = from_plain(i, plain);
        }
        if tape {
            e.params[TAPE] = 0.6;
            e.params[HISS] = 0.3;
        }
        let total = (10.0 * beat * SR) as usize + (2.5 * SR) as usize;
        let (mut l, mut r) = (vec![0.0f32; total], vec![0.0f32; total]);
        let mut events: Vec<(usize, [u8; 3])> = Vec::new();
        for &(at, key, held) in phrase {
            events.push(((at * beat * SR) as usize, [0x90, key, if mid { 100 } else { 96 }]));
            events.push((((at + held) * beat * SR) as usize, [0x80, key, 0]));
        }
        events.sort_by_key(|e| e.0);
        let mut pos = 0;
        for (at, m) in events {
            e.render(&mut l, &mut r, pos, at - pos);
            e.midi(m);
            pos = at;
        }
        e.render(&mut l, &mut r, pos, total - pos);
        let name = Path::new(kit).file_stem().unwrap().to_string_lossy();
        let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, v| m.max(v.abs()));
        // Both channels: some sets put a note mostly on one side.
        let loud = l.chunks(4800).zip(r.chunks(4800)).map(|(a, b)| (a.iter().chain(b).map(|v| v * v).sum::<f32>() / (a.len() + b.len()) as f32).sqrt()).fold(0.0f32, f32::max);
        eprintln!("{name} ({cat}): peak {:.1} dBFS, loudest 0.1 s {:.1} dBFS RMS", 20.0 * peak.max(1e-9).log10(), 20.0 * loud.max(1e-9).log10());
        for i in 0..total {
            all.push(l[i]);
            all.push(r[i]);
        }
    }
    let mut w = Vec::new();
    let n = all.len() as u32 * 2;
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + n).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    for v in [16u32] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&(SR as u32).to_le_bytes());
    w.extend_from_slice(&(SR as u32 * 4).to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&n.to_le_bytes());
    for v in all {
        w.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(out, w).expect("write the WAV");
}
