//! In-app help: the "?" key in the top bar (docs/help.md).
//!
//! Each screen has one help file in `crates/ui/help/`, beside the .slint files that draw it, and
//! `buttons.md` says what every MPC button does. They are compiled in, so the unit needs no files
//! and help is always the help of this build. The format:
//!
//! ```text
//! # Sound page                      the screen's name
//! lead: What the screen is for.     one paragraph, shown first
//!
//! ## Sounds of this step            a topic
//! area: 24 112 380 236              where it is on the screen (x y w h, landscape pixels)
//! hands: PAD 1-8 | TRACK MUTE       hardware that does the same, one key cap each
//! What it is, in plain sentences. A key printed on the screen is written in square brackets,
//! [WHOLE SONG]: it shows without them, and a test checks the screen still prints it.
//! try: one thing to try now.
//! ```
//!
//! `buttons.md` has a topic per `engine::controls::Button` (its Rust name), with `label:` (what is
//! printed on the MPC), `shift:` (with SHIFT held) and `when <screen>:` lines that replace the
//! general text on screens whose help id starts with `<screen>`.

use slint::{ModelRc, SharedString, VecModel};

/// Every help file, by its screen id. The id is what `App.help-context` gives for that screen.
pub const FILES: &[(&str, &str)] = &[
    ("perform", include_str!("../help/perform.md")),
    ("perform-parts", include_str!("../help/perform-parts.md")),
    ("setlist", include_str!("../help/setlist.md")),
    ("sound", include_str!("../help/sound.md")),
    ("sound-keys", include_str!("../help/sound-keys.md")),
    ("sound-fx", include_str!("../help/sound-fx.md")),
    ("fx-picker", include_str!("../help/fx-picker.md")),
    ("fx-plugin", include_str!("../help/fx-plugin.md")),
    ("sound-arp", include_str!("../help/sound-arp.md")),
    ("sound-midi", include_str!("../help/sound-midi.md")),
    ("chain", include_str!("../help/chain.md")),
    ("same-as", include_str!("../help/same-as.md")),
    ("rename", include_str!("../help/rename.md")),
    ("name", include_str!("../help/name.md")),
    ("rig-device", include_str!("../help/rig-device.md")),
    ("play", include_str!("../help/play.md")),
    ("touch", include_str!("../help/touch.md")),
    ("pads", include_str!("../help/pads.md")),
    ("picker", include_str!("../help/picker.md")),
    ("presets", include_str!("../help/presets.md")),
    ("bank", include_str!("../help/bank.md")),
    ("save", include_str!("../help/save.md")),
    ("panel", include_str!("../help/panel.md")),
    ("s4-piano", include_str!("../help/s4-piano.md")),
    ("s4-organ", include_str!("../help/s4-organ.md")),
    ("s4-synth", include_str!("../help/s4-synth.md")),
    ("fx", include_str!("../help/fx.md")),
    ("mixer", include_str!("../help/mixer.md")),
    ("settings", include_str!("../help/settings.md")),
    ("setups", include_str!("../help/setups.md")),
    ("engine", include_str!("../help/engine.md")),
    ("feedback", include_str!("../help/feedback.md")),
    ("updates", include_str!("../help/updates.md")),
    ("rig", include_str!("../help/rig.md")),
    ("rig-pc", include_str!("../help/rig-pc.md")),
    ("wifi", include_str!("../help/wifi.md")),
    ("library", include_str!("../help/library.md")),
    ("store", include_str!("../help/store.md")),
    ("samples-import", include_str!("../help/samples-import.md")),
    ("samples-chop", include_str!("../help/samples-chop.md")),
    ("samples-clean", include_str!("../help/samples-clean.md")),
    ("samples-send", include_str!("../help/samples-send.md")),
];

/// The top bar and the footer, the same on every screen: their topics follow each screen's own.
pub const COMMON: &str = include_str!("../help/common.md");
/// What each MPC button does.
pub const BUTTONS: &str = include_str!("../help/buttons.md");

/// One topic: a part of the screen, or a button.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Topic {
    pub title: String,
    pub body: String,
    pub hands: Vec<String>,
    pub try_this: String,
    /// x, y, w, h in landscape pixels; None when the topic is not one place on the screen.
    pub area: Option<[f32; 4]>,
    /// buttons.md only.
    pub label: String,
    pub shift: String,
    pub when: Vec<(String, String)>,
}

/// One help file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub title: String,
    pub lead: String,
    pub topics: Vec<Topic>,
}

