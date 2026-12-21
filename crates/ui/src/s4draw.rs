// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The live graphics of a signal-flow device panel (`rig::panel::Graphic`): what a wave, an FM
//! stack, a filter, an envelope, an LFO, a glide with vibrato and an arpeggio look like, as SVG
//! path commands for Slint's `Path` in a box of `w` × `h` (its viewbox). Pure, so it is tested on
//! the Mac. Ours (2026-12-09): the shapes are drawn from the parameters' values, so they move as a
//! Q-Link turns; they are pictures of what the settings do, not a scope of the audio.

use std::f32::consts::TAU;
use std::fmt::Write;

/// Points along a curve: x across the box, y -1..1 (up) mapped into it with a margin.
fn trace(_w: f32, h: f32, pts: impl Iterator<Item = (f32, f32)>) -> String {
    let mut s = String::new();
    let m = 3.0;
    for (i, (x, y)) in pts.enumerate() {
        let py = h / 2.0 - y.clamp(-1.0, 1.0) * (h / 2.0 - m);
        let _ = write!(s, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, x, py);
    }
    s.trim_end().to_string()
}

/// A path of `f(t)` for t over `cycles` cycles across the whole width.
fn periodic(w: f32, h: f32, cycles: f32, f: impl Fn(f32) -> f32) -> String {
    let n = 240;
    trace(w, h, (0..=n).map(|i| {
        let x = i as f32 / n as f32;
        (x * w, f(x * cycles))
    }))
}

/// The same curve closed down to the middle line: a filled area under it.
fn area_to_mid(line: &str, w: f32, h: f32) -> String {
    if line.is_empty() {
        return String::new();
    }
    format!("{line} L{w:.1} {:.1} L0 {:.1} Z", h / 2.0, h / 2.0)
}

fn frac(t: f32) -> f32 {
    t - t.floor()
}

/// A repeatable noise value for step `i`, -1..1.
fn noise(i: u32) -> f32 {
    let mut x = i.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    x ^= x >> 16;
    x = x.wrapping_mul(2_246_822_519);
    x ^= x >> 13;
    (x % 2001) as f32 / 1000.0 - 1.0
}

fn sine(t: f32) -> f32 {
    (TAU * t).sin()
}
fn saw(t: f32) -> f32 {
    1.0 - 2.0 * frac(t)
}
fn tri(t: f32) -> f32 {
    let p = frac(t + 0.25);
    if p < 0.5 { 4.0 * p - 1.0 } else { 3.0 - 4.0 * p }
}
fn pulse(t: f32, width: f32) -> f32 {
    if frac(t) < width { 1.0 } else { -1.0 }
}

/// A sum of harmonics `(n, gain)`, scaled to fit.
fn harmonics(t: f32, hs: &[(f32, f32)]) -> f32 {
    let total: f32 = hs.iter().map(|h| h.1.abs()).sum::<f32>().max(1e-6);
    hs.iter().map(|&(n, g)| g * sine(n * t)).sum::<f32>() / total
}

/// What wave `wave` of category `cat` of oscillator type `ty` looks like at phase `t` (one
/// cycle per unit) with the control at `ctrl` (0..1). Names come from the plugin's `osc` answer;
/// one that is not known draws as a saw.
pub fn wave_at(ty: &str, cat: &str, wave: &str, ctrl: f32, t: f32) -> f32 {
    let c = ctrl.clamp(0.0, 1.0);
    let ty = ty.to_lowercase();
    let cat = cat.to_lowercase();
    let w = wave.to_lowercase();
    if ty.starts_with("fm") {
        return fm_at(&ty, &cat, wave, c, t);
    }
    if ty.starts_with("wave") || ty.starts_with("sample") {
        return table_at(&w, t);
    }
    let base = |name: &str, t: f32| -> f32 {
        match name {
            n if n.contains("sine") => sine(t),
            n if n.contains("tri") => tri(t),
            n if n.contains("square") => pulse(t, 0.5),
            n if n.contains("pulse 33") => pulse(t, 0.33),
            n if n.contains("pulse 10") => pulse(t, 0.10),
            n if n.contains("pulse") => pulse(t, 0.25),
            _ => saw(t),
        }
    };
    match cat.as_str() {
        c0 if c0.starts_with("sub") => {
            // The wave plus an octave below at the control's level.
            let sub = w.split_whitespace().next().unwrap_or("square");
            (saw(t) + c * base(sub, t / 2.0)) / (1.0 + c)
        }
        c0 if c0.starts_with("sync") => {
            // A second oscillator restarted every cycle, higher as the control goes up.
            let ratio = 1.0 + c * 5.0;
            base(&w, frac(t) * ratio)
        }
        c0 if c0 == "shape" => match w.as_str() {
            "square" => pulse(t, 0.5 - c * 0.45),
            "triangle" => {
                // Leaning towards a saw.
                let k = (0.5 - c * 0.48).max(0.02);
                let p = frac(t);
                if p < k { 2.0 * p / k - 1.0 } else { 1.0 - 2.0 * (p - k) / (1.0 - k) }
            }
            "half sine" => {
                let s = sine(t);
                if s > 0.0 { s * 2.0 - 1.0 } else { -1.0 + c * s.abs() }
            }
            "parabolic" => {
                let p = 2.0 * frac(t) - 1.0;
                (1.0 - 2.0 * p * p) * (1.0 - c) + saw(t) * c
            }
            _ => saw(t) * (1.0 - c * 0.5) + sine(2.0 * t) * c * 0.5,
        },
        c0 if c0.starts_with("shape sine") => {
            let target = match w.as_str() {
                "squeeze" => sine(frac(t).powf(1.0 + 3.0 * c)),
                "fold" => (std::f32::consts::PI * (1.0 + 3.0 * c) * sine(t)).sin(),
                "esaw" => harmonics(t, &[(1.0, 1.0), (2.0, 0.5), (3.0, 0.33), (4.0, 0.25)]),
                "esquare" => harmonics(t, &[(1.0, 1.0), (3.0, 0.33), (5.0, 0.2), (7.0, 0.14)]),
                other => base(other, t),
            };
            if w == "squeeze" || w == "fold" { target } else { sine(t) * (1.0 - c) + target * c }
        }
        c0 if c0.starts_with("multi") => {
            let d = 1.0 + c * 0.03;
            let second = match w.as_str() {
                "saw 8ve" | "saw 8ve 8ve+" => saw(2.0 * t * d),
                "saw 5th" | "saw 5th+" | "saw 8ve 5th+" => saw(1.5 * t * d),
                _ => saw(t * d),
            };
            let third = if w.ends_with('+') { saw((if w.contains("5th+") { 3.0 } else { 4.0 }) * t) * 0.6 } else { 0.0 };
            (saw(t) + second + third) / (2.0 + third.abs().min(0.6))
        }
        c0 if c0.starts_with("super") => {
            let shape = |t: f32| if w.contains("square") { pulse(t, 0.5) } else if w.contains("organ") { harmonics(t, &[(1.0, 1.0), (2.0, 0.7), (4.0, 0.5)]) } else { saw(t) };
            let spread = c * 0.08;
            (0..5).map(|k| shape(t * (1.0 + spread * (k as f32 - 2.0) / 2.0) + k as f32 * 0.13)).sum::<f32>() / 3.2
        }
        c0 if c0.starts_with("misc") || w.contains("noise") => match w.as_str() {
            "bell" => harmonics(t, &[(1.0, 1.0), (2.76, 0.5 + 0.5 * c), (5.4, 0.3 * c), (8.9, 0.2 * c)]),
            n if n.starts_with("pink") => smooth_noise(t, 3),
            n if n.starts_with("red") => smooth_noise(t, 9),
            _ => noise((t * 120.0) as u32),
        },
        _ => base(&w, t),
    }
}

