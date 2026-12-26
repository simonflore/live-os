// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Validates every factory sound and step preset in `presets/library/` against Live OS's preset
//! schema, default plugins' state formats, Live FX rack indices, and the Live Sampler catalog.

use std::path::PathBuf;

use live_kit::catalog::{file_name as kit_file_name, Catalog};
use live_sampler_dsp::params as smp;
use live_synth_dsp::engine::Engine as SynthEngine;
use live_synth_dsp::params as syn;
use live_synth_dsp::presets::PRESETS as SYNTH_PRESETS;
use rig::fxunits;
use rig::library::{self, Kind, Preset};

const PLUG_SYNTH: &str = "Live OS - VST - Live Synth";
const PLUG_KEYS: &str = "Live OS - VST - Basic Keys";
const PLUG_SAMPLER: &str = "Live OS - VST - Live Sampler";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn check_rack(label: &str, params: &[(i32, f32)]) {
    assert_eq!(params.len(), fxunits::CLOCKS + fxunits::UNITS, "{label}: rack must carry 8 units + 8 clocks");
    for &(idx, v) in params {
        assert!(v.is_finite() && (0.0..=1.0).contains(&v), "{label}: param {idx} out of range: {v}");
    }
    let types: Vec<usize> = (0..fxunits::UNITS)
        .map(|u| {
            let p = params.iter().find(|(i, _)| *i == (u * fxunits::PER_UNIT) as i32).unwrap().1;
            fxunits::type_of(p)
        })
        .collect();
    assert!(types.iter().any(|&t| t != 0), "{label}: non-empty rack should have at least one active FX unit");
}

fn check_preset(p: &Preset, expected_kind: Kind, catalog_stems: &[String]) {
    assert_eq!(p.format, library::FORMAT, "{}: bad format", p.name);
    assert_eq!(p.kind, expected_kind, "{}: wrong kind", p.name);
    assert!(!p.name.trim().is_empty());
    assert!(!p.layers.is_empty(), "{}: no layers", p.name);
    if expected_kind == Kind::Sound {
        assert_eq!(p.layers.len(), 1, "{}: sound preset must have 1 layer", p.name);
    } else {
        assert!(p.layers.len() >= 2, "{}: step preset should combine layers", p.name);
    }

    for (li, l) in p.layers.iter().enumerate() {
        assert!(l.lo <= l.hi && l.hi <= 127, "{} layer {li}: bad key zone", p.name);
        assert!(l.vel_lo >= 1 && l.vel_lo <= l.vel_hi && l.vel_hi <= 127, "{} layer {li}: bad vel zone", p.name);
        assert!((-40.0..=12.0).contains(&l.level_db), "{} layer {li}: bad level {}", p.name, l.level_db);
        for m in &l.morphs {
            assert!(m.param >= 0 && m.from.is_finite() && m.to.is_finite(), "{} layer {li}: bad morph", p.name);
            assert!((0.0..=1.0).contains(&m.from) && (0.0..=1.0).contains(&m.to), "{} layer {li}: morph range", p.name);
            assert!((m.to - m.from).abs() > 1e-4, "{} layer {li}: no-op morph", p.name);
        }
        if let Some(ins) = &l.insert {
            check_rack(&format!("{} layer {li} insert", p.name), &ins.params);
        }
        let chunk = l.state.chunk.as_deref().unwrap_or_else(|| panic!("{} layer {li}: missing state chunk", p.name));
        match l.plugin.as_str() {
            PLUG_SYNTH => {
                let text = std::str::from_utf8(chunk).expect("Live Synth chunk utf8");
                let mut lines = text.lines();
                assert_eq!(lines.next(), Some("live-synth 1"), "{} layer {li}: header", p.name);
                let preset_name = lines.next().and_then(|s| s.strip_prefix("preset=")).expect("preset line");
                let idx = SYNTH_PRESETS
                    .iter()
                    .position(|sp| sp.name == preset_name)
                    .unwrap_or_else(|| panic!("{} layer {li}: unknown Live Synth preset {preset_name}", p.name));
                assert_eq!(l.state.program, idx as i32, "{} layer {li}: program mismatch", p.name);
                let vals: Vec<f32> = lines
                    .next()
                    .and_then(|s| s.strip_prefix("params="))
                    .expect("params line")
                    .split(',')
                    .map(|s| s.parse::<f32>().expect("f32"))
                    .collect();
                assert_eq!(vals.len(), syn::PARAMS, "{} layer {li}: param count", p.name);
                assert!(vals.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)), "{} layer {li}: param range", p.name);
                // Render a short test note through Live Synth DSP to confirm it plays cleanly.
                let mut eng = SynthEngine::new(48000.0);
                eng.params.copy_from_slice(&vals);
                let note = 60u8.clamp(l.lo, l.hi);
                eng.midi([0x90, note, 100]);
                let (mut bl, mut br) = (vec![0.0f32; 48000], vec![0.0f32; 48000]);
                for at in (0..48000).step_by(128) {
                    let k = 128.min(48000 - at);
                    eng.render(&mut bl, &mut br, at, k);
                }
                let peak = bl.iter().chain(&br).fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(peak > 0.005 && peak < 1.0, "{} layer {li}: synth peak {peak}", p.name);
            }
            PLUG_KEYS => {
                assert_eq!(chunk.len(), 20, "{} layer {li}: Basic Keys chunk must be 20 bytes", p.name);
                for c in chunk.chunks_exact(4) {
                    let v = f32::from_le_bytes(c.try_into().unwrap());
                    assert!(v.is_finite() && (0.0..=1.0).contains(&v), "{} layer {li}: Basic Keys param {v}", p.name);
                }
            }
            PLUG_SAMPLER => {
                let text = std::str::from_utf8(chunk).expect("Live Sampler chunk utf8");
                let mut lines = text.lines();
                assert_eq!(lines.next(), Some("live-sampler 1"), "{} layer {li}: header", p.name);
                let kit = lines.next().and_then(|s| s.strip_prefix("kit=")).expect("kit line");
                assert!(catalog_stems.iter().any(|k| k == kit), "{} layer {li}: kit '{kit}' not in catalog", p.name);
                let vals: Vec<f32> = lines
                    .next()
                    .and_then(|s| s.strip_prefix("params="))
                    .expect("params line")
                    .split(',')
                    .map(|s| s.parse::<f32>().expect("f32"))
                    .collect();
                assert_eq!(vals.len(), smp::PARAMS, "{} layer {li}: param count", p.name);
                assert!(vals.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)), "{} layer {li}: param range", p.name);
            }
            other => panic!("{} layer {li}: non-default plugin '{other}'", p.name),
        }
    }

    for (ri, r) in p.fx.racks.iter().enumerate() {
        check_rack(&format!("{} rack {ri}", p.name), &r.params);
    }
}

