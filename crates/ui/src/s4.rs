// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A device's own panel (`rig::proto::S4View`) laid out for the screen as its panel file
//! (`rig::panel`) asks: which buttons each tab shows, in what groups, and what a tap sends. Ours (2026-12-08): big targets
//! as on a stage keyboard's panel, lists by the plugin's categories, drawbars that follow the finger. Pure, so
//! it is tested on the Mac; `lib.rs` only copies it into Slint's models.

use rig::panel::{Graphic, Item};
use rig::proto::{S4Param, S4View};

use crate::s4draw;

/// One button: a tap sets `param` to `value` (and `param2` to `value2` when that is not -1).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Opt {
    pub label: String,
    pub param: i32,
    pub value: f32,
    pub param2: i32,
    pub value2: f32,
    pub on: bool,
    /// A small picture on the key (a wave, a filter's curve, an LFO's shape), path commands in
    /// an `ICON_W` × `ICON_H` box; empty for none.
    pub path: String,
}

/// A titled group of buttons, `cols` to a row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Group {
    pub title: String,
    pub cols: i32,
    pub options: Vec<Opt>,
    /// The Q-Link (1-4) that turns it now, 0 for none.
    pub q: i32,
}

/// One drawbar: its footage, parameter and setting 0..8; `dark` for the black (5th, 3rd) bars,
/// `brown` for the sub bars.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bar {
    pub label: String,
    pub param: i32,
    pub plain: i32,
    pub tone: i32,
    pub q: i32,
}

/// A slider that follows the finger: its parameter, value 0..1 and text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Slider {
    pub title: String,
    pub hint: String,
    pub param: i32,
    pub value: f32,
    pub display: String,
    pub q: i32,
    /// A setting in steps rather than a sweep: the name of each step (a choice, or a small whole
    /// number range), with `step` the one it is on; empty for a sweep. `switch`: on or off.
    pub steps: Vec<String>,
    pub step: i32,
    pub switch: bool,
}

/// One thing on a tab page: a group of buttons or a slider, in column `col` (0..3) of tab `tab`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    pub tab: i32,
    pub col: i32,
    pub group: Option<Group>,
    pub slider: Option<Slider>,
}

impl Cell {
    /// Its height on screen, px (as src/s4panel.slint draws it).
    pub fn height(&self) -> f32 {
        match &self.group {
            Some(g) => {
                let rows = g.options.len().div_ceil(g.cols.max(1) as usize) as f32;
                24.0 + rows * 62.0 - 8.0
            }
            None => 128.0,
        }
    }
}

/// The whole panel for the screen.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub title: String,
    /// What the first tab shows beside its groups: "list" (sounds to pick), "drawbars" or
    /// "oscillator".
    pub look: String,
    /// The tabs: the first is the kind's own page (sounds, drawbars, oscillator), the others
    /// show `cells`.
    pub tabs: Vec<String>,
    pub cells: Vec<Cell>,
    pub groups: Vec<Group>,
    pub bars: Vec<Bar>,
    /// The oscillator's types as chips, its categories, and the waves of its category.
    pub chips: Vec<Opt>,
    pub osc_cats: Vec<Opt>,
    pub waves: Vec<Opt>,
    pub sliders: Vec<Slider>,
    /// A signal-flow panel (`look` "flow"): its map of tiles, the wires between them (path
    /// commands in the map's box, `MAP_W` × `MAP_H`) and each tab's section.
    pub tiles: Vec<Tile>,
    pub wires: String,
    pub sections: Vec<Section>,
}

// The signal-flow panel's geometry (src/s4panel.slint draws it the same way): the map's tiles
// in five columns and two lanes, a tile's picture, a section's display and its pictures.
pub const MAP_W: f32 = 1232.0;
pub const MAP_H: f32 = 146.0;
pub const TILE_W: f32 = 227.0;
pub const TILE_H: f32 = 64.0;
pub const COL_STEP: f32 = 251.0;
pub const LANE_STEP: f32 = 82.0;
pub const MINI_W: f32 = 76.0;
pub const MINI_H: f32 = 40.0;
pub const ICON_W: f32 = 64.0;
pub const ICON_H: f32 = 26.0;
/// The drawing inside a section's display.
pub const DRAW_W: f32 = 508.0;
pub const DRAW_H: f32 = 220.0;
/// The oscillator's display: its wave, and under it the FM operators.
pub const OSC_W: f32 = 328.0;
pub const OSC_H: f32 = 132.0;
/// The drawbars' tone, beside the bars.
pub const REG_W: f32 = 344.0;
/// A section's drawing when it has no keys beside it.
pub const WIDE_W: f32 = 1200.0;
pub const REG_H: f32 = 120.0;
pub const OPS_H: f32 = 96.0;
/// A wave key's picture.
pub const WAVE_W: f32 = 96.0;
pub const WAVE_H: f32 = 30.0;

/// A tab on the signal-flow map: its place, what it is set to and a small live picture.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tile {
    pub tab: i32,
    pub name: String,
    pub value: String,
    pub lane: i32,
    pub col: i32,
    pub line: String,
    pub fill: String,
    /// Off (a filter switched off, an LFO at no amount): drawn dim.
    pub dim: bool,
}

/// A text on a section's display, at (x, y) in its drawing's box.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mark {
    pub x: f32,
    pub y: f32,
    pub text: String,
}

/// What a tab of a signal-flow panel shows under the map: its display (the live drawing, a
/// second "ghost" shape, a marker line, texts and FM operators) and its buttons.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Section {
    pub tab: i32,
    pub kind: String,
    pub title: String,
    pub line: String,
    pub fill: String,
    pub ghost: String,
    pub marker: String,
    pub marks: Vec<Mark>,
    pub ops: Vec<s4draw::Op>,
    pub wires: String,
    pub note: String,
    pub dim: bool,
    pub groups: Vec<Group>,
}

fn find<'a>(v: &'a S4View, field: &str) -> Option<&'a S4Param> {
    v.params.iter().find(|p| p.field == field)
}

fn plain_on(p: &S4Param, i: usize) -> bool {
    p.plain.round() as i64 == i as i64
}

/// A choice parameter as one button per choice.
fn choice(v: &S4View, field: &str, title: &str, cols: i32) -> Option<Group> {
    let p = find(v, field)?;
    let options = p
        .choices
        .iter()
        .enumerate()
        .map(|(i, c)| Opt {
            label: c.clone(),
            param: p.index,
            value: p.value_for(i as f32),
            param2: -1,
            value2: 0.0,
            on: plain_on(p, i),
            ..Default::default()
        })
        .collect();
    Some(Group {
        title: title.into(),
        cols,
        options,
        ..Default::default()
    })
}

/// Switches as one button each, lit when on; a tap flips it.
fn switches(v: &S4View, fields: &[(&str, &str)], title: &str, cols: i32) -> Option<Group> {
    let options: Vec<Opt> = fields
        .iter()
        .filter_map(|(f, label)| find(v, f).map(|p| (p, label)))
        .map(|(p, label)| {
            let on = p.plain >= 0.5;
            Opt {
                label: label.to_string(),
                param: p.index,
                value: if on { 0.0 } else { 1.0 },
                param2: -1,
                value2: 0.0,
                on,
                ..Default::default()
            }
        })
        .collect();
    (!options.is_empty()).then(|| Group {
        title: title.into(),
        cols,
        options,
        ..Default::default()
    })
}

/// A small whole-number range (an octave -3..3) as one button per step.
fn steps(v: &S4View, field: &str, title: &str, cols: i32) -> Option<Group> {
    let p = find(v, field)?;
    let (lo, hi) = (p.min.round() as i32, p.max.round() as i32);
    if hi <= lo || hi - lo > 12 {
        return None;
    }
    let options = (lo..=hi)
        .map(|n| Opt {
            label: if lo < 0 && n > 0 {
                format!("+{n}")
            } else {
                n.to_string()
            },
            param: p.index,
            value: p.value_for(n as f32),
            param2: -1,
            value2: 0.0,
            on: p.plain.round() as i32 == n,
            ..Default::default()
        })
        .collect();
    Some(Group {
        title: title.into(),
        cols,
        options,
        ..Default::default()
    })
}

