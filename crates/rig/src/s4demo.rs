// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A stand-in for a device's query answers (docs/EXTENSIONS.md, "Device panels"), for the simulator, the screenshots and tests.
//! Indices, names and choices are a real stage-keyboard plugin's (2026-12-08); the
//! catalogue is a short made-up sample, and the waves a few per category.

use serde_json::{json, Value};
use std::collections::HashMap;

/// (index, field, type, choices or "", min, max) of layer A; B and C are offset by `step`.
type Row = (
    i32,
    &'static str,
    &'static str,
    &'static [&'static str],
    f32,
    f32,
);

const ORGAN: &[Row] = &[
    (2, "On", "bool", &[], 0.0, 1.0),
    (3, "Volume", "db", &[], -40.0, 0.0),
    (
        4,
        "Model",
        "choice",
        &["B3", "Vox", "Farfisa", "Pipe 1", "Pipe 2", "B3 Bass"],
        0.0,
        0.0,
    ),
    (5, "16'", "int", &[], 0.0, 8.0),
    (6, "5 1/3'", "int", &[], 0.0, 8.0),
    (7, "8'", "int", &[], 0.0, 8.0),
    (8, "4'", "int", &[], 0.0, 8.0),
    (9, "2 2/3'", "int", &[], 0.0, 8.0),
    (10, "2'", "int", &[], 0.0, 8.0),
    (11, "1 3/5'", "int", &[], 0.0, 8.0),
    (12, "1 1/3'", "int", &[], 0.0, 8.0),
    (13, "1'", "int", &[], 0.0, 8.0),
    (14, "Vib On", "bool", &[], 0.0, 1.0),
    (
        15,
        "Vib Type",
        "choice",
        &["V1", "C1", "V2", "C2", "V3", "C3"],
        0.0,
        0.0,
    ),
    (16, "Perc On", "bool", &[], 0.0, 1.0),
    (17, "Perc 3rd", "bool", &[], 0.0, 1.0),
    (18, "Perc Fast", "bool", &[], 0.0, 1.0),
    (19, "Perc Soft", "bool", &[], 0.0, 1.0),
    (
        20,
        "Octave",
        "choice",
        &["-2", "-1", "0", "+1", "+2"],
        0.0,
        0.0,
    ),
    (21, "Sustain", "bool", &[], 0.0, 1.0),
    (22, "KB Zone", "choice", &ZONES, 0.0, 0.0),
];
/// Vibrato rate and depth sit after the other parameters: A 425/426, B 427/428, C 429/430.
const VIB: &[Row] = &[
    (425, "Vib Rate", "int", &[], 0.0, 127.0),
    (426, "Vib Depth", "int", &[], 0.0, 50.0),
];
/// Added later in the plugin, after every older parameter: A 584–594, B +11, C +22.
const EXTRA: &[Row] = &[
    (584, "Pan", "int", &[], -60.0, 60.0),
    (585, "Fine", "int", &[], -50.0, 50.0),
    (
        433,
        "Bend Range",
        "choice",
        &[
            "±1", "±2", "±3", "±4", "±5", "±7", "±10", "±12", "+2/−12", "+2/−24",
        ],
        0.0,
        0.0,
    ),
    (587, "Vib Delay", "int", &[], 0.0, 31.0),
    (
        435,
        "Smp Dynamics",
        "choice",
        &["Natural", "No dyn", "No dyn fast", "Fast attack"],
        0.0,
        0.0,
    ),
    (589, "Smp Bright", "bool", &[], 0.0, 1.0),
    (590, "LFO Clock", "bool", &[], 0.0, 1.0),
    (591, "Arp Clock", "bool", &[], 0.0, 1.0),
    (592, "Arp Zigzag", "bool", &[], 0.0, 1.0),
    (593, "Arp Pattern", "bool", &[], 0.0, 1.0),
    (594, "Arp Steps", "int", &[], 2.0, 16.0),
];
const ZONES: [&str; 12] = [
    "LO",
    "LM",
    "LO-LM",
    "LM-UM",
    "LO-UM",
    "ALL",
    "LM-UP",
    "LM-UM (2)",
    "UM-UP",
    "UM",
    "UP",
    "EXT",
];
const ROTARY: &[Row] = &[
    (
        44,
        "Rotary Speed",
        "choice",
        &["Slow", "Fast", "Stop"],
        0.0,
        0.0,
    ),
    (45, "Rotary Drive", "int", &[], 0.0, 127.0),
    (
        46,
        "Rotary Stop",
        "choice",
        &[
            "Free",
            "Front Center",
            "Front Left",
            "Front Right",
            "Back Left",
            "Back Right",
            "Back Center",
        ],
        0.0,
        0.0,
    ),
    (47, "Rotary Mic", "choice", &["Ambient", "Close"], 0.0, 0.0),
    (48, "Key Click", "percent", &[], 0.0, 100.0),
    (
        49,
        "Tone Wheels",
        "choice",
        &["No leak", "Octave", "All wheels"],
        0.0,
        0.0,
    ),
];
const PIANO: &[Row] = &[
    (51, "On", "bool", &[], 0.0, 1.0),
    (52, "Volume", "db", &[], -40.0, 0.0),
    (
        53,
        "Timbre",
        "choice",
        &["Off", "Soft", "Mid", "Bright", "Dyno 1", "Dyno 2"],
        0.0,
        0.0,
    ),
    (
        54,
        "KB Touch",
        "choice",
        &["Heavy", "Medium", "Light"],
        0.0,
        0.0,
    ),
    (
        55,
        "Octave",
        "choice",
        &["-2", "-1", "0", "+1", "+2"],
        0.0,
        0.0,
    ),
    (56, "Soft Release", "bool", &[], 0.0, 1.0),
    (57, "String Res", "bool", &[], 0.0, 1.0),
    (58, "Pedal Noise", "bool", &[], 0.0, 1.0),
    (59, "Sustain", "bool", &[], 0.0, 1.0),
    (60, "Dyn Comp", "choice", &["Off", "1", "2", "3"], 0.0, 0.0),
    (61, "Unison", "choice", &["Off", "1", "2", "3"], 0.0, 0.0),
    (62, "KB Zone", "choice", &ZONES, 0.0, 0.0),
];
const SYNTH: &[Row] = &[
    (75, "On", "bool", &[], 0.0, 1.0),
    (76, "Volume", "db", &[], -40.0, 0.0),
    (
        77,
        "Osc Type",
        "choice",
        &["Analog", "FM-H", "FM-I", "Wave", "Samples"],
        0.0,
        0.0,
    ),
    (78, "Osc Category", "int", &[], 0.0, 7.0),
    (79, "Osc Wave", "int", &[], 0.0, 60.0),
    (80, "Osc Ctrl", "int", &[], 0.0, 127.0),
    (81, "Octave", "int", &[], -3.0, 3.0),
    (82, "Pitch", "int", &[], -24.0, 24.0),
    (83, "Unison", "choice", &["Off", "1", "2", "3"], 0.0, 0.0),
    (
        84,
        "Voice Mode",
        "choice",
        &["Poly", "Mono", "Legato"],
        0.0,
        0.0,
    ),
    (85, "Glide", "int", &[], 0.0, 127.0),
    (
        86,
        "Vibrato",
        "choice",
        &["Off", "Delay 1", "Delay 2", "Delay 3", "Wheel", "A.Touch"],
        0.0,
        0.0,
    ),
    (87, "Mod Attack", "int", &[], 0.0, 127.0),
    (88, "Mod Decay", "int", &[], 0.0, 127.0),
    (89, "Mod Release", "int", &[], 0.0, 127.0),
    (90, "Mod Amount", "int", &[], -60.0, 60.0),
    (91, "Mod Dest", "choice", &["Pitch", "Osc Ctrl"], 0.0, 0.0),
    (92, "Mod Velocity", "bool", &[], 0.0, 1.0),
    (93, "Filter On", "bool", &[], 0.0, 1.0),
    (
        94,
        "Filter Type",
        "choice",
        &["LP12", "LP24", "LPM", "LP+HP", "BP", "HP"],
        0.0,
        0.0,
    ),
    (95, "Cutoff", "int", &[], 0.0, 127.0),
    (96, "Resonance", "int", &[], 0.0, 127.0),
    (97, "Filter Env Amt", "int", &[], -127.0, 127.0),
    (98, "Filter Attack", "int", &[], 0.0, 127.0),
    (99, "Filter Decay", "int", &[], 0.0, 127.0),
    (100, "Filter Release", "int", &[], 0.0, 127.0),
    (101, "Filter Velocity", "bool", &[], 0.0, 1.0),
    (
        102,
        "KB Track",
        "choice",
        &["Off", "1/3", "2/3", "1"],
        0.0,
        0.0,
    ),
    (103, "Drive", "choice", &["Off", "1", "2", "3"], 0.0, 0.0),
    (104, "Amp Attack", "int", &[], 0.0, 127.0),
    (105, "Amp Decay", "int", &[], 0.0, 127.0),
    (106, "Amp Release", "int", &[], 0.0, 127.0),
    (
        107,
        "Amp Velocity",
        "choice",
        &["Off", "1", "2", "3"],
        0.0,
        0.0,
    ),
    (
        108,
        "LFO Shape",
        "choice",
        &["Triangle", "Saw", "Inv Saw", "Square", "S/H"],
        0.0,
        0.0,
    ),
    (109, "LFO Rate", "int", &[], 0.0, 127.0),
    (110, "LFO Amount", "int", &[], 0.0, 127.0),
    (
        111,
        "LFO Dest",
        "choice",
        &["Pitch", "Filter", "Osc Ctrl"],
        0.0,
        0.0,
    ),
    (112, "Sustain", "bool", &[], 0.0, 1.0),
    (113, "Pitch Stick", "bool", &[], 0.0, 1.0),
    (114, "KB Zone", "choice", &ZONES, 0.0, 0.0),
    (115, "Arp On", "bool", &[], 0.0, 1.0),
    (
        116,
        "Arp Direction",
        "choice",
        &["Up", "Down", "Up/Down", "Random"],
        0.0,
        0.0,
    ),
    (
        117,
        "Arp Range",
        "choice",
        &["1 Oct", "2 Oct", "3 Oct", "4 Oct"],
        0.0,
        0.0,
    ),
    (118, "Arp Rate", "int", &[], 0.0, 127.0),
    (
        119,
        "Arp Mode",
        "choice",
        &["Arp", "Poly", "Gate"],
        0.0,
        0.0,
    ),
    (120, "KB Hold", "bool", &[], 0.0, 1.0),
];

