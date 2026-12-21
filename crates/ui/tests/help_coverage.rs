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
        ("store-search-open", "the search keyboard inside Get plugins, which has its own help"),
        ("sounds-search-open", "the search keyboard inside Get sounds, which has its own help"),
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
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../common/src/device/controls.rs")).expect("controls.rs");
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
            bad.push(format!("{}: not a button of common::device::Button", t.title));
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

// ---------------------------------------------------------------- the hardware shortcut guide
// help/hardware.md (src/shortcuts.rs): Settings > SHORTCUTS and site/shortcuts.html.

use ui::shortcuts;

/// Key caps the guide may print that are not a button of buttons.md.
const NOT_BUTTONS: &[&str] = &["PADS 1-8", "PADS 9-16", "Q1", "Q2", "Q3", "Q4", "WHEEL", "FOOTSWITCH", "PEDAL", "POWER"];

#[test]
fn the_guide_fits_its_window() {
    let g = shortcuts::parse(shortcuts::SOURCE).expect("hardware.md parses");
    assert!(!g.lead.is_empty(), "hardware.md: no lead");
    // One line of 1060 px under the title: about 140 characters at the largest text size.
    assert!(g.lead.chars().count() <= 140, "hardware.md: the lead has {} characters, one line holds 140", g.lead.chars().count());
    // shortcuts.slint: groups 54 px apart and rows 44 px apart from y 112, in 664 px.
    assert!(g.groups.len() <= 10, "{} groups, the window lists 10", g.groups.len());
    let mut bad = Vec::new();
    for grp in &g.groups {
        if grp.rows.is_empty() || grp.rows.len() > 12 {
            bad.push(format!("{}: {} rows, the window shows 1 to 12", grp.title, grp.rows.len()));
        }
        if grp.title.chars().count() > 24 {
            bad.push(format!("{}: group title over 24 characters", grp.title));
        }
        for r in &grp.rows {
            if r.text.chars().count() > 96 {
                bad.push(format!("{} › {}: over 96 characters, two lines at most", grp.title, r.text));
            }
            if r.caps().count() > 5 {
                bad.push(format!("{} › {}: over five key caps", grp.title, r.text));
            }
        }
    }
    assert!(bad.is_empty(), "hardware.md to fix:\n{}", bad.join("\n"));
}

#[test]
fn the_guide_names_every_button_with_a_job_and_only_those() {
    let g = shortcuts::parse(shortcuts::SOURCE).expect("hardware.md parses");
    let cards = help::parse(help::BUTTONS).expect("buttons.md parses");
    let rows: Vec<Vec<&str>> = g.groups.iter().flat_map(|grp| grp.rows.iter().map(|r| r.caps().collect())).collect();
    let mut bad = Vec::new();
    for caps in &rows {
        for c in caps {
            match cards.topics.iter().find(|t| t.label == *c) {
                Some(t) if t.body.starts_with("Not used") => bad.push(format!("[{c}]: its card says Live OS does not use it")),
                Some(_) => {}
                None if NOT_BUTTONS.contains(c) => {}
                None => bad.push(format!("[{c}]: not a label in buttons.md (or add it to NOT_BUTTONS)")),
            }
        }
    }
    for t in &cards.topics {
        if t.body.starts_with("Not used") {
            continue;
        }
        if !rows.iter().any(|caps| caps.contains(&t.label.as_str())) {
            bad.push(format!("{}: [{}] has a job and no row", t.title, t.label));
        }
        if !t.shift.is_empty() && t.label != "SHIFT" && !rows.iter().any(|caps| caps.contains(&"SHIFT") && caps.contains(&t.label.as_str())) {
            bad.push(format!("{}: it has a SHIFT job and no [SHIFT] + [{}] row", t.title, t.label));
        }
    }
    assert!(bad.is_empty(), "hardware.md and buttons.md disagree:\n{}", bad.join("\n"));
}

