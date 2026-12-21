// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Plays the presets to a WAV file, and measures what voices cost.
//!
//! `cargo run --release -p live-synth-dsp --example demo -- out.wav [preset...]`: each preset (or the
//! ones named) plays a short phrase that suits its category.
//! `cargo run --release -p live-synth-dsp --example demo -- --bench <notes> [preset]`: holds that
//! many notes for 10 s and reports the time per voice.

use std::io::Write;
use std::time::Instant;

use live_synth_dsp::engine::Engine;
use live_synth_dsp::presets::{values, Preset, PRESETS};

const SR: f32 = 48000.0;

fn render(e: &mut Engine, secs: f32, l: &mut Vec<f32>, r: &mut Vec<f32>) {
    let n = (secs * SR) as usize;
    let mut bl = [0.0f32; 128];
    let mut br = [0.0f32; 128];
    let mut done = 0;
    while done < n {
        let k = 128.min(n - done);
        bl[..k].fill(0.0);
        br[..k].fill(0.0);
        e.render(&mut bl, &mut br, 0, k);
        l.extend_from_slice(&bl[..k]);
        r.extend_from_slice(&br[..k]);
        done += k;
    }
}

fn write_wav(path: &str, l: &[f32], r: &[f32]) {
    let mut f = std::fs::File::create(path).expect("create wav");
    let data = (l.len() * 4) as u32;
    let mut h = Vec::new();
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&(SR as u32).to_le_bytes());
    h.extend_from_slice(&(SR as u32 * 4).to_le_bytes());
    h.extend_from_slice(&4u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    for (a, b) in l.iter().zip(r) {
        h.extend_from_slice(&((a.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        h.extend_from_slice(&((b.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    f.write_all(&h).expect("write wav");
}

/// (key, velocity, start s, length s)
fn phrase(category: &str) -> Vec<(u8, u8, f32, f32)> {
    match category {
        "Bass" => [36u8, 36, 48, 36, 39, 41, 43, 34].iter().enumerate().map(|(i, &k)| (k, 100 + (i as u8 % 3) * 10, i as f32 * 0.25, 0.2)).collect(),
        "Lead" => [(60u8, 0.0, 0.4), (63, 0.45, 0.4), (67, 0.9, 0.3), (70, 1.2, 0.8), (72, 2.0, 1.0)].iter().map(|&(k, t, d)| (k, 105, t, d)).collect(),
        "Pluck" | "Keys" => {
            let mut v = Vec::new();
            for (i, chord) in [[48u8, 55, 60, 64], [45, 52, 57, 60], [41, 48, 53, 57], [43, 50, 55, 59]].iter().enumerate() {
                for &k in chord {
                    v.push((k, 95, i as f32 * 0.7, 0.5));
                }
            }
            v
        }
        _ => {
            let mut v = Vec::new();
            for (i, chord) in [[48u8, 55, 60, 64], [45, 52, 57, 64]].iter().enumerate() {
                for &k in chord {
                    v.push((k, 90, i as f32 * 1.4, 1.3));
                }
            }
            v
        }
    }
}

fn play(p: &Preset, l: &mut Vec<f32>, r: &mut Vec<f32>) {
    let mut e = Engine::new(SR);
    e.params = values(p);
    let mut events: Vec<(f32, [u8; 3])> = Vec::new();
    for (k, v, t, d) in phrase(p.category) {
        events.push((t, [0x90, k, v]));
        events.push((t + d, [0x80, k, 0]));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut now = 0.0;
    for (t, m) in events {
        if t > now {
            render(&mut e, t - now, l, r);
            now = t;
        }
        e.midi(m);
    }
    render(&mut e, 1.5, l, r);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--bench") {
        let notes: usize = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(16);
        let name = args.get(2).cloned().unwrap_or_else(|| "Init".into());
        let p = PRESETS.iter().find(|p| p.name == name).expect("no such preset");
        let mut e = Engine::new(SR);
        e.params = values(p);
        for i in 0..notes {
            e.midi([0x90, (36 + i * 3 % 48) as u8, 100]);
        }
        let (mut l, mut r) = (Vec::new(), Vec::new());
        render(&mut e, 0.5, &mut l, &mut r);
        let voices = e.active();
        let t0 = Instant::now();
        let secs = 10.0;
        let (mut l, mut r) = (Vec::with_capacity(500_000), Vec::with_capacity(500_000));
        render(&mut e, secs, &mut l, &mut r);
        let took = t0.elapsed().as_secs_f64();
        println!(
            "{name}: {voices} voices, {:.1}% of one core, {:.0} ns per voice-sample",
            took / secs as f64 * 100.0,
            took * 1e9 / (secs as f64 * SR as f64 * voices.max(1) as f64)
        );
        return;
    }
    let out = args.first().cloned().unwrap_or_else(|| "live-synth-demo.wav".into());
    let names: Vec<&String> = args.iter().skip(1).collect();
    let (mut l, mut r) = (Vec::new(), Vec::new());
    for p in PRESETS.iter().filter(|p| names.is_empty() || names.iter().any(|n| *n == p.name)) {
        if p.name == "Init" {
            continue;
        }
        let from = l.len();
        play(p, &mut l, &mut r);
        let seg = l[from..].iter().chain(&r[from..]);
        let peak = seg.clone().fold(0.0f32, |m, x| m.max(x.abs()));
        let rms = (seg.map(|x| x * x).sum::<f32>() / (2 * (l.len() - from)) as f32).sqrt();
        println!(
            "{:6.1} s  {:<8} {:<16} peak {:5.1} dBFS  rms {:5.1} dBFS",
            from as f32 / SR,
            p.category,
            p.name,
            20.0 * peak.max(1e-9).log10(),
            20.0 * rms.max(1e-9).log10()
        );
    }
    write_wav(&out, &l, &r);
}