fn rows(kind: &str) -> (&'static [Row], i32, &'static str) {
    match kind {
        "organ" => (ORGAN, 21, "Organ"),
        "piano" => (PIANO, 12, "Piano"),
        _ => (SYNTH, 46, "Synth"),
    }
}

fn layer_n(layer: &str) -> i32 {
    match layer {
        "B" => 1,
        "C" => 2,
        _ => 0,
    }
}

const PIANOS: &[(&str, &[(&str, &str, bool, f32)])] = &[
    (
        "Grand Piano",
        &[
            ("White Grand", "XL 6.3", true, 203.6),
            ("Royal Grand 3D", "XL 6.1", true, 208.0),
            ("Velvet Grand", "L 6.0", true, 98.0),
            ("Italian Grand", "L 6.1", false, 129.4),
            ("Concert Grand", "M 5.3", true, 81.8),
            ("Silver Grand", "L 6.0", false, 112.4),
            ("Bright Grand", "M 6.0", false, 77.3),
            ("Mellow Grand", "XL 6.0", true, 199.9),
        ],
    ),
    (
        "Upright Piano",
        &[
            ("Bambino Upright", "L 6.1", true, 105.0),
            ("Black Upright", "XL 6.0", false, 140.2),
            ("Rhapsody Upright", "M 6.0", true, 70.4),
        ],
    ),
    (
        "EP Tines",
        &[
            ("Mk I Stage", "6.0", true, 58.0),
            ("Mk II Studio", "6.0", true, 60.1),
            ("Mk V", "6.0", false, 62.0),
        ],
    ),
    (
        "EP Reeds",
        &[
            ("Wurlitzer 200A", "6.0", false, 44.2),
            ("Wurlitzer 140B", "6.0", false, 40.0),
        ],
    ),
    ("Clavinet", &[("Clavinet D6", "6.0", true, 33.0)]),
    (
        "Harpsichord",
        &[
            ("Baroque", "6.0", false, 70.0),
            ("Lute Stop", "6.0", false, 52.0),
        ],
    ),
    (
        "Digital",
        &[
            ("Grand Digital", "6.0", true, 12.0),
            ("EP Digital", "6.0", true, 8.0),
        ],
    ),
    ("Layer", &[("Pad Grand", "6.0", true, 90.0)]),
    (
        "Mallet",
        &[
            ("Vibraphone", "6.0", false, 30.0),
            ("Marimba", "6.0", false, 28.0),
        ],
    ),
    ("Electric Grand", &[("CP80", "6.0", true, 40.0)]),
];

