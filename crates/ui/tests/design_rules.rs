// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The review gate of the design system (docs/design-system.md): rules the .slint files must keep,
//! so the look does not drift one screen at a time.

use std::path::Path;

fn slint_files() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).expect("ui dir") {
        let p = e.expect("entry").path();
        if p.extension().is_some_and(|x| x == "slint") {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            out.push((name, std::fs::read_to_string(&p).expect("read")));
        }
    }
    out.sort();
    out
}

// The theme owns every colour and face. A plugin's own panel (s4panel.slint) may wear its own
// material skin, so it is left out of the colour and shadow rules.
fn is_exempt(name: &str) -> bool {
    name == "theme.slint" || name == "s4panel.slint"
}

fn code(line: &str) -> &str {
    line.split("//").next().unwrap_or("")
}

#[test]
fn no_raw_colours_outside_the_theme() {
    let mut bad = Vec::new();
    for (name, src) in slint_files() {
        if is_exempt(&name) {
            continue;
        }
        for (i, line) in src.lines().enumerate() {
            let c = code(line);
            let hex = c.match_indices('#').any(|(at, _)| {
                let rest: String = c[at + 1..].chars().take_while(|ch| ch.is_ascii_hexdigit()).collect();
                matches!(rest.len(), 3 | 4 | 6 | 8)
            });
            if hex {
                bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "colours go in theme.slint as a role (Palette):\n{}", bad.join("\n"));
}

#[test]
fn faces_come_from_the_theme() {
    let mut bad = Vec::new();
    for (name, src) in slint_files() {
        if name == "theme.slint" {
            continue;
        }
        for (i, line) in src.lines().enumerate() {
            let c = code(line);
            if (c.contains("font-family") || c.contains("default-font-family")) && c.contains('"') {
                bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
            }
            if c.trim_start().starts_with("import \"fonts/") {
                bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "use Type.face or Type.digits:\n{}", bad.join("\n"));
}

#[test]
fn no_shadows_on_the_panel() {
    // The panel is flat. Allowed: a sheet or pop-over lifting off the panel, and the clip light's
    // red glow (a signal). Anything else is a floating card.
    let allowed = ["Palette.shadow", "Palette.red.transparentize"];
    let mut bad = Vec::new();
    for (name, src) in slint_files() {
        if is_exempt(&name) {
            continue;
        }
        for (i, line) in src.lines().enumerate() {
            let c = code(line);
            if c.contains("drop-shadow-color") && !allowed.iter().any(|a| c.contains(a)) {
                bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "no drop shadows on the panel:\n{}", bad.join("\n"));
}

#[test]
fn corners_are_key_or_round() {
    // Keys use Shape.key. Small radii (up to 4 px) are for bars, meters and dots; a circle sets its
    // radius from its size. Large literal radii are the rounded cards the system removed.
    let mut bad = Vec::new();
    for (name, src) in slint_files() {
        if is_exempt(&name) {
            continue;
        }
        for (i, line) in src.lines().enumerate() {
            let c = code(line);
            if let Some(at) = c.find("border-radius:") {
                let v = c[at + 14..].trim();
                let px: String = v.chars().take_while(|ch| ch.is_ascii_digit() || *ch == '.').collect();
                if let Ok(n) = px.parse::<f32>() {
                    if n > 4.0 && v[px.len()..].starts_with("px") && !circle_near(&src, i, n) {
                        bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "use Shape.key (or a circle):\n{}", bad.join("\n"));
}

// A literal radius is fine when it makes a circle: the element nearby is twice as wide.
fn circle_near(src: &str, line: usize, r: f32) -> bool {
    let lines: Vec<&str> = src.lines().collect();
    let from = line.saturating_sub(8);
    let to = (line + 8).min(lines.len());
    let want = format!("width: {}px", (r * 2.0) as i32);
    lines[from..to].iter().any(|l| l.contains(&want))
}