/// A choice (as buttons) or a number (as a slider), by its type.
fn one(v: &S4View, field: &str, title: &str) -> Option<Cell> {
    let p = find(v, field)?;
    match p.kind.as_str() {
        "choice" => {
            let n = p.choices.len() as i32;
            let cols = match n {
                0..=3 => n.max(1),
                4 => 4,
                5 | 6 => 3,
                _ => 4,
            };
            // Long names get wider buttons, so none is cut off ("Front Center", "LM-UM (2)").
            let longest = p
                .choices
                .iter()
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(0);
            let cols = if longest > 9 {
                cols.min(2)
            } else if longest > 6 {
                cols.min(3)
            } else {
                cols
            };
            choice(v, field, title, cols).map(|g| Cell {
                group: Some(g),
                ..Default::default()
            })
        }
        "bool" => switches(v, &[(field, title)], title, 1).map(|g| Cell {
            group: Some(g),
            ..Default::default()
        }),
        _ => slider(v, field, title, "").map(|s| Cell {
            slider: Some(s),
            ..Default::default()
        }),
    }
}


/// A tab item as a cell of a tab page.
fn cell(v: &S4View, item: &Item) -> Option<Cell> {
    let g = |g: Group| Cell { group: Some(g), ..Default::default() };
    match item {
        Item::One { field, title } => one(v, field, title),
        Item::Choice { field, title, cols } => choice(v, field, title, *cols).map(g),
        Item::Switches { title, fields, cols } => {
            let fs: Vec<(&str, &str)> = fields.iter().map(|(f, l)| (f.as_str(), l.as_str())).collect();
            switches(v, &fs, title, cols.unwrap_or(fs.len().min(2) as i32)).map(g)
        }
        Item::Steps { field, title, cols } => steps(v, field, title, *cols).map(g),
        Item::OffOrChoice { title, on, choice, cols } => off_or_choice(v, title, on, choice, *cols).map(g),
        Item::Slider { field, title } => slider(v, field, title, "").map(|s| Cell { slider: Some(s), ..Default::default() }),
        // The first tab's own widgets; on another tab they show nothing.
        Item::Drawbars { .. } | Item::Oscillator { .. } => None,
        // On the Q-Links row only.
        Item::Knob { .. } => None,
    }
}

/// One row: Off, then the choices of `choice` (each also turning `on` on), as a vibrato and
/// its type.
fn off_or_choice(v: &S4View, title: &str, on: &str, choice: &str, cols: i32) -> Option<Group> {
    let (on, ty) = (find(v, on)?, find(v, choice)?);
    let is_on = on.plain >= 0.5;
    let mut options = vec![Opt { label: "Off".into(), param: on.index, value: 0.0, param2: -1, value2: 0.0, on: !is_on, ..Default::default() }];
    options.extend(ty.choices.iter().enumerate().map(|(i, c)| Opt {
        label: c.clone(),
        param: on.index,
        value: 1.0,
        param2: ty.index,
        value2: ty.value_for(i as f32),
        on: is_on && plain_on(ty, i),
        ..Default::default()
    }));
    Some(Group { title: title.into(), cols, options, ..Default::default() })
}

/// The cells of the tabs after the first, spread over three columns in order.
fn tab_cells(v: &S4View) -> (Vec<String>, Vec<Cell>) {
    let mut names = Vec::new();
    let mut cells = Vec::new();
    let mut used = v.panel.named_fields();
    used.push("On".into());
    let mut pages: Vec<(String, Vec<Cell>)> = v
        .panel
        .tabs
        .iter()
        .map(|t| (t.name.clone(), t.items.iter().filter_map(|i| cell(v, i)).collect()))
        .collect();
    // What no tab names: on MORE (made for it when the panel has none).
    let rest: Vec<Cell> = v
        .params
        .iter()
        .filter(|p| !used.contains(&p.field))
        .filter_map(|p| one(v, &p.field, &p.field.to_uppercase()))
        .collect();
    if !rest.is_empty() {
        match pages.iter_mut().find(|(n, _)| n == "MORE") {
            Some((_, page)) => page.extend(rest),
            None => pages.push(("MORE".into(), rest)),
        }
    }
    for (name, page) in pages {
        if page.is_empty() {
            continue;
        }
        names.push(name);
        let tab = names.len() as i32;
        let total: f32 = page.iter().map(|c| c.height() + 14.0).sum();
        let mut col = 0;
        let mut height = 0.0;
        for mut c in page {
            let h = c.height() + 14.0;
            if col < 2 && height > 0.0 && height + h / 2.0 > total / 3.0 {
                col += 1;
                height = 0.0;
            }
            height += h;
            c.tab = tab;
            c.col = col;
            cells.push(c);
        }
    }
    (names, cells)
}

fn slider(v: &S4View, field: &str, title: &str, hint: &str) -> Option<Slider> {
    let p = find(v, field)?;
    Some(Slider {
        title: title.into(),
        hint: hint.into(),
        param: p.index,
        value: p.value,
        display: p.display.clone(),
        ..Default::default()
    })
}

/// A Q-Link's setting as the row draws it: a switch, steps (choices, or whole numbers over a
/// range of at most 12), or a sweep.
fn qlink(p: &S4Param, title: String, q: i32) -> Slider {
    let mut s = Slider { title, param: p.index, value: p.value, display: p.display.clone(), q, ..Default::default() };
    match p.kind.as_str() {
        "bool" => {
            s.switch = true;
            s.step = (p.plain >= 0.5) as i32;
        }
        "choice" if p.choices.len() >= 2 => {
            s.steps = p.choices.clone();
            s.step = p.plain.round().max(0.0) as i32;
        }
        "int" if p.max > p.min && p.max - p.min <= 12.0 => {
            let signed = p.min < 0.0;
            s.steps = (p.min.round() as i32..=p.max.round() as i32).map(|n| if signed && n > 0 { format!("+{n}") } else { n.to_string() }).collect();
            s.step = (p.plain - p.min).round() as i32;
        }
        _ => {}
    }
    s
}


/// Options for the choices of `p`, with what `labels` names them.
fn opts(p: &S4Param, labels: impl Iterator<Item = String>) -> Vec<Opt> {
    labels
        .enumerate()
        .map(|(i, label)| Opt { label, param: p.index, value: p.value_for(i as f32), param2: -1, value2: 0.0, on: plain_on(p, i), ..Default::default() })
        .collect()
}

pub fn layout(v: &S4View) -> Layout {
    let mut l = Layout {
        title: format!("{} {}", v.kind.to_uppercase(), v.layer).trim_end().to_string(),
        ..Default::default()
    };
    for item in &v.panel.first.items {
        match item {
            Item::Drawbars { bars } => {
                l.bars = bars
                    .iter()
                    .filter_map(|(field, label, tone)| {
                        find(v, field).map(|p| Bar { label: label.clone(), param: p.index, plain: p.plain.round() as i32, tone: *tone, ..Default::default() })
                    })
                    .collect();
            }
            Item::Oscillator { ty, category, wave, ctrl } => {
                if let Some(t) = find(v, ty) {
                    l.chips = opts(t, t.choices.iter().cloned());
                }
                if let Some(c) = find(v, category) {
                    l.osc_cats = opts(c, v.osc_cats.iter().map(|k| k.name.clone()));
                }
                if let Some(w) = find(v, wave) {
                    l.waves = opts(w, v.waves.iter().cloned());
                }
                let cat = find(v, category).map_or(0, |c| c.plain.round() as usize);
                let hint = v.osc_cats.get(cat).map(|c| c.hint.clone()).unwrap_or_default();
                let title = if hint.is_empty() || hint.starts_with("none") { "OSC CTRL".to_string() } else { format!("OSC CTRL · {hint}") };
                l.sliders.extend(slider(v, ctrl, &title, &hint));
            }
            other => match cell(v, other) {
                Some(Cell { group: Some(g), .. }) => l.groups.push(g),
                Some(Cell { slider: Some(s), .. }) => l.sliders.push(s),
                _ => {}
            },
        }
    }
    l.look = if !l.bars.is_empty() || v.panel.has_drawbars() {
        "drawbars"
    } else if v.panel.oscillator().is_some() {
        "oscillator"
    } else {
        "list"
    }
    .into();
    let (names, cells) = tab_cells(v);
    l.tabs = std::iter::once(v.panel.first.name.clone()).chain(names).collect();
    l.cells = cells;
    if v.panel.is_flow() {
        flow(v, &mut l);
        l.look = "flow".into();
    }
    l
}

/// A parameter's value 0..1, 0 when it is missing.
fn val(v: &S4View, field: &str) -> f32 {
    find(v, field).map_or(0.0, |p| p.value)
}

/// A parameter's display text, empty when it is missing.
fn disp(v: &S4View, field: &str) -> String {
    find(v, field).map_or_else(String::new, |p| p.display.clone())
}