const SAMPLES: &[(&str, &[(&str, &str, bool, f32)])] = &[
    (
        "Strings Ensemble",
        &[
            ("Violins 4", "4.1", true, 20.0),
            ("Cello Section", "4.0", true, 18.0),
            ("Big Strings", "4.0", false, 30.0),
        ],
    ),
    (
        "Brass Ensemble",
        &[
            ("Brass Section", "4.0", true, 25.0),
            ("Trumpets", "4.0", false, 15.0),
        ],
    ),
    (
        "Voice",
        &[
            ("Choir Aah", "4.0", true, 22.0),
            ("Choir Ooh", "4.0", true, 21.0),
        ],
    ),
    (
        "Mellotron",
        &[
            ("Mellotron Flute", "4.0", true, 6.0),
            ("Mellotron Strings", "4.0", true, 7.0),
        ],
    ),
    ("Synth Pad", &[("Warm Pad", "4.0", false, 12.0)]),
    ("Bass", &[("Upright Bass", "4.0", true, 14.0)]),
];

/// A device's answers, with its own parameter values and picks.
#[derive(Debug, Clone)]
pub struct Demo {
    pub kind: String,
    pub layer: String,
    pub values: HashMap<i32, f32>,
    picks: HashMap<String, String>,
}

impl Demo {
    pub fn new(kind: &str, layer: &str) -> Demo {
        let mut d = Demo {
            kind: kind.into(),
            layer: layer.into(),
            values: HashMap::new(),
            picks: HashMap::new(),
        };
        // A sound worth looking at: a classic drawbar setting, Mid timbre, a sub saw.
        for (i, v) in [
            (93, 1.0),
            (94, 0.2),
            (98, 0.1),
            (99, 0.6),
            (100, 0.3),
            (97, 0.65),
            (104, 0.05),
            (105, 1.0),
            (106, 0.35),
            (109, 0.5),
            (110, 0.2),
            (112, 1.0),
            (113, 1.0),
            (114, 5.0 / 11.0),
            (118, 0.4),
            (102, 0.67),
            (20, 0.5),
            (22, 5.0 / 11.0),
            (48, 0.5),
            (49, 0.5),
            (62, 5.0 / 11.0),
            (5, 1.0),
            (6, 1.0),
            (7, 1.0),
            (14, 1.0),
            (15, 1.0),
            (16, 1.0),
            (17, 1.0),
            (44, 0.5),
            (45, 0.3),
            (3, 0.9),
            (52, 0.88),
            (53, 0.4),
            (54, 0.5),
            (55, 0.5),
            (57, 1.0),
            (59, 1.0),
            (60, 0.33),
            (76, 0.85),
            (78, 1.0 / 7.0),
            (80, 0.55),
            (81, 0.5),
            (82, 0.5),
            (95, 0.6),
            (96, 0.25),
        ] {
            d.values.insert(i, v);
        }
        for k in 0..3 {
            for r in ORGAN.iter().filter(|r| (2..=19).contains(&r.0)) {
                if let Some(&v) = d.values.get(&r.0) {
                    d.values.insert(r.0 + 21 * k, v);
                }
            }
        }
        d
    }

