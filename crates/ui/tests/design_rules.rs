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

#[test]
fn stage_keys_are_at_least_60_px() {
    // The pages played from on stage (Play, Perform's PARTS) keep every key at 60 px or more each
    // way, so a hand finds it in the dark. Only literal sizes are read: a key whose size is worked
    // out is checked in the screenshots. A line marked `// small:` is let through, with its reason.
    const STAGE: [&str; 2] = ["play.slint", "parts.slint"];
    let mut bad = Vec::new();
    for (name, src) in slint_files() {
        if !STAGE.contains(&name.as_str()) {
            continue;
        }
        // Whether each open brace is a key's, so only a key's own sizes are read.
        let mut stack: Vec<bool> = Vec::new();
        for (i, line) in src.lines().enumerate() {
            let c = code(line);
            let mut at = 0;
            while at < c.len() {
                let rest = &c[at..];
                if rest.starts_with('{') {
                    let head = c[..at].trim_end();
                    stack.push(["Key", "Button", "Pressable"].iter().any(|k| head.ends_with(k)));
                    at += 1;
                    continue;
                }
                if rest.starts_with('}') {
                    stack.pop();
                    at += 1;
                    continue;
                }
                let prop = ["width:", "height:"].into_iter().find(|p| rest.starts_with(p) && (at == 0 || !c.as_bytes()[at - 1].is_ascii_alphanumeric() && c.as_bytes()[at - 1] != b'-'));
                if let Some(p) = prop {
                    let v = rest[p.len()..].trim_start();
                    let px: String = v.chars().take_while(|ch| ch.is_ascii_digit()).collect();
                    let small = px.parse::<u32>().is_ok_and(|n| n < 60) && v[px.len()..].starts_with("px;");
                    if small && stack.last() == Some(&true) && !line.contains("// small:") {
                        bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
                    }
                    at += p.len();
                    continue;
                }
                at += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    assert!(bad.is_empty(), "stage keys are 60 px or more (docs/design-system.md):\n{}", bad.join("\n"));
}

// Settings > TEXT grows the words on every screen, so every font size goes through `Type`: a
// `Type.sz(..)` of the designed size, or one of `Type.small`, `body`, `big`. A part that takes its
// size from its user (`root.font-size`) or from a fitted chord sheet (`c.size`) is already scaled.
// A size that must not grow says so with a `fixed:` comment.
#[test]
fn font_sizes_follow_the_text_size_setting() {
    let mut bad = Vec::new();
    for (name, src) in slint_files() {
        for (i, line) in src.lines().enumerate() {
            let c = code(line);
            let Some(at) = c.find("font-size:") else { continue };
            let e = c[at + "font-size:".len()..].trim();
            let ok = e.contains("Type.") || e.starts_with("root.font-size") || e.starts_with("c.size") || line.contains("fixed:");
            if !ok {
                bad.push(format!("{name}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "font sizes go through Type.sz(..) so the text size setting reaches them:\n{}", bad.join("\n"));
}
