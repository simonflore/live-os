//! The in-app help stays the help of this build (docs/help.md): every screen has a page, every
//! MPC button a card, every key the help names is still printed on the screen, and every page
//! fits its panel.

use std::collections::BTreeSet;
use std::path::Path;

use ui::help;

fn read(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Every "…" literal in a source file.
fn literals(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut inside = false;
    let mut esc = false;
    for c in src.chars() {
        if inside {
            if esc {
                esc = false;
                cur.push(c);
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                inside = false;
                out.push(std::mem::take(&mut cur));
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            inside = true;
        }
    }
    out
}

/// The help-context expression in app.slint.
fn context_expr() -> String {
    let app = read("ui/app.slint");
    let start = app.find("out property <string> help-context:").expect("help-context in app.slint");
    let end = start + app[start..].find(";\n").expect("end of help-context");
    app[start..end].to_string()
}

fn ids() -> BTreeSet<String> {
    help::FILES.iter().map(|(k, _)| k.to_string()).collect()
}

#[test]
fn every_page_parses_and_fits() {
    let mut bad = Vec::new();
    for (id, src) in help::FILES.iter().chain([("common", help::COMMON)].iter()) {
        let p = match help::parse(src) {
            Ok(p) => p,
            Err(e) => {
                bad.push(format!("{id}: {e}"));
                continue;
            }
        };
        if p.lead.is_empty() {
            bad.push(format!("{id}: no lead"));
        }
        if p.lead.split_whitespace().count() > 60 {
            bad.push(format!("{id}: the lead has over 60 words"));
        }
        if p.topics.is_empty() {
            bad.push(format!("{id}: no topics"));
        }
        for t in &p.topics {
            let words = t.body.split_whitespace().count() + t.try_this.split_whitespace().count();
            if t.title.chars().count() > 30 {
                bad.push(format!("{id} › {}: title over 30 characters", t.title));
            }
            if t.body.is_empty() {
                bad.push(format!("{id} › {}: no text", t.title));
            }
            // The panel holds about 90 words at Type.body beside its key caps.
            if words > 90 {
                bad.push(format!("{id} › {}: {words} words, the panel holds 90", t.title));
            }
            if t.hands.len() > 6 || t.hands.iter().any(|h| h.chars().count() > 18) {
                bad.push(format!("{id} › {}: at most six key caps, 18 characters each", t.title));
            }
            if let Some([x, y, w, h]) = t.area {
                if x < 0.0 || y < 0.0 || w < 24.0 || h < 24.0 || x + w > 1280.0 || y + h > 800.0 {
                    bad.push(format!("{id} › {}: area {x} {y} {w} {h} is off the 1280 x 800 screen", t.title));
                }
                if *id != "common" && y < 72.0 {
                    bad.push(format!("{id} › {}: only the common page talks about the top bar", t.title));
                }
            }
        }
    }
    assert!(bad.is_empty(), "help pages to fix:\n{}", bad.join("\n"));
}

#[test]
fn every_screen_has_a_page_and_every_page_a_screen() {
    let expr = context_expr();
    let mut named: BTreeSet<String> = literals(&expr).into_iter().filter(|l| !l.is_empty()).collect();
    // "s4-" + the device's kind.
    assert!(named.remove("s4-"), "help-context names the device panels as \"s4-\" + kind");
    for kind in ["piano", "organ", "synth"] {
        named.insert(format!("s4-{kind}"));
    }
    let files = ids();
    let missing: Vec<_> = named.difference(&files).collect();
    let unused: Vec<_> = files.difference(&named).collect();
    assert!(missing.is_empty(), "help-context names screens without a help file in crates/ui/help (add one, and list it in help::FILES): {missing:?}");
    assert!(unused.is_empty(), "help files no screen shows (help-context in app.slint never gives these ids): {unused:?}");
}

#[test]
fn every_window_over_a_page_has_help() {
    // A new window (an `…-open` property) must get a help id in help-context, or be listed here
    // with the reason it needs none.
    let exempt = [
        ("help-open", "help itself"),
        ("store-detail-open", "a card inside Get plugins, which has its own help"),
        ("play-open", "a sound row opened on Play, explained by the Play help"),
    ];
    let app = read("ui/app.slint");
    let expr = context_expr();
    let mut bad = Vec::new();
    for line in app.lines() {
        let l = line.trim();
        let Some(rest) = l.strip_prefix("in-out property <bool> ").or_else(|| l.strip_prefix("in property <bool> ")) else { continue };
        let name = rest.trim_end_matches(';').split(':').next().unwrap_or("").trim();
        if !name.ends_with("-open") || exempt.iter().any(|(e, _)| *e == name) {
            continue;
        }
        if !expr.contains(&format!("root.{name}")) {
            bad.push(name.to_string());
        }
    }
    assert!(bad.is_empty(), "windows without help (give each an id in help-context and a page in crates/ui/help): {bad:?}");
}

#[test]
fn every_mpc_button_has_a_card() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../engine/src/controls.rs")).expect("controls.rs");
    let start = src.find("pub enum Button {").expect("Button enum");
    let body = &src[start + "pub enum Button {".len()..start + src[start..].find('}').unwrap()];
    let buttons: Vec<&str> = body.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    assert!(buttons.len() >= 39, "read {} buttons", buttons.len());
    let page = help::parse(help::BUTTONS).expect("buttons.md parses");
    let mut bad = Vec::new();
    for b in &buttons {
        match page.topics.iter().find(|t| t.title == *b) {
            None => bad.push(format!("{b}: no ## {b} in buttons.md")),
            Some(t) if t.label.is_empty() => bad.push(format!("{b}: no label:")),
            Some(_) => {}
        }
        // The card the screen shows for it, on a page and with SHIFT.
        assert!(help::control(b, "perform", true).is_some(), "{b}");
    }
    for extra in ["Pads", "Q-Links"] {
        assert!(page.topics.iter().any(|t| t.title == extra), "buttons.md has no ## {extra}");
    }
    for t in &page.topics {
        if !buttons.contains(&t.title.as_str()) && t.title != "Pads" && t.title != "Q-Links" {
            bad.push(format!("{}: not a button of engine::controls::Button", t.title));
        }
        for (ctx, _) in &t.when {
            if !ids().iter().any(|id| id.starts_with(ctx.as_str())) {
                bad.push(format!("{}: `when {ctx}` matches no screen", t.title));
            }
        }
    }
    assert!(bad.is_empty(), "buttons.md to fix:\n{}", bad.join("\n"));
}

#[test]
fn every_button_the_engine_handles_says_what_it_does() {
    // A button given a job in the engine must not keep "Not used by Live OS yet".
    let mut used = BTreeSet::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../live/src");
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).expect("live/src") {
            let p = e.expect("entry").path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let s = std::fs::read_to_string(&p).expect("read");
                for (i, _) in s.match_indices("Button::") {
                    let name: String = s[i + 8..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                    if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                        used.insert(name);
                    }
                }
            }
        }
    }
    let page = help::parse(help::BUTTONS).expect("buttons.md parses");
    let stale: Vec<_> = page.topics.iter().filter(|t| used.contains(&t.title) && t.body.starts_with("Not used")).map(|t| t.title.clone()).collect();
    assert!(stale.is_empty(), "the engine uses these buttons now; say what they do in buttons.md: {stale:?}");
}