    pub fn get(&self, index: i32) -> f32 {
        self.values.get(&index).copied().unwrap_or(0.0)
    }

    pub fn set(&mut self, index: i32, value: f32) {
        self.values.insert(index, value.clamp(0.0, 1.0));
    }

    fn param(&self, r: &Row, offset: i32, prefix: &str) -> Value {
        let index = r.0 + offset;
        let v = self.get(index);
        let (plain, display) = match r.2 {
            "choice" => {
                let i = (v * (r.3.len() - 1) as f32).round() as usize;
                (i as f32, r.3[i.min(r.3.len() - 1)].to_string())
            }
            "bool" => (
                if v >= 0.5 { 1.0 } else { 0.0 },
                if v >= 0.5 { "On" } else { "Off" }.into(),
            ),
            "percent" => (v * 100.0, format!("{:.0} %", v * 100.0)),
            "db" => {
                let db = r.4 + v * (r.5 - r.4);
                (db, format!("{db:.1} dB"))
            }
            _ => {
                let p = (r.4 + v * (r.5 - r.4)).round();
                let d = match r.1 {
                    "Cutoff" => format!("{:.0} Hz", 20.0 * 2f32.powf(p / 127.0 * 10.0)),
                    "Pitch" => format!("{p:+} st"),
                    "Glide" => format!("{:.1}", p / 12.7),
                    f if f.ends_with("Attack")
                        || f.ends_with("Decay")
                        || f.ends_with("Release") =>
                    {
                        let ms = 0.5 * (90_000f32).powf(p / 127.0);
                        if ms < 1000.0 {
                            format!("{ms:.0} ms")
                        } else {
                            format!("{:.2} s", ms / 1000.0)
                        }
                    }
                    "LFO Rate" => format!("{:.2} Hz", 0.03 * 2f32.powf(p / 127.0 * 12.0)),
                    "Osc Ctrl" | "Resonance" | "Rotary Drive" => format!("{:.1}", p / 12.7),
                    _ => format!("{p}"),
                };
                (p, d)
            }
        };
        let name = if r.1.starts_with("Rotary") {
            r.1.to_string()
        } else {
            format!("{prefix}{}", r.1)
        };
        let mut o = json!({"index": index, "name": name, "field": r.1, "value": v, "plain": plain, "display": display, "type": r.2, "unit": null, "system": false});
        if !r.3.is_empty() {
            o["choices"] = json!(r.3);
        }
        if r.2 == "int" || r.2 == "db" {
            o["min"] = json!(r.4);
            o["max"] = json!(r.5);
        }
        o
    }