fn smooth_noise(t: f32, span: u32) -> f32 {
    let i = (t * 120.0) as u32;
    let s: f32 = (0..span).map(|k| noise(i / span * span + k + i % span)).sum::<f32>() / span as f32;
    (s * 1.8).clamp(-1.0, 1.0)
}

/// A sampled wave by its family, as a sum of harmonics: a sketch of its colour.
fn table_at(w: &str, t: f32) -> f32 {
    let hs: &[(f32, f32)] = match w {
        n if n.contains("bell") || n.contains("bar") || n.contains("tine") || n.contains("marimba") || n.contains("tub") => &[(1.0, 1.0), (2.76, 0.6), (5.4, 0.35), (8.93, 0.2)],
        n if n.contains("flute") => &[(1.0, 1.0), (2.0, 0.25), (3.0, 0.08)],
        n if n.contains("clarinet") => &[(1.0, 1.0), (3.0, 0.6), (5.0, 0.35), (7.0, 0.2)],
        n if n.contains("sax") => &[(1.0, 1.0), (2.0, 0.7), (3.0, 0.55), (4.0, 0.4), (5.0, 0.3)],
        n if n.contains("organ") || n.contains("second") || n.contains("third") || n.contains("smith") || n.contains("blues") || n.contains("gospel") || n.contains("church") => &[(0.5, 0.6), (1.0, 1.0), (2.0, 0.8), (3.0, 0.5), (4.0, 0.4), (8.0, 0.3)],
        _ => &[(1.0, 1.0), (2.0, 0.5), (3.0, 0.33), (4.0, 0.25), (5.0, 0.2)],
    };
    harmonics(t, hs)
}

/// The frequency ratio a modulator plays, from the wave's name: "×2" or "+7 st".
pub fn fm_ratio(wave: &str) -> f32 {
    let w = wave.trim();
    if let Some(r) = w.strip_prefix('×').or_else(|| w.strip_prefix('x')) {
        return r.trim().parse().unwrap_or(1.0);
    }
    if let Some(st) = w.strip_suffix("st") {
        let st: f32 = st.trim().replace('−', "-").replace('+', "").parse().unwrap_or(0.0);
        return 2f32.powf(st / 12.0);
    }
    1.0
}

/// How an FM category stacks its operators: in chains (each a list of ratios, modulator first,
/// the carrier last), summed. Taken from the category's name ("2-op", "3-op chain", "2 pairs",
/// "mid x3"): what it says, nothing more.
pub fn fm_stack(cat: &str, wave: &str) -> Vec<Vec<f32>> {
    let c = cat.to_lowercase();
    let r = fm_ratio(wave);
    if c.contains("pair") {
        return vec![vec![r, 1.0], vec![r, 2.0]];
    }
    if c.contains("3-op") || c.contains("3 op") {
        let mid = if c.contains("x3") || c.contains("×3") { 3.0 } else { r };
        return vec![vec![r, mid, 1.0]];
    }
    vec![vec![r, 1.0]]
}

fn fm_at(_ty: &str, cat: &str, wave: &str, depth: f32, t: f32) -> f32 {
    let stacks = fm_stack(cat, wave);
    let idx = depth * 4.0;
    let n = stacks.len() as f32;
    stacks
        .iter()
        .map(|chain| {
            let mut ph = 0.0;
            for (k, &ratio) in chain.iter().enumerate() {
                let last = k + 1 == chain.len();
                let x = (TAU * ratio * t + ph).sin();
                if last {
                    return x;
                }
                ph = idx * x;
            }
            0.0
        })
        .sum::<f32>()
        / n
}

/// Two cycles of a wave, and its shape with the control at 0 (what the control moves it from).
pub fn wave(ty: &str, cat: &str, w_name: &str, ctrl: f32, w: f32, h: f32) -> (String, String) {
    let cycles = 2.0;
    let line = periodic(w, h, cycles, |t| wave_at(ty, cat, w_name, ctrl, t));
    let ghost = periodic(w, h, cycles, |t| wave_at(ty, cat, w_name, 0.0, t));
    let ghost = if ghost == line { String::new() } else { ghost };
    (line, ghost)
}

/// One FM operator on the display: its box (top-left x, y, side), its label, and whether it is
/// a carrier (heard).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Op {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub label: String,
    pub carrier: bool,
}

/// The operators of an FM stack laid out left to right, chains one above the other, with the
/// wires between them and on to the output at the right.
pub fn fm_diagram(cat: &str, wave: &str, w: f32, h: f32) -> (Vec<Op>, String) {
    let stacks = fm_stack(cat, wave);
    let size = 40.0;
    let gap = 34.0;
    let longest = stacks.iter().map(Vec::len).max().unwrap_or(1) as f32;
    let row_h = h / stacks.len() as f32;
    let out_x = w - 24.0;
    let mut ops = Vec::new();
    let mut wires = String::new();
    for (j, chain) in stacks.iter().enumerate() {
        let y = row_h * j as f32 + (row_h - size) / 2.0;
        let x0 = out_x - 30.0 - longest * size - (longest - 1.0) * gap + (longest - chain.len() as f32) * (size + gap);
        for (k, &ratio) in chain.iter().enumerate() {
            let x = x0 + k as f32 * (size + gap);
            let carrier = k + 1 == chain.len();
            ops.push(Op { x, y, size, label: ratio_label(ratio), carrier });
            let (from, to) = (x + size, if carrier { out_x } else { x + size + gap });
            let _ = write!(wires, "M{:.1} {:.1} L{:.1} {:.1} ", from, y + size / 2.0, to, y + size / 2.0);
            if !carrier {
                // An arrowhead into the next operator.
                let _ = write!(wires, "M{:.1} {:.1} L{:.1} {:.1} L{:.1} {:.1} ", to - 7.0, y + size / 2.0 - 5.0, to, y + size / 2.0, to - 7.0, y + size / 2.0 + 5.0);
            }
        }
        if stacks.len() > 1 {
            let _ = write!(wires, "M{:.1} {:.1} L{:.1} {:.1} ", out_x, y + size / 2.0, out_x, h / 2.0);
        }
    }
    // The output.
    let _ = write!(wires, "M{:.1} {:.1} L{:.1} {:.1} M{:.1} {:.1} L{:.1} {:.1} L{:.1} {:.1}", out_x, h / 2.0, w - 4.0, h / 2.0, w - 11.0, h / 2.0 - 5.0, w - 4.0, h / 2.0, w - 11.0, h / 2.0 + 5.0);
    (ops, wires)
}

fn ratio_label(r: f32) -> String {
    if (r - r.round()).abs() < 0.01 {
        format!("×{}", r.round() as i32)
    } else {
        format!("×{r:.2}").trim_end_matches('0').to_string()
    }
}

