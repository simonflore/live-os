// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Synth's sound, controls and presets (prototype, 2026-12-20); the plugin around them is
//! `live-synth`.
pub mod engine;
pub mod osc;
pub mod params;
pub mod presets;

use params::{PARAMS, SPECS};
use presets::PRESETS;

/// The answer to a Live OS panel question other than `pick` (docs/EXTENSIONS.md, "Device
/// panels"), for controls `all` with preset `preset` last picked. The synth has one layer and
/// calls it "": its panel's title is the plugin's name alone.
pub fn panel_answer(q: &serde_json::Value, all: &[f32; PARAMS], preset: usize) -> serde_json::Value {
    use serde_json::json;
    let current = || {
        let p = PRESETS.get(preset).unwrap_or(&PRESETS[0]);
        json!({"": {"name": p.name, "category": p.category, "id": p.name, "variant": "", "status": ""}})
    };
    match q["q"].as_str().unwrap_or("") {
        "hello" => json!({"ok": true, "version": 1, "plugin": "Live Synth", "device": "Live Synth", "device_layer": "", "catalogue": true}),
        "params" => {
            let prefix = q["prefix"].as_str().unwrap_or("");
            let list: Vec<serde_json::Value> = (0..PARAMS).filter(|&i| SPECS[i].name.starts_with(prefix)).map(|i| params::describe(i, all)).collect();
            json!({"ok": true, "params": list})
        }
        "osc" => osc::answer(),
        "catalog" => match q["category"].as_str() {
            None => {
                let cats: Vec<serde_json::Value> = presets::categories()
                    .iter()
                    .map(|c| {
                        let n = PRESETS.iter().filter(|p| p.category == *c).count();
                        json!({"name": c, "items": n, "installed": n})
                    })
                    .collect();
                json!({"ok": true, "kind": "preset", "categories": cats, "current": current()})
            }
            Some(cat) => {
                let items: Vec<serde_json::Value> = PRESETS
                    .iter()
                    .filter(|p| p.category == cat)
                    .map(|p| {
                        // What it is built on: "Super · Saw", "FM 2-op · ×1".
                        let v = presets::values(p);
                        let (t, c, w) = params::osc_pick(&v);
                        let ty = &osc::TYPES[t];
                        let label = match t {
                            osc::ANALOG => format!("{} · {}", ty.cats[c].name, ty.cats[c].waves[w]),
                            osc::FM => format!("FM {} · {}", ty.cats[c].name, ty.cats[c].waves[w]),
                            _ => format!("{} · {}", ty.name, ty.cats[c].waves[w]),
                        };
                        json!({"name": p.name, "installed": true, "pick": p.name, "variants": [{"id": p.name, "label": label, "installed": true}]})
                    })
                    .collect();
                json!({"ok": true, "kind": "preset", "category": cat, "current": current(), "items": items})
            }
        },
        other => json!({"ok": false, "error": format!("unknown question {other}")}),
    }
}