/// A `NAME: f64 = 2.0;` constant of a source file, as "2 s" / "0.7 s".
fn seconds(rel: &str, name: &str) -> String {
    let src = read(rel);
    let at = src.find(&format!("{name}: f64 = ")).unwrap_or_else(|| panic!("{name} in {rel}"));
    let v: f64 = src[at + name.len() + 8..].split(';').next().unwrap().trim().parse().expect("a number");
    format!("{v} s")
}

#[test]
fn the_guide_gives_the_engines_hold_times() {
    let src = shortcuts::SOURCE;
    let combo = seconds("../live/src/combos.rs", "COMBO_HOLD_S");
    let skip = seconds("../live/src/combos.rs", "BOOT_SKIP_HOLD_S");
    let window = seconds("../live/src/combos.rs", "BOOT_SKIP_WINDOW_S");
    let foot = seconds("../live/src/main.rs", "FOOTSWITCH_HOLD_S");
    for (what, want) in [
        ("SHIFT + MENU", format!("[SHIFT] + [MENU] held {combo}")),
        ("SHIFT + STOP", format!("[SHIFT] + [STOP] held {combo}")),
        ("the boot skip", format!("[SHIFT] held {skip} | In the first {window}")),
        ("the footswitch", format!("Hold {foot}")),
    ] {
        assert!(src.contains(&want), "hardware.md: {what} should read \"{want}\" (the engine's time)");
    }
}