/// A filter's response over 20 Hz..20 kHz (x on a log scale): the type by its name (LP12, LP24,
/// LPM, LP+HP, BP, HP), `cutoff` and `resonance` 0..1. 0 dB sits at 40 % from the top; the
/// box shows +18 to -42 dB.
pub fn filter(kind: &str, on: bool, cutoff: f32, resonance: f32, w: f32, h: f32) -> String {
    let n = 160;
    let k = kind.to_uppercase();
    let q = 0.6 + resonance.clamp(0.0, 1.0).powf(1.5) * 11.0;
    let xc = cutoff.clamp(0.0, 1.0);
    let lp2 = |r: f32, q: f32| 1.0 / ((1.0 - r * r).powi(2) + (r / q).powi(2)).sqrt();
    let hp2 = |r: f32, q: f32| r * r * lp2(r, q);
    let bp2 = |r: f32, q: f32| (r / q) * lp2(r, q);
    let mut s = String::new();
    for i in 0..=n {
        let x = i as f32 / n as f32;
        let r = 10f32.powf((x - xc) * 3.0);
        let mag = if !on {
            1.0
        } else if k.contains("LP+HP") {
            lp2(r, q) * hp2(r * 4.0, 0.7)
        } else if k.starts_with("LP24") {
            lp2(r, q) * lp2(r, 0.7)
        } else if k.starts_with("LPM") {
            lp2(r, q * 0.7) * lp2(r, 0.6)
        } else if k.starts_with("LP") {
            lp2(r, q)
        } else if k.starts_with("BP") {
            bp2(r, q)
        } else if k.starts_with("HP") {
            hp2(r, q)
        } else {
            lp2(r, q)
        };
        let db = (20.0 * mag.max(1e-6).log10()).clamp(-42.0, 18.0);
        let y = h * (0.4 - db / 60.0 * 1.0);
        let _ = write!(s, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, x * w, y.clamp(1.0, h - 1.0));
    }
    s.trim_end().to_string()
}

/// The area under a filter curve, down to the bottom of the box.
pub fn under(line: &str, w: f32, h: f32) -> String {
    if line.is_empty() {
        return String::new();
    }
    format!("{line} L{w:.1} {h:.1} L0 {h:.1} Z")
}

/// An attack-decay-release envelope (values 0..1 as their knobs stand; a decay at its top holds).
/// The key goes up at a fixed point. `amount` (-1..1) scales it and turns it over around a middle
/// zero line when `bipolar`; a plain one (an amp envelope) stands on the bottom at amount 1.
/// Returns the curve, its area to the zero line, and the key-up marker.
pub fn env(a: f32, d: f32, r: f32, amount: f32, bipolar: bool, w: f32, h: f32) -> (String, String, String) {
    env_adsr(a, d, 0.0, r, amount, bipolar, w, h)
}

/// `env` with a sustain level (0..1) the decay falls to and holds while the key is down.
#[allow(clippy::too_many_arguments)]
pub fn env_adsr(a: f32, d: f32, s: f32, r: f32, amount: f32, bipolar: bool, w: f32, h: f32) -> (String, String, String) {
    let s = s.clamp(0.0, 1.0);
    let zero = if bipolar { h / 2.0 } else { h - 3.0 };
    let span = if bipolar { h / 2.0 - 3.0 } else { h - 6.0 };
    let la = (a.clamp(0.0, 1.0) * 0.30 * w).max(1.5);
    let up = (la + 0.22 * w).max(0.55 * w);
    let hold = d >= 0.995;
    let ld = (d.clamp(0.0, 1.0) * 0.55 * w).max(1.0);
    let lr = (r.clamp(0.0, 1.0) * 0.40 * w).max(1.5);
    let level = |x: f32| -> f32 {
        if x <= la {
            x / la
        } else if hold {
            1.0
        } else {
            s + (1.0 - s) * (-3.0 * (x - la) / ld).exp()
        }
    };
    let at_up = level(up);
    let mut pts = Vec::new();
    let n = 120;
    for i in 0..=n {
        let x = up * i as f32 / n as f32;
        pts.push((x, level(x)));
    }
    let n = 60;
    for i in 1..=n {
        let x = lr * i as f32 / n as f32;
        pts.push((up + x, at_up * (-4.0 * x / lr).exp()));
    }
    pts.push((up + lr, 0.0));
    if up + lr < w {
        pts.push((w, 0.0));
    }
    let mut s = String::new();
    for (i, (x, l)) in pts.iter().enumerate() {
        let y = zero - l * amount.clamp(-1.0, 1.0) * span;
        let _ = write!(s, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, x.min(w), y);
    }
    let line = s.trim_end().to_string();
    let fill = format!("{line} L0 {zero:.1} Z");
    let marker = format!("M{up:.1} 2 L{up:.1} {:.1}", h - 2.0);
    (line, fill, marker)
}

/// An LFO: its shape by name (Triangle, Saw, Inv Saw, Square, S/H), more cycles as `rate` goes
/// up and taller as `amount` does (0..1). Returns the wave and its area to the middle line.
pub fn lfo(shape: &str, rate: f32, amount: f32, w: f32, h: f32) -> (String, String) {
    let cycles = 1.0 + rate.clamp(0.0, 1.0) * 6.0;
    let amp = 0.12 + 0.88 * amount.clamp(0.0, 1.0);
    let s = shape.to_lowercase();
    let line = if s.starts_with("s/h") || s.contains("sample") {
        // Steps: eight a cycle, held, as many as the rate gives.
        let steps = (cycles * 4.0).round().max(2.0) as u32;
        let mut p = String::new();
        let mut y_prev = None;
        for i in 0..steps {
            let x0 = w * i as f32 / steps as f32;
            let x1 = w * (i + 1) as f32 / steps as f32;
            let y = h / 2.0 - noise(i + 7) * amp * (h / 2.0 - 3.0);
            match y_prev {
                None => {
                    let _ = write!(p, "M{x0:.1} {y:.1} ");
                }
                Some(_) => {
                    let _ = write!(p, "L{x0:.1} {y:.1} ");
                }
            }
            let _ = write!(p, "L{x1:.1} {y:.1} ");
            y_prev = Some(y);
        }
        p.trim_end().to_string()
    } else {
        let f = |t: f32| -> f32 {
            amp * match s.as_str() {
                "saw" => -saw(t),
                "inv saw" => saw(t),
                "square" => pulse(t, 0.5),
                "sine" => sine(t),
                _ => tri(t - 0.25),
            }
        };
        periodic(w, h, cycles, f)
    };
    let fill = area_to_mid(&line, w, h);
    (line, fill)
}