/// First setup's samples are the kits the factory presets play, no more and no fewer.
#[test]
fn first_setup_gets_every_kit_a_factory_preset_plays() {
    use std::collections::BTreeSet;
    let root = repo_root();
    let catalog = Catalog::parse(&std::fs::read_to_string(root.join("plugins/live-kit/catalog/sounds.json")).unwrap()).unwrap();
    let mut played = BTreeSet::new();
    for kind in [Kind::Sound, Kind::Step] {
        for p in library::list(&root.join("presets/library"), kind) {
            for l in p.layers.iter().filter(|l| l.plugin == PLUG_SAMPLER) {
                let text = String::from_utf8(l.state.chunk.clone().unwrap()).unwrap();
                played.insert(text.lines().find_map(|s| s.strip_prefix("kit=")).unwrap().to_string());
            }
        }
    }
    let got: BTreeSet<String> = ui::welcome::PACKS
        .iter()
        .flat_map(|p| p.kits)
        .map(|id| kit_file_name(&catalog.kits.iter().find(|k| k.key() == *id).unwrap_or_else(|| panic!("{id}: not in the catalog")).name))
        .collect();
    assert_eq!(got, played);
}

#[test]
fn factory_library_presets_are_valid_and_complete() {
    let root = repo_root();
    let lib_dir = root.join("presets/library");
    let cat_text = std::fs::read_to_string(root.join("plugins/live-kit/catalog/sounds.json")).expect("read catalog");
    let catalog = Catalog::parse(&cat_text).expect("parse catalog");
    let stems: Vec<String> = catalog.kits.iter().map(|k| kit_file_name(&k.name)).collect();

    let sounds = library::list(&lib_dir, Kind::Sound);
    let steps = library::list(&lib_dir, Kind::Step);
    assert_eq!(sounds.len(), 29, "expected 29 factory sound presets");
    assert_eq!(steps.len(), 21, "expected 21 factory step presets");

    for p in &sounds {
        let f = library::path(&lib_dir, Kind::Sound, &p.name);
        assert!(f.exists(), "filename slug mismatch for {}", p.name);
        check_preset(p, Kind::Sound, &stems);
    }
    for p in &steps {
        let f = library::path(&lib_dir, Kind::Step, &p.name);
        assert!(f.exists(), "filename slug mismatch for {}", p.name);
        check_preset(p, Kind::Step, &stems);
    }
}
