// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Generates the 50 classic-era factory sound and step presets in `presets/library/` combining
//! Live OS's default plugins (Live Synth, Basic Keys, Live Sampler and Live FX).
//!
//! Run from the workspace root:
//!   `cargo run -p ui --example factory_presets -- presets/library`

use std::path::PathBuf;

use live_kit::catalog::{file_name as kit_file_name, Catalog};
use live_sampler_dsp::params as smp;
use live_synth_dsp::params as syn;
use live_synth_dsp::presets::{values as synth_values, PRESETS as SYNTH_PRESETS};
use rig::arp::{Arp, Mode as ArpMode, Rate as ArpRate};
use rig::fxunits;
use rig::library::{self, FORMAT, Kind, Preset};
use rig::sounds::{rack_state_clocked, Curve, Layer, Morph, MorphOn, MorphSource, StepFx};

const PLUG_SYNTH: &str = "Live OS - VST - Live Synth";
const PLUG_KEYS: &str = "Live OS - VST - Basic Keys";
const PLUG_SAMPLER: &str = "Live OS - VST - Live Sampler";

// Clocked division knob values (0..127) matching `live_fx::dsp::DIVISIONS`:
// 6 = 1/8 (51), 8 = 1/8D (68), 9 = 1/4 (76), 12 = 1/2 (102).
const DIV_8: u8 = 51;
const DIV_8D: u8 = 68;
const DIV_4: u8 = 76;

fn with_fx(mut layer: Layer, units: &[(&str, [u8; 6], bool)]) -> Layer {
    if !units.is_empty() {
        let pairs: Vec<(usize, [u8; 6])> = units
            .iter()
            .map(|(name, k, _)| (fxunits::by_name(name).unwrap_or_else(|| panic!("unknown Live FX unit: {name}")), *k))
            .collect();
        let clocks: Vec<bool> = units.iter().map(|(_, _, c)| *c).collect();
        layer.insert = Some(rack_state_clocked(&pairs, &clocks));
    }
    layer
}

fn step_fx_rack(units: &[(&str, [u8; 6], bool)]) -> StepFx {
    if units.is_empty() {
        return StepFx::default();
    }
    let pairs: Vec<(usize, [u8; 6])> = units
        .iter()
        .map(|(name, k, _)| (fxunits::by_name(name).unwrap_or_else(|| panic!("unknown Live FX unit: {name}")), *k))
        .collect();
    let clocks: Vec<bool> = units.iter().map(|(_, _, c)| *c).collect();
    StepFx { racks: vec![rack_state_clocked(&pairs, &clocks)], ..StepFx::default() }
}

fn synth_layer(name: &str, preset_name: &str, overrides: &[(&str, f32)]) -> Layer {
    let idx = SYNTH_PRESETS
        .iter()
        .position(|p| p.name == preset_name)
        .unwrap_or_else(|| panic!("unknown Live Synth preset: {preset_name}"));
    let mut vals = synth_values(&SYNTH_PRESETS[idx]);
    for &(param, plain) in overrides {
        let i = syn::index(param).unwrap_or_else(|| panic!("unknown Live Synth control: {param}"));
        vals[i] = syn::from_plain(i, plain);
    }
    let text = vals.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",");
    let chunk = format!("live-synth 1\npreset={preset_name}\nparams={text}\n").into_bytes();
    let mut l = Layer::new(PLUG_SYNTH);
    l.name = name.into();
    l.state.program = idx as i32;
    l.state.chunk = Some(chunk);
    l.quick = vec![Some(syn::CUTOFF as i32), Some(syn::RESONANCE as i32), Some(syn::FENV_AMT as i32), Some(syn::A_RELEASE as i32)];
    l
}

fn keys_layer(name: &str, params: [f32; 5]) -> Layer {
    let chunk: Vec<u8> = params.iter().flat_map(|x| x.clamp(0.0, 1.0).to_le_bytes()).collect();
    let mut l = Layer::new(PLUG_KEYS);
    l.name = name.into();
    l.state.chunk = Some(chunk);
    l.quick = vec![Some(1), Some(3), Some(2), Some(4)];
    l
}

fn sampler_layer(name: &str, catalog: &Catalog, kit_name: &str, holds: bool, overrides: &[(&str, f32)]) -> Layer {
    let kit = catalog
        .kits
        .iter()
        .find(|k| k.name == kit_name)
        .unwrap_or_else(|| panic!("unknown Live Sampler catalog kit: {kit_name}"));
    let stem = kit_file_name(&kit.name);
    let mut vals = smp::defaults();
    for &(i, plain) in smp::kit_defaults(&kit.category, holds) {
        vals[i] = smp::from_plain(i, plain);
    }
    for &(param, plain) in overrides {
        let i = smp::index(param).unwrap_or_else(|| panic!("unknown Live Sampler control: {param}"));
        vals[i] = smp::from_plain(i, plain);
    }
    let text = vals.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",");
    let chunk = format!("live-sampler 1\nkit={stem}\nparams={text}\n").into_bytes();
    let mut l = Layer::new(PLUG_SAMPLER);
    l.name = name.into();
    l.state.chunk = Some(chunk);
    l.quick = vec![Some(smp::CUTOFF as i32), Some(smp::A_ATTACK as i32), Some(smp::A_RELEASE as i32), Some(smp::TAPE as i32)];
    l
}

fn m_sound(source: MorphSource, param: usize, from: f32, to: f32) -> Morph {
    Morph { source, on: MorphOn::Sound, param: param as i32, from, to }
}

fn m_chain(source: MorphSource, unit: usize, knob_1_based: usize, from: f32, to: f32) -> Morph {
    Morph { source, on: MorphOn::Chain, param: (unit * fxunits::PER_UNIT + knob_1_based) as i32, from, to }
}

fn sound(name: &str, era: &str, tags: &[&str], notes: &str, layer: Layer) -> Preset {
    let mut all_tags = vec!["factory".to_string(), era.to_string()];
    all_tags.extend(tags.iter().map(|s| (*s).to_string()));
    if layer.plugin == PLUG_SAMPLER && !all_tags.iter().any(|t| t == "needs-kit") {
        all_tags.push("needs-kit".into());
    }
    Preset {
        format: FORMAT,
        kind: Kind::Sound,
        name: name.into(),
        notes: notes.into(),
        tags: all_tags,
        from: "Live OS · Factory".into(),
        layers: vec![layer],
        scene_ii: false,
        fx: StepFx::default(),
    }
}

fn step(name: &str, era: &str, tags: &[&str], notes: &str, layers: Vec<Layer>, scene_ii: bool, fx: StepFx) -> Preset {
    let mut all_tags = vec!["factory".to_string(), era.to_string()];
    all_tags.extend(tags.iter().map(|s| (*s).to_string()));
    if layers.iter().any(|l| l.plugin == PLUG_SAMPLER) && !all_tags.iter().any(|t| t == "needs-kit") {
        all_tags.push("needs-kit".into());
    }
    Preset {
        format: FORMAT,
        kind: Kind::Step,
        name: name.into(),
        notes: notes.into(),
        tags: all_tags,
        from: "Live OS · Factory".into(),
        layers,
        scene_ii,
        fx,
    }
}

