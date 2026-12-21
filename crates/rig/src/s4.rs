// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A device's own panel (2026-12-08: the generic MPC skin was unusable on the
//! unit). The plugin answers JSON questions over the control line (`Req::Query`, the native
//! panel interface in docs/EXTENSIONS.md); this turns its answers into an `S4View`.
//! What the panel shows and the Q-Links turn is the device's panel file (`rig::panel`). Shared by
//! the brain, the screenshots and the simulator (`s4demo` stands in for the plugin).

use crate::proto::{S4Cat, S4Item, S4Param};
use serde_json::Value;

/// The device kind and layer from a `hello` answer; None when the plugin is not a device.
pub fn hello(json: &str) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(json).ok()?;
    if v["ok"] != true {
        return None;
    }
    let kind = v["device"].as_str()?.to_lowercase();
    let layer = v["device_layer"].as_str().unwrap_or("A").to_string();
    Some((kind, layer))
}

/// The parameters of a `params` answer. Asked with a layer's prefix (`layered`), a parameter
/// goes by its field ("Volume"); otherwise it keeps its whole name ("Rotary Speed").
pub fn params(json: &str, layered: bool) -> Vec<S4Param> {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    v["params"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    let name = p["name"].as_str().unwrap_or("");
                    let field = if layered {
                        p["field"].as_str().unwrap_or(name).to_string()
                    } else {
                        name.to_string()
                    };
                    S4Param {
                        index: p["index"].as_i64().unwrap_or(-1) as i32,
                        field,
                        value: p["value"].as_f64().unwrap_or(0.0) as f32,
                        plain: p["plain"].as_f64().unwrap_or(0.0) as f32,
                        display: p["display"].as_str().unwrap_or("").to_string(),
                        kind: p["type"].as_str().unwrap_or("int").to_string(),
                        choices: p["choices"]
                            .as_array()
                            .map(|c| {
                                c.iter()
                                    .filter_map(|x| x.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        min: p["min"].as_f64().unwrap_or(0.0) as f32,
                        max: p["max"].as_f64().unwrap_or(0.0) as f32,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `params` answer for a plain plugin that answers no panel questions: its parameters
/// (`(index, name, host value, display)`, as any plugin lists them) that the panel file describes
/// in `fields` and whose name starts with `prefix`, each with its type and steps from there. A
/// choice or a switch is on the step its host value rounds to; an int counts `min..=max`.
pub fn plain_params<'a>(fields: &std::collections::BTreeMap<String, crate::panel::Field>, list: impl IntoIterator<Item = (i32, &'a str, f32, &'a str)>, prefix: &str) -> String {
    let params: Vec<Value> = list
        .into_iter()
        .filter(|(_, name, ..)| name.starts_with(prefix))
        .filter_map(|(index, name, value, display)| {
            let f = fields.get(name)?;
            let v = value.clamp(0.0, 1.0);
            let plain = match f.kind.as_str() {
                "choice" => (v * f.choices.len().saturating_sub(1) as f32).round(),
                "bool" => v.round(),
                _ => f.min + (v * (f.max - f.min)).round(),
            };
            Some(serde_json::json!({
                "index": index, "name": name, "value": value, "plain": plain, "display": display,
                "type": f.kind, "choices": f.choices, "min": f.min, "max": f.max,
            }))
        })
        .collect();
    serde_json::json!({"ok": true, "params": params}).to_string()
}

pub fn find<'a>(params: &'a [S4Param], field: &str) -> Option<&'a S4Param> {
    params.iter().find(|p| p.field == field)
}

/// Categories and the layer's current sound from a `catalog` answer without a category: the
/// categories, the index of the current sound's, what it plays and its status.
pub fn catalog(json: &str, layer: &str) -> (Vec<S4Cat>, Option<usize>, String, String) {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return (Vec::new(), None, String::new(), String::new());
    };
    let cats: Vec<S4Cat> = v["categories"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| S4Cat {
                    name: c["name"].as_str().unwrap_or("").into(),
                    items: c["items"].as_u64().unwrap_or(0) as u32,
                    installed: c["installed"].as_u64().unwrap_or(0) as u32,
                    hint: String::new(),
                })
                .collect()
        })
        .unwrap_or_default();
    let cur = &v["current"][layer];
    let cat = cur["category"]
        .as_str()
        .and_then(|c| cats.iter().position(|x| x.name == c));
    let playing = match (cur["name"].as_str(), cur["variant"].as_str()) {
        (Some(n), Some(var)) if !var.is_empty() => format!("{n} · {var}"),
        (Some(n), _) => n.to_string(),
        _ => String::new(),
    };
    (
        cats,
        cat,
        playing,
        cur["status"].as_str().unwrap_or("").to_string(),
    )
}