/// What a choice parameter is set to, by its name.
fn chosen(v: &S4View, field: &str) -> String {
    find(v, field)
        .and_then(|p| p.choices.get(p.plain.round().max(0.0) as usize).cloned())
        .unwrap_or_else(|| disp(v, field))
}

fn is_on(v: &S4View, field: &str) -> bool {
    find(v, field).is_some_and(|p| p.plain >= 0.5)
}

/// A signed amount as -1..1 of its range (an envelope's amount -60..60).
fn signed(v: &S4View, field: &str) -> f32 {
    match find(v, field) {
        Some(p) if p.min < 0.0 && p.max > 0.0 => (p.plain / if p.plain < 0.0 { -p.min } else { p.max }).clamp(-1.0, 1.0),
        Some(p) => p.value,
        None => 1.0,
    }
}

/// The oscillator's type, category and wave names, and its control 0..1.
fn osc_names(v: &S4View) -> Option<(String, String, String, f32, String)> {
    let (ty, category, wave, ctrl) = v.panel.osc_fields()?;
    let (ty, category, wave, ctrl) = (ty.as_str(), category.as_str(), wave.as_str(), ctrl.as_str());
    let t = chosen(v, ty);
    let c = find(v, category).map_or(0, |p| p.plain.round().max(0.0) as usize);
    let w = find(v, wave).map_or(0, |p| p.plain.round().max(0.0) as usize);
    let cat = v.osc_cats.get(c).map(|c| c.name.clone()).unwrap_or_default();
    let hint = v.osc_cats.get(c).map(|c| c.hint.clone()).unwrap_or_default();
    let wv = v.waves.get(w).cloned().unwrap_or_default();
    Some((t, cat, wv, val(v, ctrl), hint))
}

/// The first tab's drawbars, 0..8 each, in their order.
fn bar_levels(v: &S4View) -> Vec<f32> {
    v.panel
        .first
        .items
        .iter()
        .find_map(|i| match i {
            Item::Drawbars { bars } => Some(bars.iter().map(|(f, _, _)| find(v, f).map_or(0.0, |p| p.plain.round())).collect()),
            _ => None,
        })
        .unwrap_or_default()
}

/// A registration as organists write it: 88 8000 000.
fn registration(levels: &[f32]) -> String {
    let mut s = String::new();
    for (i, l) in levels.iter().enumerate() {
        if i == 2 || i == 6 {
            s.push(' ');
        }
        s.push(char::from_digit(l.clamp(0.0, 8.0) as u32, 10).unwrap_or('0'));
    }
    s
}

/// The drawings of a graphic in a `w` × `h` box: line, fill, ghost, marker; and whether it is off.
fn draw(v: &S4View, g: &Graphic, w: f32, h: f32) -> (String, String, String, String, bool) {
    let none = String::new;
    match g {
        Graphic::Osc { .. } => match osc_names(v) {
            Some((t, _, _, _, _)) if t.to_lowercase().starts_with("sample") => {
                // A sample has no shape to draw from its settings: the middle line only.
                (format!("M0 {:.1} L{w:.1} {:.1}", h / 2.0, h / 2.0), none(), none(), none(), false)
            }
            Some((t, c, wv, ctrl, _)) => {
                let (l, g) = s4draw::wave(&t, &c, &wv, ctrl, w, h);
                (l, none(), g, none(), false)
            }
            None => (none(), none(), none(), none(), true),
        },
        Graphic::Env { attack, decay, release, amount, sustain, .. } => {
            let amt = amount.as_ref().map_or(1.0, |a| signed(v, a));
            let s = sustain.as_ref().map_or(0.0, |s| val(v, s));
            let (l, f, m) = s4draw::env_adsr(val(v, attack), val(v, decay), s, val(v, release), amt, amount.is_some(), w, h);
            (l, f, none(), m, amt.abs() < 0.01)
        }
        Graphic::Filter { on, kind, cutoff, resonance, env } => {
            let lit = is_on(v, on) || find(v, on).is_none();
            let k = chosen(v, kind);
            let l = s4draw::filter(&k, lit, val(v, cutoff), val(v, resonance), w, h);
            let ghost = match env {
                Some(e) if lit && signed(v, e).abs() > 0.02 => s4draw::filter(&k, true, (val(v, cutoff) + signed(v, e) * 0.35).clamp(0.0, 1.0), val(v, resonance), w, h),
                _ => none(),
            };
            let f = s4draw::under(&l, w, h);
            (l, f, ghost, none(), !lit)
        }
        Graphic::Lfo { shape, rate, amount, .. } => {
            let (l, f) = s4draw::lfo(&chosen(v, shape), val(v, rate), val(v, amount), w, h);
            (l, f, none(), none(), val(v, amount) < 0.01)
        }
        Graphic::Pitch { glide, vibrato, vib_rate, vib_depth, vib_delay, .. } => {
            let vib = chosen(v, vibrato).to_lowercase();
            let by_hand = vib.contains("wheel") || vib.contains("touch");
            let on = vib != "off" && !by_hand;
            let (l, g) = s4draw::pitch(val(v, glide), on, val(v, vib_rate), val(v, vib_depth), val(v, vib_delay), w, h);
            (l, none(), if by_hand { g } else { none() }, none(), false)
        }
        Graphic::Arp { on, direction, range, steps, .. } => {
            let oct = chosen(v, range).chars().find(|c| c.is_ascii_digit()).and_then(|c| c.to_digit(10)).unwrap_or(1);
            let n = steps.as_ref().and_then(|s| find(v, s)).map_or(16, |p| p.plain.round() as u32).max(8);
            let l = s4draw::arp(&chosen(v, direction), oct, n, w, h);
            (l.clone(), l, none(), none(), !is_on(v, on))
        }
        Graphic::Out { zone, .. } => {
            let (l, f) = s4draw::keyboard(s4draw::zones(&chosen(v, zone)), w, h);
            (l, f, none(), none(), false)
        }
        Graphic::Drawbars { .. } => {
            let levels = bar_levels(v);
            // The tile shows the bars; the section's display the tone they add up to.
            let (l, f) = if w <= MINI_W { s4draw::drawbars(&levels, w, h) } else { s4draw::registration_wave(&levels, w, h) };
            (l, f, none(), none(), levels.iter().all(|l| *l < 0.5))
        }
        Graphic::Keys { click, sustain, .. } => {
            let c = click.as_ref().map_or(0.0, |c| val(v, c));
            let (l, f, m) = s4draw::keys(c, sustain.as_ref().is_some_and(|s| is_on(v, s)), w, h);
            (l, f, none(), m, false)
        }
        Graphic::Vibrato { on, kind } => {
            let lit = is_on(v, on);
            let (l, g) = s4draw::vibrato(&chosen(v, kind), lit, w, h);
            (l, none(), g, none(), !lit)
        }
        Graphic::Perc { on, third, fast, soft } => {
            let lit = is_on(v, on);
            let (l, tone, f) = s4draw::perc(lit, is_on(v, third), is_on(v, fast), is_on(v, soft), w, h);
            (l, f, tone, none(), !lit)
        }
        Graphic::List { look } if look.as_deref() == Some("keys") => {
            let (l, f) = s4draw::keyboard([true; 4], w, h);
            (l, f, none(), none(), false)
        }
        Graphic::List { .. } => (s4draw::grand(w, h), none(), none(), none(), false),
        Graphic::Touch { touch, .. } => {
            let (l, g) = s4draw::touch(&chosen(v, touch), w, h);
            (l, none(), g, none(), false)
        }
        Graphic::Release { sustain, soft, res } => {
            let on = |f: &Option<String>| f.as_ref().is_some_and(|f| is_on(v, f));
            let (l, f, g, m) = s4draw::release(is_on(v, sustain), on(soft), on(res), w, h);
            (l, f, g, m, false)
        }
        Graphic::Eq { timbre } => {
            let t = chosen(v, timbre);
            let (l, f) = s4draw::eq(&t, w, h);
            (l, f, none(), none(), t.eq_ignore_ascii_case("off"))
        }
        Graphic::Comp { amount } => {
            let n = find(v, amount).map_or(0, |p| p.plain.round().max(0.0) as u32);
            let (l, g) = s4draw::comp(n, w, h);
            (l, none(), g, none(), n == 0)
        }
        Graphic::Level { level, .. } => {
            let x = val(v, level);
            let (l, f) = s4draw::level(x, w, h);
            (l, f, none(), none(), x < 0.01)
        }
        Graphic::Drive { amount, on } => {
            let lit = on.as_ref().is_none_or(|o| is_on(v, o));
            let (l, g) = s4draw::drive(val(v, amount), lit, w, h);
            (l, none(), g, none(), !lit)
        }
        Graphic::Reverb { amount } => {
            let x = val(v, amount);
            let (l, f, g) = s4draw::reverb(x, w, h);
            (l, f, g, none(), x < 0.01)
        }
        Graphic::Rotary { speed, mic, .. } => {
            let sp = chosen(v, speed);
            let close = mic.as_ref().is_some_and(|m| chosen(v, m).to_lowercase().starts_with("close"));
            let (horn, drum) = s4draw::rotary(&sp, close, w, h);
            (horn, none(), drum, none(), sp.to_lowercase().starts_with("stop"))
        }
    }
}

