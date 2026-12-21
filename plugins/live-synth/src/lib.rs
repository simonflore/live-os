// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Synth: the synth that ships with Live OS (prototype, 2026-12-20). One oscillator with
//! unison, a filter, two envelopes, an LFO and a vibrato, on one panel; presets to start from.
pub use live_synth_dsp::{engine, osc, panel_answer, params, presets};

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use engine::Engine;
use live_plugin::{export, lock, Block, Host, Info, Params, Plugin, Step};
use params::{OSC_CAT, OSC_TYPE, OSC_WAVE, PARAMS, SPECS};
use presets::PRESETS;

pub struct LiveSynth {
    params: Params<PARAMS>,
    /// The preset last picked (index in PRESETS).
    preset: AtomicUsize,
    /// Serializes preset loads.
    control: Mutex<()>,
}

impl LiveSynth {
    fn load_preset(&self, i: usize) {
        let _g = lock(&self.control);
        if let Some(p) = PRESETS.get(i) {
            for (k, v) in presets::values(p).iter().enumerate() {
                self.params.set(k, *v);
            }
            self.preset.store(i, Ordering::Relaxed);
        }
    }

    /// The answer to one Live OS panel question; a pick loads the preset.
    fn answer(&self, q: &str) -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_str(q).unwrap_or_default();
        if v["q"] == "pick" {
            let id = v["id"].as_str().unwrap_or("");
            return match PRESETS.iter().position(|p| p.name == id) {
                Some(i) => {
                    self.load_preset(i);
                    serde_json::json!({"ok": true, "layer": "", "id": id})
                }
                None => serde_json::json!({"ok": false, "error": format!("No preset called {id}")}),
            };
        }
        panel_answer(&v, &self.params.all(), self.preset.load(Ordering::Relaxed))
    }
}

impl Plugin for LiveSynth {
    const INFO: Info = Info { name: "Live Synth", id: *b"LvSy", params: PARAMS, ..Info::INSTRUMENT };
    type Audio = Engine;

    fn new(_host: Host) -> (Self, Engine) {
        let synth = LiveSynth { params: Params::new(params::defaults()), preset: AtomicUsize::new(0), control: Mutex::new(()) };
        (synth, Engine::new(44100.0))
    }

    fn param(&self, i: usize) -> f32 {
        self.params.get(i)
    }

    fn set_param(&self, i: usize, v: f32) {
        let mut all = self.params.all();
        let before = params::osc_pick(&all);
        all[i] = v;
        let after = params::osc_pick(&all);
        // A new oscillator type starts at its first category and wave; a new category at its first
        // wave: what the picker shows then plays. Those go first, so the audio never plays the
        // new type with the old type's wave.
        if i == OSC_TYPE && after.0 != before.0 {
            self.params.set(OSC_WAVE, 0.0);
            self.params.set(OSC_CAT, 0.0);
        } else if i == OSC_CAT && after.1 != before.1 {
            self.params.set(OSC_WAVE, 0.0);
        }
        self.params.set(i, v);
    }

    fn param_name(&self, i: usize) -> String {
        SPECS[i].name.to_string()
    }

    fn param_display(&self, i: usize) -> String {
        params::display(i, &self.params.all())
    }

    fn programs(&self) -> usize {
        PRESETS.len()
    }

    fn program(&self) -> usize {
        self.preset.load(Ordering::Relaxed)
    }

    fn set_program(&self, i: usize) {
        self.load_preset(i);
    }

    fn program_name(&self, i: usize) -> Option<String> {
        PRESETS.get(i).map(|p| p.name.to_string())
    }

    fn state(&self) -> Vec<u8> {
        let name = PRESETS.get(self.preset.load(Ordering::Relaxed)).map_or("", |p| p.name);
        format!("live-synth 1\npreset={name}\nparams={}\n", self.params.text()).into_bytes()
    }

    fn set_state(&self, chunk: &[u8]) {
        for line in String::from_utf8_lossy(chunk).lines() {
            if let Some(name) = line.strip_prefix("preset=") {
                if let Some(i) = PRESETS.iter().position(|p| p.name == name) {
                    self.preset.store(i, Ordering::Relaxed);
                }
            } else if let Some(ps) = line.strip_prefix("params=") {
                self.params.set_text(ps, |_| false);
            }
        }
    }

    fn panel(&self, q: &str) -> Option<String> {
        Some(self.answer(q).to_string())
    }

    fn process(&self, engine: &mut Engine, block: &Block, l: &mut [f32], r: &mut [f32]) {
        if block.reset {
            engine.reset();
        }
        engine.set_sample_rate(block.rate);
        engine.params = self.params.all();
        if let Some(bpm) = block.host.tempo() {
            engine.set_tempo(bpm);
        }
        for step in block.steps(l.len()) {
            match step {
                Step::Render(at, len) => engine.render(l, r, at, len),
                Step::Midi(m) => engine.midi(m),
            }
        }
    }
}

export!(LiveSynth);