/// Square brackets mark a printed key: shown without them.
pub fn plain(s: &str) -> String {
    s.replace(['[', ']'], "")
}

/// Reads a help file. Errors name the line, so the test can say what to fix.
pub fn parse(src: &str) -> Result<Page, String> {
    let mut page = Page::default();
    let mut cur: Option<Topic> = None;
    let mut body = String::new();
    let mut gap = false;
    fn close(page: &mut Page, cur: &mut Option<Topic>, body: &mut String) {
        if let Some(mut t) = cur.take() {
            t.body = std::mem::take(body).trim().to_string();
            page.topics.push(t);
        }
        body.clear();
    }
    for (i, raw) in src.lines().enumerate() {
        let line = raw.trim_end();
        let n = i + 1;
        if let Some(t) = line.strip_prefix("## ") {
            close(&mut page, &mut cur, &mut body);
            cur = Some(Topic { title: t.trim().to_string(), ..Default::default() });
            gap = false;
            continue;
        }
        if let Some(t) = line.strip_prefix("# ") {
            if !page.title.is_empty() {
                return Err(format!("line {n}: a second page title"));
            }
            page.title = t.trim().to_string();
            continue;
        }
        let Some(t) = cur.as_mut() else {
            if let Some(l) = line.strip_prefix("lead:") {
                page.lead = l.trim().to_string();
            } else if !line.trim().is_empty() {
                if page.lead.is_empty() {
                    return Err(format!("line {n}: text before the first topic must start with lead:"));
                }
                page.lead.push(' ');
                page.lead.push_str(line.trim());
            }
            continue;
        };
        if let Some(a) = line.strip_prefix("area:") {
            let v: Vec<f32> = a.split_whitespace().map(|x| x.parse::<f32>().map_err(|_| format!("line {n}: area wants four numbers"))).collect::<Result<_, _>>()?;
            if v.len() != 4 {
                return Err(format!("line {n}: area wants four numbers: x y w h"));
            }
            t.area = Some([v[0], v[1], v[2], v[3]]);
        } else if let Some(h) = line.strip_prefix("hands:") {
            t.hands = h.split('|').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        } else if let Some(x) = line.strip_prefix("try:") {
            t.try_this = x.trim().to_string();
        } else if let Some(x) = line.strip_prefix("label:") {
            t.label = x.trim().to_string();
        } else if let Some(x) = line.strip_prefix("shift:") {
            t.shift = x.trim().to_string();
        } else if let Some(x) = line.strip_prefix("when ") {
            let (ctx, text) = x.split_once(':').ok_or_else(|| format!("line {n}: when <screen>: <text>"))?;
            t.when.push((ctx.trim().to_string(), text.trim().to_string()));
        } else if line.trim().is_empty() {
            gap = !body.is_empty();
        } else {
            if gap {
                body.push_str("\n\n");
                gap = false;
            } else if !body.is_empty() {
                body.push(' ');
            }
            body.push_str(line.trim());
        }
    }
    close(&mut page, &mut cur, &mut body);
    if page.title.is_empty() {
        return Err("no # title".into());
    }
    Ok(page)
}

/// A screen's help: its own topics, then the common ones. None for an unknown id.
pub fn page(id: &str) -> Option<Page> {
    let src = FILES.iter().find(|(k, _)| *k == id)?.1;
    let mut p = parse(src).ok()?;
    if let Ok(c) = parse(COMMON) {
        p.topics.extend(c.topics);
    }
    Some(p)
}

/// The topic of one control pressed while help is open: a button by its Rust name ("Plus"),
/// "pad:5", "qlink:2". `context` is the screen's help id, for `when` lines.
pub fn control(name: &str, context: &str, shift: bool) -> Option<Topic> {
    let all = parse(BUTTONS).ok()?;
    let (key, detail) = match name.split_once(':') {
        Some(("pad", n)) => ("Pads", format!("PAD {n}")),
        Some(("qlink", n)) => ("Q-Links", format!("Q{n}")),
        _ => (name, String::new()),
    };
    let t = all.topics.into_iter().find(|t| t.title == key)?;
    let when = t.when.iter().find(|(c, _)| context.starts_with(c.as_str())).map(|(_, x)| x.clone());
    let mut body = when.unwrap_or_else(|| t.body.clone());
    if !t.shift.is_empty() {
        body.push_str(&format!("\n\nWith SHIFT: {}", t.shift));
    }
    let label = if detail.is_empty() { t.label.clone() } else { detail };
    let mut hands = vec![label.clone()];
    if shift && !t.shift.is_empty() {
        hands.insert(0, "SHIFT".into());
    }
    Some(Topic { title: label, body, hands, try_this: t.try_this, ..Default::default() })
}