/// Pitch over time: a held note, a glide (0..1) up to the next, then the vibrato (rate, depth
/// 0..1) after its delay (0..1). `vibrato` false: the line stays flat after the glide; `ghost`
/// draws the vibrato the wheel or aftertouch would bring in. Returns the line and the ghost.
pub fn pitch(glide: f32, vibrato: bool, rate: f32, depth: f32, delay: f32, w: f32, h: f32) -> (String, String) {
    let low = h * 0.78;
    let high = h * 0.32;
    let x1 = w * 0.18;
    let lg = glide.clamp(0.0, 1.0) * w * 0.32;
    let x2 = x1 + lg.max(1.0);
    let vx = x2 + delay.clamp(0.0, 1.0) * w * 0.3;
    let cycles_per_px = (1.5 + rate.clamp(0.0, 1.0) * 10.0) / w;
    let amp = depth.clamp(0.0, 1.0) * h * 0.16 + 1.0;
    let mut base = format!("M0 {low:.1} L{x1:.1} {low:.1} ");
    // The glide as an ease from one note to the other.
    for i in 1..=24 {
        let f = i as f32 / 24.0;
        let e = 1.0 - (1.0 - f).powi(2);
        let _ = write!(base, "L{:.1} {:.1} ", x1 + lg * f, low + (high - low) * e);
    }
    let _ = write!(base, "L{vx:.1} {high:.1} ");
    let wobble = |out: &mut String| {
        let n = 160;
        for i in 1..=n {
            let x = vx + (w - vx) * i as f32 / n as f32;
            let fade = ((x - vx) / (w * 0.12)).min(1.0);
            let y = high - (TAU * (x - vx) * cycles_per_px).sin() * amp * fade;
            let _ = write!(out, "L{x:.1} {y:.1} ");
        }
    };
    let mut line = base.clone();
    let mut ghost = String::new();
    if vibrato {
        wobble(&mut line);
    } else {
        let _ = write!(line, "L{w:.1} {high:.1}");
        ghost = format!("M{vx:.1} {high:.1} ");
        wobble(&mut ghost);
    }
    (line.trim_end().to_string(), ghost.trim_end().to_string())
}

/// The notes an arpeggiator plays from a three-note chord over `octaves`, in its direction (Up,
/// Down, Up/Down, Random), one bar per step: `steps` of them. Returns the bars as one path.
pub fn arp(direction: &str, octaves: u32, steps: u32, w: f32, h: f32) -> String {
    let octaves = octaves.clamp(1, 4);
    let notes: Vec<u32> = (0..octaves).flat_map(|o| [0, 4, 7].map(|n| o * 12 + n)).collect();
    let d = direction.to_lowercase();
    let order: Vec<u32> = if d.starts_with("down") {
        notes.iter().rev().cloned().collect()
    } else if d.contains("up/down") || d.contains("up-down") {
        let mut v = notes.clone();
        v.extend(notes.iter().rev().skip(1).take(notes.len().saturating_sub(2)));
        v
    } else if d.starts_with("rand") {
        (0..notes.len() as u32 * 2).map(|i| notes[((noise(i + 3) + 1.0) * 0.5 * (notes.len() as f32 - 0.01)) as usize]).collect()
    } else {
        notes.clone()
    };
    let steps = steps.clamp(2, 32);
    let top = (octaves * 12) as f32;
    let bw = w / steps as f32;
    let mut s = String::new();
    for i in 0..steps {
        let n = order[i as usize % order.len()] as f32;
        let y = h - 6.0 - n / top * (h - 16.0);
        let x = i as f32 * bw + bw * 0.15;
        let _ = write!(s, "M{x:.1} {y:.1} L{:.1} {y:.1} L{:.1} {:.1} L{x:.1} {:.1} Z ", x + bw * 0.7, x + bw * 0.7, y + 6.0, y + 6.0);
    }
    s.trim_end().to_string()
}

/// The four zones of the keyboard (LO, LM, UM, UP) a zone setting covers: "LM-UM", "ALL", "UP";
/// none for EXT (an external keyboard).
pub fn zones(zone: &str) -> [bool; 4] {
    let names = ["LO", "LM", "UM", "UP"];
    let z = zone.to_uppercase();
    if z.starts_with("ALL") {
        return [true; 4];
    }
    let z = z.split_whitespace().next().unwrap_or("");
    let mut parts = z.split('-').filter_map(|p| names.iter().position(|n| *n == p));
    let Some(a) = parts.next() else { return [false; 4] };
    let b = parts.next().unwrap_or(a);
    let mut out = [false; 4];
    for (i, o) in out.iter_mut().enumerate() {
        *o = i >= a.min(b) && i <= a.max(b);
    }
    out
}

/// A keyboard in four zones: the outline of every zone, and the zones played filled.
pub fn keyboard(on: [bool; 4], w: f32, h: f32) -> (String, String) {
    let zw = w / 4.0;
    let mut line = String::new();
    let mut fill = String::new();
    for (i, lit) in on.iter().enumerate() {
        let x = i as f32 * zw + 2.0;
        let r = format!("M{x:.1} 2 L{:.1} 2 L{:.1} {:.1} L{x:.1} {:.1} Z ", x + zw - 4.0, x + zw - 4.0, h - 2.0, h - 2.0);
        line.push_str(&r);
        if *lit {
            fill.push_str(&r);
        }
        // Its white keys, from the bottom up to where the black keys end.
        for k in 1..7 {
            let kx = x + (zw - 4.0) * k as f32 / 7.0;
            let _ = write!(line, "M{kx:.1} {:.1} L{kx:.1} {:.1} ", h * 0.45, h - 2.0);
        }
    }
    (line.trim_end().to_string(), fill.trim_end().to_string())
}

/// The footages of the nine drawbars as harmonics of the 16' (16' = 1): 16', 5 1/3', 8', 4',
/// 2 2/3', 2', 1 3/5', 1 1/3', 1'.
pub const FOOTAGE: [f32; 9] = [1.0, 3.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 16.0];

/// A drawbar's level 0..8 as an amplitude: each step about 3 dB, 0 silent.
fn bar_amp(level: f32) -> f32 {
    if level < 0.5 { 0.0 } else { 10f32.powf(-(8.0 - level.clamp(0.0, 8.0)) * 3.0 / 20.0) }
}

/// Nine drawbars (levels 0..8) as bars hanging from the top, the way they are pulled out:
/// the outlines and the filled part.
pub fn drawbars(levels: &[f32], w: f32, h: f32) -> (String, String) {
    let n = levels.len().max(1) as f32;
    let bw = w / n;
    let mut line = String::new();
    let mut fill = String::new();
    for (i, l) in levels.iter().enumerate() {
        let x0 = i as f32 * bw + bw * 0.18;
        let x1 = (i + 1) as f32 * bw - bw * 0.18;
        let y1 = 2.0 + (h - 4.0) * (l.clamp(0.0, 8.0) / 8.0);
        // Each bar's slot: a short stub under the rail; the bar itself as far as it is pulled.
        let _ = write!(line, "M{x0:.1} 2 L{x1:.1} 2 ");
        if *l >= 0.5 {
            let _ = write!(fill, "M{x0:.1} 2 L{x1:.1} 2 L{x1:.1} {y1:.1} L{x0:.1} {y1:.1} Z ");
        }
    }
    (line.trim_end().to_string(), fill.trim_end().to_string())
}

/// The tone the drawbars add up to: sines at their footages, two cycles of the 16'. Drawn from
/// the levels (a tonewheel sum), not a scope of the audio. Returns the wave and its area.
pub fn registration_wave(levels: &[f32], w: f32, h: f32) -> (String, String) {
    let parts: Vec<(f32, f32)> = levels.iter().zip(FOOTAGE).map(|(l, f)| (f, bar_amp(*l))).filter(|p| p.1 > 0.0).collect();
    let n = 480;
    let ys: Vec<f32> = (0..=n).map(|i| {
        let t = 2.0 * i as f32 / n as f32;
        parts.iter().map(|(f, a)| a * (TAU * f * t).sin()).sum()
    }).collect();
    let peak = ys.iter().fold(0.0f32, |m, y| m.max(y.abs()));
    let scale = if peak > 0.0 { 0.92 / peak } else { 0.0 };
    let line = trace(w, h, ys.iter().enumerate().map(|(i, y)| (w * i as f32 / n as f32, y * scale)));
    let fill = area_to_mid(&line, w, h);
    (line, fill)
}

