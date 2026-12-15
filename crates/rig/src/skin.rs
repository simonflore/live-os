// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A plugin's MPC skin (`<plugin folder>/Plugin Skins`): its pages (tabs) as things to draw and
//! places to touch, and its Q-Link banks. Read the way the MPC reads it (the format is described in
//! `mpc-plugin-builder-sdk/docs/ui-reference.md`), flattened into absolute rectangles on the skin's
//! 1280 x 628 page, so a screen draws it without knowing the format.
//!
//! Ours: the well-trodden widgets are drawn (images, film strips, knobs, colour-bar sliders,
//! labels, buttons, filled backgrounds); overlays, envelopes, meters and the like are left out,
//! and `repeats` is not expanded yet. The MPC's own renderer has the last word on how a skin looks.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The page a skin draws on, in its pixels.
pub const PAGE_W: f32 = 1280.0;
pub const PAGE_H: f32 = 628.0;

/// The MPC Key 37's own skin variants first, then the family, then the four-knob layout, then the
/// plain file (ui-reference 8.4).
const VARIANTS: [&str; 4] = [" - MPC Key 37", " - MPC", " - 1by4", ""];

#[derive(Debug, Clone, PartialEq)]
pub enum Text {
    Fixed(String),
    /// The parameter's name.
    Name,
    /// The parameter's value as the plugin shows it.
    Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Fill { colour: u32 },
    /// An image stretched over the rectangle.
    Picture { file: String },
    /// One frame of a vertical film strip, picked by the parameter's value.
    Strip { file: String, frames: u32, invert: bool },
    /// A bar filled from the bottom by the value.
    Bar { bg: u32, fg: u32, outline: u32, invert: bool },
    /// A knob with no images of its own.
    Dial,
    Label { text: Text, size: f32, colour: u32, align: i8, bold: bool, upper: bool },
    /// A button's image (drawn at its own size, centred): `on` when the value picks this button.
    Button { on: String, off: String, id: u32, n: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub look: Look,
    pub param: Option<i32>,
    /// Shown only while this parameter's value picks option `index` of `count`.
    pub when: Option<(i32, u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Touch {
    /// Drag up and down to turn it.
    Drag,
    /// Drag down to turn it up: a slider drawn inverted (`Invert/` handle), such as an organ
    /// drawbar, which comes out further the more it is pulled down.
    DragDown,
    /// A tap flips it between off and on.
    Toggle,
    /// A tap picks option `id` of `n`.
    Choose { id: u32, n: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub param: i32,
    pub touch: Touch,
    pub when: Option<(i32, u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tab {
    pub name: String,
    pub bg: u32,
    pub items: Vec<Item>,
    pub zones: Vec<Zone>,
    /// The tab's Q-Links in banks of four (the Key 37 has four): each knob's parameter, or None.
    pub banks: Vec<[Option<i32>; 4]>,
    /// The frame drawn around each group of four Q-Links (`qlinkBoundsData`), in bank order.
    pub frames: Vec<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Skin {
    /// The `Plugin Skins` folder, where its images are.
    pub dir: PathBuf,
    pub tabs: Vec<Tab>,
}

impl Tab {
    /// Every parameter the tab shows or touches, sorted, once each.
    pub fn params(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self
            .items
            .iter()
            .flat_map(|i| i.param.into_iter().chain(i.when.map(|w| w.0)))
            .chain(self.zones.iter().flat_map(|z| std::iter::once(z.param).chain(z.when.map(|w| w.0))))
            .chain(self.banks.iter().flatten().flatten().copied())
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The bank whose knobs hold `param`.
    pub fn bank_of(&self, param: i32) -> Option<usize> {
        self.banks.iter().position(|b| b.contains(&Some(param)))
    }
}

/// Whether `when` lets an item show at these values (`value(p)` is a parameter's 0..1 value).
pub fn shown(when: Option<(i32, u32, u32)>, value: impl Fn(i32) -> f32) -> bool {
    match when {
        None => true,
        Some((p, index, count)) => option(value(p), count) == index,
    }
}

/// The option a 0..1 value picks out of `count`.
pub fn option(v: f32, count: u32) -> u32 {
    let n = count.max(2) - 1;
    (v.clamp(0.0, 1.0) * n as f32).round() as u32
}

/// The frame of a film strip of `frames` for a 0..1 value.
pub fn frame(v: f32, frames: u32, invert: bool) -> u32 {
    let v = if invert { 1.0 - v } else { v };
    let n = frames.max(1) - 1;
    (v.clamp(0.0, 1.0) * n as f32).round() as u32
}

/// The skin folder of a plugin folder, when it has a page description.
pub fn skin_dir(plugin: &Path) -> Option<PathBuf> {
    let d = plugin.join("Plugin Skins");
    pick(&d, "TUI").map(|_| d)
}

fn pick(dir: &Path, base: &str) -> Option<PathBuf> {
    VARIANTS.iter().map(|v| dir.join(format!("{base}{v}.json"))).find(|p| p.is_file())
}

/// Reads a plugin's skin. None when it has none or it does not parse.
pub fn load(plugin: &Path) -> Option<Skin> {
    let dir = skin_dir(plugin)?;
    let tui: Value = serde_json::from_slice(&std::fs::read(pick(&dir, "TUI")?).ok()?).ok()?;
    let ql: Option<Value> = pick(&dir, "Q-Links").and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok());
    let mut skin = parse(&tui, ql.as_ref())?;
    skin.dir = dir;
    Some(skin)
}

/// A page description (`TUI.json`) and its Q-Links (`Q-Links.json`), read.
pub fn parse(tui: &Value, qlinks: Option<&Value>) -> Option<Skin> {
    let page = tui.get("pageData")?;
    let comps: HashMap<String, Value> = page
        .pointer("/componentDefinitions/localComponentDefinitions")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|c| Some((c.get("key")?.as_str()?.to_string(), c.get("value")?.clone()))).collect())
        .unwrap_or_default();
    let mut tabs = Vec::new();
    for (i, t) in page.get("tabs").and_then(Value::as_array)?.iter().enumerate() {
        let root = match t.get("componentDefinition") {
            Some(c) => c.clone(),
            None => match t.get("componentName").and_then(Value::as_str).and_then(|n| comps.get(n)) {
                Some(c) => c.clone(),
                None => continue,
            },
        };
        let mut tab = Tab { name: t.get("tabName").and_then(Value::as_str).unwrap_or("").to_string(), ..Default::default() };
        tab.bg = colour(root.pointer("/backgroundData/unfocussed/colour"));
        let mut r = Reader { comps: &comps, tab: &mut tab, depth: 0 };
        r.component(&root, &HashMap::new(), 0.0, 0.0, PAGE_W, PAGE_H, None, true);
        let key = |k: &str| t.get(k).and_then(Value::as_u64).unwrap_or(0);
        tab.banks = banks(qlinks, key("fnKeyIndex"), key("fnKeySubIndex"), i);
        tab.frames = t.get("qlinkBoundsData").and_then(Value::as_array).into_iter().flatten().filter_map(|r| r.as_str().and_then(rect)).collect();
        tabs.push(tab);
    }
    Some(Skin { dir: PathBuf::new(), tabs })
}

/// The Q-Links of the tab on function key `fnkey`, sub-tab `sub` (both 0-based; the file counts
/// from 1), in banks of four, per its bank direction (ui-reference 8.3). The tab's place in the
/// list is the fallback.
fn banks(qlinks: Option<&Value>, fnkey: u64, sub: u64, index: usize) -> Vec<[Option<i32>; 4]> {
    let Some(entry) = qlinks.and_then(|q| q.pointer("/Screen Mode Q-Links/map")).and_then(Value::as_array).and_then(|m| {
        let at = |e: &&Value, k: &str| e.get(k).and_then(Value::as_u64);
        m.iter().find(|e| at(e, "Tab") == Some(fnkey + 1) && at(e, "SubTab").unwrap_or(1) == sub + 1).or_else(|| m.get(index))
    }) else {
        return Vec::new();
    };
    let q = |n: usize| -> Option<i32> {
        let v = entry.pointer(&format!("/Q-Links/Q-Link {n}"))?.as_i64()?;
        (v >= 0).then_some(v as i32)
    };
    let order: [[usize; 4]; 4] = match entry.get("Bank Direction").and_then(Value::as_str).unwrap_or("Column") {
        "ColumnBottomUp" => [[1, 5, 9, 13], [2, 6, 10, 14], [3, 7, 11, 15], [4, 8, 12, 16]],
        "Row" => [[1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12], [13, 14, 15, 16]],
        "RowTopDown" => [[13, 14, 15, 16], [9, 10, 11, 12], [5, 6, 7, 8], [1, 2, 3, 4]],
        _ => [[13, 9, 5, 1], [14, 10, 6, 2], [15, 11, 7, 3], [16, 12, 8, 4]],
    };
    order.iter().map(|b| [q(b[0]), q(b[1]), q(b[2]), q(b[3])]).filter(|b| b.iter().any(Option::is_some)).collect()
}

fn colour(v: Option<&Value>) -> u32 {
    v.and_then(Value::as_str).and_then(|s| u32::from_str_radix(s.trim(), 16).ok()).unwrap_or(0)
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
}

fn rect(s: &str) -> Option<[f32; 4]> {
    let v: Vec<f32> = s.split(|c: char| c == ' ' || c == ',' || c == ';' || c == '\t').filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect();
    (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
}

/// What a handle points at, through the remapping in force.
#[derive(Debug, Default, Clone, Copy)]
struct Handle {
    param: Option<i32>,
    invert: bool,
    when: Option<(i32, u32, u32)>,
    /// Points at nothing ("Invalid", or a name we cannot follow).
    invalid: bool,
}

fn handle(h: &str, map: &HashMap<String, String>) -> Handle {
    let mut out = Handle::default();
    let mut rest = h.trim();
    // A few rounds: a remapped value can carry modifiers of its own.
    for _ in 0..8 {
        if let Some(r) = rest.strip_prefix("Invert/") {
            out.invert = !out.invert;
            rest = r;
            continue;
        }
        if let Some(r) = rest.strip_prefix("IndexedEnabling/") {
            let mut it = r.splitn(3, '/');
            let (i, n, t) = (it.next(), it.next(), it.next());
            if let (Some(i), Some(n), Some(t)) = (i.and_then(|s| s.parse().ok()), n.and_then(|s| s.parse().ok()), t) {
                let inner = handle(t, map);
                if let Some(p) = inner.param {
                    out.when = Some((p, i, n));
                }
                out.param = inner.param;
                out.invert ^= inner.invert;
                return out;
            }
        }
        if let Some(p) = rest.strip_prefix("Parameter ").and_then(|s| s.trim().parse::<i32>().ok()) {
            out.param = Some(p);
            return out;
        }
        if let Some(v) = map.get(rest) {
            rest = v;
            continue;
        }
        // Other modifiers ("Hold/", "AsDB/", "NonZero/", "WithSuffix[..]/", "TabLimited/"):
        // drop the first part and look again.
        match rest.split_once('/') {
            Some((head, tail)) if !head.starts_with("Parameter") && !head.starts_with("Local") && !head.starts_with("PageIndex") => {
                rest = tail;
            }
            _ => break,
        }
    }
    out.invalid = true;
    out
}

struct Reader<'a> {
    comps: &'a HashMap<String, Value>,
    tab: &'a mut Tab,
    depth: u32,
}

impl Reader<'_> {
    /// A component's own background and actions, then its children.
    #[allow(clippy::too_many_arguments)]
    fn component(&mut self, c: &Value, map: &HashMap<String, String>, ox: f32, oy: f32, w: f32, h: f32, when: Option<(i32, u32, u32)>, root: bool) {
        if self.depth > 12 {
            return;
        }
        if !root {
            let bg = colour(c.pointer("/backgroundData/unfocussed/colour"));
            let img = c.pointer("/backgroundData/unfocussed/image").and_then(Value::as_str).unwrap_or("");
            if !img.is_empty() {
                self.tab.items.push(Item { x: ox, y: oy, w, h, look: Look::Picture { file: img.into() }, param: None, when });
            } else if bg >> 24 != 0 {
                self.tab.items.push(Item { x: ox, y: oy, w, h, look: Look::Fill { colour: bg }, param: None, when });
            }
        }
        let mut zone: Option<Zone> = None;
        for a in c.get("actions").and_then(Value::as_array).into_iter().flatten() {
            if a.get("onAction").and_then(Value::as_str) != Some("Mouse Down") {
                continue;
            }
            let hd = handle(a.get("handleName").and_then(Value::as_str).unwrap_or("Data"), map);
            let Some(p) = hd.param else { continue };
            let touch = match a.get("handler").and_then(Value::as_str) {
                Some("Toggle Switch") => Touch::Toggle,
                Some("Q-Link") => Touch::Drag,
                _ => continue,
            };
            zone = Some(Zone { x: ox, y: oy, w, h, param: p, touch, when: when.or(hd.when) });
        }
        self.depth += 1;
        for e in c.get("componentsData").and_then(Value::as_array).into_iter().flatten() {
            self.entry(e, map, ox, oy, w, h, when);
        }
        self.depth -= 1;
        // A component's own touch goes over what it holds.
        if let Some(z) = zone {
            self.tab.zones.push(z);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn entry(&mut self, e: &Value, parent: &HashMap<String, String>, ox: f32, oy: f32, pw: f32, ph: f32, when: Option<(i32, u32, u32)>) {
        let b = e.get("bounds").cloned().unwrap_or(Value::Null);
        if b.get("whenVisible").and_then(Value::as_str) == Some("WhenFocussed") {
            return;
        }
        let Some([bx, by, bw, bh]) = b.get("bounds").and_then(Value::as_str).and_then(rect) else { return };
        let (x, y, w, h) = match b.get("boundsType").and_then(Value::as_str) {
            Some("Proportional") => (ox + bx * pw, oy + by * ph, bw * pw, bh * ph),
            _ => (ox + bx, oy + by, bw, bh),
        };
        // Each remapping is read through the one around it.
        let mut map = parent.clone();
        let remaps = e.pointer("/handle remapping/map").or_else(|| e.get("map"));
        for kv in remaps.and_then(Value::as_array).into_iter().flatten() {
            let (Some(k), Some(v)) = (kv.get("key").and_then(Value::as_str), kv.get("value").and_then(Value::as_str)) else { continue };
            if k.contains('*') {
                continue;
            }
            let v = parent.get(v).cloned().unwrap_or_else(|| v.to_string());
            map.insert(k.to_string(), v);
        }
        let hide_invalid = matches!(b.get("showWhenDataModelInvalid").and_then(Value::as_str), Some("Hide") | Some("HideOnInvalidName"));
        let Some(cd) = e.get("componentData") else { return };
        let kind = cd.get("type").and_then(Value::as_str).unwrap_or("");
        let data = cd.get("data").cloned().unwrap_or(Value::Null);
        let hname = data.get("handleName").and_then(Value::as_str).unwrap_or("Data");
        let hd = handle(hname, &map);
        if hide_invalid && hd.invalid && data.get("handleName").is_some() {
            // Its data points nowhere: the MPC hides it.
            return;
        }
        // Handles that make it invalid, hence hidden, unless their option is picked (pop-up menus
        // that show while their switch is on).
        let gate = b.get("additionalInvalidatingHandles").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).find_map(|g| handle(g, &map).when);
        let when = when.or(hd.when).or(gate);
        let item = |look: Look| Item { x, y, w, h, look, param: hd.param, when };
        let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(c) = self.comps.get(kind).cloned() {
            self.component(&c, &map, x, y, w, h, when, false);
            return;
        }
        match kind {
            "Image" => {
                let file = s("image");
                if data.get("imageType").and_then(Value::as_str) == Some("FilmStrip") && !file.is_empty() {
                    let frames = num(data.get("numFrames")).unwrap_or(1.0) as u32;
                    self.tab.items.push(item(Look::Strip { file, frames, invert: hd.invert }));
                } else if !file.is_empty() {
                    self.tab.items.push(Item { param: None, ..item(Look::Picture { file }) });
                } else {
                    let c = colour(data.get("colour"));
                    if c >> 24 != 0 {
                        self.tab.items.push(Item { param: None, ..item(Look::Fill { colour: c }) });
                    }
                }
            }
            "Knob" => {
                let file = s("filmStrip");
                let look = if data.get("knobType").and_then(Value::as_str) == Some("FilmStrip") && !file.is_empty() {
                    let invert = data.get("invert").and_then(Value::as_bool).unwrap_or(false) ^ hd.invert;
                    Look::Strip { file, frames: num(data.get("numFrames")).unwrap_or(1.0) as u32, invert }
                } else {
                    Look::Dial
                };
                self.tab.items.push(item(look));
                self.drag(x, y, w, h, hd.param, when);
            }
            "Slider" => {
                let d = |k: &str, def: u32| match data.get(k) {
                    Some(v) => colour(Some(v)),
                    None => def,
                };
                let look = Look::Bar { bg: d("backgroundColour", 0xff2a2a2a), fg: d("valueColour", 0xffd31145), outline: d("outlineColour", 0xff6a6a6c), invert: hd.invert };
                self.tab.items.push(item(look));
                // Ours: an inverted bar fills as the value falls, so the drag follows the fill.
                if let (Some(p), true) = (hd.param, hd.invert) {
                    self.tab.zones.push(Zone { x, y, w, h, param: p, touch: Touch::DragDown, when });
                } else {
                    self.drag(x, y, w, h, hd.param, when);
                }
            }
            "Label" => {
                let ts = data.get("textStyle").cloned().unwrap_or(Value::Null);
                let text = match data.get("type").and_then(Value::as_str) {
                    Some("Name") => Text::Name,
                    Some("Value") => Text::Value,
                    _ => Text::Fixed(s("text")),
                };
                let j = ts.get("justification").and_then(Value::as_str).unwrap_or("");
                let align = if j.contains("left") { -1 } else if j.contains("right") { 1 } else { 0 };
                let style = ts.pointer("/font/style").and_then(Value::as_str).unwrap_or("");
                let look = Look::Label {
                    text,
                    size: num(ts.pointer("/font/height")).unwrap_or(20.0) as f32,
                    colour: ts.get("colour").map(|c| colour(Some(c))).unwrap_or(0xffffffff),
                    align,
                    bold: style.contains("Bold"),
                    upper: ts.get("case").and_then(Value::as_str) == Some("Upper Case"),
                };
                let fixed = matches!(look, Look::Label { text: Text::Fixed(_), .. });
                self.tab.items.push(Item { param: if fixed { None } else { hd.param }, ..item(look) });
            }
            "Button" => {
                let id = num(data.get("buttonId")).unwrap_or(0.0) as u32;
                let n = num(data.get("numButtonsInGroup")).unwrap_or(1.0) as u32;
                self.tab.items.push(item(Look::Button { on: s("onImage"), off: s("offImage"), id, n }));
                if let Some(p) = hd.param {
                    let touch = if n >= 2 { Touch::Choose { id, n } } else { Touch::Toggle };
                    self.tab.zones.push(Zone { x, y, w, h, param: p, touch, when });
                }
            }
            _ => {}
        }
    }

    fn drag(&mut self, x: f32, y: f32, w: f32, h: f32, param: Option<i32>, when: Option<(i32, u32, u32)>) {
        if let Some(p) = param {
            self.tab.zones.push(Zone { x, y, w, h, param: p, touch: Touch::Drag, when });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(kind: &str, data: Value, bounds: &str, map: &[(&str, &str)]) -> Value {
        json!({
            "version": 2,
            "componentData": {"version": 1, "name": "", "type": kind, "data": data},
            "handle remapping": {"version": 1, "map": map.iter().map(|(k, v)| json!({"key": k, "value": v})).collect::<Vec<_>>()},
            "bounds": {"version": 2, "acceptsHWFocus": "No", "showWhenDataModelInvalid": "Hide", "whenVisible": "Always", "boundsType": "Absolute", "bounds": bounds, "additionalInvalidatingHandles": []}
        })
    }

    fn skin() -> Value {
        let knob = json!({
            "version": 2,
            "actions": [{"version": 1, "onAction": "Mouse Down", "handler": "Q-Link", "handleName": "Data", "additionalData": ""}],
            "backgroundData": {"version": 1, "focussed": {"version": 1, "colour": "0", "image": ""}, "unfocussed": {"version": 1, "colour": "0", "image": ""}},
            "componentsData": [
                entry("Knob", json!({"version": 2, "knobType": "FilmStrip", "filmStrip": "ring.png", "numFrames": 61, "invert": false, "handleName": "Data"}), "10 0 80 80", &[]),
                entry("Label", json!({"version": 1, "type": "Name", "handleName": "Data", "textStyle": {"font": {"style": "SemiBold", "height": 18.0}, "colour": "ffffffff", "justification": "horizontallyCentred verticallyCentred", "case": "Upper Case"}}), "0 80 100 20", &[]),
                entry("Label", json!({"version": 1, "type": "Value", "handleName": "Text", "textStyle": {"font": {"style": "Regular", "height": 16.0}, "colour": "ffcccccc", "justification": "left verticallyCentred", "case": "Original"}}), "0 100 100 20", &[]),
            ]
        });
        let mut menu = entry("Image", json!({"version": 2, "imageType": "Regular", "colour": "0", "image": "menu.png"}), "800 100 100 200", &[]);
        menu["bounds"]["additionalInvalidatingHandles"] = json!(["IndexedEnabling/1/2/Parameter 13"]);
        json!({"pageData": {
            "version": 1,
            "componentDefinitions": {"version": 2, "importFiles": [], "localComponentDefinitions": [{"key": "dial", "value": knob}]},
            "tabs": [
                {"version": 1, "tabName": "MAIN", "fnKeyIndex": 0, "fnKeySubIndex": 0, "qlinkBoundsData": ["90 190 120 140", "290 190 120 140"], "componentDefinition": {
                    "version": 2, "actions": [],
                    "backgroundData": {"version": 1, "focussed": {"colour": "ff101010", "image": ""}, "unfocussed": {"colour": "ff101010", "image": ""}},
                    "componentsData": [
                        entry("Image", json!({"version": 2, "imageType": "Regular", "colour": "0", "image": "bg.png"}), "0 0 1280 628", &[]),
                        entry("dial", json!({"version": 1, "handleName": "Data"}), "100 200 100 120", &[("Data", "Parameter 7"), ("Text", "Parameter 3")]),
                        entry("dial", json!({"version": 1, "handleName": "Data"}), "300 200 100 120", &[]),
                        entry("Slider", json!({"version": 2, "sliderType": "ColourBar", "backgroundColour": "ff222222", "valueColour": "ffff6a1a", "outlineColour": "ff444444", "handleName": "Invert/Data"}), "500 100 40 300", &[("Data", "Parameter 9")]),
                        entry("Button", json!({"version": 1, "onImage": "on.png", "offImage": "off.png", "buttonId": 2, "numButtonsInGroup": 3, "handleName": "Data"}), "600 100 60 40", &[("Data", "Parameter 11")]),
                        entry("Image", json!({"version": 2, "imageType": "FilmStrip", "colour": "0", "image": "led.png", "numFrames": 2, "handleName": "IndexedEnabling/1/2/Parameter 12"}), "700 100 20 20", &[]),
                        menu,
                    ]
                }},
                {"version": 1, "tabName": "SECOND", "fnKeyIndex": 1, "fnKeySubIndex": 0, "qlinkBoundsData": [], "componentDefinition": {"version": 2, "actions": [], "componentsData": []}}
            ]
        }})
    }

    fn qlinks() -> Value {
        let mut q = serde_json::Map::new();
        for n in 1..=16 {
            q.insert(format!("Q-Link {n}"), json!(-1));
        }
        q.insert("Q-Link 13".into(), json!(7));
        q.insert("Q-Link 9".into(), json!(9));
        q.insert("Q-Link 14".into(), json!(11));
        json!({"version": 4, "Screen Mode Q-Links": {"version": 4, "map": [
            {"Tab": 2, "SubTab": 1, "Bank Direction": "Row", "Q-Links": {}},
            {"Tab": 1, "SubTab": 1, "Bank Direction": "Column", "Q-Links": q}
        ]}})
    }

    #[test]
    fn a_skin_page_becomes_rectangles_to_draw_and_places_to_touch() {
        let s = parse(&skin(), Some(&qlinks())).unwrap();
        assert_eq!(s.tabs.len(), 2);
        let t = &s.tabs[0];
        assert_eq!(t.name, "MAIN");
        assert_eq!(t.bg, 0xff101010);
        assert_eq!(t.items[0].look, Look::Picture { file: "bg.png".into() });

        // The custom knob's parts land where it is placed, on the parameter its remapping names.
        let ring = t.items.iter().find(|i| matches!(i.look, Look::Strip { ref file, .. } if file == "ring.png")).unwrap();
        assert_eq!((ring.x, ring.y, ring.w, ring.h, ring.param), (110.0, 200.0, 80.0, 80.0, Some(7)));
        let value = t.items.iter().find(|i| matches!(i.look, Look::Label { text: Text::Value, .. })).unwrap();
        assert_eq!(value.param, Some(3), "its Text handle is remapped to another parameter");
        assert!(matches!(t.items.iter().find(|i| matches!(i.look, Look::Label { text: Text::Name, .. })).unwrap().look, Look::Label { upper: true, bold: true, .. }));

        // The second knob points nowhere and hides, as the MPC hides it.
        assert!(t.items.iter().all(|i| i.x < 300.0 || i.x >= 500.0), "{:?}", t.items);

        let bar = t.items.iter().find(|i| matches!(i.look, Look::Bar { .. })).unwrap();
        assert_eq!(bar.look, Look::Bar { bg: 0xff222222, fg: 0xffff6a1a, outline: 0xff444444, invert: true });
        assert_eq!(bar.param, Some(9));

        let led = t.items.iter().find(|i| matches!(i.look, Look::Strip { ref file, .. } if file == "led.png")).unwrap();
        assert_eq!(led.when, Some((12, 1, 2)));
        assert!(shown(led.when, |_| 1.0) && !shown(led.when, |_| 0.0));
        let menu = t.items.iter().find(|i| i.look == Look::Picture { file: "menu.png".into() }).unwrap();
        assert_eq!(menu.when, Some((13, 1, 2)), "a pop-up shows only while its switch is on");

        // Touch: the knob drags (its own and its component's Q-Link action), the slider drags,
        // the button picks its option.
        assert!(t.zones.iter().any(|z| z.param == 7 && z.touch == Touch::Drag && z.x == 100.0 && z.w == 100.0));
        assert!(t.zones.iter().any(|z| z.param == 9 && z.touch == Touch::DragDown), "an inverted bar is dragged the way it fills");
        assert!(t.zones.iter().any(|z| z.param == 11 && z.touch == Touch::Choose { id: 2, n: 3 }));

        // Q-Links by column: knob 1 is Q-Link 13, knob 2 Q-Link 9; the next bank starts at 14.
        assert_eq!(t.banks, vec![[Some(7), Some(9), None, None], [Some(11), None, None, None]]);
        assert_eq!(t.bank_of(11), Some(1));
        assert_eq!(t.params(), vec![3, 7, 9, 11, 12, 13]);
        assert!(s.tabs[1].banks.is_empty());
        assert_eq!(t.frames, vec![[90.0, 190.0, 120.0, 140.0], [290.0, 190.0, 120.0, 140.0]]);
    }

    #[test]
    fn values_pick_frames_and_options() {
        assert_eq!(frame(0.0, 61, false), 0);
        assert_eq!(frame(1.0, 61, false), 60);
        assert_eq!(frame(1.0, 61, true), 0);
        assert_eq!(frame(0.5, 61, false), 30);
        assert_eq!(option(0.5, 3), 1);
        assert_eq!(option(1.0, 3), 2);
    }

    #[test]
    fn the_key_37_variant_wins_over_the_plain_file() {
        let d = std::env::temp_dir().join(format!("skin-variant-{}", std::process::id()));
        let skins = d.join("Plugin Skins");
        std::fs::create_dir_all(&skins).unwrap();
        let mut plain = skin();
        plain["pageData"]["tabs"][0]["tabName"] = json!("PLAIN");
        std::fs::write(skins.join("TUI.json"), plain.to_string()).unwrap();
        assert_eq!(load(&d).unwrap().tabs[0].name, "PLAIN");
        std::fs::write(skins.join("TUI - MPC Key 37.json"), skin().to_string()).unwrap();
        let s = load(&d).unwrap();
        assert_eq!(s.tabs[0].name, "MAIN");
        assert_eq!(s.dir, skins);
        assert!(load(&d.join("nothing")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