#[test]
fn the_websites_guide_is_made_from_the_same_file() {
    let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site");
    if !site.is_dir() {
        // The exported release tree has no website.
        eprintln!("skipped: no site/ folder here");
        return;
    }
    let path = site.join("shortcuts.html");
    let want = shortcuts::html(&shortcuts::parse(shortcuts::SOURCE).expect("hardware.md parses"));
    if std::env::var_os("SHORTCUTS_WRITE").is_some() {
        std::fs::write(&path, &want).expect("write site/shortcuts.html");
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(have == want, "site/shortcuts.html is not hardware.md's page: run SHORTCUTS_WRITE=1 cargo test -p ui --test help_coverage");
}

/// The help id a screen gives once drawn, and its help as the ? key would show it there.
fn shown(stage: &ui::Stage, page: ui::Page, extra: impl Fn(&ui::App) + 'static) -> (String, Vec<ui::HelpTopic>) {
    use slint::Model;
    let got = std::rc::Rc::new(std::cell::RefCell::new((String::new(), Vec::new())));
    let keep = got.clone();
    ui::render_then(stage, page, extra, move |app, _| {
        let id = app.get_help_context().to_string();
        help::show(app, &id);
        *keep.borrow_mut() = (id, app.get_help_topics().iter().collect());
    })
    .expect("render");
    let out = got.borrow().clone();
    out
}

#[test]
fn screens_as_drawn_open_their_own_help_with_parts_on_the_screen() {
    use setlist::Position;
    let stage = |pos: Position| {
        let mut st = ui::Stage::new(ui::demo::demo_set(), ui::Source::Cached, pos);
        st.sound = Some(ui::sound::demo_view());
        st
    };
    let mut cases: Vec<(String, ui::Stage, ui::Page, Box<dyn Fn(&ui::App)>)> = Vec::new();
    let none = || -> Box<dyn Fn(&ui::App)> { Box::new(|_| {}) };
    cases.push(("perform".into(), stage(Position { song: 0, step: 1 }), ui::Page::Perform, none()));
    cases.push(("setlist".into(), stage(Position { song: 0, step: 1 }), ui::Page::Setlist, none()));
    cases.push(("mixer".into(), stage(Position { song: 0, step: 1 }), ui::Page::Perform, Box::new(|a: &ui::App| a.set_mixer_open(true))));
    cases.push(("samples-import".into(), stage(Position { song: 0, step: 1 }), ui::Page::Perform, Box::new(|a: &ui::App| a.set_samples_open(true))));
    cases.push(("trying".into(), stage(Position { song: 0, step: 1 }), ui::Page::Perform, Box::new(|a: &ui::App| a.set_trying_name("A preset".into()))));
    // A device's own panel opens the help of its device (not of how the panel is drawn).
    for kind in ["piano", "organ", "synth"] {
        let mut st = stage(Position { song: 0, step: 1 });
        if let Some(v) = st.sound.as_mut() {
            v.s4 = Some(rig::s4demo::view(kind, "A", None));
        }
        cases.push((format!("s4-{kind}"), st, ui::Page::Sound, none()));
    }
    // Simple mode: Play, and its chord chart.
    for (id, notes) in [("play", false), ("play-notes", true)] {
        let mut st = stage(Position { song: 0, step: 1 });
        if let Some(v) = st.sound.as_mut() {
            v.simple = true;
            v.notes = notes;
        }
        cases.push((id.into(), st, ui::Page::Perform, none()));
    }
    let mut bad = Vec::new();
    for (want, st, page, extra) in cases {
        let (id, topics) = shown(&st, page, extra);
        if id != want {
            bad.push(format!("{want}: the screen gives help id {id:?}"));
            continue;
        }
        if help::page(&id).is_none() {
            bad.push(format!("{id}: no help page"));
        }
        for t in topics.iter().filter(|t| t.has_area) {
            if t.x < 0.0 || t.y < 0.0 || t.w <= 0.0 || t.h <= 0.0 || t.x + t.w > 1280.0 || t.y + t.h > 800.0 {
                bad.push(format!("{id} › {}: area {} {} {} {} is off the screen", t.title, t.x, t.y, t.w, t.h));
            }
        }
    }
    assert!(bad.is_empty(), "help as shown:\n{}", bad.join("\n"));
}

#[test]
fn a_window_over_the_footer_leaves_the_footers_topics_out() {
    let titles = |id: &str| help::page(id).unwrap().topics.into_iter().map(|t| t.title).collect::<Vec<_>>();
    assert!(titles("perform").iter().any(|t| t == "The pages"));
    assert!(!titles("samples-import").iter().any(|t| t == "The pages" || t == "Saving"));
    assert!(titles("samples-import").iter().any(|t| t == "Panic"), "the top bar still shows over the sheet");
}

#[test]
fn outlines_follow_the_layout_as_drawn() {
    use setlist::Position;
    let area = |topics: &[ui::HelpTopic], title: &str| topics.iter().find(|t| t.title == title).map(|t| (t.x, t.y, t.w, t.h));
    // A song with one step: no steps band, the songs start under the top bar.
    let mut one = ui::demo::demo_set();
    if let setlist::Entry::Song(s) = &mut one.entries[0] {
        s.steps.truncate(1);
        s.step_sequence = vec![s.steps[0].step_id.clone()];
    }
    let mut st = ui::Stage::new(one, ui::Source::Cached, Position { song: 0, step: 0 });
    st.sound = Some(ui::sound::demo_view());
    let (_, topics) = shown(&st, ui::Page::Perform, |_| {});
    assert_eq!(area(&topics, "Now"), None, "no steps band, no Now");
    assert_eq!(area(&topics, "The song's steps"), None);
    assert_eq!(area(&topics, "Songs and chords").map(|a| a.1), Some(72.0));
    // The setlist with LIBRARY and SAVE: the keys line up from SYNC (1172) leftwards.
    let mut st = ui::Stage::new(ui::demo::demo_set(), ui::Source::Cached, Position { song: 0, step: 0 });
    st.sound = Some(ui::sound::demo_view());
    let (_, topics) = shown(&st, ui::Page::Setlist, |a| {
        a.set_library_on(true);
        a.set_standalone(true);
    });
    assert_eq!(area(&topics, "Library").map(|a| a.0), Some(1080.0));
    assert_eq!(area(&topics, "Jam").map(|a| a.0), Some(804.0));
    assert_eq!(area(&topics, "Sync").map(|a| a.0), Some(1172.0));
}
