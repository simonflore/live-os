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
//! A part that moves with what is on the screen (a song with one step, the mixer's number of
//! strips) names a layout instead of pixels, `area: @mixer-sounds`: `anchor` works it out from
//! the same numbers the screen is laid out with. A window that covers the footer starts with
//! `covers: footer`, so the footer's topics from `common.md` stay out of its help.
//!
//! `buttons.md` has a topic per `common::device::Button` (its Rust name; `engine::controls::Button` is the same), with `label:` (what is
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
    ("fx-send", include_str!("../help/fx-send.md")),
    ("same-as", include_str!("../help/same-as.md")),
    ("rename", include_str!("../help/rename.md")),
    ("name", include_str!("../help/name.md")),
    ("rig-device", include_str!("../help/rig-device.md")),
    ("play", include_str!("../help/play.md")),
    ("play-notes", include_str!("../help/play-notes.md")),
    ("trying", include_str!("../help/trying.md")),
    ("touch", include_str!("../help/touch.md")),
    ("pads", include_str!("../help/pads.md")),
    ("morphs", include_str!("../help/morphs.md")),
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
    ("settings-pedals", include_str!("../help/settings-pedals.md")),
    ("settings-audio", include_str!("../help/settings-audio.md")),
    ("settings-features", include_str!("../help/settings-features.md")),
    ("settings-system", include_str!("../help/settings-system.md")),
    ("shortcuts", include_str!("../help/shortcuts.md")),
    ("setups", include_str!("../help/setups.md")),
    ("engine", include_str!("../help/engine.md")),
    ("levels", include_str!("../help/levels.md")),
    ("feedback", include_str!("../help/feedback.md")),
    ("updates", include_str!("../help/updates.md")),
    ("rig", include_str!("../help/rig.md")),
    ("rig-pc", include_str!("../help/rig-pc.md")),
    ("wifi", include_str!("../help/wifi.md")),
    ("library", include_str!("../help/library.md")),
    ("store", include_str!("../help/store.md")),
    ("welcome", include_str!("../help/welcome.md")),
    ("sounds", include_str!("../help/sounds.md")),
    ("samples-import", include_str!("../help/samples-import.md")),
    ("samples-chop", include_str!("../help/samples-chop.md")),
    ("samples-clean", include_str!("../help/samples-clean.md")),
    ("samples-send", include_str!("../help/samples-send.md")),
    ("samples-pads", include_str!("../help/samples-pads.md")),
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
    /// `area: @name`: a part whose place depends on the layout (see `anchor`).
    pub anchor: String,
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
    /// `covers: footer`: the window hides the footer, so common.md's footer topics are left out.
    pub covers_footer: bool,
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
            } else if let Some(c) = line.strip_prefix("covers:") {
                if c.trim() != "footer" {
                    return Err(format!("line {n}: covers: footer is the only cover"));
                }
                page.covers_footer = true;
            } else if !line.trim().is_empty() {
                if page.lead.is_empty() {
                    return Err(format!("line {n}: text before the first topic must start with lead:"));
                }
                page.lead.push(' ');
                page.lead.push_str(line.trim());
            }
            continue;
        };
        if let Some(a) = line.strip_prefix("area:").map(str::trim).and_then(|a| a.strip_prefix('@')) {
            if !ANCHORS.contains(&a) {
                return Err(format!("line {n}: no layout called @{a} (help::ANCHORS)"));
            }
            t.anchor = a.to_string();
            t.area = anchor(a, &Layout::default()).flatten();
        } else if let Some(a) = line.strip_prefix("area:") {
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
        let hidden = |t: &Topic| p.covers_footer && t.area.is_some_and(|a| a[1] >= FOOTER_Y);
        let common: Vec<Topic> = c.topics.into_iter().filter(|t| !hidden(t)).collect();
        p.topics.extend(common);
    }
    Some(p)
}

/// Where the footer starts on the 1280 x 800 screen.
const FOOTER_Y: f32 = 736.0;

/// What the parts that move depend on, read from the app when help opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Perform: the song has one step (no steps band, everything under it 132 px higher).
    pub one_step: bool,
    /// Perform: the Q-Links on stage are shown (the columns stop above them).
    pub perform_knobs: bool,
    /// Perform: a split board shows (a keyboard plays now); without one SOUNDS NOW takes its room.
    pub boards: bool,
    /// Mixer: its strips (sounds, line in, FX returns) and how many of them are sounds.
    pub strips: usize,
    pub sounds: usize,
    /// Setlist: the LIBRARY key shows (a band app with a library), SAVE shows (no setlist app).
    pub library: bool,
    pub standalone: bool,
}