#[test]
fn every_key_the_help_names_is_still_on_the_screen() {
    // A [KEY] in the help must still be printed by the screens (a literal in ui/*.slint or the
    // Rust that fills them), so renaming a key on the screen fails here until the help follows.
    let mut printed = String::new();
    for dir in ["ui", "src"] {
        for e in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(dir)).expect("dir") {
            let p = e.expect("entry").path();
            if p.extension().is_some_and(|x| x == "slint" || x == "rs") && !p.ends_with("help.rs") {
                for l in literals(&std::fs::read_to_string(&p).expect("read")) {
                    printed.push_str(&l.to_lowercase());
                    printed.push('\n');
                }
            }
        }
    }
    let mut bad = Vec::new();
    for (id, src) in help::FILES.iter().chain([("common", help::COMMON)].iter()) {
        for (i, _) in src.match_indices('[') {
            let Some(len) = src[i + 1..].find(']') else {
                bad.push(format!("{id}: an unclosed ["));
                continue;
            };
            let key = &src[i + 1..i + 1 + len];
            if !printed.contains(&key.to_lowercase()) {
                bad.push(format!("{id}: [{key}] is not printed on any screen"));
            }
        }
    }
    assert!(bad.is_empty(), "keys the help names that the screens no longer print:\n{}", bad.join("\n"));
}