    fn list(
        &self,
        kind: &str,
    ) -> &'static [(
        &'static str,
        &'static [(&'static str, &'static str, bool, f32)],
    )] {
        if kind == "piano" {
            PIANOS
        } else {
            SAMPLES
        }
    }

    fn id(name: &str, label: &str) -> String {
        format!("{}_{}.n", name.replace(' ', "_"), label.replace(' ', "_"))
    }

    fn current(&self, kind: &str) -> Value {
        let layers: &[&str] = if kind == "piano" {
            &["A", "B"]
        } else {
            &["A", "B", "C"]
        };
        let mut o = serde_json::Map::new();
        for &l in layers {
            let key = format!("{kind} {l}");
            let (cat, item) = match self.picks.get(&key) {
                Some(id) => self
                    .list(kind)
                    .iter()
                    .flat_map(|(c, items)| items.iter().map(move |it| (*c, *it)))
                    .find(|(_, it)| Demo::id(it.0, it.1) == *id)
                    .unwrap_or((self.list(kind)[0].0, self.list(kind)[0].1[0])),
                None => (self.list(kind)[0].0, self.list(kind)[0].1[0]),
            };
            o.insert(l.into(), json!({"name": item.0, "category": cat, "id": Demo::id(item.0, item.1), "variant": item.1, "picked": self.picks.get(&key), "status": ""}));
        }
        Value::Object(o)
    }

    /// The answer to one question, as the plugin would give it.
    pub fn answer(&mut self, q: &str) -> String {
        let q: Value = serde_json::from_str(q).unwrap_or(Value::Null);
        let (table, step, word) = rows(&self.kind);
        let off = step * layer_n(&self.layer);
        let a = match q["q"].as_str().unwrap_or("") {
            "hello" => {
                json!({"ok": true, "version": 1, "plugin": format!("Stage {word}"), "device": word, "device_layer": self.layer, "catalogue": true})
            }
            "params" => {
                let prefix = q["prefix"].as_str().unwrap_or("");
                let mut out = Vec::new();
                for (k, (t, st, w)) in [rows("organ"), rows("piano"), rows("synth")]
                    .into_iter()
                    .enumerate()
                {
                    for l in 0..3 {
                        let lp = format!("{w} {} ", ["A", "B", "C"][l]);
                        for r in t {
                            let full = format!("{lp}{}", r.1);
                            if full.starts_with(prefix) && (l < 2 || k == 2) {
                                out.push(self.param(r, st * l as i32, &lp));
                            }
                        }
                        if k == 2 && lp.starts_with(prefix) {
                            for r in VIB {
                                out.push(self.param(r, 2 * l as i32, &lp));
                            }
                            for r in EXTRA {
                                out.push(self.param(r, 11 * l as i32, &lp));
                            }
                        }
                    }
                    if k == 0 {
                        for r in ROTARY {
                            if r.1.starts_with(prefix)
                                || prefix.is_empty()
                                || (prefix.len() > 3 && r.1.starts_with(prefix.trim()))
                            {
                                out.push(self.param(r, 0, ""));
                            }
                        }
                    }
                }
                let _ = (table, off);
                json!({"ok": true, "params": out})
            }
            "catalog" => {
                let kind = q["kind"].as_str().unwrap_or("piano");
                let list = self.list(kind);
                match q["category"].as_str() {
                    None => json!({"ok": true, "kind": kind, 
                        "categories": list.iter().map(|(c, items)| json!({"name": c, "items": items.len(), "installed": items.iter().filter(|i| i.2).count()})).collect::<Vec<_>>(),
                        "current": self.current(kind)}),
                    Some(cat) => {
                        let items = list
                            .iter()
                            .find(|(c, _)| *c == cat)
                            .map(|(_, i)| *i)
                            .unwrap_or(&[]);
                        json!({"ok": true, "kind": kind, "category": cat, "current": self.current(kind),
                            "items": items.iter().map(|it| json!({"name": it.0, "installed": it.2, "pick": Demo::id(it.0, it.1),
                                "variants": [{"id": Demo::id(it.0, it.1), "label": it.1, "installed": it.2, "mb": it.3}]})).collect::<Vec<_>>()})
                    }
                }
            }
            "pick" => {
                let key = format!(
                    "{} {}",
                    q["kind"].as_str().unwrap_or(""),
                    q["layer"].as_str().unwrap_or("A")
                );
                let id = q["id"].as_str().unwrap_or("").to_string();
                self.picks.insert(key.clone(), id.clone());
                if key.starts_with("sample") {
                    self.set(77 + off, 1.0); // a sample pick switches the oscillator to Samples
                }
                json!({"ok": true, "layer": key, "id": id})
            }
            "osc" => json!({"ok": true, "waves_known": true, "types": [
                {"name": "Analog", "categories": [
                    {"name": "Pure", "ctrl": "none (fixed waves)", "waves": ["Sine", "Triangle", "Saw", "Square", "Pulse 33", "Pulse 10", "White Noise"]},
                    {"name": "Sub Osc", "ctrl": "sub-oscillator level", "waves": ["Square Saw", "Pulse Saw", "Sine Saw"]},
                    {"name": "Sync", "ctrl": "synced oscillator's pitch", "waves": ["Sine", "Triangle", "Saw", "Square", "Pulse 33", "Pulse 10"]},
                    {"name": "Shape", "ctrl": "wave shape (Square: pulse width)", "waves": ["Triangle", "Saw", "Square", "Half Sine", "Parabolic"]},
                    {"name": "Shape Sine", "ctrl": "bends the sine towards the wave", "waves": ["Saw", "Square", "Pulse", "Squeeze", "Fold", "ESaw", "ESquare"]},
                    {"name": "Multi", "ctrl": "detune between the saws", "waves": ["Saw", "Saw 8ve", "Saw 5th", "Saw 5th+", "Saw 8ve 8ve+", "Saw 8ve 5th+"]},
                    {"name": "Super", "ctrl": "detune spread", "waves": ["Saw", "Square", "Organ", "Saw Bright", "Square Bright"]},
                    {"name": "Misc", "ctrl": "Bell: strike brightness; noises: none", "waves": ["Pink Noise", "Red Noise", "Bell"]}]},
                {"name": "FM-H", "categories": [
                    {"name": "A: 2-op", "ctrl": "modulation depth (brightness)", "waves": ["×0.5", "×1", "×2", "×3", "×4", "×5", "×6", "×7", "×8"]},
                    {"name": "B: 3-op chain", "ctrl": "second modulator's depth", "waves": ["×0.5", "×1", "×2", "×3", "×4"]},
                    {"name": "C: 3-op, mid x3", "ctrl": "second modulator's depth", "waves": ["×0.5", "×1", "×2", "×3"]},
                    {"name": "D: 3-op, deep", "ctrl": "second modulator's depth", "waves": ["×0.5", "×1", "×2"]},
                    {"name": "E: 2 pairs", "ctrl": "modulation depth (brightness)", "waves": ["×0.5", "×1", "×2", "×3"]}]},
                {"name": "FM-I", "categories": [
                    {"name": "A: 2-op", "ctrl": "modulation depth (brightness)", "waves": ["-12 st", "-7 st", "0 st", "+7 st", "+12 st", "+19 st", "+24 st"]}]},
                {"name": "Wave", "categories": [
                    {"name": "Bells/Tines", "ctrl": "none", "waves": ["Bell", "Bar1", "Bar2", "Tines", "Marimba", "TubBells"]},
                    {"name": "Acoustic", "ctrl": "none", "waves": ["Flute1", "Flute2", "Clarinet1", "Clarinet2", "AltoSax", "TenorSax"]},
                    {"name": "Organ", "ctrl": "none", "waves": ["Second", "Third", "JimmySmith", "Blues", "Gospel", "Church"]}]},
                {"name": "Samples", "categories": []}]}),
            other => json!({"ok": false, "error": format!("unknown question {other}")}),
        };
        a.to_string()
    }
}