impl Default for Layout {
    /// The demo set's look: a song with steps, pinned Q-Links, three sounds with the line in
    /// and two FX returns.
    fn default() -> Self {
        Layout { one_step: false, perform_knobs: true, boards: true, strips: 6, sounds: 3, library: false, standalone: false }
    }
}

impl Layout {
    pub fn of(app: &crate::App) -> Layout {
        use slint::Model;
        Layout {
            one_step: app.get_steps().row_count() <= 1,
            perform_knobs: app.get_show_perform_knobs(),
            boards: app.get_boards().row_count() > 0,
            strips: app.get_strips().row_count(),
            sounds: app.get_strip_sounds().max(0) as usize,
            library: app.get_library_on(),
            standalone: app.get_standalone(),
        }
    }
}

/// Every `area: @name` the help files may use.
pub const ANCHORS: &[&str] = &[
    "perform-now",
    "perform-prev-next",
    "perform-steps",
    "perform-songs",
    "perform-splits",
    "perform-coming",
    "perform-sounds",
    "perform-qlinks",
    "parts-bar",
    "parts-variations",
    "parts-start",
    "parts-import",
    "parts-cards",
    "mixer-sounds",
    "mixer-returns",
    "setlist-set",
    "setlist-jam",
    "setlist-new",
    "setlist-save",
    "setlist-library",
];