/// A tile's one line: what the section is set to now.
fn tile_value(v: &S4View, g: &Graphic) -> String {
    match g {
        Graphic::Osc { .. } => match osc_names(v) {
            Some((t, ..)) if t.to_lowercase().starts_with("sample") => {
                if v.playing.is_empty() { "Samples".into() } else { v.playing.clone() }
            }
            Some((t, c, wv, ..)) if t.to_lowercase().starts_with("fm") => format!("{t} {} · {wv}", c.split(':').next().unwrap_or("")),
            Some((_, c, wv, ..)) => format!("{c} · {wv}"),
            None => String::new(),
        },
        Graphic::Env { attack, release, amount, dest, .. } => match (amount, dest) {
            (Some(a), Some(d)) => format!("{} → {}", disp(v, a), chosen(v, d)),
            (Some(a), None) => format!("Amount {}", disp(v, a)),
            _ => format!("A {}  R {}", disp(v, attack), disp(v, release)),
        },
        Graphic::Filter { on, kind, cutoff, .. } => {
            if find(v, on).is_some() && !is_on(v, on) { "Off".into() } else { format!("{} · {}", chosen(v, kind), disp(v, cutoff)) }
        }
        Graphic::Lfo { shape, rate, .. } => format!("{} · {}", chosen(v, shape), disp(v, rate)),
        Graphic::Pitch { mode, glide, .. } => format!("{} · Glide {}", chosen(v, mode), disp(v, glide)),
        Graphic::Arp { on, direction, range, .. } => {
            if is_on(v, on) { format!("{} · {}", chosen(v, direction), chosen(v, range)) } else { "Off".into() }
        }
        Graphic::Out { level, zone, .. } => format!("{} · {}", disp(v, level), chosen(v, zone)),
        Graphic::Drawbars { model } => {
            let r = registration(&bar_levels(v));
            match model {
                Some(m) => format!("{} · {r}", chosen(v, m)),
                None => r,
            }
        }
        Graphic::Keys { click, octave, .. } => {
            let mut parts = Vec::new();
            if let Some(o) = octave {
                parts.push(format!("Oct {}", chosen(v, o)));
            }
            if let Some(c) = click {
                parts.push(format!("Click {}", disp(v, c)));
            }
            parts.join(" · ")
        }
        Graphic::Vibrato { on, kind } => if is_on(v, on) { chosen(v, kind) } else { "Off".into() },
        Graphic::Perc { on, third, fast, soft } => {
            if !is_on(v, on) {
                "Off".into()
            } else {
                let mut p = vec![if is_on(v, third) { "3rd" } else { "2nd" }, if is_on(v, fast) { "Fast" } else { "Slow" }];
                if is_on(v, soft) {
                    p.push("Soft");
                }
                p.join(" · ")
            }
        }
        Graphic::List { .. } => if v.playing.is_empty() { "Pick a sound".into() } else { v.playing.clone() },
        Graphic::Touch { touch, octave } => match octave {
            Some(o) => format!("{} · Oct {}", chosen(v, touch), chosen(v, o)),
            None => chosen(v, touch),
        },
        Graphic::Release { sustain, soft, res } => {
            let on = |f: &Option<String>| f.as_ref().is_some_and(|f| is_on(v, f));
            let mut p = Vec::new();
            if is_on(v, sustain) {
                p.push("Sustain");
            }
            if on(soft) {
                p.push("Soft rel.");
            }
            if on(res) {
                p.push("Res");
            }
            if p.is_empty() { "Damped".into() } else { p.join(" · ") }
        }
        Graphic::Eq { timbre } => chosen(v, timbre),
        Graphic::Comp { amount } => {
            let c = chosen(v, amount);
            if c.eq_ignore_ascii_case("off") { "Off".into() } else { format!("Comp {c}") }
        }
        Graphic::Level { level, .. } => disp(v, level),
        Graphic::Drive { amount, on } => match on {
            Some(o) if !is_on(v, o) => "Off".into(),
            _ => format!("Drive {}", disp(v, amount)),
        },
        Graphic::Reverb { amount } => if val(v, amount) < 0.01 { "Dry".into() } else { format!("Reverb {}", disp(v, amount)) },
        Graphic::Rotary { speed, drive, .. } => match drive {
            Some(d) => format!("{} · Drive {}", chosen(v, speed), disp(v, d)),
            None => chosen(v, speed),
        },
    }
}

/// The column a lane-1 tab's wire goes up into: where its destination's choice routes it, else
/// the tab right above it.
fn target_col(v: &S4View, g: Option<&Graphic>, col: i32, cols: &[(String, i32)]) -> i32 {
    let dest = match g {
        Some(Graphic::Env { dest: Some(d), .. }) => Some(chosen(v, d)),
        Some(Graphic::Lfo { dest, .. }) => Some(chosen(v, dest)),
        _ => None,
    };
    dest.and_then(|d| v.panel.routes.iter().find(|(c, _)| c.eq_ignore_ascii_case(&d)))
        .and_then(|(_, tab)| cols.iter().find(|(n, _)| n == tab).map(|(_, c)| *c))
        .unwrap_or(col)
}

/// Lays out a signal-flow panel: the tiles, their wires, and each tab's section.
fn flow(v: &S4View, l: &mut Layout) {
    let tabs: Vec<&rig::panel::Tab> = std::iter::once(&v.panel.first).chain(&v.panel.tabs).collect();
    let lane0: Vec<(String, i32)> = tabs.iter().filter_map(|t| t.at.filter(|a| a[0] == 0).map(|a| (t.name.clone(), a[1]))).collect();
    let mut wires = String::new();
    // The audio path: an arrow between neighbouring tiles of lane 0.
    let mut cols: Vec<i32> = lane0.iter().map(|c| c.1).collect();
    cols.sort();
    for pair in cols.windows(2) {
        let x = pair[0] as f32 * COL_STEP + TILE_W + (COL_STEP - TILE_W) / 2.0;
        let y = TILE_H / 2.0;
        wires.push_str(&format!("M{:.1} {:.1} L{:.1} {:.1} L{:.1} {:.1} ", x - 4.0, y - 8.0, x + 4.0, y, x - 4.0, y + 8.0));
    }
    for t in &tabs {
        let Some([lane, col]) = t.at else { continue };
        let Some(tab) = l.tabs.iter().position(|n| *n == t.name).map(|i| i as i32) else { continue };
        let (line, fill, _, _, dim) = t.graphic.as_ref().map_or_else(Default::default, |g| draw(v, g, MINI_W, MINI_H));
        l.tiles.push(Tile {
            tab,
            name: t.name.clone(),
            value: t.graphic.as_ref().map_or_else(String::new, |g| tile_value(v, g)),
            lane,
            col,
            line,
            fill,
            dim,
        });
        if lane == 1 {
            let to = target_col(v, t.graphic.as_ref(), col, &lane0);
            let (x0, y0, top) = (col as f32 * COL_STEP + TILE_W / 2.0, LANE_STEP, TILE_H);
            let x1 = if to == col { x0 } else { to as f32 * COL_STEP + TILE_W / 2.0 + 44.0 };
            let mid = (top + y0) / 2.0;
            if to == col {
                wires.push_str(&format!("M{x0:.1} {y0:.1} L{x0:.1} {top:.1} "));
            } else {
                wires.push_str(&format!("M{x0:.1} {y0:.1} L{x0:.1} {mid:.1} L{x1:.1} {mid:.1} L{x1:.1} {top:.1} "));
            }
            wires.push_str(&format!("M{:.1} {:.1} L{x1:.1} {top:.1} L{:.1} {:.1} ", x1 - 5.0, top + 6.0, x1 + 5.0, top + 6.0));
        }
        l.sections.push(section(v, t, tab));
    }
    l.wires = wires.trim_end().to_string();
    // The wave keys show their own wave at the control as it stands.
    if let Some((t, c, _, ctrl, _)) = osc_names(v) {
        for w in &mut l.waves {
            w.path = s4draw::wave(&t, &c, &w.label, ctrl, WAVE_W, WAVE_H).0;
        }
    }
}