#[cfg(test)]
mod tests {
    /// A knob turned on the panel reads its parameters again, not the sample list: the plugin
    /// builds that by walking Content/ on the SD card, ~0.3 s a turn on the unit (9 Dec: the
    /// screen waited past 2 s while a knob turned and reset to an empty, dark Sound page).
    #[test]
    fn a_params_only_read_leaves_the_list_alone() {
        let mut d = super::Demo::new("synth", "A");
        d.set(77, 1.0); // Osc Type 4: Sample, which shows the list
        let mut v = crate::proto::S4View { kind: "synth".into(), layer: "A".into(), panel: super::panel("synth"), ..Default::default() };
        crate::s4::read(&mut v, None, &mut None, true, |q| Some(d.answer(&q.to_string())));
        assert!(!v.cats.is_empty(), "the demo synth lists samples");
        let (cats, items) = (v.cats.len(), v.items.len());
        let mut asked = Vec::new();
        crate::s4::read(&mut v, None, &mut None, false, |q| {
            asked.push(q["q"].as_str().unwrap_or_default().to_string());
            Some(d.answer(&q.to_string()))
        });
        assert!(!asked.iter().any(|q| q == "catalog"), "{asked:?}");
        assert_eq!((v.cats.len(), v.items.len()), (cats, items), "the list stays shown");
        assert!(!v.params.is_empty());
    }