fn to_slint(t: &Topic, n: usize) -> crate::HelpTopic {
    let a = t.area.unwrap_or([0.0; 4]);
    crate::HelpTopic {
        n: n as i32,
        title: SharedString::from(plain(&t.title)),
        body: SharedString::from(plain(&t.body)),
        hands: ModelRc::new(VecModel::from(t.hands.iter().map(|h| SharedString::from(h.as_str())).collect::<Vec<_>>())),
        try_this: SharedString::from(plain(&t.try_this)),
        has_area: t.area.is_some(),
        x: a[0],
        y: a[1],
        w: a[2],
        h: a[3],
    }
}

thread_local! {
    // The screen whose help is up: a load for the same screen keeps the topic picked.
    static SHOWN: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Puts a screen's help on the app. Another screen than last time starts at its overview.
pub fn show(app: &crate::App, id: &str) {
    let same = SHOWN.with(|s| std::mem::replace(&mut *s.borrow_mut(), id.to_string()) == id);
    if !same {
        app.set_help_at(-1);
        app.set_help_hand_on(false);
    }
    let p = page(id).unwrap_or_else(|| Page { title: "Help".into(), lead: format!("No help for this screen yet ({id})."), topics: Vec::new() });
    app.set_help_title(SharedString::from(p.title.as_str()));
    app.set_help_lead(SharedString::from(plain(&p.lead)));
    let topics: Vec<_> = p.topics.iter().enumerate().map(|(i, t)| to_slint(t, i + 1)).collect();
    app.set_help_topics(ModelRc::new(VecModel::from(topics)));
}

/// A control pressed while help is open: its card, or a turn of the wheel through the topics.
pub fn show_control(app: &crate::App, name: &str) {
    use slint::Model;
    if let Some(d) = name.strip_prefix("wheel:") {
        let n = app.get_help_topics().row_count() as i32;
        let d = d.parse::<i32>().unwrap_or(0).signum();
        app.set_help_hand_on(false);
        app.set_help_at((app.get_help_at() + d).clamp(-1, n - 1));
        return;
    }
    let ctx = app.get_help_context();
    let shift = app.get_shift_held();
    match control(name, &ctx, shift) {
        Some(t) => {
            app.set_help_hand(to_slint(&t, 0));
            app.set_help_hand_on(true);
        }
        None => {
            let t = Topic { title: name.to_string(), body: "Nothing on this screen yet.".into(), ..Default::default() };
            app.set_help_hand(to_slint(&t, 0));
            app.set_help_hand_on(true);
        }
    }
}

/// Hooks the help callbacks; both the unit's screen and the offscreen renders call this.
pub fn wire(app: &crate::App) {
    let weak = slint::ComponentHandle::as_weak(app);
    app.on_help_load(move |id| {
        if let Some(a) = weak.upgrade() {
            show(&a, &id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_topic() {
        let p = parse("# Page\nlead: Lead one\nand two.\n\n## A\narea: 1 2 3 4\nhands: PLUS | SHIFT + PLUS\nFirst line\nsecond.\n\nNew para.\ntry: Do it.\n## B\nOnly body.").unwrap();
        assert_eq!(p.title, "Page");
        assert_eq!(p.lead, "Lead one and two.");
        assert_eq!(p.topics.len(), 2);
        let a = &p.topics[0];
        assert_eq!(a.area, Some([1.0, 2.0, 3.0, 4.0]));
        assert_eq!(a.hands, ["PLUS", "SHIFT + PLUS"]);
        assert_eq!(a.body, "First line second.\n\nNew para.");
        assert_eq!(a.try_this, "Do it.");
        assert_eq!(p.topics[1].body, "Only body.");
    }

    #[test]
    fn bad_area_names_the_line() {
        let e = parse("# P\nlead: x\n## A\narea: 1 2 3\n").unwrap_err();
        assert!(e.contains("line 4"), "{e}");
    }

    #[test]
    fn a_button_uses_its_screen_text() {
        let t = control("Plus", "sound-keys", false).expect("Plus is in buttons.md");
        assert_eq!(t.hands, [t.title.clone()]);
        assert!(!t.body.is_empty());
        let pad = control("pad:3", "perform", false).expect("pads");
        assert_eq!(pad.title, "PAD 3");
    }

    #[test]
    fn brackets_drop() {
        assert_eq!(plain("Tap [WHOLE SONG] now"), "Tap WHOLE SONG now");
    }
}