/// A tab's section: its display and the buttons its items make (numbers are on the Q-Links row).
fn section(v: &S4View, t: &rig::panel::Tab, tab: i32) -> Section {
    let kind = match &t.graphic {
        Some(Graphic::Osc { .. }) => "osc",
        Some(Graphic::Env { .. }) => "env",
        Some(Graphic::Filter { .. }) => "filter",
        Some(Graphic::Lfo { .. }) => "lfo",
        Some(Graphic::Pitch { .. }) => "pitch",
        Some(Graphic::Arp { .. }) => "arp",
        Some(Graphic::Out { .. }) => "out",
        Some(Graphic::Drawbars { .. }) => "drawbars",
        Some(Graphic::Keys { .. }) => "keys",
        Some(Graphic::Vibrato { .. }) => "vibrato",
        Some(Graphic::Perc { .. }) => "perc",
        Some(Graphic::Rotary { .. }) => "rotary",
        Some(Graphic::List { .. }) => "list",
        Some(Graphic::Touch { .. }) => "touch",
        Some(Graphic::Release { .. }) => "release",
        Some(Graphic::Eq { .. }) => "eq",
        Some(Graphic::Comp { .. }) => "comp",
        Some(Graphic::Level { .. }) => "level",
        Some(Graphic::Drive { .. }) => "drive",
        Some(Graphic::Reverb { .. }) => "reverb",
        None => "",
    };
    // Buttons: what the items make, but the oscillator's own (its picker) and the numbers. A
    // switch or a choice of a few the Q-Links row already shows as keys is not shown twice.
    let mut groups = Vec::new();
    // A panel with an oscillator picker shows the type, category and wave there; one without
    // shows them as keys here.
    if kind != "osc" || v.panel.oscillator().is_none() {
        let pages = v.panel.knob_pages(if tab == 0 { "" } else { &t.name });
        let on_row = |f: &str| {
            pages.len() == 1
                && kind != "drawbars"
                && pages[0].iter().any(|n| n == f)
                && find(v, f).is_some_and(|p| p.kind == "bool" || (p.kind == "choice" && p.choices.len() <= 5) || (p.kind == "int" && p.max > p.min && p.max - p.min <= 4.0))
        };
        for item in &t.items {
            if !item.fields().is_empty() && item.fields().iter().all(|f| on_row(f)) {
                continue;
            }
            if let Some(Cell { group: Some(mut g), .. }) = cell(v, item) {
                icons(v, t.graphic.as_ref(), &mut g);
                groups.push(g);
            }
        }
    }
    let fm = osc_names(v).is_some_and(|o| o.0.to_lowercase().starts_with("fm"));
    let (w, h) = match kind {
        // FM: the wave shorter, the operators under it.
        "osc" if fm => (OSC_W, OSC_H),
        "osc" if v.panel.oscillator().is_some() => (OSC_W, DRAW_H),
        "drawbars" => (REG_W, REG_H),
        // No keys left beside it: the display takes the whole width.
        _ if groups.is_empty() => (WIDE_W, DRAW_H),
        _ => (DRAW_W, DRAW_H),
    };
    let (line, fill, ghost, marker, dim) = t.graphic.as_ref().map_or_else(Default::default, |g| draw(v, g, w, h));
    let mut s = Section { tab, kind: kind.into(), title: t.name.clone(), line, fill, ghost, marker, dim, groups, ..Default::default() };
    match &t.graphic {
        Some(Graphic::Osc { .. }) => {
            if let Some((ty, c, wv, _, hint)) = osc_names(v) {
                if ty.to_lowercase().starts_with("fm") {
                    let (ops, wires) = s4draw::fm_diagram(&c, &wv, OSC_W, OPS_H);
                    s.ops = ops;
                    s.wires = wires;
                }
                let hint = if hint.is_empty() || hint.starts_with("none") { "no control on these waves".to_string() } else { hint };
                let sample = ty.to_lowercase().starts_with("sample");
                s.note = if sample { "Pick a sample on the right".into() } else { format!("OSC CTRL · {hint}") };
                s.title = if sample { format!("OSC · {}", v.playing) } else { format!("OSC · {c} · {wv}") };
            }
        }
        Some(Graphic::Filter { cutoff, resonance, env, .. }) => {
            for (f, text) in [(100.0f32, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
                s.marks.push(Mark { x: (f / 20.0).log10() / 3.0 * w, y: h - 18.0, text: text.into() });
            }
            s.marks.push(Mark { x: val(v, cutoff) * w, y: 4.0, text: disp(v, cutoff) });
            s.note = match env {
                Some(e) if !s.ghost.is_empty() => format!("Resonance {} · the faint curve: where the envelope ({}) takes it", disp(v, resonance), disp(v, e)),
                _ => format!("Resonance {}", disp(v, resonance)),
            };
        }
        Some(Graphic::Env { attack, decay, release, amount, dest, sustain }) => {
            s.note = match sustain {
                Some(su) => format!("A {}   D {}   S {}   R {}", disp(v, attack), disp(v, decay), disp(v, su), disp(v, release)),
                None => format!("A {}   D {}   R {}", disp(v, attack), disp(v, decay), disp(v, release)),
            };
            if let Some(a) = amount {
                s.note.push_str(&format!("   ·   amount {}", disp(v, a)));
            }
            if let Some(d) = dest {
                s.note.push_str(&format!("  → {}", chosen(v, d)));
            }
            s.marks.push(Mark { x: s.marker.split_whitespace().next().and_then(|m| m.trim_start_matches('M').parse().ok()).unwrap_or(0.0) + 6.0, y: 4.0, text: "KEY UP".into() });
        }
        Some(Graphic::Lfo { rate, amount, dest, .. }) => {
            s.note = format!("{} · amount {} → {}", disp(v, rate), disp(v, amount), chosen(v, dest));
        }
        Some(Graphic::Pitch { mode, glide, vibrato, vib_delay, .. }) => {
            let vib = chosen(v, vibrato);
            let after = if find(v, vib_delay).is_some() { format!(" after {}", disp(v, vib_delay)) } else { String::new() };
            s.note = format!("{} · glide {} · vibrato {}{after}", chosen(v, mode), disp(v, glide), vib);
            if !s.ghost.is_empty() {
                s.note.push_str(" (faint: by wheel or aftertouch)");
            }
        }
        Some(Graphic::Arp { on, rate, .. }) => {
            s.note = if is_on(v, on) { format!("Rate {} · a C major chord as played", disp(v, rate)) } else { "Off: switch it on to play".into() };
        }
        Some(Graphic::Out { level, pan, zone }) => {
            s.note = match pan {
                Some(p) => format!("Level {} · pan {} · zone {}", disp(v, level), disp(v, p), chosen(v, zone)),
                None => format!("Level {} · zone {}", disp(v, level), chosen(v, zone)),
            };
            for (i, z) in ["LO", "LM", "UM", "UP"].iter().enumerate() {
                s.marks.push(Mark { x: w * i as f32 / 4.0 + 10.0, y: 8.0, text: (*z).into() });
            }
        }
        Some(Graphic::Drawbars { .. }) => {
            s.title = format!("TONE · {}", registration(&bar_levels(v)));
            s.note = "The drawbars' sines added up, two cycles of the 16'".into();
        }
        Some(Graphic::Keys { click, sustain, octave }) => {
            let mut parts = Vec::new();
            if let Some(c) = click {
                parts.push(format!("Click {}", disp(v, c)));
            }
            if let Some(o) = octave {
                parts.push(format!("octave {}", chosen(v, o)));
            }
            if let Some(su) = sustain {
                parts.push(if is_on(v, su) { "rings on after key up".to_string() } else { "stops at key up".to_string() });
            }
            s.note = parts.join(" · ");
            let up = s.marker.split_whitespace().next().and_then(|m| m.trim_start_matches('M').parse().ok()).unwrap_or(0.0);
            s.marks.push(Mark { x: 6.0, y: 4.0, text: "CLICK".into() });
            s.marks.push(Mark { x: up + 6.0, y: 4.0, text: "KEY UP".into() });
        }
        Some(Graphic::Vibrato { on, kind }) => {
            let k = chosen(v, kind);
            s.note = if !is_on(v, on) {
                "Off: the pitch stays put".into()
            } else if k.to_uppercase().starts_with('C') {
                format!("Chorus {k}: the swaying pitch mixed with the straight one (faint)")
            } else {
                format!("Vibrato {k}: the pitch sways, deeper with the number")
            };
        }
        Some(Graphic::Perc { on, third, fast, soft }) => {
            s.note = if is_on(v, on) {
                format!(
                    "{} harmonic · {} decay{}",
                    if is_on(v, third) { "3rd" } else { "2nd" },
                    if is_on(v, fast) { "fast" } else { "slow" },
                    if is_on(v, soft) { " · soft" } else { "" }
                )
            } else {
                "Off".into()
            };
        }
        Some(Graphic::List { .. }) => {
            s.title = v.playing.clone();
            s.line.clear();
        }
        Some(Graphic::Touch { touch, octave }) => {
            s.marks.push(Mark { x: 4.0, y: 2.0, text: "LOUD".into() });
            s.marks.push(Mark { x: w - 60.0, y: h - 18.0, text: "HARD".into() });
            s.note = format!("{} touch: how loud for how hard you strike (faint: the others)", chosen(v, touch));
            if let Some(o) = octave {
                s.note.push_str(&format!(" · octave {}", chosen(v, o)));
            }
        }
        Some(Graphic::Release { sustain, soft, .. }) => {
            let up = s.marker.split_whitespace().next().and_then(|m| m.trim_start_matches('M').parse().ok()).unwrap_or(0.0);
            s.marks.push(Mark { x: up + 6.0, y: 4.0, text: "KEY UP".into() });
            s.note = if is_on(v, sustain) {
                "Sustain: the note rings on after key up".into()
            } else if soft.as_ref().is_some_and(|f| is_on(v, f)) {
                "Soft release: the damper takes longer to stop it".into()
            } else {
                "The damper stops the note at key up".into()
            };
            if !s.ghost.is_empty() {
                s.note.push_str(" · faint: the strings ringing along");
            }
        }
        Some(Graphic::Eq { timbre }) => {
            for (f, text) in [(100.0f32, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
                s.marks.push(Mark { x: (f / 20.0).log10() / 3.0 * w, y: h - 18.0, text: text.into() });
            }
            s.note = format!("{}: a sketch of the tone it shapes, not a measurement", chosen(v, timbre));
        }
        Some(Graphic::Level { level, note }) => {
            s.marks.push(Mark { x: 4.0, y: 2.0, text: disp(v, level) });
            s.note = note.clone().unwrap_or_else(|| "The level this sound leaves at, before the mixer".into());
        }
        Some(Graphic::Drive { amount, on }) => {
            s.note = match on {
                Some(o) if !is_on(v, o) => "Off: the clean wave passes as it is".into(),
                _ => format!("Drive {} · a sine through it, the faint one clean", disp(v, amount)),
            };
        }
        Some(Graphic::Reverb { amount }) => {
            s.marks.push(Mark { x: w * 0.2 + 6.0, y: 4.0, text: "KEY UP".into() });
            s.note = format!("Reverb {} · a note held, then the room ringing on (a sketch)", disp(v, amount));
        }
        Some(Graphic::Comp { amount }) => {
            s.marks.push(Mark { x: 4.0, y: 2.0, text: "OUT".into() });
            s.marks.push(Mark { x: w - 40.0, y: h - 18.0, text: "IN".into() });
            let c = chosen(v, amount);
            s.note = if c.eq_ignore_ascii_case("off") {
                "Off: what you play is what you hear (straight line)".into()
            } else {
                format!("Comp {c}: soft notes lifted, loud ones held back")
            };
        }
        Some(Graphic::Rotary { speed, drive, mic, stop }) => {
            let sp = chosen(v, speed);
            s.marks.push(Mark { x: 4.0, y: 2.0, text: "HORN".into() });
            s.marks.push(Mark { x: 4.0, y: h / 2.0 + 2.0, text: "DRUM".into() });
            let mut parts = vec![sp.clone()];
            if let Some(m) = mic {
                parts.push(format!("{} mic", chosen(v, m).to_lowercase()));
            }
            if let Some(d) = drive {
                parts.push(format!("drive {}", disp(v, d)));
            }
            if let Some(st) = stop {
                if sp.to_lowercase().starts_with("stop") {
                    parts.push(format!("stopped at {}", chosen(v, st).to_lowercase()));
                }
            }
            s.note = parts.join(" · ");
        }
        None => {}
    }
    s
}

/// Pictures on the keys of a filter's types and an LFO's shapes.
fn icons(v: &S4View, g: Option<&Graphic>, group: &mut Group) {
    let param = |f: &str| find(v, f).map_or(-2, |p| p.index);
    match g {
        Some(Graphic::Filter { kind, .. }) if group.options.first().is_some_and(|o| o.param == param(kind)) => {
            for o in &mut group.options {
                o.path = s4draw::filter(&o.label, true, 0.55, 0.45, ICON_W, ICON_H);
            }
        }
        Some(Graphic::Lfo { shape, .. }) if group.options.first().is_some_and(|o| o.param == param(shape)) => {
            for o in &mut group.options {
                o.path = s4draw::lfo(&o.label, 0.17, 1.0, ICON_W, ICON_H).0;
            }
        }
        _ => {}
    }
}

/// The row of Q-Links under a signal-flow section: what the four turn now (`names`, by field),
/// titled as the tab's items title them.
pub fn knob_row(v: &S4View, tab: &str, names: &[String]) -> Vec<Slider> {
    // The tab shown first, then any other that titles the field.
    let mut tabs: Vec<&rig::panel::Tab> = std::iter::once(&v.panel.first).chain(&v.panel.tabs).collect();
    tabs.sort_by_key(|t| !(t.name == tab || (tab.is_empty() && t.name == v.panel.first.name)));
    let title = |f: &str| -> String {
        tabs.iter()
            .find_map(|t| {
                t.items.iter().find_map(|i| match i {
                    Item::One { field, title } | Item::Choice { field, title, .. } | Item::Steps { field, title, .. } | Item::Slider { field, title } | Item::Knob { field, title } if field == f => Some(title.clone()),
                    _ => None,
                })
            })
            .unwrap_or_else(|| f.to_uppercase())
    };
    names
        .iter()
        .enumerate()
        .map(|(i, n)| match find(v, n) {
            Some(p) => qlink(p, title(n), i as i32 + 1),
            None => Slider { param: -1, ..Default::default() },
        })
        .collect()
}


/// Marks what the Q-Links turn now (`params[i]` is Q-Link i+1's parameter index, -1 for none),
/// so the panel can badge it.
pub fn mark_qlinks(l: &mut Layout, params: &[i32]) {
    let q = |param: i32| {
        params
            .iter()
            .position(|&p| p >= 0 && p == param)
            .map_or(0, |i| i as i32 + 1)
    };
    let gq = |g: &Group| {
        g.options
            .iter()
            .map(|o| q(o.param).max(if o.param2 >= 0 { q(o.param2) } else { 0 }))
            .max()
            .unwrap_or(0)
    };
    for s in &mut l.sliders {
        s.q = q(s.param);
    }
    for b in &mut l.bars {
        b.q = q(b.param);
    }
    for g in &mut l.groups {
        g.q = gq(g);
    }
    for c in &mut l.cells {
        if let Some(s) = &mut c.slider {
            s.q = q(s.param);
        }
        if let Some(g) = &mut c.group {
            g.q = gq(g);
        }
    }
}

/// Where the drawbars sit on the 1280x800 screen (src/s4panel.slint: the panel at y 72; on the
/// drawbar page the black insert from y 76 of the panel, nine bars 104 wide every 120 px from
/// x 96, with a 24 px gap after the two sub-harmonic bars as on a tonewheel organ, each slot
/// 460 px from 42 px into the insert; on a signal-flow panel, under the map, nine bars 84 wide
/// every 92 px from x 24 with a 12 px gap, slots 350 px from y 258 of the panel; a 78 px cap).
/// Kept in step with the Slint file by `a_finger_on_a_drawbar_sets_it`.
#[derive(Debug, Clone, Copy)]
pub struct BarGeo {
    pub x: f32,
    pub pitch: f32,
    pub gap: f32,
    pub w: f32,
    pub top: f32,
    pub track: f32,
}
pub const BARS_PAGE: BarGeo = BarGeo { x: 96.0, pitch: 120.0, gap: 24.0, w: 104.0, top: 72.0 + 76.0 + 42.0, track: 460.0 };
pub const BARS_FLOW: BarGeo = BarGeo { x: 24.0, pitch: 92.0, gap: 12.0, w: 84.0, top: 72.0 + 228.0 + 30.0, track: 350.0 };
const CAP: f32 = 78.0;

impl BarGeo {
    /// The geometry the layout draws its bars with.
    pub fn of(l: &Layout) -> BarGeo {
        if l.look == "flow" { BARS_FLOW } else { BARS_PAGE }
    }
    /// The left edge of drawbar i.
    pub fn bar_x(&self, i: usize) -> f32 {
        self.x + i as f32 * self.pitch + if i >= 2 { self.gap } else { 0.0 }
    }
}

/// The drawbar under a finger at (x, y) and the value it pulls it to: (parameter, 0..1).
pub fn drawbar_at(l: &Layout, x: f32, y: f32) -> Option<(i32, f32)> {
    let g = BarGeo::of(l);
    if !(g.top..g.top + g.track).contains(&y) {
        return None;
    }
    let i = (0..l.bars.len()).find(|&i| (g.bar_x(i)..g.bar_x(i) + g.w).contains(&x))?;
    let bar = l.bars.get(i)?;
    let step = (g.track - CAP) / 8.0;
    let plain = ((y - g.top - CAP / 2.0) / step).round().clamp(0.0, 8.0);
    Some((bar.param, plain / 8.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(kind: &str) -> S4View {
        rig::s4demo::view(kind, "A", None)
    }

    #[test]
    fn the_piano_is_a_map_from_touch_to_out_with_the_sounds_in_the_middle() {
        let v = view("piano");
        let l = layout(&v);
        assert_eq!(l.look, "flow");
        let tiles: Vec<(&str, i32, i32)> = l.tiles.iter().map(|t| (t.name.as_str(), t.lane, t.col)).collect();
        assert_eq!(tiles, [("PIANO", 0, 1), ("TOUCH", 0, 0), ("PEDAL", 1, 1), ("TIMBRE", 0, 2), ("DYN COMP", 0, 3), ("OUT", 0, 4)]);
        let value = |n: &str| l.tiles.iter().find(|t| t.name == n).unwrap().value.clone();
        assert_eq!(value("PIANO"), v.playing);
        assert_eq!(value("TOUCH"), "Medium · Oct 0");
        assert_eq!(value("TIMBRE"), "Mid");
        assert_eq!(value("DYN COMP"), "Comp 1");
        let sect = |k: &str| l.sections.iter().find(|s| s.kind == k).unwrap();
        assert!(sect("list").groups.is_empty() && sect("list").line.is_empty(), "the sounds fill the space");
        let timbre = &sect("eq").groups[0];
        assert_eq!(timbre.options.len(), 6);
        assert_eq!(timbre.options.iter().filter(|o| o.on).map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Mid"], "one lit: the current timbre");
        assert_eq!((timbre.options[3].param, timbre.options[3].value), (53, 0.6), "Bright sets Timbre to 3 of 0..5");
        let pedal = sect("release");
        assert!(pedal.groups.is_empty(), "the four switches are on the Q-Links row");
        let row = knob_row(&v, "PEDAL", &v.panel.knob_pages("PEDAL")[0]);
        let sr = row.iter().find(|s| s.title == "String Res" || s.title == "STRING RES").unwrap();
        assert!(sr.switch && sr.step == 1);
        assert!(!pedal.ghost.is_empty(), "the strings ringing along");
        assert!(!sect("touch").ghost.is_empty(), "the other touch curves, faint");
        assert!(!sect("comp").dim);
    }

    #[test]
    fn a_q_link_on_a_switch_or_a_choice_is_drawn_in_steps() {
        let v = view("piano");
        let row = knob_row(&v, "PEDAL", &["Sustain".into(), "Dyn Comp".into(), "Volume".into(), "Octave".into()]);
        assert!(row[0].switch && row[0].steps.is_empty());
        assert_eq!(row[1].steps, ["Off", "1", "2", "3"]);
        assert_eq!(row[1].step, 1);
        assert!(!row[2].switch && row[2].steps.is_empty(), "a level sweeps");
        assert_eq!(row[3].steps.len(), 5);
        let synth = view("synth");
        let oct = knob_row(&synth, "KEYS", &["Octave".into()]);
        assert_eq!(oct[0].steps, ["-3", "-2", "-1", "0", "+1", "+2", "+3"], "a small whole-number range is steps too");
    }

    #[test]
    fn every_tab_of_a_signal_flow_panel_has_a_tile() {
        // A map has no tab row: a tab without a tile (MORE, for a parameter no tab names) could
        // not be opened. The panel files name every parameter the stand-in devices have.
        for kind in ["synth", "organ", "piano"] {
            let l = layout(&view(kind));
            let tiled: Vec<&str> = l.tiles.iter().map(|t| t.name.as_str()).collect();
            for t in &l.tabs {
                assert!(tiled.contains(&t.as_str()), "{kind}: {t} has no tile");
            }
        }
    }

    #[test]
    fn the_organ_has_nine_drawbars_and_vibrato_as_one_row() {
        let l = layout(&view("organ"));
        assert_eq!(
            l.bars
                .iter()
                .map(|b| (b.label.as_str(), b.param, b.plain))
                .collect::<Vec<_>>()[..3],
            [("16'", 5, 8), ("5 1/3", 6, 8), ("8'", 7, 8)]
        );
        assert_eq!(l.bars.len(), 9);
        assert_eq!(l.bars[4].tone, 2, "2 2/3 is a black bar");
        let vib = l
            .cells
            .iter()
            .filter_map(|c| c.group.as_ref())
            .find(|g| g.title.starts_with("VIBRATO"))
            .unwrap();
        assert_eq!(
            vib.options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>(),
            ["Off", "V1", "C1", "V2", "C2", "V3", "C3"]
        );
        assert!(vib.options[6].on, "C3, switched on");
        assert_eq!(
            (
                vib.options[1].param,
                vib.options[1].value,
                vib.options[1].param2,
                vib.options[1].value2
            ),
            (14, 1.0, 15, 0.0),
            "V1 switches vibrato on and sets the type"
        );
        assert!(l
            .cells
            .iter()
            .filter_map(|c| c.group.as_ref())
            .any(|g| g.title == "SPEED" && g.options.iter().any(|o| o.on && o.label == "Fast")));
    }

    #[test]
    fn the_synth_is_a_signal_flow_map_with_a_section_per_tile() {
        let v = view("synth");
        let l = layout(&v);
        assert_eq!(l.look, "flow");
        let at = |n: &str| l.tiles.iter().find(|t| t.name == n).map(|t| (t.lane, t.col));
        // The audio path left to right, what modulates it under it.
        for (i, n) in ["KEYS", "OSC", "FILTER", "AMP", "OUT"].iter().enumerate() {
            assert_eq!(at(n), Some((0, i as i32)), "{n}");
        }
        assert_eq!(at("FILTER ENV"), Some((1, 2)));
        assert_eq!(l.sections.len(), l.tiles.len(), "a section for every tile");
        assert!(l.tiles.iter().all(|t| !t.line.is_empty()), "every tile has its picture");
        assert!(l.sections.iter().all(|s| !s.line.is_empty() && !s.note.is_empty()), "every display draws and says what");
        // Every tile's tab is the tab it opens, and the first is the oscillator.
        for t in &l.tiles {
            assert_eq!(l.tabs[t.tab as usize], t.name);
        }
        assert_eq!(l.tabs[0], "OSC");
        let filter = l.sections.iter().find(|s| s.title == "FILTER").unwrap();
        assert!(filter.groups.iter().any(|g| g.title == "TYPE" && g.options.len() == 6 && g.options.iter().all(|o| !o.path.is_empty())), "filter types carry their curve");
        assert!(filter.groups.iter().all(|g| g.title != "CUTOFF"), "numbers are on the Q-Links row, not as keys");
        // Every parameter but the layer switch is reachable: a key, the picker or a Q-Link page.
        let panel = &v.panel;
        let on_knobs: Vec<String> = l.tabs.iter().flat_map(|t| panel.knob_pages(t)).flatten().collect();
        let keys: Vec<i32> = l
            .sections
            .iter()
            .flat_map(|s| s.groups.iter().flat_map(|g| g.options.iter().flat_map(|o| [o.param, o.param2])))
            .chain(l.chips.iter().chain(&l.osc_cats).chain(&l.waves).map(|o| o.param))
            .collect();
        for p in v.params.iter().filter(|p| p.field != "On") {
            assert!(keys.contains(&p.index) || on_knobs.contains(&p.field), "{} can not be reached", p.field);
        }
    }

    #[test]
    fn a_modulators_wire_goes_where_its_destination_routes_it() {
        let mut v = view("synth");
        let lfo_dest = v.params.iter().position(|p| p.field == "LFO Dest").unwrap();
        // Pitch: up into the oscillator (column 1), past the filter.
        v.params[lfo_dest].plain = 0.0;
        let to_osc = layout(&v).wires;
        v.params[lfo_dest].plain = 1.0; // Filter
        let to_filter = layout(&v).wires;
        assert_ne!(to_osc, to_filter);
        let osc_x = 1.0 * COL_STEP + TILE_W / 2.0 + 44.0;
        assert!(to_osc.contains(&format!("L{osc_x:.1} {TILE_H:.1}")), "{to_osc}");
    }

    #[test]
    fn the_q_links_row_shows_what_the_four_turn_with_the_sections_titles() {
        let v = view("synth");
        let names = v.panel.knob_pages("FILTER ENV")[0].clone();
        let row = knob_row(&v, "FILTER ENV", &names);
        assert_eq!(row.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["ATTACK", "DECAY", "RELEASE", "AMOUNT"]);
        assert_eq!(row.iter().map(|s| s.q).collect::<Vec<_>>(), [1, 2, 3, 4]);
        let row = knob_row(&v, "OSC", &["Osc Ctrl".into(), String::new(), "Nope".into(), "Pitch".into()]);
        assert_eq!((row[1].param, row[2].param), (-1, -1), "nothing on those Q-Links");
        assert_eq!(row[3].title, "PITCH");
    }

    #[test]
    fn unknown_parameters_land_on_a_more_tab() {
        let mut v = view("organ");
        let l = layout(&v);
        assert_eq!(l.tabs, ["DRAWBARS", "KEYS", "PERCUSSION", "VIBRATO", "ROTARY", "OUT"]);
        assert!(l
            .cells
            .iter()
            .any(|c| c.group.as_ref().is_some_and(|g| g.title == "STOPS AT")));
        v.params.push(rig::proto::S4Param {
            index: 500,
            field: "Pan".into(),
            kind: "int".into(),
            min: -64.0,
            max: 63.0,
            ..Default::default()
        });
        let l = layout(&v);
        assert!(
            l.cells
                .iter()
                .any(|c| c.slider.as_ref().is_some_and(|s| s.title == "PAN")),
            "a new parameter shows up without a code change"
        );
        assert_eq!(layout(&view("piano")).tabs, ["PIANO", "TOUCH", "PEDAL", "TIMBRE", "DYN COMP", "OUT"]);
    }

    #[test]
    fn the_organ_is_a_signal_flow_map_from_the_keys_to_the_rotary() {
        let l = layout(&view("organ"));
        assert_eq!(l.look, "flow");
        assert_eq!(l.bars.len(), 9);
        let tiles: Vec<(&str, i32, i32)> = l.tiles.iter().map(|t| (t.name.as_str(), t.lane, t.col)).collect();
        assert_eq!(
            tiles,
            [("DRAWBARS", 0, 1), ("KEYS", 0, 0), ("PERCUSSION", 1, 1), ("VIBRATO", 0, 2), ("ROTARY", 0, 3), ("OUT", 0, 4)]
        );
        let value = |n: &str| l.tiles.iter().find(|t| t.name == n).unwrap().value.clone();
        assert_eq!(value("DRAWBARS"), "B3 · 88 8000 000", "the model and the registration as organists write it");
        assert_eq!(value("PERCUSSION"), "3rd · Slow");
        assert_eq!(value("VIBRATO"), "C3");
        assert!(value("ROTARY").starts_with("Fast"));
        // Percussion joins the tone at the drawbars.
        assert!(l.wires.contains(&format!("M{:.1} {:.1}", COL_STEP + TILE_W / 2.0, LANE_STEP)));
        let sect = |n: &str| l.sections.iter().find(|s| s.title.starts_with(n) || s.kind == n).unwrap();
        let bars = sect("drawbars");
        assert!(bars.title.ends_with("88 8000 000"));
        assert_eq!(bars.groups.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["MODEL"]);
        assert!(!bars.line.is_empty() && !bars.dim);
        assert!(sect("perc").groups.is_empty(), "its four switches are on the Q-Links row, not twice");
        assert!(!sect("perc").ghost.is_empty(), "the harmonic inside its envelope");
        assert!(!sect("vibrato").ghost.is_empty(), "a chorus keeps the straight pitch");
        let rot = sect("rotary");
        assert_eq!(rot.groups.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["STOPS AT"], "Slow/Fast/Stop are keys on the row");
        assert!(rot.marks.iter().any(|m| m.text == "HORN") && rot.marks.iter().any(|m| m.text == "DRUM"));
        let keys = sect("keys");
        assert!(keys.groups.iter().any(|g| g.title == "LEAKAGE"));
        assert!(keys.marks.iter().any(|m| m.text == "KEY UP"));
        assert!(sect("out").note.starts_with("Level"), "no pan on the organ");
    }

    #[test]
    fn the_controls_the_q_links_turn_carry_their_number() {
        let v = view("organ");
        let mut l = layout(&v);
        let idx = |f: &str| {
            v.params
                .iter()
                .find(|p| p.field == f)
                .map_or(-1, |p| p.index)
        };
        mark_qlinks(&mut l, &[idx("16'"), idx("5 1/3'"), idx("8'"), idx("4'")]);
        assert_eq!(
            l.bars.iter().map(|b| b.q).collect::<Vec<_>>(),
            [1, 2, 3, 4, 0, 0, 0, 0, 0]
        );
        mark_qlinks(
            &mut l,
            &[
                idx("Rotary Drive"),
                idx("Rotary Speed"),
                idx("Vib Type"),
                -1,
            ],
        );
        assert!(l.bars.iter().all(|b| b.q == 0));
        let groups = || l.cells.iter().filter_map(|c| c.group.as_ref());
        assert!(groups().any(|g| g.title == "SPEED" && g.q == 2));
        assert!(
            groups().any(|g| g.title.starts_with("VIBRATO") && g.q == 3),
            "the type is part of the vibrato row"
        );
        let row = knob_row(&v, "ROTARY", &["Rotary Drive".into(), "Rotary Speed".into(), "Rotary Mic".into(), "Rotary Stop".into()]);
        assert_eq!(row.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["DRIVE", "SPEED", "MIC", "STOPS AT"]);
    }

    #[test]
    fn a_finger_on_a_drawbar_sets_it() {
        let l = layout(&view("organ"));
        let g = BarGeo::of(&l);
        assert_eq!(l.look, "flow");
        let x = |i: usize| g.bar_x(i) + g.w / 2.0;
        assert_eq!(drawbar_at(&l, x(0), g.top + 20.0), Some((5, 0.0)), "the top of 16' pushes it in");
        assert_eq!(drawbar_at(&l, x(3), g.top + g.track - 20.0), Some((8, 1.0)), "the bottom of 4' pulls it out");
        let mid = g.top + g.track / 2.0;
        assert_eq!(drawbar_at(&l, g.bar_x(1) + g.w + 4.0, mid), None, "between two bars");
        assert_eq!(drawbar_at(&l, g.bar_x(1) + g.w + 10.0, mid), None, "in the gap after the sub-harmonics");
        assert_eq!(drawbar_at(&l, g.x - 6.0, mid), None, "left of the bars");
        assert_eq!(drawbar_at(&l, x(0), g.top - 10.0), None, "above the bars");
        assert!(drawbar_at(&l, x(8), g.top + 100.0).is_some(), "1' is the last");
        assert_eq!(drawbar_at(&l, g.bar_x(8) + g.w + 10.0, mid), None, "the tone display right of 1'");
        // An organ panel without a map keeps the whole drawbar page.
        let mut page = l.clone();
        page.look = "drawbars".into();
        let p = BarGeo::of(&page);
        assert_eq!(drawbar_at(&page, p.bar_x(3) + p.w / 2.0, p.top + p.track - 20.0), Some((8, 1.0)));
    }

    #[test]
    fn the_synth_shows_its_type_categories_and_only_its_categorys_waves() {
        let v = view("synth");
        let l = layout(&v);
        assert_eq!(
            l.chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            ["Analog", "FM-H", "FM-I", "Wave", "Samples"]
        );
        assert!(l.chips[0].on);
        assert!(l.osc_cats[1].on, "category 1 (Sub Osc)");
        assert_eq!(
            l.waves.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
            ["Square Saw", "Pulse Saw", "Sine Saw"]
        );
        assert_eq!(
            l.sliders[0].title, "OSC CTRL · sub-oscillator level",
            "OSC CTRL says what it does here"
        );
    }
}