    use super::*;

    #[test]
    fn a_demo_answers_with_its_layers_parameters_and_follows_picks() {
        let mut d = Demo::new("piano", "B");
        let v: Value =
            serde_json::from_str(&d.answer(r#"{"q":"params","prefix":"Piano B "}"#)).unwrap();
        let p = v["params"].as_array().unwrap();
        assert_eq!(p.len(), PIANO.len());
        assert_eq!(p[2]["index"], 65, "layer B is 12 on");
        assert_eq!(p[2]["field"], "Timbre");
        d.answer(r#"{"q":"pick","kind":"piano","layer":"B","id":"Clavinet_D6_6.0.n"}"#);
        let c: Value =
            serde_json::from_str(&d.answer(r#"{"q":"catalog","kind":"piano"}"#)).unwrap();
        assert_eq!(c["current"]["B"]["name"], "Clavinet D6");
        assert_eq!(c["current"]["B"]["category"], "Clavinet");
        let r: Value = serde_json::from_str(
            &Demo::new("organ", "A").answer(r#"{"q":"params","prefix":"Rotary "}"#),
        )
        .unwrap();
        assert_eq!(r["params"][0]["name"], "Rotary Speed");
    }
}

/// The repository's panel file for a device kind (crates/rig/panels), for the stand-in.
pub fn panel(kind: &str) -> crate::panel::Panel {
    let text = match kind {
        "piano" => include_str!("../panels/piano.json"),
        "organ" => include_str!("../panels/organ.json"),
        _ => include_str!("../panels/synth.json"),
    };
    crate::panel::Panel::parse(text).expect("stand-in panel file")
}

/// A whole panel view of a stand-in device, read the way the brain reads a real one: for the
/// screenshots and the simulator's tests.
pub fn view(kind: &str, layer: &str, synth_type: Option<usize>) -> crate::proto::S4View {
    let mut d = Demo::new(kind, layer);
    if let Some(t) = synth_type {
        d.set(77 + 46 * layer_n(layer), t as f32 / 4.0);
    }
    let mut v = crate::proto::S4View {
        kind: kind.into(),
        layer: layer.into(),
        panel: panel(kind),
        ..Default::default()
    };
    crate::s4::read(&mut v, None, &mut None, true, |q| Some(d.answer(&q.to_string())));
    v
}