/// A held note on organ keys: the tone starts at once with a click on top (`click` 0..1), holds,
/// and after key up stops dead or rings on (`sustain`). Returns the level line, its area and
/// the key-up marker.
pub fn keys(click: f32, sustain: bool, w: f32, h: f32) -> (String, String, String) {
    let base = h - 3.0;
    let level = h * 0.42;
    let (on, off) = (w * 0.08, w * 0.62);
    let mut s = format!("M0 {base:.1} L{on:.1} {base:.1} ");
    // The click: a few sharp spikes over the first moment, as tall as the click is loud.
    let c = click.clamp(0.0, 1.0);
    if c > 0.01 {
        for k in 0..6 {
            let x = on + k as f32 * w * 0.006;
            let tall = level - (h * 0.40) * c * (1.0 - k as f32 / 6.0) * if k % 2 == 0 { 1.0 } else { 0.45 };
            let _ = write!(s, "L{x:.1} {tall:.1} ");
        }
    }
    let _ = write!(s, "L{:.1} {level:.1} L{off:.1} {level:.1} ", on + w * 0.04);
    if sustain {
        let lr = w * 0.30;
        for i in 1..=40 {
            let x = lr * i as f32 / 40.0;
            let _ = write!(s, "L{:.1} {:.1} ", off + x, base - (base - level) * (-3.5 * x / lr).exp());
        }
        let _ = write!(s, "L{w:.1} {base:.1}");
    } else {
        let _ = write!(s, "L{off:.1} {base:.1} L{w:.1} {base:.1}");
    }
    let line = s.trim_end().to_string();
    let fill = format!("{line} L0 {base:.1} Z");
    let marker = format!("M{off:.1} 2 L{off:.1} {:.1}", h - 2.0);
    (line, fill, marker)
}

/// Percussion: a harmonic (2nd, or 3rd with `third`) that strikes and dies away, quickly with
/// `fast`, from half as high with `soft`. Returns the envelope, the tone inside it and its area.
pub fn perc(on: bool, third: bool, fast: bool, soft: bool, w: f32, h: f32) -> (String, String, String) {
    let base = h - 3.0;
    if !on {
        let flat = format!("M0 {base:.1} L{w:.1} {base:.1}");
        return (flat, String::new(), String::new());
    }
    let peak = if soft { 0.5 } else { 1.0 };
    let tau = if fast { 0.12 } else { 0.32 };
    let start = w * 0.06;
    let env = |x: f32| if x < start { 0.0 } else { peak * (-(x - start) / (tau * w)).exp() };
    let n = 240;
    let mut line = String::new();
    let mut tone = String::new();
    let cycles = if third { 24.0 } else { 16.0 };
    for i in 0..=n {
        let x = w * i as f32 / n as f32;
        let e = env(x);
        let _ = write!(line, "{}{x:.1} {:.1} ", if i == 0 { "M" } else { "L" }, base - e * (h - 6.0));
        let mid = base - e * (h - 6.0) / 2.0;
        let y = mid - (TAU * cycles * x / w).sin() * e * (h - 6.0) / 2.0;
        let _ = write!(tone, "{}{x:.1} {y:.1} ", if i == 0 { "M" } else { "L" });
    }
    let line = line.trim_end().to_string();
    let fill = format!("{line} L{w:.1} {base:.1} L0 {base:.1} Z");
    (line, tone.trim_end().to_string(), fill)
}

/// A scanner vibrato (V1..V3) or chorus (C1..C3): the pitch swaying, deeper with the number;
/// a chorus also keeps the straight pitch (returned second). Off: the straight line.
pub fn vibrato(kind: &str, on: bool, w: f32, h: f32) -> (String, String) {
    let mid = format!("M0 {:.1} L{w:.1} {:.1}", h / 2.0, h / 2.0);
    if !on {
        return (mid, String::new());
    }
    let k = kind.to_uppercase();
    let depth = k.chars().find(|c| c.is_ascii_digit()).and_then(|c| c.to_digit(10)).unwrap_or(1) as f32 / 3.0;
    let line = periodic(w, h, 6.0, |t| 0.85 * depth * sine(t));
    (line, if k.starts_with('C') { mid } else { String::new() })
}

/// A rotary speaker's horn (top half) and drum (bottom half) as the level each sends the mic
/// over time: fast or slow, still when stopped; deeper with a close mic. Returns horn, drum.
pub fn rotary(speed: &str, close: bool, w: f32, h: f32) -> (String, String) {
    let s = speed.to_lowercase();
    let (horn, drum) = if s.starts_with("fast") {
        (13.0, 11.0)
    } else if s.starts_with("stop") {
        (0.0, 0.0)
    } else {
        (1.6, 1.2)
    };
    let depth = if close { 0.85 } else { 0.5 };
    let half = h / 2.0;
    let lane = |cycles: f32, top: f32| -> String {
        let n = 360;
        let mut p = String::new();
        for i in 0..=n {
            let x = w * i as f32 / n as f32;
            let y = top + half / 2.0 - (TAU * cycles * i as f32 / n as f32).sin() * depth * (half / 2.0 - 3.0);
            let _ = write!(p, "{}{x:.1} {y:.1} ", if i == 0 { "M" } else { "L" });
        }
        p.trim_end().to_string()
    };
    (lane(horn, 0.0), lane(drum, half))
}

/// A grand piano from above, its keys at the bottom: the sound list's tile.
pub fn grand(w: f32, h: f32) -> String {
    let (l, r, t, b) = (w * 0.22, w * 0.78, 3.0, h - 3.0);
    let kb = b - h * 0.22;
    let mut s = format!("M{l:.1} {b:.1} L{l:.1} {t:.1} L{:.1} {t:.1} ", l + (r - l) * 0.35);
    // The bentside: a curve from the tail out to the keyboard's right end.
    for i in 1..=24 {
        let a = i as f32 / 24.0;
        let x = l + (r - l) * (0.35 + 0.65 * (a * std::f32::consts::FRAC_PI_2).sin());
        let y = t + (kb - t) * a * a;
        let _ = write!(s, "L{x:.1} {y:.1} ");
    }
    let _ = write!(s, "L{r:.1} {b:.1} Z M{l:.1} {kb:.1} L{r:.1} {kb:.1} ");
    for k in 1..8 {
        let x = l + (r - l) * k as f32 / 8.0;
        let _ = write!(s, "M{x:.1} {kb:.1} L{x:.1} {b:.1} ");
    }
    s.trim_end().to_string()
}

