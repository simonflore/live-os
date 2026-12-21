// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Plays a kit to a WAV file, and measures what it costs.
//!
//! `cargo run --release --example play -- <kit.lpk> <out.wav>`: a short demo (scale at rising
//! velocity, pedalled chords, a fast run).
//! `cargo run --release --example play -- <kit.lpk> --bench <voices>`: holds that many voices
//! with the pedal for 10 s and reports the time per voice.

use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use live_piano::engine::{Engine, MAX_VOICES};
use live_piano::pack::Pack;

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

fn rss_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("RssAnon:")).map(|l| l.split_whitespace().nth(1).unwrap_or("0").parse::<f64>().unwrap_or(0.0)))
        .unwrap_or(0.0)
        / 1024.0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let kit = args.first().expect("kit.lpk");
    let t = Instant::now();
    let pack = Arc::new(Pack::open(std::path::Path::new(kit)).expect("open kit"));
    println!("opened {} ({:.0} MB) in {:.0} ms, own memory {:.1} MB", pack.manifest.name, pack.len() as f64 / 1e6, t.elapsed().as_secs_f64() * 1e3, rss_mb());
    let mut e = Engine::new(Arc::clone(&pack), SR);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    if args.get(1).map(|s| s.as_str()) == Some("--bench") {
        let voices: usize = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(64).min(MAX_VOICES);
        e.params[live_piano::engine::PEDAL_NOISE] = 0.0;
        e.midi([0xb0, 64, 127]);
        // Spread keys across the keyboard, each struck once (velocity 90), all held by the pedal.
        for i in 0..voices {
            let key = 21 + (i * 87 / voices.max(1)) as u8;
            e.midi([0x90, key, 90]);
            e.midi([0x80, key, 0]);
        }
        let playing = e.active_voices();
        let t = Instant::now();
        render(&mut e, 10.0, &mut l, &mut r);
        let dt = t.elapsed().as_secs_f64();
        let ns = dt * 1e9 / (10.0 * SR as f64 * playing as f64);
        println!(
            "{playing} voices for 10 s: {:.1}% of one core, {ns:.0} ns per voice-sample, {} still playing, own memory {:.1} MB",
            dt / 10.0 * 100.0,
            e.active_voices(),
            rss_mb()
        );
        return;
    }
    let out = args.get(1).expect("out.wav");
    // A rising C major scale, soft to hard.
    for (i, k) in [60u8, 62, 64, 65, 67, 69, 71, 72].iter().enumerate() {
        e.midi([0x90, *k, 20 + i as u8 * 15]);
        render(&mut e, 0.35, &mut l, &mut r);
        e.midi([0x80, *k, 0]);
    }
    render(&mut e, 0.6, &mut l, &mut r);
    // Pedalled chords: C, Am, F, G.
    for chord in [[36u8, 48, 55, 60, 64], [33, 45, 57, 60, 64], [29, 41, 57, 60, 65], [31, 43, 55, 59, 62]] {
        e.midi([0xb0, 64, 127]);
        for k in chord {
            e.midi([0x90, k, 85]);
        }
        render(&mut e, 0.05, &mut l, &mut r);
        for k in chord {
            e.midi([0x80, k, 0]);
        }
        render(&mut e, 1.4, &mut l, &mut r);
        e.midi([0xb0, 64, 0]);
        render(&mut e, 0.05, &mut l, &mut r);
    }
    // A fast run up the top of the keyboard and a held low octave.
    e.midi([0x90, 24, 110]);
    e.midi([0x90, 36, 110]);
    for k in (72..=108).step_by(2) {
        e.midi([0x90, k, 70]);
        render(&mut e, 0.06, &mut l, &mut r);
        e.midi([0x80, k, 0]);
    }
    render(&mut e, 2.0, &mut l, &mut r);
    e.midi([0x80, 24, 0]);
    e.midi([0x80, 36, 0]);
    render(&mut e, 1.5, &mut l, &mut r);
    let peak = l.iter().chain(&r).fold(0.0f32, |m, v| m.max(v.abs()));
    write_wav(out, &l, &r);
    println!("wrote {out}: {:.1} s, peak {:.1} dBFS, own memory {:.1} MB", l.len() as f32 / SR, 20.0 * peak.log10(), rss_mb());
}