/// One category's items from a `catalog` answer with a category; `current` is the id playing.
pub fn items(json: &str, current: Option<&str>) -> Vec<S4Item> {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    v["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|it| {
                    let pick = it["pick"].as_str().unwrap_or("").to_string();
                    let variants = it["variants"].as_array().cloned().unwrap_or_default();
                    let chosen = variants
                        .iter()
                        .find(|x| x["id"].as_str() == Some(pick.as_str()));
                    let label = match chosen {
                        Some(c) if c["installed"] == true => {
                            c["label"].as_str().unwrap_or("").to_string()
                        }
                        Some(c) => format!(
                            "{} · {:.0} MB",
                            c["label"].as_str().unwrap_or(""),
                            c["mb"].as_f64().unwrap_or(0.0)
                        ),
                        None => String::new(),
                    };
                    let is_current = current.is_some_and(|c| {
                        variants.iter().any(|x| x["id"].as_str() == Some(c)) || c == pick
                    });
                    S4Item {
                        name: it["name"].as_str().unwrap_or("").into(),
                        id: pick,
                        installed: it["installed"] == true,
                        label,
                        current: is_current,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The id the layer plays now, from a `catalog` answer.
pub fn current_id(json: &str, layer: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    v["current"][layer]["id"].as_str().map(String::from)
}

/// The oscillator's categories (with what OSC CTRL does) for type `ty`, and the waves of
/// category `cat`, from an `osc` answer.
pub fn osc(v: &Value, ty: usize, cat: usize) -> (Vec<S4Cat>, Vec<String>) {
    let cats = v["types"][ty]["categories"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let list = cats
        .iter()
        .map(|c| {
            let waves = c["waves"].as_array().map_or(0, |w| w.len()) as u32;
            S4Cat {
                name: c["name"].as_str().unwrap_or("").into(),
                items: waves,
                installed: waves,
                hint: c["ctrl"].as_str().unwrap_or("").into(),
            }
        })
        .collect();
    let waves = cats
        .get(cat)
        .and_then(|c| c["waves"].as_array())
        .map(|w| {
            w.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    (list, waves)
}

/// Reads a whole panel view the way its file asks: the parameters under the panel's prefixes,
/// the list (with the category `cat_pick`, else the current sound's) and the oscillator (its
/// `osc` answer asked once, kept in `osc`). `ask` sends one query to the plugin. The brain reads
/// a real device this way, the screenshots and the simulator a stand-in (`s4demo`). Without
/// `with_list` (a knob turned) the list shown stays as it is: the plugin builds it by walking
/// its whole Content/ (~0.3 s on the unit); it is read again only when it appears or goes.
pub fn read(
    v: &mut crate::proto::S4View,
    cat_pick: Option<usize>,
    osc_answer: &mut Option<Value>,
    with_list: bool,
    mut ask: impl FnMut(Value) -> Option<String>,
) {
    let layer = v.layer.clone();
    let mut ps = Vec::new();
    for (prefix, layered) in v.panel.prefixes(&layer) {
        if let Some(a) = ask(serde_json::json!({"q": "params", "prefix": prefix})) {
            ps.extend(params(&a, layered));
        }
    }
    let list = v.panel.list.clone().filter(|l| match &l.when {
        Some(w) => find(&ps, &w.field).is_some_and(|p| p.plain.round() == w.is),
        None => true,
    });
    if !with_list && list.is_some() == !v.cats.is_empty() {
        read_osc(v, &ps, osc_answer, &mut ask);
        v.params = ps;
        return;
    }
    v.cats.clear();
    v.items.clear();
    v.playing.clear();
    v.status.clear();
    if let Some(list) = list {
        if let Some(a) = ask(serde_json::json!({"q": "catalog", "kind": list.kind})) {
            let (cats, at, playing, status) = catalog(&a, &layer);
            let cur = current_id(&a, &layer);
            let cat = cat_pick.filter(|&c| c < cats.len()).or(at).unwrap_or(0);
            if let Some(name) = cats.get(cat).map(|c| c.name.clone()) {
                if let Some(b) = ask(serde_json::json!({"q": "catalog", "kind": list.kind, "category": name})) {
                    v.items = items(&b, cur.as_deref());
                }
            }
            (v.cats, v.cat, v.playing, v.status) = (cats, cat, playing, status);
        }
    }
    read_osc(v, &ps, osc_answer, &mut ask);
    v.params = ps;
}

/// The oscillator's categories and waves for the type and category in `ps`.
fn read_osc(v: &mut crate::proto::S4View, ps: &[S4Param], osc_answer: &mut Option<Value>, ask: &mut impl FnMut(Value) -> Option<String>) {
    v.osc_cats.clear();
    v.waves.clear();
    if let Some((ty, category, _, _)) = v.panel.osc_fields() {
        if osc_answer.is_none() {
            *osc_answer = ask(serde_json::json!({"q": "osc"})).and_then(|a| serde_json::from_str(&a).ok());
        }
        let t = find(ps, &ty).map_or(0, |t| t.plain as usize);
        let c = find(ps, &category).map_or(0, |t| t.plain as usize);
        (v.osc_cats, v.waves) = osc_answer.as_ref().map(|o| osc(o, t, c)).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMS: &str = r#"{"ok":true,"params":[
      {"display":"0.0 dB","field":"Volume","index":3,"max":0.0,"min":-40.0,"name":"Organ A Volume","plain":0.0,"type":"db","unit":"dB","value":1.0},
      {"choices":["B3","Vox","Farfisa","Pipe 1","Pipe 2","B3 Bass"],"display":"B3","field":"Model","index":4,"name":"Organ A Model","plain":0.0,"type":"choice","value":0.0},
      {"display":"8","field":"16'","index":5,"max":8,"min":0,"name":"Organ A 16'","plain":8.0,"type":"int","value":1.0},
      {"choices":["Slow","Fast","Stop"],"display":"Fast","field":"Speed","index":44,"name":"Rotary Speed","plain":1.0,"type":"choice","value":0.5}]}"#;

    #[test]
    fn a_plain_plugin_gets_its_params_from_the_panel_file() {
        let p = crate::panel::Panel::parse(r#"{"first": {"name": "X"}, "fields": {
            "Drawbar 16'": {"type": "int", "min": 0, "max": 8},
            "Leslie": {"type": "choice", "choices": ["Stop", "Slow", "Fast"]},
            "Percussion": {"type": "bool"}}}"#)
        .unwrap();
        let list = [(0, "Drawbar 16'", 0.75, "6"), (1, "Leslie", 0.5, "Slow"), (2, "Percussion", 1.0, "On"), (3, "Unknown", 0.3, "x")];
        let ps = params(&plain_params(&p.fields, list, ""), false);
        assert_eq!(ps.len(), 3, "what the file does not describe stays out");
        let bar = find(&ps, "Drawbar 16'").unwrap();
        assert_eq!((bar.kind.as_str(), bar.plain, bar.steps()), ("int", 6.0, Some(8)));
        assert_eq!(bar.value_for(8.0), 1.0, "all out is the top of the host range");
        let les = find(&ps, "Leslie").unwrap();
        assert_eq!((les.plain, les.choices.len(), les.display.as_str()), (1.0, 3, "Slow"));
        assert_eq!(find(&ps, "Percussion").unwrap().plain, 1.0);
        assert!(params(&plain_params(&p.fields, list, "Dr"), false).len() == 1, "the prefix narrows it");
    }

    /// PARAMS as the layer's prefix and "Rotary " give them: the last one by its whole name.
    fn asked() -> Vec<S4Param> {
        let mut p = params(PARAMS, true);
        p.retain(|x| x.index != 44);
        p.extend(params(PARAMS, false).into_iter().filter(|x| x.index == 44));
        p
    }

    #[test]
    fn a_hello_names_the_device_and_its_layer() {
        let a = r#"{"ok":true,"version":1,"plugin":"Stage Piano","device":"Piano","device_layer":"B"}"#;
        assert_eq!(hello(a), Some(("piano".into(), "B".into())));
        assert_eq!(
            hello(r#"{"ok":true,"device":null}"#),
            None,
            "the whole multi-device plugin is no device"
        );
        assert_eq!(hello("not json"), None);
    }

    #[test]
    fn params_keep_index_kind_and_choices_and_a_shared_one_its_whole_name() {
        let p = asked();
        assert_eq!(p.len(), 4);
        assert_eq!(find(&p, "Model").unwrap().choices.len(), 6);
        assert_eq!(
            find(&p, "16'").map(|p| (p.index, p.plain, p.max)),
            Some((5, 8.0, 8.0))
        );
        assert_eq!(find(&p, "Rotary Speed").map(|p| p.index), Some(44));
    }

    #[test]
    fn a_plain_value_becomes_the_host_value() {
        let p = asked();
        assert_eq!(find(&p, "16'").unwrap().value_for(4.0), 0.5);
        assert_eq!(find(&p, "Model").unwrap().value_for(5.0), 1.0);
        assert_eq!(find(&p, "Rotary Speed").unwrap().value_for(1.0), 0.5);
        assert_eq!(find(&p, "Volume").unwrap().value_for(-20.0), 0.5);
    }

    #[test]
    fn only_a_range_through_zero_has_a_centre() {
        let p = asked();
        assert_eq!(find(&p, "Volume").unwrap().centre(), None, "0 dB is its top, not a middle");
        assert_eq!(find(&p, "16'").unwrap().centre(), None);
        assert_eq!(find(&p, "Model").unwrap().centre(), None);
        let tune = S4Param { kind: "int".into(), min: -12.0, max: 12.0, ..find(&p, "16'").unwrap().clone() };
        assert_eq!(tune.centre(), Some(0.5));
        let pan = S4Param { kind: "percent".into(), min: -100.0, max: 50.0, ..tune.clone() };
        assert_eq!(pan.centre(), Some(100.0 / 150.0));
    }

    #[test]
    fn a_catalog_gives_categories_the_current_sound_and_its_items() {
        let cats = r#"{"ok":true,"kind":"piano","categories":[{"name":"Grand Piano","items":17,"installed":3},{"name":"Upright Piano","items":14,"installed":7}],
          "current":{"A":{"name":"White Grand","category":"Grand Piano","id":"White_Grand_XL_6.3.npno","variant":"XL 6.3","picked":null,"status":""},
                     "B":{"name":"Upright","category":"Upright Piano","id":"U.npno","variant":"","picked":null,"status":"fetching U…"}}}"#;
        let (c, at, playing, status) = catalog(cats, "A");
        assert_eq!(
            (c.len(), at, playing.as_str(), status.as_str()),
            (2, Some(0), "White Grand · XL 6.3", "")
        );
        let (_, at, playing, status) = catalog(cats, "B");
        assert_eq!(
            (at, playing.as_str(), status.as_str()),
            (Some(1), "Upright", "fetching U…")
        );
        assert_eq!(
            current_id(cats, "A").as_deref(),
            Some("White_Grand_XL_6.3.npno")
        );

        let one = r#"{"ok":true,"items":[
          {"name":"White Grand","installed":true,"pick":"White_Grand_M_6.3.npno","variants":[
             {"id":"White_Grand_XL_6.3.npno","label":"XL 6.3","installed":false,"mb":199.2},
             {"id":"White_Grand_M_6.3.npno","label":"M 6.3","installed":true,"mb":58.6}]},
          {"name":"Silver","installed":false,"pick":"S_L.npno","variants":[{"id":"S_L.npno","label":"L 6.0","installed":false,"mb":112.4}]}]}"#;
        let it = items(one, Some("White_Grand_XL_6.3.npno"));
        assert_eq!(
            (it[0].label.as_str(), it[0].current, it[0].installed),
            ("M 6.3", true, true),
            "another size of the same piano is current"
        );
        assert_eq!(
            (it[1].label.as_str(), it[1].current, it[1].installed),
            ("L 6.0 · 112 MB", false, false)
        );
    }

    #[test]
    fn the_oscillator_lists_a_types_categories_and_one_categorys_waves() {
        let v: Value = serde_json::from_str(
            r#"{"ok":true,"types":[{"name":"Analog","categories":[
              {"name":"Pure","ctrl":"none (fixed waves)","waves":["Sine","Saw"]},
              {"name":"Sub Osc","ctrl":"sub-oscillator level","waves":["Square Saw","Pulse Saw","Sine Saw"]}]}]}"#,
        )
        .unwrap();
        let (cats, waves) = osc(&v, 0, 1);
        assert_eq!(
            cats.iter()
                .map(|c| (c.name.as_str(), c.items))
                .collect::<Vec<_>>(),
            [("Pure", 2), ("Sub Osc", 3)]
        );
        assert_eq!(cats[1].hint, "sub-oscillator level");
        assert_eq!(waves, ["Square Saw", "Pulse Saw", "Sine Saw"]);
        assert_eq!(
            osc(&v, 3, 0),
            (vec![], vec![]),
            "an unknown type lists nothing"
        );
    }
}