/// A touch curve: how loud (up) for how hard a key is struck (across). Heavy needs a harder
/// strike, Light less. Returns the chosen curve and the other two, faint.
pub fn touch(name: &str, w: f32, h: f32) -> (String, String) {
    let exp = |n: &str| {
        let n = n.to_lowercase();
        if n.contains("heavy") { 1.9 } else if n.contains("light") { 0.55 } else { 1.0 }
    };
    let curve = |e: f32| -> String {
        let n = 80;
        let mut p = String::new();
        for i in 0..=n {
            let x = i as f32 / n as f32;
            let _ = write!(p, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, 3.0 + x * (w - 6.0), h - 3.0 - x.powf(e) * (h - 6.0));
        }
        p.trim_end().to_string()
    };
    let mine = exp(name);
    let others: Vec<String> = [1.9f32, 1.0, 0.55].iter().filter(|e| (**e - mine).abs() > 0.01).map(|e| curve(*e)).collect();
    (curve(mine), others.join(" "))
}

/// A struck note: it dies away while held, and at key up (the marker) the damper stops it,
/// slower with `soft`, not at all with `sustain`. With `res`, the strings ringing along (faint).
/// Returns the level line, its area, the faint ring and the key-up marker.
pub fn release(sustain: bool, soft: bool, res: bool, w: f32, h: f32) -> (String, String, String, String) {
    let base = h - 3.0;
    let span = h - 6.0;
    let (on, off) = (w * 0.05, w * 0.55);
    let held = |x: f32| (-(x - on) / (w * 0.55)).exp();
    let damp = if sustain { None } else if soft { Some(w * 0.10) } else { Some(w * 0.025) };
    let level = |x: f32| -> f32 {
        if x < on {
            0.0
        } else if x <= off {
            held(x)
        } else {
            match damp {
                None => held(x),
                Some(d) => held(off) * (-(x - off) / d).exp(),
            }
        }
    };
    let n = 300;
    let mut line = String::new();
    let mut ring = String::new();
    for i in 0..=n {
        let x = w * i as f32 / n as f32;
        // The attack: straight up at the strike.
        let l = if (x - on).abs() < w / n as f32 { 1.0 } else { level(x) };
        let _ = write!(line, "{}{x:.1} {:.1} ", if i == 0 { "M" } else { "L" }, base - l * span);
        if res && x >= on {
            let r = 0.18 * (-(x - on) / (w * 0.9)).exp();
            let _ = write!(ring, "{}{x:.1} {:.1} ", if ring.is_empty() { "M" } else { "L" }, base - r * span);
        }
    }
    let line = line.trim_end().to_string();
    let fill = format!("{line} L{w:.1} {base:.1} L0 {base:.1} Z");
    let marker = format!("M{off:.1} 2 L{off:.1} {:.1}", h - 2.0);
    (line, fill, ring.trim_end().to_string(), marker)
}

/// A tone setting as a frequency curve (20 Hz..20 kHz across, ±12 dB up and down): Soft takes
/// the top off, Mid lifts the middle, Bright the top, Dyno 1 and 2 the bell of an electric
/// piano's tines and some low end. A sketch of what each does, not a measurement.
pub fn eq(timbre: &str, w: f32, h: f32) -> (String, String) {
    let t = timbre.to_lowercase();
    // (kind, centre Hz, dB): 0 bell, 1 low shelf, 2 high shelf.
    let bands: Vec<(u8, f32, f32)> = if t.starts_with("soft") {
        vec![(2, 2500.0, -7.0)]
    } else if t.starts_with("mid") {
        vec![(0, 1000.0, 5.0)]
    } else if t.starts_with("bright") {
        vec![(2, 3000.0, 7.0)]
    } else if t.starts_with("dyno") {
        let k = if t.contains('2') { 1.5 } else { 1.0 };
        vec![(1, 120.0, 3.0 * k), (0, 3500.0, 6.0 * k)]
    } else {
        vec![]
    };
    let db = |f: f32| -> f32 {
        bands
            .iter()
            .map(|&(kind, c, g)| {
                let o = (f / c).log2();
                match kind {
                    0 => g * (-o * o / 1.2).exp(),
                    1 => g / (1.0 + (o * 2.0).exp()),
                    _ => g / (1.0 + (-o * 2.0).exp()),
                }
            })
            .sum()
    };
    let n = 200;
    let line = trace(w, h, (0..=n).map(|i| {
        let x = i as f32 / n as f32;
        let f = 20.0 * 1000f32.powf(x);
        (x * w, db(f) / 12.0)
    }));
    let fill = area_to_mid(&line, w, h);
    (line, fill)
}

/// A compressor's curve: the level out (up) for the level in (across). Off is the straight line;
/// 1..3 flatten what is above the knee more and more. Returns the curve and the straight line.
pub fn comp(amount: u32, w: f32, h: f32) -> (String, String) {
    let ratio = [1.0, 2.0, 4.0, 8.0][amount.min(3) as usize];
    let knee = 0.45;
    let out = |x: f32| if x <= knee { x } else { knee + (x - knee) / ratio };
    // Made up to the same top as the straight line, the way a compressor's gain does.
    let gain = 1.0 / out(1.0);
    let n = 100;
    let pts = |f: &dyn Fn(f32) -> f32| -> String {
        let mut p = String::new();
        for i in 0..=n {
            let x = i as f32 / n as f32;
            let _ = write!(p, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, 3.0 + x * (w - 6.0), h - 3.0 - f(x).min(1.0) * (h - 6.0));
        }
        p.trim_end().to_string()
    };
    (pts(&|x| out(x) * gain.min(1.0 + 0.5 * amount as f32)), pts(&|x| x))
}

/// A level as a bar: a thin track across, filled to `x` (0..1). Returns the track to the fill's
/// end and the fill.
pub fn level(x: f32, w: f32, h: f32) -> (String, String) {
    let (l, r) = (3.0, w - 3.0);
    let end = l + x.clamp(0.0, 1.0) * (r - l);
    let (top, bottom) = (h * 0.3, h * 0.7);
    let line = format!("M{l:.1} {:.1} L{end:.1} {:.1}", h / 2.0, h / 2.0);
    let fill = format!("M{l:.1} {top:.1} L{end:.1} {top:.1} L{end:.1} {bottom:.1} L{l:.1} {bottom:.1} Z");
    (line, fill)
}

/// An overdrive: two cycles of a sine through a soft clipper that bends harder as `amount`
/// (0..1) rises, around the middle line; off leaves it clean. Returns the driven wave and the
/// clean one (faint).
pub fn drive(amount: f32, on: bool, w: f32, h: f32) -> (String, String) {
    let k = if on { 0.5 + 5.0 * amount.clamp(0.0, 1.0).powf(1.4) } else { 0.0 };
    let shape = |x: f32| if k < 0.01 { x } else { (k * x).tanh() / k.tanh() };
    let n = 160;
    let wave = |f: &dyn Fn(f32) -> f32| -> String {
        let mut p = String::new();
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let y = f((t * std::f32::consts::TAU * 2.0).sin()) * 0.8;
            let _ = write!(p, "{}{:.1} {:.1} ", if i == 0 { "M" } else { "L" }, 3.0 + t * (w - 6.0), h / 2.0 - y * (h / 2.0 - 3.0));
        }
        p.trim_end().to_string()
    };
    (wave(&shape), if k < 0.01 { String::new() } else { wave(&|x| x) })
}