/// Where a part that moves is now: Some(Some(area)), Some(None) for a topic that stays without
/// a place on the screen, None for a part this layout doesn't show (the topic is left out).
/// The numbers are app.slint's and mixer.slint's own; a change there changes them here.
pub fn anchor(name: &str, l: &Layout) -> Option<Option<[f32; 4]>> {
    // Perform (app.slint, y = 72..736): flush 72px banner + 56px step rail = 128px, 760/518 split,
    // 108px docked Q-Links strip at y = 72 + 556 = 628.
    let work_y = if l.one_step { 72.0 } else { 72.0 + 128.0 };
    let work_bottom = if l.perform_knobs { 72.0 + 556.0 } else { 72.0 + 664.0 };
    let work_h = work_bottom - work_y;
    let ry = if l.one_step { 72.0 } else { 0.0 };
    let splits_h = if l.boards { 68.0 } else { 0.0 };
    let coming_h = if l.perform_knobs { 132.0 } else { 182.0 };
    let sounds_h = work_h - ry - splits_h - coming_h;
    let sounds_y = work_y + ry;
    let splits_y = sounds_y + sounds_h;
    let coming_y = splits_y + splits_h;
    // Mixer (mixer.slint at y = 72, sub-header 56px -> channels at y = 128, width 924px).
    let group_gap = if l.sounds > 0 && l.strips > l.sounds { 4.0 } else { 0.0 };
    let w = f32::min(168.0, (924.0 - group_gap) / (l.strips.max(1) as f32));
    let sounds_w = (l.sounds as f32) * w;
    let returns_w = (l.strips.saturating_sub(l.sounds) as f32) * w;
    // Setlist (app.slint, the keys from the right at y 86): `lib-x`, `save-x`, `new-x`, `jam-x`.
    let save_x = 1172.0 - 92.0 * if l.library { 2.0 } else { 1.0 };
    let new_x = save_x - if l.standalone { 92.0 } else { 0.0 };
    let jam_x = new_x - 92.0;
    let at = |x: f32, y: f32, w: f32, h: f32| Some(Some([x, y, w, h]));
    match name {
        "perform-now" if l.one_step => None,
        "perform-now" => at(196.0, 72.0, 812.0, 72.0),
        "perform-prev-next" if l.one_step => at(762.0, 72.0, 518.0, 72.0),
        "perform-prev-next" => at(0.0, 72.0, 1280.0, 72.0),
        "perform-steps" if l.one_step => None,
        "perform-steps" => at(0.0, 144.0, 1280.0, 56.0),
        "perform-songs" => at(0.0, work_y, 760.0, work_h),
        "perform-splits" if l.boards => at(762.0, splits_y, 518.0, splits_h),
        "perform-splits" => None,
        "perform-coming" => at(762.0, coming_y, 518.0, coming_h),
        "perform-sounds" => at(762.0, sounds_y, 518.0, sounds_h),
        "perform-qlinks" if l.perform_knobs => at(0.0, 628.0, 1280.0, 108.0),
        "perform-qlinks" => Some(None),
        // The PARTS tab inside Left Pane (`x: 16, y: work_y + 66, w: 728`).
        "parts-bar" => at(16.0, work_y + 66.0, 410.0, 60.0),
        "parts-variations" => at(16.0, work_y + 134.0, 252.0, 60.0),
        "parts-start" => at(444.0, work_y + 66.0, 208.0, 60.0),
        "parts-import" => at(668.0, work_y + 66.0, 76.0, 60.0),
        "parts-cards" => at(16.0, work_y + 202.0, 728.0, work_h - 210.0),
        "mixer-sounds" => at(0.0, 128.0, sounds_w.max(24.0), 608.0),
        "mixer-returns" => at(sounds_w + group_gap, 128.0, returns_w.max(24.0), 608.0),
        "setlist-set" => at(24.0, 90.0, jam_x - 40.0, 56.0),
        "setlist-jam" => at(jam_x, 86.0, 84.0, 56.0),
        "setlist-new" => at(new_x, 86.0, 84.0, 56.0),
        "setlist-save" if l.standalone => at(save_x, 86.0, 84.0, 56.0),
        "setlist-library" if l.library => at(1080.0, 86.0, 84.0, 56.0),
        "setlist-save" | "setlist-library" => None,
        _ => Some(None),
    }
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
    let mut p = page(id).unwrap_or_else(|| Page { title: "Help".into(), lead: format!("No help for this screen yet ({id})."), ..Default::default() });
    let layout = Layout::of(app);
    p.topics.retain_mut(|t| {
        if t.anchor.is_empty() {
            return true;
        }
        match anchor(&t.anchor, &layout) {
            Some(a) => {
                t.area = a;
                true
            }
            None => false,
        }
    });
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
    crate::shortcuts::fill(app);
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
    fn mixer_groups_follow_the_number_of_strips() {
        for sounds in 1..=8 {
            let l = Layout { strips: sounds + 3, sounds, ..Layout::default() };
            let s = anchor("mixer-sounds", &l).flatten().unwrap();
            let r = anchor("mixer-returns", &l).flatten().unwrap();
            // Flush console channels separated by a 4 px group divider inside the 924 px desk.
            assert!((r[0] - (s[0] + s[2] + 4.0)).abs() < 0.5, "{sounds} sounds: {s:?} {r:?}");
            assert!(r[0] + r[2] <= 924.0 + 0.5, "{sounds} sounds: {r:?}");
        }
        // The demo's six strips (3 sounds + line in + 2 returns): 153.33 px flush channels filling 924 px.
        assert_eq!(anchor("mixer-sounds", &Layout::default()), Some(Some([0.0, 128.0, 460.0, 608.0])));
    }

    #[test]
    fn a_one_step_song_has_no_steps_band_and_its_columns_move_up() {
        let one = Layout { one_step: true, ..Layout::default() };
        assert_eq!(anchor("perform-now", &one), None);
        assert_eq!(anchor("perform-steps", &one), None);
        let songs = anchor("perform-songs", &one).flatten().unwrap();
        assert_eq!(songs[1], 72.0, "{songs:?}");
        let full = anchor("perform-songs", &Layout::default()).flatten().unwrap();
        assert_eq!(songs[1] + songs[3], full[1] + full[3], "both columns stop above the Q-Links");
        // Without pinned Q-Links the right column (ending in Coming up) runs down to the footer.
        let free = Layout { perform_knobs: false, ..Layout::default() };
        let coming = anchor("perform-coming", &free).flatten().unwrap();
        assert_eq!(coming[1] + coming[3], 736.0);
        assert_eq!(anchor("perform-qlinks", &free), Some(None));
    }

    #[test]
    fn setlist_keys_line_up_from_the_right() {
        let all = Layout { library: true, standalone: true, ..Layout::default() };
        let x = |n: &str, l: &Layout| anchor(n, l).flatten().map(|a| a[0]);
        assert_eq!(x("setlist-library", &all), Some(1080.0));
        assert_eq!(x("setlist-save", &all), Some(988.0));
        assert_eq!(x("setlist-new", &all), Some(896.0));
        assert_eq!(x("setlist-jam", &all), Some(804.0));
        let plain = Layout::default();
        assert_eq!(anchor("setlist-save", &plain), None);
        assert_eq!(anchor("setlist-library", &plain), None);
        assert_eq!(x("setlist-jam", &plain), Some(988.0));
    }

    #[test]
    fn an_unknown_layout_names_the_line() {
        let e = parse("# P\nlead: x\n## A\narea: @nowhere\n").unwrap_err();
        assert!(e.contains("line 4"), "{e}");
    }

    #[test]
    fn brackets_drop() {
        assert_eq!(plain("Tap [WHOLE SONG] now"), "Tap WHOLE SONG now");
    }
}