fn all_presets(cat: &Catalog) -> Vec<Preset> {
    let mut out = Vec::with_capacity(50);

    // =========================================================================
    // 1960s & 1970s — Vintage Keys, Prog, Funk & Cosmic (10)
    // =========================================================================

    // 01 · Berry Fields Flute (Sound)
    {
        let mut l = sampler_layer(
            "Berry Fields Flute",
            cat,
            "Flute (Vibrato)",
            true,
            &[("Tape", 58.0), ("Hiss", 18.0), ("Tape Limit", 1.0), ("Filter Type", 1.0), ("Cutoff", 6800.0), ("Amp Attack", 28.0), ("Amp Release", 260.0)],
        );
        l = with_fx(l, &[
            ("Delay Analog", [52, 34, 48, 28, 30, 64], false),
            ("Reverb Room", [48, 52, 12, 30, 64, 64], false),
        ]);
        out.push(sound("Berry Fields Flute", "60s", &["winds", "tape", "sampler"], "Tape-worn 8s flute with analog echo · Kit: Flute (Vibrato)", l));
    }

    // 02 · Pale Shade Organ (Sound)
    {
        let mut l = synth_layer("Pale Shade Organ", "Pale Shade Organ", &[]);
        l = with_fx(l, &[
            ("Rotary", [64, 28, 64, 52, 84, 64], false),
            ("Reverb Hall", [54, 58, 16, 30, 64, 64], false),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 0, 1, 0.5, 1.0)); // Wheel: Rotary Slow -> Fast
        out.push(sound("Pale Shade Organ", "60s", &["organ", "keys"], "Wheel switches Rotary Slow to Fast", l));
    }

    // 03 · Stormy Tines (Sound)
    {
        let mut l = keys_layer("Stormy Tines", [0.85, 0.42, 0.55, 0.30, 0.35]);
        l = with_fx(l, &[
            ("Mod1 Auto-Pan Soft", [54, 68, 64, 64, 64, 64], false),
            ("Amp Twin Type I", [24, 68, 60, 66, 66, 64], false),
            ("Reverb Hall", [62, 56, 20, 36, 64, 64], false),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 0, 2, 0.54, 0.92)); // Wheel deepens autopan
        out.push(sound("Stormy Tines", "70s", &["ep", "keys"], "Swaying suitcase tines through Twin amp and hall · Wheel deepens pan", l));
    }

    // 04 · Superstition Bite (Sound)
    {
        let mut l = sampler_layer(
            "Superstition Bite",
            cat,
            "Clavisynth",
            false,
            &[("Amp Attack", 1.0), ("Amp Release", 140.0), ("Amp Velocity", 2.0)],
        );
        l = with_fx(l, &[
            ("Mod1 A-Wah Envelope", [78, 42, 68, 62, 64, 64], false),
            ("Amp Small Speaker", [30, 60, 74, 68, 68, 64], false),
            ("Comp Normal", [52, 32, 46, 68, 64, 64], false),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 0, 1, 0.61, 0.95)); // Wheel increases touch-wah bite
        out.push(sound("Superstition Bite", "70s", &["clav", "funk", "keys", "sampler"], "Envelope-wah clav bite · Wheel pushes wah sensitivity · Kit: Clavisynth", l));
    }

    // 05 · Lucky Glide (Sound)
    {
        let mut l = synth_layer("Lucky Glide", "Lucky Glide", &[]);
        l = with_fx(l, &[
            ("Delay Analog", [62, 42, 44, 34, 48, 64], false),
            ("Reverb Stage", [48, 54, 16, 28, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 2600.0), syn::from_plain(syn::CUTOFF, 8500.0)));
        out.push(sound("Lucky Glide", "70s", &["lead", "prog"], "Classic gliding mono prog lead · Wheel opens filter", l));
    }

    // 06 · Shine On Diamonds (Step)
    {
        let mut pad = synth_layer("Warm Pad", "Shine On Pad", &[]);
        pad.level_db = -1.5;
        pad = with_fx(pad, &[("Mod2 Phaser Type I", [24, 58, 42, 48, 64, 64], false)]);
        pad.rack_sends = vec![0.65];

        let mut glass = sampler_layer(
            "Wine Glasses",
            cat,
            "Wine Glasses (Slow)",
            true,
            &[("Tape", 35.0), ("Amp Attack", 900.0), ("Amp Release", 2600.0)],
        );
        glass.level_db = -5.0;
        glass.expression = Some(-24.0);
        glass.rack_sends = vec![0.8];

        let mut lead = synth_layer("Solo Lead", "Lucky Glide", &[]);
        lead.lo = 60; // C4+
        lead.mute = true; // Scene I off
        lead.mute_ii = false; // Scene II solo on
        lead.level_db = -1.0;
        lead.rack_sends = vec![0.45];

        let fx = step_fx_rack(&[
            ("Delay Analog", [DIV_8D, 46, 44, 38, 64, 64], true),
            ("Reverb Hall Chorale", [74, 56, 24, 68, 64, 64], false),
        ]);
        out.push(step("Shine On Diamonds", "70s", &["pad", "prog", "sampler", "scene-ii"], "Phased pad + Wine Glasses swell (pedal) · Scene II adds upper mono lead · Kit: Wine Glasses (Slow)", vec![pad, glass, lead], true, fx));
    }

    // 07 · Oxygene Mist (Step)
    {
        let mut strings = synth_layer("String Machine", "Oxygene Strings", &[]);
        strings.hi = 59; // C-1..B3
        strings.fade = 3;
        strings.bend = false;
        strings.level_db = -1.5;
        strings = with_fx(strings, &[
            ("Mod2 Ensemble Stereo", [44, 66, 62, 64, 64, 64], false),
            ("Mod2 Phaser Type II", [22, 72, 58, 56, 64, 64], false),
        ]);
        strings.rack_sends = vec![0.5];

        let mut lead = synth_layer("Sweep Lead", "Cars Unison", &[("Osc Ctrl", 28.0), ("Cutoff", 2800.0), ("Resonance", 32.0)]);
        lead.lo = 60; // C4+
        lead.level_db = -1.5;
        lead.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 2800.0), syn::from_plain(syn::CUTOFF, 10000.0)));
        lead.rack_sends = vec![0.6];

        let mut wind = synth_layer("Cosmic Wind", "Oxygene Wind", &[]);
        wind.mute = true;
        wind.mute_ii = false;
        wind.level_db = -4.0;
        wind.rack_sends = vec![0.8];

        let fx = step_fx_rack(&[
            ("Delay Analog", [DIV_8D, 52, 42, 46, 72, 64], true),
            ("Reverb Hall", [64, 54, 18, 55, 64, 64], false),
        ]);
        out.push(step("Oxygene Mist", "70s", &["strings", "cosmic", "split", "scene-ii"], "Split: phased string machine left, sweep lead right · Scene II adds cosmic wind", vec![strings, lead, wind], true, fx));
    }

    // 08 · Chameleon Funk (Sound)
    {
        let mut l = synth_layer("Chameleon Funk", "Chameleon Funk", &[]);
        l = with_fx(l, &[
            ("Comp Fast", [54, 24, 42, 68, 64, 64], false),
            ("Amp Clean", [28, 72, 64, 60, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 300.0), syn::from_plain(syn::CUTOFF, 2400.0)));
        out.push(sound("Chameleon Funk", "70s", &["bass", "funk"], "Punchy sub-osc funk bass with fast comp · Wheel opens filter", l));
    }

    // 09 · Cars Unison (Sound)
    {
        let mut l = synth_layer("Cars Unison", "Cars Unison", &[]);
        l = with_fx(l, &[
            ("Mod2 Flanger Stereo", [32, 48, 76, 46, 42, 64], false),
            ("Reverb Room", [44, 60, 10, 26, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::OSC_CTRL, 0.42, 0.85));
        out.push(sound("Cars Unison", "70s", &["lead", "new-wave"], "Sync unison new-wave hook with stereo flanger · Wheel sweeps sync pitch", l));
    }

    // 10 · Bohemian Parlour (Step)
    {
        let mut piano = sampler_layer("Upright Piano", cat, "Upright Piano, Yamaha", false, &[("Amp Release", 420.0)]);
        piano.level_db = 0.0;
        piano.rack_sends = vec![0.38];

        let mut strings = sampler_layer("Strings", cat, "Violin Section (Vibrato)", true, &[("Amp Attack", 180.0), ("Amp Release", 850.0)]);
        strings.level_db = -5.5;
        strings.expression = Some(-28.0);
        strings.mute_ii = true;
        strings.rack_sends = vec![0.55];

        let mut organ = sampler_layer("Pipe Organ", cat, "Pipe Organ (Loud)", true, &[("Amp Attack", 14.0), ("Amp Release", 300.0)]);
        organ.level_db = -3.5;
        organ.mute = true;
        organ.mute_ii = false;
        organ.rack_sends = vec![0.65];

        let fx = step_fx_rack(&[("Reverb Stage", [58, 60, 14, 60, 64, 64], false)]);
        out.push(step("Bohemian Parlour", "70s", &["piano", "strings", "organ", "sampler", "scene-ii"], "Parlour upright + expression strings · Scene II brings in full Pipe Organ · Kits: Upright Piano, Violin Section, Pipe Organ", vec![piano, strings, organ], true, fx));
    }

    // =========================================================================
    // 1980s — Polysynth Brass, FM Glass & Stadium Anthems (10)
    // =========================================================================

    // 11 · 1984 Leap (Sound)
    {
        let mut l = synth_layer("1984 Leap", "1984 Leap", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus Analog", [40, 56, 48, 64, 64, 64], false),
            ("Reverb Stage", [48, 64, 14, 30, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 720.0), syn::from_plain(syn::CUTOFF, 4500.0)));
        out.push(sound("1984 Leap", "80s", &["brass", "anthem"], "Iconic arena polysynth brass with analog chorus · Wheel brightens", l));
    }

    // 12 · Tears in Rain (Sound)
    {
        let mut l = synth_layer("Tears in Rain", "Tears in Rain", &[]);
        l = with_fx(l, &[
            ("Delay Analog", [66, 46, 44, 34, 64, 64], false),
            ("Reverb Cathedral Chorale", [82, 54, 30, 56, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 480.0), syn::from_plain(syn::CUTOFF, 5200.0)));
        out.push(sound("Tears in Rain", "80s", &["pad", "brass", "cinematic"], "Lush sci-fi brass swell in cathedral chorale · Aftertouch vibrato, Wheel opens cutoff", l));
    }

    // 13 · Countdown Horn (Step)
    {
        let mut brass = synth_layer("Poly Brass", "Countdown Horn", &[]);
        brass.level_db = -1.0;
        brass.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 560.0), syn::from_plain(syn::CUTOFF, 4200.0)));
        brass.rack_sends = vec![0.45];

        let mut top = synth_layer("Octave Super", "1984 Leap", &[("Filter Attack", 35.0)]);
        top.transpose = 12;
        top.level_db = -6.0;
        top.rack_sends = vec![0.5];

        let fx = step_fx_rack(&[
            ("Mod2 Ensemble Stereo", [46, 54, 48, 64, 64, 64], false),
            ("Reverb Hall", [60, 62, 18, 52, 64, 64], false),
        ]);
        out.push(step("Countdown Horn", "80s", &["brass", "anthem", "layered"], "Stacked arena brass + octave supersaw through Ensemble & Hall", vec![brass, top], false, fx));
    }

    // 14 · Take On Pluck (Sound)
    {
        let mut l = synth_layer("Take On Pluck", "Take On Pluck", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus", [48, 48, 44, 64, 64, 64], false),
            ("Delay Normal", [DIV_8, 32, 72, 26, 56, 64], true),
            ("Reverb Room", [44, 68, 12, 26, 64, 64], false),
        ]);
        out.push(sound("Take On Pluck", "80s", &["pluck", "synthpop"], "Bright 80s synth-pop hook with chorus and 1/8 ping-pong echo", l));
    }

    // 15 · Sweet Dreams Pulse (Sound)
    {
        let mut l = synth_layer("Sweet Dreams Pulse", "Sweet Dreams Pulse", &[]);
        l = with_fx(l, &[
            ("Comp Fast", [56, 22, 40, 68, 64, 64], false),
            ("Mod2 Chorus Analog", [34, 42, 30, 64, 64, 64], false),
            ("Reverb Booth", [34, 52, 8, 18, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 340.0), syn::from_plain(syn::CUTOFF, 2800.0)));
        out.push(sound("Sweet Dreams Pulse", "80s", &["bass", "synthpop"], "Punchy 80s analog octave bass · Wheel opens filter", l));
    }

    // 16 · Africa Tines & Brass (Step)
    {
        let mut ep = keys_layer("Warm Tines", [0.85, 0.40, 0.55, 0.32, 0.35]);
        ep.level_db = -1.5;
        ep.rack_sends = vec![0.4];

        let mut brass = synth_layer("Poly Brass", "Africa Poly Brass", &[]);
        brass.level_db = -2.0;
        brass.expression = Some(-24.0);
        brass.rack_sends = vec![0.5];

        let mut marimba = sampler_layer("Marimba", cat, "Marimba", false, &[("Amp Release", 300.0)]);
        marimba.lo = 55;
        marimba.vel_lo = 70;
        marimba.level_db = -4.5;
        marimba.rack_sends = vec![0.35];

        let fx = step_fx_rack(&[
            ("Mod2 Chorus Analog", [36, 52, 44, 64, 64, 64], false),
            ("Reverb Room", [50, 58, 14, 50, 64, 64], false),
        ]);
        out.push(step("Africa Tines & Brass", "80s", &["brass", "keys", "mallets", "sampler"], "Tines + warm poly brass (pedal swell) + velocity marimba shimmer · Kit: Marimba", vec![ep, brass, marimba], false, fx));
    }

    // 17 · Purple Ballad Keys (Step)
    {
        let mut fm = sampler_layer("FM Piano", cat, "FM Piano", false, &[("Amp Release", 450.0)]);
        fm.level_db = -1.0;
        fm.rack_sends = vec![0.45];

        let mut tines = keys_layer("Tine Body", [0.80, 0.35, 0.62, 0.45, 0.40]);
        tines.level_db = -5.0;
        tines.rack_sends = vec![0.4];

        let mut pad = synth_layer("Warm Pad", "Shine On Pad", &[]);
        pad.level_db = -6.0;
        pad.expression = Some(-28.0);
        pad.rack_sends = vec![0.65];

        let fx = step_fx_rack(&[
            ("Mod2 Chorus", [42, 58, 52, 64, 64, 64], false),
            ("Reverb Hall", [64, 60, 20, 58, 64, 64], false),
        ]);
        out.push(step("Purple Ballad Keys", "80s", &["keys", "ep", "pad", "sampler"], "Classic 80s FM ballad piano + tine body + warm pad swell · Kit: FM Piano", vec![fm, tines, pad], false, fx));
    }

    // 18 · Axel Synth Pluck (Sound)
    {
        let mut l = synth_layer("Axel Synth Pluck", "Axel Synth Pluck", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus", [44, 44, 38, 64, 64, 64], false),
            ("Delay Normal", [DIV_8, 28, 68, 24, 42, 64], true),
            ("Reverb Room", [42, 64, 10, 24, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 340.0), syn::from_plain(syn::CUTOFF, 2600.0)));
        out.push(sound("Axel Synth Pluck", "80s", &["pluck", "synthpop"], "Bouncy resonant 80s soundtrack synth pluck · Wheel opens filter", l));
    }

    // 19 · Blue Monday Choir (Sound)
    {
        let mut l = synth_layer("Blue Monday Choir", "Blue Monday Choir", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus Analog", [36, 58, 54, 64, 64, 64], false),
            ("Reverb Hall", [68, 56, 20, 44, 64, 64], false),
        ]);
        out.push(sound("Blue Monday Choir", "80s", &["pad", "choir", "new-wave"], "Dark haunting wave choir with analog chorus and hall", l));
    }

    // 20 · Sledgehammer Horn (Step)
    {
        let mut sub = synth_layer("Sub Bass", "Chameleon Funk", &[]);
        sub.hi = 47; // C-1..B2
        sub.sustain = false;
        sub.bend = false;
        sub.level_db = -1.0;

        let mut tpt = sampler_layer("Trumpet", cat, "Trumpet", true, &[("Amp Attack", 12.0), ("Amp Release", 180.0)]);
        tpt.lo = 48; // C3+
        tpt.level_db = -2.0;
        tpt.mute_ii = false;
        tpt.rack_sends = vec![0.32];

        let mut sax = sampler_layer("Tenor Sax", cat, "Tenor Saxophone (Vibrato)", true, &[("Amp Attack", 18.0), ("Amp Release", 220.0)]);
        sax.lo = 48;
        sax.level_db = -3.0;
        sax.rack_sends = vec![0.35];

        let mut flute = sampler_layer("Breathy Flute", cat, "Flute (Expressive)", true, &[("Tape", 25.0), ("Amp Attack", 10.0), ("Amp Release", 260.0)]);
        flute.lo = 60;
        flute.mute = true;
        flute.mute_ii = false;
        flute.level_db = -1.5;
        flute.rack_sends = vec![0.5];

        let fx = step_fx_rack(&[
            ("Comp Normal", [52, 30, 46, 68, 64, 64], false),
            ("Reverb Room", [48, 62, 12, 46, 64, 64], false),
        ]);
        out.push(step("Sledgehammer Horn", "80s", &["brass", "winds", "split", "sampler", "scene-ii"], "Split: funk sub left, Trumpet + Tenor Sax right · Scene II adds breathy lead flute · Kits: Trumpet, Tenor Sax, Flute", vec![sub, tpt, sax, flute], true, fx));
    }

    // =========================================================================
    // 1990s — House, Trance, Trip-Hop & Neo-Soul (10)
    // =========================================================================

    // 21 · Show Me Organ (Sound)
    {
        let mut l = synth_layer("Show Me Organ", "Show Me Organ", &[]);
        l = with_fx(l, &[
            ("Comp Fast", [58, 20, 38, 70, 64, 64], false),
            ("3-Band EQ", [74, 68, 62, 54, 66, 64], false),
            ("Reverb Room", [36, 56, 8, 22, 64, 64], false),
        ]);
        out.push(sound("Show Me Organ", "90s", &["organ", "house", "bass"], "Percussive 90s club FM organ bass with tight punch", l));
    }

    // 22 · Children Piano Dream (Step)
    {
        let mut piano = sampler_layer("Dream Piano", cat, "Upright Piano, Yamaha", false, &[("Amp Release", 480.0)]);
        piano.level_db = -1.0;
        piano.rack_sends = vec![0.58];

        let mut pad = synth_layer("Glass Pad", "Children Glass Pad", &[]);
        pad.level_db = -5.5;
        pad.expression = Some(-26.0);
        pad.rack_sends = vec![0.7];

        let fx = step_fx_rack(&[
            ("Delay Normal", [DIV_8D, 48, 64, 42, 72, 64], true),
            ("Reverb Hall Chorale", [74, 62, 24, 64, 64, 64], false),
        ]);
        out.push(step("Children Piano Dream", "90s", &["piano", "pad", "trance", "sampler"], "90s dream-house piano + glassy pad with 1/8D echo & chorale hall · Kit: Upright Piano", vec![piano, pad], false, fx));
    }

    // 23 · Insomnia Pizz (Step)
    {
        let mut vln = sampler_layer("Violin Pizz", cat, "Violin Section (Pizzicato)", false, &[("Amp Release", 240.0)]);
        vln.level_db = -1.5;
        vln.rack_sends = vec![0.48];

        let mut vc = sampler_layer("Cello Pizz", cat, "Cello Section (Pizzicato)", false, &[("Amp Release", 260.0)]);
        vc.hi = 64;
        vc.level_db = -3.0;
        vc.rack_sends = vec![0.45];

        let mut pluck = synth_layer("Pluck Bite", "Strobe Pluck", &[("Cutoff", 420.0)]);
        pluck.level_db = -6.5;
        pluck.rack_sends = vec![0.4];

        let fx = step_fx_rack(&[
            ("Delay Normal", [DIV_8, 36, 68, 32, 62, 64], true),
            ("Reverb Hall", [62, 64, 16, 56, 64, 64], false),
        ]);
        out.push(step("Insomnia Pizz", "90s", &["strings", "pluck", "club", "sampler"], "Club pizzicato strings layered with crisp synth pluck · Kits: Violin & Cello Pizzicato", vec![vln, vc, pluck], false, fx));
    }

    // 24 · Sandstorm Super (Sound)
    {
        let mut l = synth_layer("Sandstorm Super", "Sandstorm Super", &[]);
        l = with_fx(l, &[
            ("Comp Fast", [52, 22, 40, 68, 64, 64], false),
            ("Delay Normal", [DIV_8D, 38, 70, 30, 64, 64], true),
            ("Reverb Stage", [52, 64, 14, 30, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 5200.0), syn::from_plain(syn::CUTOFF, 15000.0)));
        out.push(sound("Sandstorm Super", "90s", &["lead", "trance"], "Razor-tight 90s trance supersaw lead with 1/8D echo", l));
    }

    // 25 · Adagio Trance Saw (Sound)
    {
        let mut l = synth_layer("Adagio Trance Saw", "Adagio Trance Saw", &[]);
        l = with_fx(l, &[
            ("Mod1 Pump (LFO)", [DIV_4, 58, 54, 64, 64, 64], true),
            ("Reverb Cathedral Chorale", [76, 62, 24, 48, 64, 64], false),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 0, 2, 0.46, 0.90)); // Wheel deepens sidechain pump
        out.push(sound("Adagio Trance Saw", "90s", &["strings", "pad", "trance"], "Wide euphoric trance supersaw with 1/4 tempo pump · Wheel deepens pump", l));
    }

    // 26 · Bitter Sweet Strings (Step)
    {
        let mut vln = sampler_layer("Violins", cat, "Violin Section (Vibrato)", true, &[("Tape", 36.0), ("Amp Attack", 110.0), ("Amp Release", 720.0)]);
        vln.level_db = -1.5;
        vln.rack_sends = vec![0.52];

        let mut vla = sampler_layer("Violas", cat, "Viola Section (Vibrato)", true, &[("Tape", 36.0), ("Amp Attack", 120.0), ("Amp Release", 720.0)]);
        vla.level_db = -3.5;
        vla.rack_sends = vec![0.52];

        let mut vc = sampler_layer("Cellos", cat, "Cello Section (Vibrato)", true, &[("Tape", 36.0), ("Amp Attack", 130.0), ("Amp Release", 780.0)]);
        vc.hi = 64;
        vc.level_db = -2.5;
        vc.rack_sends = vec![0.48];

        let fx = step_fx_rack(&[
            ("3-Band EQ", [68, 70, 58, 52, 64, 64], false),
            ("Reverb Hall", [66, 56, 20, 58, 64, 64], false),
        ]);
        out.push(step("Bitter Sweet Strings", "90s", &["strings", "britpop", "sampler"], "Full tape-warmed orchestral string section · Kits: Violin, Viola & Cello Sections", vec![vln, vla, vc], false, fx));
    }

    // 27 · Around the Funk (Sound)
    {
        let mut l = synth_layer("Around the Funk", "Around the Funk", &[]);
        l = with_fx(l, &[
            ("Mod1 A-Wah Cry", [72, 46, 62, 52, 64, 64], false),
            ("Comp Fast", [54, 22, 40, 68, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 520.0), syn::from_plain(syn::CUTOFF, 3600.0)));
        out.push(sound("Around the Funk", "90s", &["bass", "french-house", "funk"], "Rubbery French-house sync bass with cry auto-wah · Wheel opens cutoff", l));
    }

    // 28 · Teardrop Harpsi (Step)
    {
        let mut harpsi = sampler_layer(
            "Tape Harpsi",
            cat,
            "Harpsichord, French",
            false,
            &[("Tape", 46.0), ("Hiss", 14.0), ("Filter Type", 1.0), ("Cutoff", 7200.0), ("Amp Release", 360.0)],
        );
        harpsi.level_db = -1.0;
        harpsi.rack_sends = vec![0.52];

        let mut sub = synth_layer("Deep Sub", "Bad Sub Drone", &[]);
        sub.hi = 59; // C-1..B3
        sub.sustain = false;
        sub.bend = false;
        sub.level_db = -4.0;

        let fx = step_fx_rack(&[
            ("Delay Analog", [DIV_8D, 44, 40, 38, 56, 64], true),
            ("Reverb Room", [58, 48, 16, 52, 64, 64], false),
        ]);
        out.push(step("Teardrop Harpsi", "90s", &["keys", "trip-hop", "split", "sampler"], "Tape-aged French harpsichord with deep left-hand sub and analog echo · Kit: Harpsichord, French", vec![harpsi, sub], false, fx));
    }

    // 29 · Neo Soul Tines (Sound)
    {
        let mut l = keys_layer("Neo Soul Tines", [0.86, 0.34, 0.62, 0.24, 0.42]);
        l = with_fx(l, &[
            ("Mod2 Phaser Type I", [28, 52, 36, 44, 64, 64], false),
            ("Mod1 Tremolo Soft", [48, 46, 64, 64, 64, 64], false),
            ("Amp Clean", [20, 70, 62, 58, 66, 64], false),
            ("Reverb Room", [44, 52, 12, 26, 64, 64], false),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 1, 2, 0.36, 0.85)); // Wheel deepens soft tremolo
        out.push(sound("Neo Soul Tines", "90s", &["ep", "neo-soul", "keys"], "Velvety phased neo-soul electric piano · Wheel deepens tremolo", l));
    }

    // 30 · Enjoy the Choir (Step)
    {
        let mut bass = synth_layer("Dark Bass", "Sweet Dreams Pulse", &[]);
        bass.hi = 59; // C-1..B3
        bass.sustain = false;
        bass.bend = false;
        bass.level_db = -2.0;

        let mut choir = synth_layer("Choir Pad", "Blue Monday Choir", &[]);
        choir.lo = 60; // C4+
        choir.fade = 3;
        choir.level_db = -1.5;
        choir.rack_sends = vec![0.6];

        let mut glass = synth_layer("Glass Shimmer", "Children Glass Pad", &[]);
        glass.lo = 60;
        glass.level_db = -6.0;
        glass.expression = Some(-24.0);
        glass.rack_sends = vec![0.7];

        let fx = step_fx_rack(&[
            ("Mod2 Ensemble Stereo", [40, 56, 50, 64, 64, 64], false),
            ("Delay Analog", [DIV_8, 38, 46, 30, 52, 64], true),
            ("Reverb Hall", [68, 56, 20, 58, 64, 64], false),
        ]);
        out.push(step("Enjoy the Choir", "90s", &["pad", "choir", "split", "synthpop"], "Split: pulsing dark bass left, lush wave choir + glass shimmer right", vec![bass, choir, glass], false, fx));
    }

    // =========================================================================
    // 2000s — French Touch, Indie Synth & Stadium Piano (10)
    // =========================================================================

    // 31 · Clocks Arp Keys (Step)
    {
        let mut piano = sampler_layer("Stadium Piano", cat, "Upright Piano, Yamaha", false, &[("Amp Release", 400.0)]);
        piano.level_db = -0.5;
        piano.arp = Some(Arp { on: false, mode: ArpMode::Down, rate: ArpRate::Eighth, gate: 0.78, octaves: 1, ..Arp::default() });
        piano.rack_sends = vec![0.48];

        let mut pad = synth_layer("Warm Bed", "Shine On Pad", &[]);
        pad.level_db = -7.0;
        pad.expression = Some(-28.0);
        pad.rack_sends = vec![0.65];

        let mut sub = synth_layer("Sub Anchor", "Bad Sub Drone", &[]);
        sub.hi = 47; // C-1..B2
        sub.sustain = false;
        sub.bend = false;
        sub.level_db = -5.5;

        let fx = step_fx_rack(&[
            ("Comp Normal", [48, 32, 48, 68, 64, 64], false),
            ("Delay Normal", [DIV_8D, 36, 60, 28, 56, 64], true),
            ("Reverb Stage", [60, 60, 16, 54, 64, 64], false),
        ]);
        out.push(step("Clocks Arp Keys", "00s", &["piano", "pad", "arp", "sampler"], "Stadium upright (1/8 Down arp ready on ARP button) + warm pad + low sub · Kit: Upright Piano", vec![piano, pad, sub], false, fx));
    }

    // 32 · One More Filter (Sound)
    {
        let mut l = synth_layer("One More Filter", "1984 Leap", &[("Cutoff", 1100.0), ("Filter Env Amt", 35.0)]);
        l = with_fx(l, &[
            ("Filter LP24", [44, 52, 64, 24, 64, 64], false),
            ("Mod2 Phaser Type I", [34, 60, 48, 48, 64, 64], false),
            ("Mod1 Pump (LFO)", [DIV_4, 68, 58, 64, 64, 64], true),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 0, 1, 0.35, 0.92)); // Wheel sweeps French-house filter!
        out.push(sound("One More Filter", "00s", &["house", "french-house", "keys"], "Pumping French-house filtered chords · Wheel sweeps LP24 filter wide open", l));
    }

    // 33 · Time to Pretend (Sound)
    {
        let mut l = synth_layer("Time to Pretend", "Time to Pretend", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus", [46, 50, 46, 64, 64, 64], false),
            ("Delay Analog", [DIV_8, 36, 56, 28, 54, 64], true),
            ("Reverb Stage", [54, 64, 14, 32, 64, 64], false),
        ]);
        out.push(sound("Time to Pretend", "00s", &["lead", "indie"], "Bright detuned indie-electro anthem synth with chorus & analog echo", l));
    }

    // 34 · Stadium Nation (Sound)
    {
        let mut l = synth_layer("Stadium Nation", "Stadium Nation", &[]);
        l = with_fx(l, &[
            ("Comp Fast", [62, 18, 36, 70, 64, 64], false),
            ("Delay Normal", [DIV_8, 32, 64, 24, 48, 64], true),
            ("Reverb Hall", [58, 62, 16, 34, 64, 64], false),
        ]);
        out.push(sound("Stadium Nation", "00s", &["lead", "rave", "anthem"], "Raw driven arena rave sync-square lead", l));
    }

    // 35 · Brightside Sparkle (Step)
    {
        let mut lead = synth_layer("Indie Hook", "Cars Unison", &[("Voice Mode", 0.0), ("Glide", 0.0), ("Cutoff", 5200.0)]);
        lead.level_db = -2.0;
        lead.rack_sends = vec![0.45];

        let mut pad = synth_layer("Arena Pad", "Midnight Super Pad", &[]);
        pad.level_db = -5.5;
        pad.expression = Some(-24.0);
        pad.rack_sends = vec![0.6];

        let mut keys = keys_layer("Sparkle Attack", [0.80, 0.58, 0.38, 0.65, 0.25]);
        keys.transpose = 12;
        keys.level_db = -7.0;
        keys.rack_sends = vec![0.45];

        let fx = step_fx_rack(&[
            ("Mod2 Chorus", [42, 48, 42, 64, 64, 64], false),
            ("Delay Normal", [DIV_8D, 40, 68, 36, 86, 64], true),
            ("Reverb Stage", [56, 64, 16, 50, 64, 64], false),
        ]);
        out.push(step("Brightside Sparkle", "00s", &["lead", "pad", "indie", "anthem"], "Arena indie synth hook + supersaw pad + octave sparkle keys", vec![lead, pad, keys], false, fx));
    }

    // 36 · Strobe Pluck (Sound)
    {
        let mut l = synth_layer("Strobe Pluck", "Strobe Pluck", &[]);
        l = with_fx(l, &[
            ("Delay Normal", [DIV_8D, 46, 62, 38, 76, 64], true),
            ("Reverb Cathedral", [74, 58, 22, 44, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 220.0), syn::from_plain(syn::CUTOFF, 6500.0)));
        l.morphs.push(m_sound(MorphSource::Wheel, syn::F_DECAY, syn::from_plain(syn::F_DECAY, 240.0), syn::from_plain(syn::F_DECAY, 1200.0)));
        out.push(sound("Strobe Pluck", "00s", &["pluck", "progressive"], "Progressive house saw pluck · Wheel blooms cutoff and filter decay", l));
    }

    // 37 · Crazy Soul Organ (Step)
    {
        let mut vln = sampler_layer("Stab Strings", cat, "Violin Section (Spiccato)", false, &[("Tape", 28.0), ("Amp Release", 220.0)]);
        vln.level_db = -2.0;
        vln.rack_sends = vec![0.42];

        let mut vc = sampler_layer("Soul Cello", cat, "Cello Section (Vibrato)", true, &[("Tape", 30.0), ("Amp Attack", 65.0), ("Amp Release", 550.0)]);
        vc.hi = 62;
        vc.level_db = -4.5;
        vc.rack_sends = vec![0.42];

        let mut organ = synth_layer("Soul Organ", "Pale Shade Organ", &[]);
        organ.level_db = -4.0;
        organ = with_fx(organ, &[("Rotary", [64, 42, 64, 54, 78, 64], false)]);
        organ.morphs.push(m_chain(MorphSource::Wheel, 0, 1, 0.5, 1.0));
        organ.rack_sends = vec![0.35];

        let fx = step_fx_rack(&[
            ("Amp Small Speaker", [24, 62, 70, 60, 66, 64], false),
            ("Reverb Spring", [54, 52, 8, 52, 64, 64], false),
        ]);
        out.push(step("Crazy Soul Organ", "00s", &["strings", "organ", "soul", "sampler"], "Retro soul spiccato strings + rotary organ through spring reverb · Kits: Violin Spiccato, Cello", vec![vln, vc, organ], false, fx));
    }

    // 38 · Kids Anthem Saw (Sound)
    {
        let mut l = synth_layer("Kids Anthem Saw", "Kids Anthem Saw", &[]);
        l = with_fx(l, &[
            ("Amp Twin Type I", [34, 66, 68, 64, 64, 64], false),
            ("Mod2 Chorus", [42, 46, 38, 64, 64, 64], false),
            ("Reverb Stage", [46, 60, 12, 26, 64, 64], false),
        ]);
        out.push(sound("Kids Anthem Saw", "00s", &["lead", "indie", "anthem"], "Driven fuzzy sub-saw indie hook through Twin amp", l));
    }

    // 39 · Viva Choir & Strings (Step)
    {
        let mut vln = sampler_layer("Violin Spic", cat, "Violin Section (Spiccato)", false, &[("Amp Release", 220.0)]);
        vln.level_db = -1.0;
        vln.rack_sends = vec![0.48];

        let mut vc = sampler_layer("Cello Spic", cat, "Cello Section (Spiccato)", false, &[("Amp Release", 260.0)]);
        vc.hi = 64;
        vc.level_db = -2.0;
        vc.rack_sends = vec![0.45];

        let mut bells = sampler_layer("Tubular Bells", cat, "Tubular Bells 1", false, &[("Amp Release", 1200.0)]);
        bells.lo = 60;
        bells.mute = true;
        bells.mute_ii = false;
        bells.level_db = -3.0;
        bells.rack_sends = vec![0.6];

        let fx = step_fx_rack(&[
            ("Comp Normal", [52, 28, 46, 68, 64, 64], false),
            ("Reverb Hall", [64, 60, 18, 56, 64, 64], false),
        ]);
        out.push(step("Viva Choir & Strings", "00s", &["strings", "bells", "anthem", "sampler", "scene-ii"], "Driving anthem spiccato strings · Scene II rings in Tubular Bells · Kits: Violin/Cello Spiccato, Tubular Bells 1", vec![vln, vc, bells], true, fx));
    }

    // 40 · Everything in Place (Sound)
    {
        let mut l = synth_layer("Everything in Place", "Everything in Place", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus Analog", [32, 54, 46, 64, 64, 64], false),
            ("Delay Analog", [56, 34, 42, 24, 40, 64], false),
            ("Reverb Room", [54, 48, 16, 36, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 820.0), syn::from_plain(syn::CUTOFF, 4200.0)));
        out.push(sound("Everything in Place", "00s", &["keys", "alt", "warm"], "Warm melancholic analog poly keys · Wheel opens filter", l));
    }

    // =========================================================================
    // 2010s & 2020s — Synthwave, Psych, Nu-Disco & Modern Pop (10)
    // =========================================================================

    // 41 · Midnight City Horn (Step)
    {
        let mut pad = synth_layer("Neon Pad", "Midnight Super Pad", &[]);
        pad.level_db = -2.5;
        pad.bend = false;
        pad.rack_sends = vec![0.6];

        let mut hook = synth_layer("Synth Hook", "Cars Unison", &[("Osc Ctrl", 46.0), ("Cutoff", 3600.0)]);
        hook.lo = 60;
        hook.level_db = -2.5;
        hook.mute_ii = true;
        hook.rack_sends = vec![0.52];

        let mut sax = sampler_layer("Outro Sax", cat, "Tenor Saxophone (Vibrato)", true, &[("Amp Attack", 22.0), ("Amp Release", 260.0)]);
        sax.lo = 55;
        sax.mute = true;
        sax.mute_ii = false;
        sax.level_db = -1.0;
        sax.rack_sends = vec![0.65];

        let fx = step_fx_rack(&[
            ("Delay Normal", [DIV_8, 40, 60, 32, 68, 64], true),
            ("Reverb Hall Chorale", [74, 60, 22, 62, 64, 64], false),
        ]);
        out.push(step("Midnight City Horn", "10s", &["pad", "lead", "synthwave", "sampler", "scene-ii"], "Neon supersaw pad + vocal-sync hook · Scene II switches upper lead to Tenor Sax solo · Kit: Tenor Saxophone", vec![pad, hook, sax], true, fx));
    }

    // 42 · Blinding Lights Synth (Sound)
    {
        let mut l = synth_layer("Blinding Lights Synth", "Blinding Lights", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus Analog", [42, 54, 48, 64, 64, 64], false),
            ("Delay Normal", [DIV_8, 32, 66, 26, 60, 64], true),
            ("Reverb Stage", [54, 64, 14, 34, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 2800.0), syn::from_plain(syn::CUTOFF, 10000.0)));
        out.push(sound("Blinding Lights Synth", "20s", &["lead", "synthwave", "pop"], "Punchy neon-80s revival hook with analog chorus & 1/8 delay", l));
    }

    // 43 · Upside Down Arp (Sound)
    {
        let mut l = synth_layer("Upside Down Arp", "Upside Down Arp", &[]);
        l.arp = Some(Arp { on: true, mode: ArpMode::UpDown, rate: ArpRate::Sixteenth, gate: 0.65, octaves: 1, ..Arp::default() });
        l = with_fx(l, &[
            ("Mod2 Chorus Analog", [34, 58, 52, 64, 64, 64], false),
            ("Delay Analog", [DIV_8D, 44, 44, 34, 58, 64], true),
            ("Reverb Hall", [66, 52, 20, 42, 64, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 240.0), syn::from_plain(syn::CUTOFF, 4600.0)));
        out.push(sound("Upside Down Arp", "10s", &["bass", "arp", "synthwave"], "16th Up-Down dark sci-fi arp bass · Hold a chord and sweep Wheel", l));
    }

    // 44 · Nightcall Drive (Step)
    {
        let mut bass = synth_layer("Nightcall Sub", "Nightcall Sub", &[]);
        bass.hi = 59; // C-1..B3
        bass.sustain = false;
        bass.bend = false;
        bass.level_db = -1.5;

        let mut pad = synth_layer("Dark Brass Pad", "Tears in Rain", &[("Cutoff", 620.0), ("Amp Attack", 180.0)]);
        pad.lo = 60; // C4+
        pad.fade = 3;
        pad.level_db = -2.5;
        pad.morphs.push(m_sound(MorphSource::Wheel, syn::CUTOFF, syn::from_plain(syn::CUTOFF, 620.0), syn::from_plain(syn::CUTOFF, 4400.0)));
        pad.rack_sends = vec![0.62];

        let fx = step_fx_rack(&[
            ("Mod2 Chorus Analog", [34, 56, 48, 64, 64, 64], false),
            ("Delay Analog", [DIV_8D, 42, 44, 34, 60, 64], true),
            ("Reverb Hall", [68, 52, 20, 56, 64, 64], false),
        ]);
        out.push(step("Nightcall Drive", "10s", &["bass", "pad", "synthwave", "split"], "Split: midnight sub bass left, moody synthwave brass pad right · Wheel opens pad", vec![bass, pad], false, fx));
    }

    // 45 · Currents Psych Keys (Sound)
    {
        let mut l = synth_layer("Currents Psych Keys", "Currents Psych Keys", &[]);
        l = with_fx(l, &[
            ("Mod2 Phaser Type II", [36, 74, 58, 56, 64, 64], false),
            ("Mod2 Vibe Stereo", [48, 54, 46, 64, 64, 64], false),
            ("Reverb Spring", [58, 54, 12, 38, 64, 64], false),
        ]);
        l.morphs.push(m_chain(MorphSource::Wheel, 0, 1, 0.28, 0.78)); // Wheel speeds up phaser wobble
        out.push(sound("Currents Psych Keys", "10s", &["keys", "psych", "indie"], "Wobbly psychedelic phased keys with stereo vibe & spring · Wheel speeds phaser", l));
    }

    // 46 · Get Lucky Clav (Step)
    {
        let mut ep = keys_layer("Disco Tines", [0.84, 0.50, 0.46, 0.42, 0.28]);
        ep.level_db = -1.5;
        ep.rack_sends = vec![0.35];

        let mut clav = sampler_layer("Funk Clav", cat, "Clavisynth", false, &[("Amp Attack", 1.0), ("Amp Release", 150.0)]);
        clav.curve = Curve::Hard;
        clav.level_db = -3.0;
        clav.rack_sends = vec![0.35];

        let mut pad = synth_layer("Disco Strings", "Oxygene Strings", &[]);
        pad.mute = true;
        pad.mute_ii = false;
        pad.level_db = -5.5;
        pad.rack_sends = vec![0.55];

        let fx = step_fx_rack(&[
            ("Mod2 Phaser Type I", [40, 56, 44, 46, 64, 64], false),
            ("Comp Normal", [52, 26, 44, 68, 64, 64], false),
            ("Reverb Room", [44, 60, 10, 40, 64, 64], false),
        ]);
        out.push(step("Get Lucky Clav", "10s", &["keys", "funk", "nu-disco", "sampler", "scene-ii"], "Crisp disco tines + hard-velocity Clavisynth · Scene II adds silky disco strings · Kit: Clavisynth", vec![ep, clav, pad], true, fx));
    }

    // 47 · As It Was Bell (Sound)
    {
        let mut l = synth_layer("As It Was Bell", "As It Was Bell", &[]);
        l = with_fx(l, &[
            ("Mod2 Chorus", [46, 52, 46, 64, 64, 64], false),
            ("Delay Normal", [DIV_8, 30, 74, 24, 58, 64], true),
            ("Reverb Room", [48, 68, 12, 30, 64, 64], false),
        ]);
        out.push(sound("As It Was Bell", "20s", &["keys", "bell", "pop"], "Bright glassy 2020s synth-pop hook with chorus & 1/8 delay", l));
    }

    // 48 · Bad Sub Drone (Sound)
    {
        let mut l = synth_layer("Bad Sub Drone", "Bad Sub Drone", &[]);
        l = with_fx(l, &[
            ("Comp Fast", [56, 20, 44, 70, 64, 64], false),
            ("3-Band EQ", [76, 64, 58, 48, 66, 64], false),
        ]);
        l.morphs.push(m_sound(MorphSource::Wheel, syn::DRIVE, 0.28, 0.88)); // Wheel adds gritty sub saturation
        out.push(sound("Bad Sub Drone", "10s", &["bass", "sub", "pop"], "Weighty modern driven sine sub · Wheel pushes saturation", l));
    }

    // 49 · Runaway High Note (Step)
    {
        let mut piano = sampler_layer("Lonely Piano", cat, "Upright Piano, Yamaha", false, &[("Amp Release", 600.0)]);
        piano.level_db = -0.5;
        piano.rack_sends = vec![0.65];

        let mut strings = sampler_layer("Strings", cat, "Violin Section (Vibrato)", true, &[("Amp Attack", 260.0), ("Amp Release", 1200.0)]);
        strings.level_db = -5.0;
        strings.expression = Some(-28.0);
        strings.rack_sends = vec![0.72];

        let mut horn = sampler_layer("French Horn", cat, "F Horn", true, &[("Amp Attack", 45.0), ("Amp Release", 550.0)]);
        horn.hi = 67;
        horn.mute = true;
        horn.mute_ii = false;
        horn.level_db = -3.0;
        horn.rack_sends = vec![0.68];

        let fx = step_fx_rack(&[
            ("Comp Normal", [46, 30, 48, 68, 64, 64], false),
            ("Reverb Cathedral", [76, 56, 26, 64, 64, 64], false),
        ]);
        out.push(step("Runaway High Note", "10s", &["piano", "brass", "strings", "sampler", "scene-ii"], "Cathedral upright piano + swelling violins · Scene II adds dramatic French Horn · Kits: Upright Piano, F Horn, Violin Section", vec![piano, strings, horn], true, fx));
    }

    // 50 · Pink Pony Club (Step)
    {
        let mut bass = synth_layer("Club Sub", "Sweet Dreams Pulse", &[]);
        bass.hi = 59; // C-1..B3
        bass.sustain = false;
        bass.bend = false;
        bass.level_db = -2.0;

        let mut stab = synth_layer("Super Stab", "1984 Leap", &[("Cutoff", 1200.0)]);
        stab.lo = 60; // C4+
        stab.level_db = -2.5;
        stab = with_fx(stab, &[("Mod1 Pump (LFO)", [DIV_4, 54, 52, 64, 64, 64], true)]);
        stab.rack_sends = vec![0.48];

        let mut keys = keys_layer("Pop Keys", [0.82, 0.52, 0.45, 0.48, 0.30]);
        keys.lo = 60;
        keys.level_db = -5.0;
        keys.rack_sends = vec![0.42];

        let fx = step_fx_rack(&[
            ("Mod2 Chorus", [44, 52, 46, 64, 64, 64], false),
            ("Reverb Stage", [56, 64, 16, 50, 64, 64], false),
        ]);
        out.push(step("Pink Pony Club", "20s", &["pop", "brass", "keys", "split"], "Split: club octave bass left, pumping supersaw + pop keys right", vec![bass, stab, keys], false, fx));
    }

    out
}

fn main() {
    let out_dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "presets/library".into()));
    let catalog_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/live-kit/catalog/sounds.json");
    let catalog_json = std::fs::read_to_string(&catalog_path).expect("read Live Sampler catalog");
    let catalog = Catalog::parse(&catalog_json).expect("parse Live Sampler catalog");

    // Clean existing generated json files so renames don't leave stale presets behind.
    for sub in ["sounds", "steps"] {
        let d = out_dir.join(sub);
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                if e.path().extension().is_some_and(|x| x == "json") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    let presets = all_presets(&catalog);
    assert_eq!(presets.len(), 50, "expected 50 factory presets");
    let (mut sounds, mut steps) = (0usize, 0usize);
    for p in &presets {
        let path = library::save(&out_dir, p, true).unwrap_or_else(|e| panic!("{}: {e}", p.name));
        match p.kind {
            Kind::Sound => sounds += 1,
            Kind::Step => steps += 1,
        }
        println!("wrote {:<5} {}", match p.kind { Kind::Sound => "sound", Kind::Step => "step" }, path.display());
    }
    // Remove trash folder if replace created any during regeneration.
    let _ = std::fs::remove_dir_all(out_dir.join("trash"));
    println!("generated {sounds} sound presets + {steps} step presets = {} total in {}", sounds + steps, out_dir.display());
}