/// A struck note and the reverb after it: the note held for the first fifth, then the room
/// ringing on, louder and longer as `amount` (0..1) rises. Returns the tail's outline, its area,
/// and the dry note (faint), which stops at key up.
pub fn reverb(amount: f32, w: f32, h: f32) -> (String, String, String) {
    let a = amount.clamp(0.0, 1.0);
    let (x0, top, floor) = (3.0, 6.0, h - 3.0);
    let span = w - 6.0;
    let up = x0 + span * 0.2;
    let level = 0.15 + 0.6 * a;
    let length = 0.08 + 0.72 * a; // of the width after key up
    let n = 120;
    let mut line = format!("M{x0:.1} {floor:.1} L{x0:.1} {:.1} L{up:.1} {:.1} ", floor - level * (floor - top), floor - level * (floor - top));
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let x = up + t * (w - 3.0 - up);
        let y = level * (-(t / length.max(0.01)) * 4.0).exp();
        let _ = write!(line, "L{x:.1} {:.1} ", floor - y * (floor - top));
    }
    let line = line.trim_end().to_string();
    let fill = format!("{line} L{:.1} {floor:.1} Z", w - 3.0);
    let dry = format!("M{x0:.1} {floor:.1} L{x0:.1} {top:.1} L{up:.1} {top:.1} L{:.1} {floor:.1}", up + 4.0);
    (line, fill, dry)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every coordinate in a path.
    fn coords(p: &str) -> Vec<(f32, f32)> {
        let nums: Vec<f32> = p
            .split(|c: char| c.is_ascii_alphabetic() || c == ' ')
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().unwrap())
            .collect();
        nums.chunks(2).map(|c| (c[0], c[1])).collect()
    }

    fn inside(p: &str, w: f32, h: f32) -> bool {
        coords(p).iter().all(|&(x, y)| (-0.01..=w + 0.01).contains(&x) && (-0.01..=h + 0.01).contains(&y))
    }

    #[test]
    fn every_drawing_stays_in_its_box() {
        let (w, h) = (300.0, 120.0);
        for (ty, cat, wv) in [
            ("Analog", "Pure", "Saw"),
            ("Analog", "Sub Osc", "Square Saw"),
            ("Analog", "Sync", "Pulse 10"),
            ("Analog", "Shape", "Triangle"),
            ("Analog", "Shape Sine", "Fold"),
            ("Analog", "Multi", "Saw 8ve 5th+"),
            ("Analog", "Super", "Saw"),
            ("Analog", "Misc", "Pink Noise"),
            ("FM-H", "B: 3-op chain", "×3"),
            ("FM-I", "A: 2-op", "+7 st"),
            ("Wave", "Acoustic", "Clarinet1"),
        ] {
            for c in [0.0, 0.5, 1.0] {
                let (line, _) = wave(ty, cat, wv, c, w, h);
                assert!(inside(&line, w, h), "{ty} {cat} {wv} at {c}");
            }
        }
        for k in ["LP12", "LP24", "LPM", "LP+HP", "BP", "HP"] {
            for (c, r) in [(0.0, 0.0), (0.5, 1.0), (1.0, 0.5)] {
                assert!(inside(&filter(k, true, c, r, w, h), w, h), "{k}");
            }
        }
        for (a, d, r, amt) in [(0.0, 0.0, 0.0, 1.0), (1.0, 1.0, 1.0, 1.0), (0.3, 0.5, 0.2, -0.6)] {
            let (line, fill, mark) = env(a, d, r, amt, amt < 0.99, w, h);
            assert!(inside(&line, w, h) && inside(&fill, w, h) && inside(&mark, w, h));
        }
        for s in ["Triangle", "Saw", "Inv Saw", "Square", "S/H"] {
            assert!(inside(&lfo(s, 1.0, 1.0, w, h).0, w, h), "{s}");
        }
        let (l, g) = pitch(1.0, false, 1.0, 1.0, 1.0, w, h);
        assert!(inside(&l, w, h) && inside(&g, w, h));
        for d in ["Up", "Down", "Up/Down", "Random"] {
            assert!(inside(&arp(d, 4, 16, w, h), w, h), "{d}");
        }
        let (ops, wires) = fm_diagram("E: 2 pairs", "×2", w, h);
        assert!(inside(&wires, w, h));
        assert!(ops.iter().all(|o| o.x >= 0.0 && o.x + o.size <= w && o.y >= 0.0 && o.y + o.size <= h));
    }

    #[test]
    fn the_control_changes_the_wave_where_it_does_something() {
        let a = wave("Analog", "Shape", "Square", 0.0, 200.0, 80.0).0;
        let b = wave("Analog", "Shape", "Square", 1.0, 200.0, 80.0).0;
        assert_ne!(a, b, "pulse width");
        let (_, ghost) = wave("Analog", "Pure", "Saw", 0.7, 200.0, 80.0);
        assert!(ghost.is_empty(), "a pure wave has no control, so no second shape");
    }

    #[test]
    fn fm_stacks_follow_the_categorys_name() {
        assert_eq!(fm_stack("A: 2-op", "×2"), vec![vec![2.0, 1.0]]);
        assert_eq!(fm_stack("B: 3-op chain", "×4"), vec![vec![4.0, 4.0, 1.0]]);
        assert_eq!(fm_stack("C: 3-op, mid x3", "×0.5"), vec![vec![0.5, 3.0, 1.0]]);
        assert_eq!(fm_stack("E: 2 pairs", "×1"), vec![vec![1.0, 1.0], vec![1.0, 2.0]]);
        assert!((fm_ratio("+12 st") - 2.0).abs() < 1e-4);
        assert!((fm_ratio("-12 st") - 0.5).abs() < 1e-4);
        let (ops, _) = fm_diagram("B: 3-op chain", "×3", 360.0, 110.0);
        assert_eq!(ops.iter().map(|o| (o.label.as_str(), o.carrier)).collect::<Vec<_>>(), [("×3", false), ("×3", false), ("×1", true)]);
        assert!(ops[0].x < ops[1].x && ops[1].x < ops[2].x, "modulators left of the carrier");
    }

    #[test]
    fn a_filter_lets_through_what_its_type_says() {
        let (w, h) = (400.0, 100.0);
        let y_at = |p: &str, x: f32| {
            coords(p).into_iter().min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs())).unwrap().1
        };
        let lp = filter("LP24", true, 0.5, 0.0, w, h);
        let hp = filter("HP", true, 0.5, 0.0, w, h);
        assert!(y_at(&lp, 10.0) < y_at(&lp, 390.0), "a low pass keeps the lows (smaller y is louder)");
        assert!(y_at(&hp, 390.0) < y_at(&hp, 10.0), "a high pass keeps the highs");
        let res = filter("LP12", true, 0.5, 1.0, w, h);
        assert!(y_at(&res, 200.0) < y_at(&lp, 200.0) - 10.0, "resonance peaks at the cutoff");
        let off = filter("LP24", false, 0.2, 1.0, w, h);
        assert!((y_at(&off, 10.0) - y_at(&off, 390.0)).abs() < 0.5, "off: flat");
    }

    #[test]
    fn an_envelope_turns_over_with_a_negative_amount_and_holds_at_full_decay() {
        let (w, h) = (300.0, 100.0);
        let (up, _, _) = env(0.0, 0.5, 0.3, 1.0, false, w, h);
        let (down, _, _) = env(0.0, 0.5, 0.3, -1.0, true, w, h);
        let peak = |p: &str| coords(p).iter().map(|c| c.1).fold(f32::MAX, f32::min);
        let dip = |p: &str| coords(p).iter().map(|c| c.1).fold(f32::MIN, f32::max);
        assert!(peak(&up) < 10.0, "a plain envelope reaches the top");
        assert!(dip(&down) > 90.0, "a negative amount goes below the zero line");
        let (hold, _, mark) = env(0.0, 1.0, 0.3, 1.0, false, w, h);
        let key_up = coords(&mark)[0].0;
        let y_before = coords(&hold).into_iter().filter(|c| c.0 < key_up - 1.0).last().unwrap().1;
        assert!(y_before < 10.0, "full decay holds until the key goes up");
    }

    #[test]
    fn keyboard_zones_read_from_their_names() {
        assert_eq!(zones("ALL"), [true; 4]);
        assert_eq!(zones("LO-LM"), [true, true, false, false]);
        assert_eq!(zones("LM-UM (2)"), [false, true, true, false]);
        assert_eq!(zones("UP"), [false, false, false, true]);
        assert_eq!(zones("EXT"), [false; 4]);
    }

    #[test]
    fn an_arpeggio_climbs_falls_or_wanders() {
        let first_y = |d: &str| coords(&arp(d, 2, 8, 200.0, 80.0)).iter().map(|c| c.1).collect::<Vec<_>>();
        let up = first_y("Up");
        let down = first_y("Down");
        assert!(up[0] > up[4 * 4], "up: the first bar is the lowest");
        assert!(down[0] < down[4 * 4], "down: the first bar is the highest");
    }

    #[test]
    fn the_drawbars_add_up_to_their_harmonics() {
        // 8' alone is a sine: two cycles of the 16' are four of it, so it crosses the middle
        // line eight times (plus the ends).
        let (l, _) = registration_wave(&[0.0, 0.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 400.0, 100.0);
        let ys: Vec<f32> = coords(&l).iter().map(|c| c.1 - 50.0).filter(|y| y.abs() > 0.5).collect();
        let crossings = ys.windows(2).filter(|p| p[0].signum() != p[1].signum()).count();
        assert!((7..=9).contains(&crossings), "{crossings}");
        // All in: still inside the box; all out: a flat line.
        assert!(inside(&registration_wave(&[8.0; 9], 400.0, 100.0).0, 400.0, 100.0));
        assert!(coords(&registration_wave(&[0.0; 9], 400.0, 100.0).0).iter().all(|c| (c.1 - 50.0).abs() < 0.01));
        let (line, fill) = drawbars(&[8.0, 8.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 90.0, 40.0);
        assert!(inside(&line, 90.0, 40.0) && inside(&fill, 90.0, 40.0));
        assert_eq!(fill.matches('Z').count(), 3);
    }

    #[test]
    fn the_organ_pictures_follow_their_switches() {
        // Percussion dies sooner when fast, starts lower when soft, and is flat when off.
        let at = |p: &str, x: f32| coords(p).into_iter().find(|c| c.0 >= x).unwrap().1;
        let slow = perc(true, false, false, false, 400.0, 100.0).0;
        let fast = perc(true, false, true, false, 400.0, 100.0).0;
        assert!(at(&fast, 150.0) > at(&slow, 150.0));
        let soft = perc(true, false, false, true, 400.0, 100.0).0;
        assert!(at(&soft, 25.0) > at(&slow, 25.0));
        assert!(perc(false, false, false, false, 400.0, 100.0).1.is_empty());
        // A chorus keeps the straight line, a vibrato does not; deeper with the number.
        assert!(!vibrato("C3", true, 400.0, 100.0).1.is_empty());
        assert!(vibrato("V3", true, 400.0, 100.0).1.is_empty());
        let top = |p: &str| coords(p).iter().fold(100.0f32, |m, c| m.min(c.1));
        assert!(top(&vibrato("V3", true, 400.0, 100.0).0) < top(&vibrato("V1", true, 400.0, 100.0).0));
        // The rotary is still when stopped, and the horn swings more often fast than slow.
        let swings = |p: &str| { let ys: Vec<f32> = coords(p).iter().map(|c| c.1).collect(); ys.windows(3).filter(|w| w[1] < w[0] && w[1] <= w[2]).count() };
        assert!(swings(&rotary("Fast", true, 400.0, 100.0).0) > swings(&rotary("Slow", true, 400.0, 100.0).0));
        assert_eq!(swings(&rotary("Stop", true, 400.0, 100.0).0), 0);
        // Keys: with sustain the note rings past key up.
        let (dry, ..) = keys(0.5, false, 400.0, 100.0);
        let (wet, ..) = keys(0.5, true, 400.0, 100.0);
        assert!(at(&wet, 270.0) < at(&dry, 270.0));
        for p in [slow, fast, soft, wet, dry, rotary("Fast", false, 400.0, 100.0).1] {
            assert!(inside(&p, 400.0, 100.0), "{p}");
        }
    }

    #[test]
    fn the_piano_pictures_follow_their_settings() {
        let at = |p: &str, x: f32| coords(p).into_iter().find(|c| c.0 >= x).unwrap().1;
        // A heavy touch is quieter for the same middle strike than a light one.
        let (heavy, others) = touch("Heavy", 200.0, 100.0);
        let (light, _) = touch("Light", 200.0, 100.0);
        assert!(at(&heavy, 100.0) > at(&light, 100.0));
        assert_eq!(others.matches('M').count(), 2, "the other two curves, faint");
        // Key up: the damper stops the note, soft release more slowly, sustain not at all.
        let after = |s: bool, soft: bool| at(&release(s, soft, false, 400.0, 100.0).0, 240.0);
        assert!(after(false, false) > after(false, true) && after(false, true) > after(true, false));
        assert!(release(false, false, false, 400.0, 100.0).2.is_empty());
        assert!(!release(false, false, true, 400.0, 100.0).2.is_empty());
        // Soft takes the top off, Bright lifts it, Off is flat.
        assert!(at(&eq("Soft", 400.0, 100.0).0, 390.0) > 50.0);
        assert!(at(&eq("Bright", 400.0, 100.0).0, 390.0) < 50.0);
        assert!(coords(&eq("Off", 400.0, 100.0).0).iter().all(|c| (c.1 - 50.0).abs() < 0.01));
        assert!(at(&eq("Dyno 2", 400.0, 100.0).0, 300.0) < at(&eq("Dyno 1", 400.0, 100.0).0, 300.0));
        // The compressor: off is the straight line; more flattens the top more.
        let (off, straight) = comp(0, 200.0, 100.0);
        assert_eq!(off, straight);
        let slope = |p: &str| at(p, 150.0) - at(p, 190.0);
        assert!(slope(&comp(3, 200.0, 100.0).0) < slope(&comp(1, 200.0, 100.0).0));
        for p in [heavy, light, release(true, true, true, 400.0, 100.0).0, eq("Dyno 2", 400.0, 100.0).0, comp(3, 200.0, 100.0).0] {
            let (w, h) = if p.contains("400") || coords(&p).iter().any(|c| c.0 > 200.0) { (400.0, 100.0) } else { (200.0, 100.0) };
            assert!(inside(&p, w, h), "{p}");
        }
        assert!(inside(&grand(76.0, 40.0), 76.0, 40.0));
    }
}
