// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Build step 6: the stage screens, Perform and Setlist, in Slint with the software renderer.
//!
//! `Stage` holds the set and the position and moves it (Next, a step tap, a song pick). `view` and `chords`
//! work out what the screens show; `apply` copies that into the Slint `App`. On the Mac (and in `mpc-ui --dry`
//! on the unit) the screens render into an offscreen buffer; on the unit `mpc-ui` runs them on Slint's
//! linuxkms backend.

pub mod chords;
pub mod control;
pub mod demo;
pub mod engine;
pub mod enginestats;
pub mod levels;
pub mod help;
pub mod library;
pub mod setups;
pub mod shortcuts;
pub mod panel;
pub mod s4;
pub mod s4draw;
pub mod presets;
pub mod reporting;
pub mod pulls;
pub mod mixer;
pub mod samples;
pub mod sound;
pub mod sounds;
pub mod store;
pub mod thumbs;
pub mod touch;
pub mod updates;
pub mod view;
pub mod web;
pub mod welcome;
pub mod wifi;

use std::cell::RefCell;
use std::rc::Rc;

use setlist::{Position, Set};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RenderingRotation, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, Model, ModelRc, PhysicalSize, PlatformError, Rgb8Pixel, SharedString, VecModel};

slint::include_modules!();

/// Logical (landscape) size the player sees.
pub const LANDSCAPE_W: u32 = 1280;
pub const LANDSCAPE_H: u32 = 800;
/// Physical panel size (portrait). Seen 2026-12-06: DSI-1, one mode 800x1280.
pub const PANEL_W: u32 = 800;
pub const PANEL_H: u32 = 1280;
/// Value for `SLINT_KMS_ROTATION`: Slint's "rotate 90° to the left", which puts the landscape top edge
/// on the panel's left edge, as the MPC app does. The rotation test checks this mapping.
pub const KMS_ROTATION: &str = "270";

/// `SLINT_KMS_ROTATION` for a panel whose modes (`/sys/class/drm/*/modes`) are `modes`: the
/// Key 37's portrait 800x1280 turns (`KMS_ROTATION`), a landscape panel does not ("0"). Ours
/// (2026-12-13): other Gen 2 models' panels are not seen; this keeps a landscape one upright.
pub fn kms_rotation_for(modes: &str) -> &'static str {
    let first = modes.lines().next().unwrap_or("");
    let size = first.split_once('x').and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().ok()?)));
    match size {
        Some((w, h)) if w > h => "0",
        _ => KMS_ROTATION,
    }
}

/// `kms_rotation_for` this unit's connected panel (the first connected DRM connector).
pub fn kms_rotation() -> &'static str {
    let mut dirs: Vec<_> = std::fs::read_dir("/sys/class/drm").map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    dirs.sort();
    for d in dirs {
        if std::fs::read_to_string(d.join("status")).is_ok_and(|s| s.trim() == "connected") {
            return kms_rotation_for(&std::fs::read_to_string(d.join("modes")).unwrap_or_default());
        }
    }
    KMS_ROTATION
}

/// Where the touch orientation can be set when `MPC_UI_TOUCH` is not (the same words: swap,
/// flipx, flipy, landscape), for a model whose touch lands in the wrong place.
pub const TOUCH_FILE: &str = "/storage/mpc-live-os/live/touch";
/// The current step's colour, `Palette.amber` in ui/app.slint (tests count it).
pub const AMBER_RGB: [u8; 3] = [0xff, 0x6a, 0x13];
/// The chord chart area on the Perform screen, as placed in ui/app.slint.
pub const CHORD_X: u32 = 16;

/// Whether a chord chart's section is the step playing now: the same name, or the step is a
/// numbered repeat of it ("Chorus" for "Chorus 2").
pub fn section_is_current(section: &str, step: &str) -> bool {
    let (a, b) = (section.trim().to_lowercase(), step.trim().to_lowercase());
    !a.is_empty() && (a == b || b.strip_prefix(&a).is_some_and(|r| r.trim().chars().all(|c| c.is_ascii_digit()) && !r.trim().is_empty()))
}
pub const CHORD_Y: u32 = 72 + 128 + 66;
pub const CHORD_W: f32 = 728.0;
pub const CHORD_H: f32 = 462.0;
/// The chart's height when the Perform Q-Links take the bottom of the area.
pub const CHORD_H_WITH_KNOBS: f32 = 354.0;
/// How far the chart (and the rest under the steps band) lifts: 0 on a multi-step song, and the
/// full 128 px hero + step rail on a one-step song.
pub const CHORD_LIFT: f32 = 0.0;
pub const CHORD_LIFT_ONE_STEP: f32 = 128.0;

/// Something is pinned to a Perform Q-Link on this step: the page shows them under the chords.
pub fn has_perform_knobs(stage: &Stage) -> bool {
    stage.sound.as_ref().is_some_and(|v| v.perform.iter().any(|k| !k.name.is_empty()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Perform,
    Setlist,
    Sound,
    Mixer,
}

/// Where the set on screen came from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// No cached set yet: the built-in demo.
    Demo,
    /// The cached copy on the device.
    Cached,
    /// Fetched from its source just now.
    Fresh,
}

/// The set, the position in it and what the status lights say.
pub struct Stage {
    pub set: Set,
    pub pos: Position,
    pub source: Source,
    /// The last sync failed (the set on screen is the offline copy).
    pub sync_error: Option<String>,
    pub syncing: bool,
    /// The live engine's last view; None while no engine is connected.
    pub sound: Option<rig::proto::View>,
}

impl Stage {
    pub fn new(set: Set, source: Source, pos: Position) -> Stage {
        let pos = set.clamp_position(pos);
        Stage { set, pos, source, sync_error: None, syncing: false, sound: None }
    }

    /// Next (footswitch or the Next key). False when nothing happens: past the end of the set.
    pub fn next(&mut self) -> bool {
        self.go(self.set.next_position(self.pos))
    }

    /// One step back inside the song.
    pub fn prev(&mut self) -> bool {
        self.go(self.set.prev_position(self.pos))
    }

    /// A tap on the step strip.
    pub fn step(&mut self, index: usize) -> bool {
        self.go(self.set.step_position(self.pos.song, index))
    }

    /// A pick from the setlist.
    pub fn pick(&mut self, song: usize) -> bool {
        self.go(self.set.song_position(song))
    }

    fn go(&mut self, p: Option<Position>) -> bool {
        match p {
            Some(p) if p != self.pos => {
                self.pos = p;
                true
            }
            _ => false,
        }
    }

    /// A new copy of the set (after a sync). The position follows the same placed song when it is still
    /// there, at the same step if that still exists.
    pub fn replace_set(&mut self, set: Set, source: Source) {
        let entry = self.set.song(self.pos.song).map(|s| s.entry_id.clone());
        let same = entry.and_then(|e| set.songs().position(|s| s.entry_id == e));
        let pos = match same {
            Some(song) => Position { song, step: self.pos.step },
            None if self.set.setlist_id == set.setlist_id => self.pos,
            None => Position::start(),
        };
        self.pos = set.clamp_position(pos);
        self.set = set;
        self.source = source;
    }

    /// The set light: green with the copy's date, orange when there is no real set.
    pub fn set_status(&self) -> (String, bool) {
        let synced = self.set.synced_at.as_deref().map(|s| s.replacen('T', " ", 1).trim_end_matches('Z').get(..16).unwrap_or(s).to_string());
        match (&self.source, &self.sync_error, synced) {
            (Source::Demo, _, _) if self.set.songs().next().is_none() => ("Set: none yet".into(), false),
            (Source::Demo, _, _) => ("Set: demo".into(), false),
            (_, Some(_), Some(t)) => (format!("Set: offline copy, {t} UTC"), true),
            (Source::Fresh, None, _) => ("Set: synced just now".into(), true),
            (_, _, Some(t)) => (format!("Set: cached {t} UTC"), true),
            (_, _, None) => ("Set: cached".into(), true),
        }
    }

    /// The set tile's value in the top bar.
    pub fn set_short(&self) -> &'static str {
        match (&self.source, &self.sync_error) {
            (Source::Demo, _) if self.set.songs().next().is_none() => "NO SET",
            (Source::Demo, _) => "DEMO",
            (_, Some(_)) => "OFFLINE",
            (Source::Fresh, None) => "SYNCED",
            _ => "CACHED",
        }
    }

    /// The setlist page's line under the set's name.
    pub fn set_detail(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(d) = &self.set.date {
            parts.push(d.clone());
        }
        let n = self.set.songs().count();
        parts.push(format!("{n} song{}", if n == 1 { "" } else { "s" }));
        if let Some(e) = &self.sync_error {
            parts.push(format!("last sync failed: {e}"));
        }
        parts.join("  ·  ")
    }
}

fn s(x: &str) -> SharedString {
    x.into()
}

fn row(r: &view::Row) -> Row {
    Row {
        kind: match r.kind {
            view::RowKind::Song => 0,
            view::RowKind::Break => 1,
            view::RowKind::Cue => 2,
            view::RowKind::Line => 3,
        },
        number: s(&r.number),
        title: s(&r.title),
        detail: s(&r.detail),
        medley: s(&r.medley),
        song: r.song.map_or(-1, |i| i as i32),
        current: r.current,
        done: r.done,
        kinds: slint::ModelRc::new(slint::VecModel::from(r.kinds.clone())),
        not_gapless: r.not_gapless,
        col: 0,
        gy: 0.0,
    }
}

/// `keep` for setlist rows: a row whose step kinds are unchanged keeps its old `kinds` model,
/// since Slint compares models by pointer and a new one would make every row count as changed
/// (and be redrawn) on each view.
/// `at` places the rows in the Perform song grid (column, y); empty for the other lists.
fn keep_rows<'a>(current: ModelRc<Row>, rows: impl Iterator<Item = &'a view::Row>, at: &[(usize, f32)]) -> ModelRc<Row> {
    let new: Vec<Row> = rows
        .enumerate()
        .map(|(i, r)| {
            let mut row = row(r);
            if let Some((col, y)) = at.get(i) {
                (row.col, row.gy) = (*col as i32, *y);
            }
            if let Some(old) = current.row_data(i) {
                if old.kinds.iter().eq(r.kinds.iter().copied()) {
                    row.kinds = old.kinds;
                }
            }
            row
        })
        .collect();
    keep(current, new)
}

/// Copies the stage into the screens. The page shown is left as it is.
pub fn apply(app: &App, stage: &Stage) {
    let v = view::perform(&stage.set, stage.pos);
    app.set_set_line(s(&v.set_line));
    app.set_song(s(&v.song));
    app.set_medley(s(&v.medley));
    app.set_key(s(&v.key));
    app.set_tempo(s(&v.tempo));
    app.set_meter(s(&v.meter));
    app.set_prev_name(s(&v.prev_name));
    app.set_prev_is_song(v.prev_is_song);
    app.set_at_start(v.at_start);
    app.set_cur_name(s(&v.cur_name));
    app.set_cur_program(s(&v.cur_program));
    app.set_step_no(v.step_no as i32);
    app.set_step_count(v.step_count as i32);
    app.set_next_name(s(&v.next_name));
    app.set_cur_kind(rig::kind::StepKind::of(&v.cur_name).index());
    app.set_next_kind(if v.next_is_song { 0 } else { rig::kind::StepKind::of(&v.next_name).index() });
    app.set_next_hint(s(&v.next_hint));
    app.set_next_is_song(v.next_is_song);
    app.set_at_end(v.at_end);
    app.set_next_song(s(&v.next_song));
    let cells = |cells: &[view::StepCell]| -> Vec<StepCell> {
        cells
            .iter()
            .map(|c| StepCell {
                label: s(&c.label),
                kind: c.kind,
                state: match c.state {
                    view::StepState::Past => 0,
                    view::StepState::Current => 1,
                    view::StepState::Upcoming => 2,
                },
                song: c.song.map_or(-1, |i| i as i32),
                step: c.step as i32,
            })
            .collect()
    };
    app.set_steps(keep(app.get_steps(), cells(&v.steps)));
    app.set_strip(keep(app.get_strip(), cells(&v.strip)));
    app.set_medley_line(s(&v.medley_line));
    app.set_medley_no(v.medley_no as i32);

    let knobs = has_perform_knobs(stage);
    app.set_show_perform_knobs(knobs);
    let lift = if v.strip.len() <= 1 { CHORD_LIFT_ONE_STEP } else { CHORD_LIFT };
    let lay = chords::layout(&v.chords, CHORD_W, if knobs { CHORD_H_WITH_KNOBS } else { CHORD_H } + lift);
    let items = chord_items(&lay, &v.cur_name);
    app.set_chords(keep(app.get_chords(), items));
    app.set_chords_cut(lay.cut);
    app.set_coming(keep_rows(app.get_coming(), v.coming.iter(), &[]));
    // Play (simple mode): the chords over the whole left column, under the steps strip when the
    // song has more than one step; the next song, and whether a break comes first.
    let play_h = if v.steps.len() > 1 { PLAY_CHORD_H_STEPS } else { PLAY_CHORD_H };
    let lay = chords::layout(&v.chords, PLAY_CHORD_W, play_h);
    app.set_play_chords(keep(app.get_play_chords(), chord_items(&lay, &v.cur_name)));
    app.set_play_chords_cut(lay.cut);
    let (title, detail) = next_song_line(&v.coming);
    app.set_play_next_title(s(&title));
    app.set_play_next_detail(s(&detail));
    let not_gapless: &[usize] = stage.sound.as_ref().map_or(&[], |v| &v.not_gapless);
    app.set_play_next_not_gapless(not_gapless.contains(&(stage.pos.song + 1)));

    let mut rows = view::setlist_rows(&stage.set, stage.pos);
    view::mark_not_gapless(&mut rows, not_gapless);
    app.set_current_row(rows.iter().position(|r| r.current).unwrap_or(0) as i32);
    app.set_rows(keep_rows(app.get_rows(), rows.iter(), &[]));
    let songs: Vec<view::Row> = rows.iter().filter(|r| r.kind == view::RowKind::Song).cloned().collect();
    app.set_current_song(songs.iter().position(|r| r.current).unwrap_or(0) as i32);
    let grid = view::song_grid(&songs);
    app.set_songs(keep_rows(app.get_songs(), songs.iter(), &grid.tiles));
    let bands: Vec<MedleyBand> = grid
        .bands
        .iter()
        .map(|b| MedleyBand { col: b.col as i32, cols: b.cols as i32, y: b.y, name: s(&b.name), current: b.current })
        .collect();
    app.set_medley_bands(keep(app.get_medley_bands(), bands));
    app.set_add_col(grid.add.0 as i32);
    app.set_add_y(grid.add.1);
    app.set_grid_h(grid.height);
    app.set_current_song_y(grid.current_y);

    app.set_set_name(s(&stage.set.name));
    app.set_set_detail(s(&stage.set_detail()));
    let (text, ok) = stage.set_status();
    app.set_set_status(s(&text));
    app.set_set_ok(ok);
    app.set_set_short(s(stage.set_short()));
    // Ours: the MPC as band host and clock is the next slice of step 6; until then the light says so.
    app.set_band_status(s("Band: not connected"));
    app.set_band_ok(false);
    app.set_syncing(stage.syncing);
    apply_sound(app, stage.sound.as_ref());
}

/// Play's chord sheet: the left column's width and height under the top margin, with and without the
/// steps strip (ui/play.slint).
pub const PLAY_CHORD_W: f32 = 900.0;
pub const PLAY_CHORD_H: f32 = 638.0;
pub const PLAY_CHORD_H_STEPS: f32 = 566.0;

fn chord_items(lay: &chords::Layout, cur_name: &str) -> Vec<ChordItem> {
    lay.items
        .iter()
        .map(|p| ChordItem {
            kind: match p.kind {
                chords::Kind::Chords => 0,
                chords::Kind::Section => 1,
                chords::Kind::Comment => 2,
                _ => 3,
            },
            text: s(&p.text),
            tone: if p.kind == chords::Kind::Section { rig::kind::StepKind::of(&p.text).index() } else { 0 },
            current: p.kind == chords::Kind::Section && section_is_current(&p.text, cur_name),
            in_group: p.in_group,
            x: p.x,
            y: p.y,
            w: p.width,
            size: p.size,
        })
        .collect()
}

/// The next song in the set and its key and tempo, "after the break" when a break comes first;
/// empty at the end of the set.
pub fn next_song_line(coming: &[view::Row]) -> (String, String) {
    let Some(i) = coming.iter().position(|r| r.kind == view::RowKind::Song) else { return (String::new(), String::new()) };
    let r = &coming[i];
    let after = coming[..i].iter().any(|r| r.kind == view::RowKind::Break);
    let detail = match (r.detail.is_empty(), after) {
        (_, false) => r.detail.clone(),
        (true, true) => "after the break".into(),
        (false, true) => format!("{} · after the break", r.detail),
    };
    (r.title.clone(), detail)
}

/// What a step uses that Simple mode can't edit: it plays, so Play names it.
pub fn play_extras(v: &rig::proto::View) -> Vec<String> {
    let mut out = Vec::new();
    for l in &v.layers {
        let name = layer_title(l);
        if l.arp.is_some() {
            out.push(format!("Arp on {name}"));
        }
        // A scale lock changes which notes sound, and Simple has no Touch page to show it.
        if l.scale.is_some() {
            out.push(format!("Scale lock on {name}"));
        }
        if !l.morphs.is_empty() {
            out.push(format!("Morph on {name}"));
        }
        if let Some(m) = &l.midi_out {
            out.push(format!("MIDI out · {}", m.device));
        }
        if l.insert.is_some() {
            out.push(format!("FX chain on {name}"));
        }
    }
    if v.scene > 0 {
        out.push("Scene II".into());
    }
    // Three fit beside OPEN IN FULL; the rest are counted in the third.
    if out.len() > PLAY_EXTRAS {
        let more = out.len() - (PLAY_EXTRAS - 1);
        out.truncate(PLAY_EXTRAS - 1);
        out.push(format!("+{more} more"));
    }
    out
}

/// The engine's name for what the screen shows (ui/app.slint, `shown`): a page, or the Mixer or
/// Samples sheet over it; page 0 is Play in Simple mode.
pub fn screen_name(shown: i32, simple: bool) -> &'static str {
    match shown {
        0 if simple => "play",
        p => ["perform", "setlist", "sound", "mixer", "samples", "chop", "clean", "send", "padboard"].get(p as usize).copied().unwrap_or("perform"),
    }
}

/// What a new engine is told is up, so its wheel, pads and Q-Links act for that screen: the
/// sheet that is open, not the page under it.
pub fn screen_now(app: &App, simple: bool) -> &'static str {
    screen_name(app.get_shown(), simple)
}

/// What Play's "Also on this step" line has room for.
pub const PLAY_EXTRAS: usize = 3;

/// Play's four Q-Links: the picked sound's first three on the page shown, then its level.
pub fn play_knobs(v: &rig::proto::View) -> Vec<KnobItem> {
    if v.play_fx {
        // The FX row: the engine names all four (reverb, delay, decay, time).
        return (0..4)
            .map(|i| {
                let k = v.knobs.get(i).cloned().unwrap_or_default();
                KnobItem { name: s(&k.name), display: s(&k.display), value: k.value, touched: v.touched as usize == i + 1, ..Default::default() }
            })
            .collect();
    }
    let mut out: Vec<KnobItem> = (0..3)
        .map(|i| {
            let k = v.knobs.get(i).cloned().unwrap_or_default();
            KnobItem { name: s(&k.name), display: s(&k.display), value: k.value, touched: v.touched as usize == i + 1, ..Default::default() }
        })
        .collect();
    let level = v.layers.get(v.selected).map(|l| l.level_db);
    out.push(KnobItem {
        name: s(if level.is_some() { "Level" } else { "" }),
        display: s(&level.map(sound::level_text).unwrap_or_default()),
        value: level.map_or(0.0, |db| ((db + 40.0) / 52.0).clamp(0.0, 1.0)),
        touched: v.touched == 4,
        ..Default::default()
    });
    out
}

/// The FX row's line at rest: how much of the lit sounds goes to the step's reverb and delay.
pub fn play_fx_line(v: &rig::proto::View) -> String {
    let lit: Vec<&rig::proto::LayerView> = v.layers.iter().filter(|l| !l.mute).collect();
    let amount = |u: usize, on: bool| {
        let sum: f32 = lit.iter().map(|l| l.sends.get(u).copied().unwrap_or(0.0)).sum();
        let avg = if lit.is_empty() { 0.0 } else { sum / lit.len() as f32 };
        if !on || avg <= 0.0 { "off".to_string() } else { format!("{:.0}%", avg * 100.0) }
    };
    format!("Reverb {}   ·   Delay {}", amount(0, v.reverb_on), amount(1, v.delay_on))
}

thread_local! {
    /// The position Play last showed: a step change folds the open sound.
    static PLAY_AT: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
    /// The last view's hand on Play: the Q-Link touched, the sound picked, the FX row, the value.
    static PLAY_HAND: std::cell::Cell<Option<(u8, usize, bool, Option<f32>)>> = const { std::cell::Cell::new(None) };
    /// The last view's song, step and sounds (their plugins), for the name sheet.
    static RENAME_FOR: RefCell<Option<RenameFor>> = const { RefCell::new(None) };
    /// The last auditioned preset (tab, source, name), so the My presets grid auto-follows the
    /// wheel and closes cleanly when Wheel Push commits.
    static LAST_TRYING: RefCell<Option<(i32, String, String)>> = const { RefCell::new(None) };
}

type RenameFor = (usize, usize, Vec<String>);

/// A new app starts with no last view: what Play and the name sheet remember is per screen.
fn forget_last_view() {
    PLAY_AT.with(|p| p.set(None));
    PLAY_HAND.with(|h| h.set(None));
    RENAME_FOR.with(|r| *r.borrow_mut() = None);
    LAST_TRYING.with(|t| *t.borrow_mut() = None);
}

fn apply_play(app: &App, v: &rig::proto::View) {
    app.set_simple(v.simple);
    app.set_notes(v.notes);
    app.set_browse_name(s(v.browse.as_deref().unwrap_or("")));
    let t = v.trying.clone().unwrap_or_default();
    let trying_tab = if t.kind == "sound" { 1 } else { 0 };
    app.set_trying_name(s(&t.name));
    app.set_trying_from(s(&t.from));
    app.set_trying_sounds(s(&t.sounds.join("  ·  ")));
    app.set_trying_count(s(&if t.total > 0 { format!("{} / {}", t.index, t.total) } else { String::new() }));
    app.set_trying_tab(trying_tab);
    app.set_trying_letter(s(&t.letter));
    app.set_trying_source(s(&t.source));
    let now_trying = (!t.name.is_empty()).then(|| (trying_tab, t.source.clone(), t.name.clone()));
    let prev_trying = LAST_TRYING.with(|c| c.replace(now_trying.clone()));
    if prev_trying.is_some() && now_trying.is_none() && app.get_bank_open() {
        app.set_bank_open(false);
    } else if app.get_bank_open() && now_trying.is_some() && now_trying != prev_trying {
        if let Some((tab, src, name)) = now_trying {
            app.set_bank_tab(tab);
            app.set_bank_source(s(&src));
            if let Some(lib) = v.library.as_deref() {
                let source = rig::library::Source::parse(&src);
                let letter = app.get_bank_letter().chars().next();
                if let Some(pg) = presets::page_of(lib, tab, source, letter, &name) {
                    app.set_bank_page(pg as i32);
                } else {
                    app.set_bank_letter("".into());
                    if let Some(pg) = presets::page_of(lib, tab, source, None, &name) {
                        app.set_bank_page(pg as i32);
                    }
                }
            }
        }
    }
    app.set_play_knobs(keep(app.get_play_knobs(), play_knobs(v)));
    app.set_play_fx(v.play_fx);
    app.set_play_fx_line(s(&play_fx_line(v)));
    app.set_play_extras(keep(app.get_play_extras(), play_extras(v).iter().map(|e| s(e)).collect()));
    let at = (v.song, v.step);
    if PLAY_AT.with(|p| p.replace(Some(at))).is_some_and(|was| was != at) {
        app.set_play_open(false);
    }
    // The name sheet holds only a row number: when the step or the sound in that row changes
    // under it, Done would name another sound, so it closes (2026-12-10).
    // Views come every 80 ms, so the last one is what the sheet was opened on.
    let now: RenameFor = (v.song, v.step, v.layers.iter().map(|l| l.plugin.clone()).collect());
    let was = RENAME_FOR.with(|r| r.replace(Some(now.clone())));
    // A song's or a set's name (a negative row) has no sound under it.
    if app.get_rename_open() && app.get_rename_layer() >= 0 {
        let l = app.get_rename_layer() as usize;
        if was.is_some_and(|w| (w.0, w.1, w.2.len(), w.2.get(l)) != (now.0, now.1, now.2.len(), now.2.get(l))) {
            app.set_rename_open(false);
        }
    }
    // A hand on a Q-Link opens the sound it turns: a new touch, or a turn. A hand only resting
    // there doesn't, so a tap outside folds the sound for good (2026-12-10: every view, 80 ms
    // apart, reopened it while the engine kept `touched`).
    let hand = (v.touched, v.selected, v.play_fx, play_knobs(v).get((v.touched as usize).wrapping_sub(1)).map(|k| k.value));
    let before = PLAY_HAND.with(|h| h.replace(Some(hand)));
    let new_touch = before.is_none_or(|b| b.0 != hand.0);
    let turned = before.is_some_and(|b| (b.1, b.2) == (hand.1, hand.2) && b.3 != hand.3);
    if v.touched != 0 && !v.layers.is_empty() && (new_touch || turned) {
        app.set_play_open(true);
    }
}

/// A pedal of an effects board as the screen draws it: a unit in its family's colour, a
/// plugin in the colour of the family its name says (a reverb, a delay...), else the rack's.
fn pedal_item(p: &rig::proto::PedalView) -> PedalItem {
    use rig::fxunits::{FAMILIES, TYPES};
    let fam = if p.unit >= 0 {
        TYPES[(p.kind as usize).min(TYPES.len() - 1)].family as usize
    } else {
        plugin_family(&p.name)
    };
    let f = FAMILIES[fam.min(FAMILIES.len() - 1)];
    let (icon, tone) = if fam == 0 { ("fx", [127, 61, 24]) } else { (f.icon, f.rgb) };
    PedalItem {
        unit: p.unit,
        plugin: p.plugin,
        name: s(&p.name),
        maker: s(&p.maker),
        icon: s(icon),
        color: rgb(sound::pad_to_screen(tone)),
        on: p.on,
        selected: p.selected,
        panel: p.panel,
    }
}

/// The FX family (`fxunits::FAMILIES`) an effect plugin's name says it is in, 0 when it says none.
pub fn plugin_family(name: &str) -> usize {
    // Whole words that start with a keyword: "Compressor" is a comp, "Champ" is no amp.
    let n = name.to_lowercase();
    let words: Vec<&str> = n.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |keys: &[&str]| words.iter().any(|w| keys.iter().any(|k| w.starts_with(k)));
    // Delays before reverbs: a "Space Echo" is a delay.
    if has(&["delay", "echo"]) {
        2
    } else if has(&["reverb", "hall", "plate", "room", "verb", "space"]) {
        1
    } else if has(&["chorus", "phaser", "flang", "ensemble", "vibe"]) {
        3
    } else if has(&["trem", "wah", "wobble", "autopan", "pan"]) {
        4
    } else if has(&["amp", "drive", "overdrive", "dist", "fuzz", "rodent", "crunch", "tube"]) {
        5
    } else if has(&["comp", "limit", "fet", "dynamic"]) {
        6
    } else if has(&["eq", "filter"]) {
        7
    } else if has(&["rotary", "leslie"]) {
        8
    } else {
        0
    }
}

/// The effects board the Sound page shows (a sound's or a shared send's), and the shared sends
/// for the FX page.
fn apply_pedal_board(app: &App, v: &rig::proto::View) {
    let pedals: Vec<PedalItem> = v.fx_pedals.iter().map(pedal_item).collect();
    let plugins = v.fx_pedals.iter().filter(|p| p.plugin >= 0).count();
    let units = v.fx_pedals.iter().filter(|p| p.unit >= 0).count();
    let rack_here = v.has_rack_plugin && v.board_bus.is_none_or(|r| r < v.racks.len());
    app.set_board_add_plugin(plugins < rig::sounds::MAX_FX_PLUGINS);
    app.set_board_add_unit(rack_here && units < rig::fxunits::UNITS);
    app.set_board_bus(v.board_bus.map_or(-1, |r| r as i32));
    app.set_board_pick(v.fx_pedals.iter().position(|p| p.selected).map_or(-1, |i| i as i32));
    app.set_pedal_board(keep(app.get_pedal_board(), pedals));
    let buses: Vec<BusItem> = v
        .buses
        .iter()
        .map(|b| {
            let pedals: Vec<PedalItem> = b.pedals.iter().map(pedal_item).collect();
            let on: Vec<&str> = b.pedals.iter().filter(|p| p.on).map(|p| p.name.as_str()).collect();
            BusItem {
                name: s(&if on.is_empty() { "Empty".to_string() } else { on.join(" · ") }),
                live: !on.is_empty(),
                pedals: std::rc::Rc::new(slint::VecModel::from(pedals)).into(),
                return_db: b.return_db,
            }
        })
        .collect();
    app.set_buses(keep(app.get_buses(), buses));
}

/// The chain the Sound page edits, as a pedalboard: the units in use, the unit a new one goes
/// in, the latency the units that are on add, and every unit's type for the picker.
fn apply_chain(app: &App, v: &rig::proto::View) {
    use rig::fxunits::{FAMILIES, TYPES, UNIT_MS};
    let editing = v.editing_rack.is_some() || v.editing_insert;
    app.set_chain_shown(editing && v.units.len() == rig::fxunits::UNITS);
    let pedals: Vec<FxPedal> = v
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.kind != 0)
        .map(|(i, u)| {
            let t = TYPES[(u.kind as usize).min(TYPES.len() - 1)];
            let f = FAMILIES[t.family as usize];
            FxPedal { unit: i as i32, name: s(t.label), family: s(f.name), icon: s(f.icon), color: rgb(sound::pad_to_screen(f.rgb)), on: u.on, selected: i == v.section }
        })
        .collect();
    let on = v.units.iter().filter(|u| u.on).count();
    app.set_chain_ms(s(&if on == 0 { String::new() } else { format!("+{:.0} MS", on as f32 * UNIT_MS) }));
    app.set_chain_full(pedals.len() >= rig::fxunits::UNITS);
    app.set_fx_pedals(keep(app.get_fx_pedals(), pedals));
    let kinds: Vec<i32> = v.units.iter().map(|u| u.kind as i32).collect();
    app.set_fx_unit_kinds(keep(app.get_fx_unit_kinds(), kinds));
    let sel = v.units.get(v.section).filter(|u| u.kind != 0);
    app.set_fx_unit_name(s(&sel.map(|u| TYPES[(u.kind as usize).min(TYPES.len() - 1)].label.to_string()).unwrap_or_default()));
    let types: Vec<usize> = v.units.iter().map(|u| u.kind as usize).collect();
    app.set_fx_free(rig::fxunits::free_unit(&types, &[]).map_or(-1, |u| u as i32));
    app.set_fx_unit(if sel.is_some() { v.section as i32 } else { -1 });
    if app.get_fx_types().row_count() == 0 {
        let mut pos = [0i32; FAMILIES.len()];
        let types: Vec<FxType> = TYPES
            .iter()
            .map(|t| {
                let p = pos[t.family as usize];
                pos[t.family as usize] += 1;
                FxType { family: t.family as i32, pos: p, name: s(t.label) }
            })
            .collect();
        app.set_fx_types(Rc::new(VecModel::from(types)).into());
        let fams: Vec<FxFamily> = FAMILIES.iter().map(|f| FxFamily { name: s(f.name), icon: s(f.icon), color: rgb(sound::pad_to_screen(f.rgb)) }).collect();
        app.set_fx_families(Rc::new(VecModel::from(fams)).into());
    }
}

fn rgb(c: [u8; 3]) -> slint::Color {
    slint::Color::from_rgb_u8(c[0], c[1], c[2])
}

/// The engine's view into the Sound page and the sounds-now panel. Without an engine: empty.
pub fn apply_sound(app: &App, v: Option<&rig::proto::View>) {
    app.set_engine_ok(v.is_some());
    let (health, warn) = v.map_or((String::new(), false), sound::health);
    app.set_engine_health(health.into());
    app.set_engine_warn(warn);
    app.set_engine_short(s(&v.map(sound::engine_short).unwrap_or_default()));
    let empty = rig::proto::View::default();
    let v = v.unwrap_or(&empty);
    app.set_tempo_tapped(v.tempo_tapped.map(|t| format!("{t:.0}")).unwrap_or_default().into());
    app.set_step_tempo(s(&v.step_tempo));
    app.set_follow(s(&v.follow));
    app.set_tempo_followed(if v.tempo_followed > 0.0 { format!("{:.0}", v.tempo_followed).into() } else { Default::default() });
    app.set_tempo_source(s(match v.tempo_source.as_str() {
        "line_left" => "line L",
        "line_right" => "line R",
        "midi_clock" => "MIDI clock",
        _ => "line L+R",
    }));
    let keys = sound::key_view(&v.layers, v.keybed_octave);
    app.set_key_count((keys.1 - keys.0) as i32 + 1);
    let k = v.keybed_octave as i32 * 12;
    let (bed_lo, bed_hi) = (
        (sound::KEYBED_LO as i32 + k).clamp(0, 127) as u8,
        (sound::KEYBED_HI as i32 + k).clamp(0, 127) as u8,
    );
    app.set_keybed_from(sound::on_keys(bed_lo, keys));
    app.set_keybed_to(sound::on_keys(bed_hi, keys));
    app.set_keybed_octave(v.keybed_octave as i32);
    app.set_keybed_text(s(&if v.keybed_octave == 0 { String::new() } else { format!("KEYS {} – {}", sound::note_name(bed_lo), sound::note_name(bed_hi)) }));
    app.set_key_lo(keys.0 as i32);
    // The KEYS tab shows the selected sound only: the keybed and its zone, C to C, so a sound on
    // the MPC's keys gets 37 keys big enough to read rather than every sound's span.
    if let Some(l) = v.layers.get(v.selected) {
        let span = sound::key_view(std::slice::from_ref(l), v.keybed_octave);
        app.set_sel_keys(SelKeys {
            lo: span.0 as i32,
            count: (span.1 - span.0) as i32 + 1,
            from: sound::on_keys(l.lo, span),
            to: sound::on_keys(l.hi, span),
            win_from: sound::on_keys(bed_lo, span),
            win_to: sound::on_keys(bed_hi, span),
        });
    }
    let down = sound::keys_held(&v.keys_down);
    let model = app.get_keys_down();
    if model.row_count() != down.len() || model.iter().zip(&down).any(|(a, b)| a != *b) {
        app.set_keys_down(Rc::new(VecModel::from(down)).into());
    }
    let layers: Vec<LayerItem> = v
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| LayerItem {
            name: s(&layer_title(l)),
            preset: s(&layer_detail(l)),
            zone: s(&sound::zone_text(l)),
            zone_from: sound::on_keys(l.lo, keys),
            zone_to: sound::on_keys(l.hi, keys),
            transpose: s(&sound::transpose_text(l.transpose)),
            level: s(&sound::level_text(l.level_db)),
            mute: l.mute,
            loading: l.status == "loading",
            failed: l.status == "stopped",
            meter: sound::meter(l.peak),
            color: rgb(sound::layer_rgb(i)),
            selected: i == v.selected && v.editing_rack.is_none(),
            morphs: s(&sound::morph_badge(&l.morphs)),
            aux: l.aux,
        })
        .collect();
    let sel = v.layers.get(v.selected);
    app.set_layers(keep(app.get_layers(), layers));
    // A board's zones keep their model while they don't change, so the glimpse isn't redrawn
    // with every view.
    let old_boards = app.get_boards();
    let mut before = 0;
    let boards: Vec<BoardItem> = sound::boards(v)
        .into_iter()
        .enumerate()
        .map(|(n, b)| {
            let whites = b.whites() as i32;
            let zones: Vec<ZoneBar> = b.zones.iter().map(|&(from, to, i)| ZoneBar { from, to, color: rgb(sound::layer_rgb(i)) }).collect();
            let zones = match old_boards.row_data(n) {
                Some(o) if o.zones.iter().eq(zones.iter().cloned()) => o.zones,
                _ => ModelRc::new(VecModel::from(zones)),
            };
            let item = BoardItem { label: s(&b.label), lo: b.lo as i32, count: (b.hi - b.lo) as i32 + 1, whites, before, zones };
            before += whites;
            item
        })
        .collect();
    app.set_boards(keep(app.get_boards(), boards));
    app.set_selected(v.selected.min(v.layers.len().saturating_sub(1)) as i32);
    let sound_name = sel.map(layer_title).unwrap_or_default();
    // The effects boards keep the sound's (or the send's) name on top: the pedal edited is
    // named on the board (2026-12-13).
    match v.board_bus {
        Some(r) => app.set_plugin_name(s(&format!("Send {}", r + 3))),
        None => app.set_plugin_name(s(&sound_name)),
    }
    apply_pedal_board(app, v);
    app.set_has_insert(sel.is_some_and(|l| l.insert.is_some()));
    app.set_insert_text(s(sel.and_then(|l| l.insert.as_deref()).unwrap_or("")));
    app.set_editing_insert(v.editing_insert);
    app.set_editing_fx(v.editing_fx.map_or(-1, |i| i as i32));
    app.set_has_rack_plugin(v.has_rack_plugin);
    let chips: Vec<FxChip> = sel
        .map(|l| l.fx_plugins.iter().map(|p| { let (name, maker) = sound::plugin_names(&p.plugin); FxChip { name: s(&name), maker: s(&maker), on: p.on } }).collect())
        .unwrap_or_default();
    app.set_fx_plugins(keep(app.get_fx_plugins(), chips));
    app.set_preset_name(s(&sel.map(|l| l.preset.clone()).unwrap_or_default()));
    app.set_zone_text(s(&sel.map(sound::zone_text).unwrap_or_default()));
    app.set_mem_text(s(&v.mem_free_mb.map(|mb| format!("{:.1} GB FREE", mb as f32 / 1024.0)).unwrap_or_default()));
    app.set_mem_low(v.mem_free_mb.is_some_and(|mb| mb < 700));
    apply_engine_stats(app, v.engine_stats.as_ref());
    apply_levels(app, v);
    app.set_touch_text(s(&sel.map(sound::touch_text).unwrap_or_default()));
    app.set_vel_lo(sel.map_or(1, |l| l.vel_lo.max(1) as i32));
    app.set_vel_hi(sel.map_or(127, |l| if l.vel_hi == 0 { 127 } else { l.vel_hi as i32 }));
    app.set_curve(s(sel.map_or("normal", |l| l.curve.as_str())));
    app.set_expr_on(sel.is_some_and(|l| l.expression.is_some()));
    app.set_expr_heel(sel.and_then(|l| l.expression).map_or(-30, |h| h.round() as i32));
    app.set_sustain_on(sel.is_none_or(|l| l.sustain));
    app.set_bend_on(sel.is_none_or(|l| l.bend));
    app.set_modwheel_on(sel.is_none_or(|l| l.modwheel));
    app.set_aftertouch_on(sel.is_none_or(|l| l.aftertouch));
    app.set_modwheel_morph(sel.is_some_and(|l| l.modwheel_morph));
    app.set_aftertouch_morph(sel.is_some_and(|l| l.aftertouch_morph));
    app.set_fade(sel.map_or(0, |l| l.fade as i32));
    apply_lock(app, sel);
    app.set_midi_channel(sel.map_or(0, |l| l.channel as i32));
    app.set_played_by(s(&sel.map(|l| if l.played_by.is_empty() { "MPC keys".to_string() } else { l.played_by.clone() }).unwrap_or_default()));
    app.set_layer_input(s(&sel.map(|l| if l.input.is_empty() { "Any input".to_string() } else { l.input.clone() }).unwrap_or_default()));
    app.set_layer_aux(sel.is_some_and(|l| l.aux));
    app.set_layer_aux_keys(sel.is_some_and(|l| l.aux_keys));
    app.set_layer_takes_audio(sel.is_some_and(|l| l.takes_audio));
    app.set_layer_audio_in(s(sel.map_or("", |l| l.audio_in.as_str())));
    apply_arp(app, v, sel);
    apply_parts(app, v);
    let mo = sel.and_then(|l| l.midi_out.as_ref());
    app.set_sel_midi(mo.is_some());
    app.set_midi_device(s(mo.map_or("", |m| m.device.as_str())));
    app.set_midi_present(mo.is_some_and(|m| m.present));
    app.set_midi_out_channel(mo.map_or(1, |m| m.channel as i32));
    let opt = |v: Option<u16>| v.map_or("–".to_string(), |v| v.to_string());
    app.set_midi_program(s(&opt(mo.and_then(|m| m.program))));
    app.set_midi_msb(s(&opt(mo.and_then(|m| m.msb).map(u16::from))));
    app.set_midi_lsb(s(&opt(mo.and_then(|m| m.lsb).map(u16::from))));
    app.set_midi_volume(mo.is_some_and(|m| m.volume));
    app.set_midi_send(mo.map_or(0, |m| m.send as i32));
    let pass: Vec<bool> = mo.map(|m| m.pass.clone()).unwrap_or_default();
    app.set_midi_pass(keep(app.get_midi_pass(), pass));
    app.set_song_transpose(v.song_transpose as i32);
    app.set_song_gapless(!v.song_gapless_off);
    app.set_expression_cc(v.expression_cc as i32);
    app.set_expression_pos(v.expression);
    app.set_expression_learning(v.expression_learning);
    let sends: Vec<SendItem> = (0..2 + v.racks.len())
        .map(|i| SendItem { name: s(&sound::send_name(i)), val: sel.and_then(|l| l.sends.get(i).copied()).unwrap_or(0.0) })
        .collect();
    app.set_sends(keep(app.get_sends(), sends));
    // One unit per line on the FX page: wrapped as one string it broke inside a unit's name
    // ("Twin Amp" / "1 · Chorus", 2026-12-09 review).
    app.set_racks(keep(app.get_racks(), v.racks.iter().map(|r| s(&r.replace(" · ", "\n"))).collect::<Vec<_>>()));
    app.set_editing_rack(v.editing_rack.map_or(-1, |r| r as i32));
    apply_chain(app, v);
    app.set_transpose_text(s(&sel.map(|l| sound::transpose_text(l.transpose)).unwrap_or_default()));
    app.set_level_text(s(&sel.map(|l| sound::level_text(l.level_db)).unwrap_or_default()));
    app.set_layer_mute(sel.is_some_and(|l| l.mute));
    app.set_shared_from(s(v.shared_from.as_deref().unwrap_or("")));
    apply_play(app, v);
    app.set_same_as(v.same_as);
    let before = SoundStep { index: -1, name: "The step before".into() };
    let steps: Vec<SoundStep> = std::iter::once(before).chain(v.sound_steps.iter().filter(|(i, _)| *i != v.step).map(|(i, n)| SoundStep { index: *i as i32, name: s(n) })).collect();
    app.set_sound_steps(keep(app.get_sound_steps(), steps));
    app.set_dirty(v.dirty);
    let link = |l: &Option<rig::proto::PresetLink>| l.clone().unwrap_or_default();
    let (sp, tp) = (link(&v.sound_preset), link(&v.step_preset));
    app.set_sound_preset(s(&sp.name));
    app.set_sound_preset_changed(sp.changed);
    app.set_sound_preset_gone(sp.gone);
    app.set_step_preset(s(&tp.name));
    app.set_step_preset_changed(tp.changed);
    app.set_step_preset_gone(tp.gone);
    app.set_save_name_sound(s(v.save_names.first().map_or("", |n| n.as_str())));
    app.set_save_name_step(s(v.save_names.get(1).map_or("", |n| n.as_str())));
    app.set_learning(v.learning);
    let chips: Vec<SectionChip> = sound::bank_chips(v)
        .into_iter()
        .map(|c| match c {
            Some(i) => SectionChip {
                name: s(&v.sections[i]),
                color: rgb(sound::pad_to_screen(v.section_rgb.get(i).copied().unwrap_or([100, 100, 100]))),
                current: i == v.section,
                index: i as i32,
            },
            None => SectionChip { name: s(""), color: rgb([0, 0, 0]), current: false, index: -1 },
        })
        .collect();
    app.set_sections(keep(app.get_sections(), chips));
    app.set_bank((v.section / 8) as i32);
    app.set_banks(sound::banks(v) as i32);
    app.set_section_name(s(v.sections.get(v.section).map(String::as_str).unwrap_or("")));
    app.set_section_color(rgb(sound::pad_to_screen(v.section_rgb.get(v.section).copied().unwrap_or([0, 100, 127]))));
    app.set_sound_page(v.page as i32);
    app.set_sound_pages(v.pages as i32);
    let mut knobs: Vec<KnobItem> = v
        .knobs
        .iter()
        .enumerate()
        .map(|(i, k)| KnobItem {
            name: s(&k.name),
            display: s(&k.display),
            value: k.value,
            touched: v.touched as usize == i + 1,
            pinned: v.pinned.get(i).copied().unwrap_or(false),
            source: s(""),
            quick: v.quick.get(i).copied().unwrap_or(false),
        })
        .collect();
    while knobs.len() < 4 {
        knobs.push(KnobItem { name: s(""), display: s(""), value: 0.0, touched: false, pinned: false, source: s(""), quick: false });
    }
    app.set_knobs(keep(app.get_knobs(), knobs));
    let morphs: Vec<MorphItem> = v
        .morphs
        .iter()
        .map(|m| MorphItem {
            index: m.index as i32,
            source: s(&sound::source_tag(&m.source)),
            name: s(&m.name),
            range: s(&format!("{:.0} → {:.0}", m.from * 100.0, m.to * 100.0)),
            src: s(&m.source),
            from: m.from,
            to: m.to,
        })
        .collect();
    app.set_morphs(keep(app.get_morphs(), morphs));
    // A MIDI controller being learned, or learned, lights MIDI.
    app.set_morph_learn(s(if v.morph_learn.starts_with("cc") { "midi" } else { &v.morph_learn }));
    let perform: Vec<KnobItem> = (0..4)
        .map(|i| {
            let k = v.perform.get(i).cloned().unwrap_or_default();
            KnobItem { name: s(&k.name), display: s(&k.display), value: k.value, touched: v.touched as usize == i + 1, pinned: k.keep, source: s(&k.source), quick: false }
        })
        .collect();
    app.set_perform_knobs(keep(app.get_perform_knobs(), perform));
    app.set_keys_as_aux(v.keys_as_aux);
    app.set_keybed_aux(v.keybed_aux);
    app.set_keybed_auto(v.keybed_auto);
    let devs: Vec<MidiDevItem> = v
        .midi_devices
        .iter()
        .map(|d| {
            let has = |r: &str| d.roles.iter().any(|x| x == r);
            MidiDevItem {
                name: s(&d.name),
                present: d.present,
                input: d.input,
                output: d.output,
                rx: d.rx,
                tx: d.tx,
                last: s(&d.last),
                keys: has("keys"),
                aux: has("aux"),
                pedals: has("pedals"),
                ctrl: has("controller"),
                sound: has("sound"),
                clock: has("clock"),
                transpose: d.shape.transpose as i32,
                touch: rig::midi::TOUCHES.iter().position(|t| *t == d.shape.touch).unwrap_or(1) as i32,
                sustain_invert: d.shape.sustain_invert,
                half_damper: d.shape.half_damper,
                transport: d.shape.transport,
                size: d.shape.keys as i32,
                learning: s(&d.learning),
            }
        })
        .collect();
    app.set_midi_devs(keep(app.get_midi_devs(), devs));
    // The open device sheet's learned controls.
    let open = usize::try_from(app.get_rig_dev()).ok().and_then(|i| v.midi_devices.get(i));
    let maps: Vec<MapItem> = open
        .map(|d| d.maps.iter().enumerate().map(|(i, m)| MapItem { device: s(&d.name), row: i as i32, control: s(&m.control), target: s(&m.target) }).collect())
        .unwrap_or_default();
    app.set_dev_maps(keep(app.get_dev_maps(), maps));
    app.set_midi_missing(s(&v.midi_missing.join(", ")));
    app.set_follow_pc(v.follow_pc);
    let patches: Vec<PatchItem> = v.patches.iter().map(|p| PatchItem { label: s(&p.label), target: s(&p.target), here: p.here, learning: p.learning }).collect();
    app.set_patches(keep(app.get_patches(), patches));
    app.set_has_aux(v.has_aux);
    app.set_aux_device(s(if v.aux_device.is_empty() { "Any input" } else if v.aux_device == rig::midi::DIN { "MIDI IN" } else { v.aux_device.as_str() }));
    app.set_aux_channel(v.aux_channel as i32);
    app.set_aux_present(v.aux_present);
    app.set_scene(v.scene as i32);
    app.set_scenes(v.scenes);
    app.set_clock_out(v.clock_out);
    app.set_footswitch_reversed(v.footswitch_reversed);
    app.set_chord_detect(v.chord_detect);
    let p = &v.pads;
    app.set_pads_on(p.on);
    app.set_pads_kind(s(&p.kind));
    app.set_pads_root(s(&p.root));
    app.set_pads_scale(s(&p.scale));
    app.set_pads_octave(p.octave as i32);
    app.set_pads_chord(s(&p.chord));
    app.set_pads_label(s(&p.label));
    app.set_pads_bank(p.bank.min(7) as i32);
    app.set_pads_names(keep(app.get_pads_names(), p.names.iter().map(|n| s(n)).collect()));
    app.set_heard_key(s(&v.heard_key));
    app.set_chord(s(&v.chord));
    app.set_save_mode(s(v.save_mode.as_str()));
    app.set_unsaved_count(v.unsaved.len() as i32);
    app.set_unsaved_names(s(&v.unsaved.join(", ")));
    app.set_power(v.power as i32);
    app.set_power_left(v.power_left as i32);
    app.set_line_text(s(&sound::level_text(v.line_db)));
    app.set_line_meter(sound::meter(v.line_peak));
    app.set_voice_in(s(if v.voice_in.is_empty() { "auto" } else { v.voice_in.as_str() }));
    app.set_usb_audio(s(v.usb_audio.as_deref().unwrap_or("")));
    app.set_usb_meter(sound::meter(v.usb_peak));
    app.set_out_meter(sound::meter(v.out_peak));
    app.set_limiter_on(v.limiter);
    app.set_boost_db(v.boost_db.round() as i32);
    app.global::<Palette>().set_light(v.light);
    app.global::<Type>().set_size(i32::from(v.text_size.min(2)));
    app.set_help_key(!v.hide_help);
    app.set_learning_cc(v.learning_cc);
    app.set_pedals(keep(app.get_pedals(), v.pedals.iter().map(|p| s(p)).collect::<Vec<_>>()));
    app.set_reverb_on(v.reverb_on);
    app.set_delay_on(v.delay_on);
    app.set_reverb_db(v.reverb_db);
    app.set_reverb_decay(v.reverb_decay);
    app.set_delay_db(v.delay_db);
    app.set_delay_note(s(&v.delay_note));
    app.set_delay_ms(v.delay_ms);
    app.set_delay_feedback(v.delay_feedback);
    let mut eq = v.eq.clone();
    eq.resize(3, 0.0);
    app.set_eq(keep(app.get_eq(), eq));
    app.set_hpf_hz(v.hpf_hz as i32);
    app.set_mono_mode(s(if v.mono.is_empty() { "off" } else { v.mono.as_str() }));
    app.set_pedal_learning(s(v.pedal_learning.as_deref().unwrap_or("")));
    app.set_limit_text(s(&sound::limit_text(v.limiter, v.limit_db)));
    app.set_message(s(&v.message));
    let plugins: Vec<PluginItem> = v
        .plugins
        .iter()
        .map(|p| {
            let (name, maker) = sound::plugin_names(p);
            PluginItem { name: s(&name), maker: s(&maker) }
        })
        .collect();
    app.set_plugins(keep(app.get_plugins(), plugins));
    let effects: Vec<PluginItem> = v
        .effects
        .iter()
        .map(|p| {
            let (name, maker) = sound::plugin_names(p);
            PluginItem { name: s(&name), maker: s(&maker) }
        })
        .collect();
    app.set_effects(keep(app.get_effects(), effects));
    apply_presets(app, v.library.as_deref().unwrap_or(&[]));
    app.set_presets(keep(app.get_presets(), v.presets.iter().map(|p| s(p)).collect::<Vec<_>>()));
    app.set_program(v.program);
    apply_panel(app, v);
    apply_s4(app, v);
    apply_mixer(app, v);
    apply_samples(app, v);
    apply_board(app, v);
}

/// The pad board (ui/samples.slint, PADS): all 64 pads, the picked pad and its settings. A new
/// pick shows its bank.
fn apply_board(app: &App, v: &rig::proto::View) {
    let Some(b) = v.board.as_ref() else { return };
    let s = |t: &str| SharedString::from(t);
    let mut pads = vec![BoardPadItem::default(); rig::samples::PADS as usize];
    for p in &b.pads {
        if let Some(it) = pads.get_mut(p.pad as usize) {
            *it = BoardPadItem { label: s(&p.label), midi: p.midi, looping: p.looping, follows: p.follows, step: p.step, playing: false, waiting: false };
        }
    }
    for (i, it) in pads.iter_mut().enumerate() {
        it.playing = b.playing >> i & 1 == 1;
        it.waiting = b.waiting >> i & 1 == 1 && !it.playing;
    }
    app.set_board_pads(keep(app.get_board_pads(), pads));
    let fields: Vec<BoardFieldItem> = b
        .rows
        .iter()
        .enumerate()
        .flat_map(|(r, row)| row.iter().enumerate().map(move |(c, f)| (r, c, f)))
        .map(|(r, c, f)| BoardFieldItem { key: s(&f.key), label: s(&f.label), value: s(&f.value), row: r as i32, col: c as i32 })
        .collect();
    app.set_board_fields(keep(app.get_board_fields(), fields));
    let info = BoardInfo { selected: b.selected as i32, kind: s(&b.kind), title: s(&b.title), detail: s(&b.detail), place: s(&b.place) };
    let old = app.get_board();
    if old.selected != info.selected {
        app.set_board_bank(info.selected / 16);
    }
    if old != info {
        app.set_board(info);
    }
}

/// The sample screens (ui/samples.slint): the view, the waveform and the playhead.
fn apply_samples(app: &App, v: &rig::proto::View) {
    let s = |t: &str| SharedString::from(t);
    let Some(sv) = v.samples.as_ref() else { return };
    let sources: Vec<SampleSource> =
        sv.sources.iter().map(|x| SampleSource { source: s(&x.source), label: s(&x.label), detail: s(&x.detail), present: x.present }).collect();
    app.set_samples_sources(keep(app.get_samples_sources(), sources));
    app.set_samples_source(s(&sv.source));
    app.set_samples_path(s(&sv.path));
    let entries: Vec<SampleEntry> = sv
        .entries
        .iter()
        .map(|e| SampleEntry { name: s(&e.name), folder: e.folder, ticked: e.ticked, id: s(&e.id), detail: s(&e.detail) })
        .collect();
    app.set_samples_entries(keep(app.get_samples_entries(), entries));
    app.set_samples_selected(sv.selected as i32);
    app.set_samples_drop(s(&sv.drop_url));
    app.set_samples_message(s(&sv.message));
    let edit = match &sv.edit {
        Some(e) => {
            let count = e.slices.len().max(1);
            SampleEdit {
                has: true,
                id: s(&e.id),
                name: s(&e.name),
                info: s(&samples::info(e)),
                mode: samples::mode_index(e.mode),
                setting: s(&e.setting),
                count: count as i32,
                selected: e.selected.min(count - 1) as i32,
                start: s(&samples::slice_time(e, false)),
                end: s(&samples::slice_time(e, true)),
                whole: e.whole,
                gain: s(&samples::gain_text(e.clean.gain_db)),
                fade_in: s(&samples::ms_text(e.clean.fade_in_ms)),
                fade_out: s(&samples::ms_text(e.clean.fade_out_ms)),
                normalize: e.clean.normalize,
                reverse: e.clean.reverse,
                mono: e.clean.mono,
                trimmed: e.clean.trimmed,
                can_undo: e.can_undo,
                can_redo: e.can_redo,
                range_a: samples::share(e.range.0, e.window).clamp(0.0, 1.0),
                range_b: samples::share(e.range.1, e.window).clamp(0.0, 1.0),
            }
        }
        None => SampleEdit::default(),
    };
    if app.get_samples_edit() != edit {
        app.set_samples_edit(edit);
    }
    let slices: Vec<SliceItem> = sv
        .edit
        .as_ref()
        .map(|e| samples::slices(e).into_iter().map(|(x0, x1, label, selected)| SliceItem { x0, x1, label: s(&label), selected }).collect())
        .unwrap_or_default();
    app.set_samples_slices(keep(app.get_samples_slices(), slices));
    // The waveform only when it is of the open sample and its window; the playhead over it.
    let window = sv.edit.as_ref().map(|e| (e.id.as_str(), e.window));
    match (&v.wave, window) {
        (Some(w), Some((id, win))) if w.id == id && w.window == win => {
            WAVE_LAST.with(|last| {
                let mut last = last.borrow_mut();
                let fresh = !matches!(&*last, Some((lw, lp)) if lw == w && app.get_samples_wave().as_str() == lp);
                if fresh {
                    let path = samples::wave_path(w, samples::CHOP_H);
                    app.set_samples_wave(s(&path));
                    app.set_samples_wave_small(s(&samples::wave_path(w, samples::CLEAN_H)));
                    *last = Some((w.clone(), path));
                }
            });
        }
        _ => {}
    }
    let head = match (v.playhead, window) {
        (Some(f), Some((_, win))) => samples::share(f, win),
        _ => -1.0,
    };
    app.set_samples_playhead(head);
}

thread_local! {
    // The waveform last drawn. UI thread.
    static WAVE_LAST: RefCell<Option<(rig::samples::Wave, String)>> = const { RefCell::new(None) };
}

thread_local! {
    // Skins read so far (per plugin folder), their images, and the panel last drawn. UI thread.
    static SKINS: RefCell<std::collections::HashMap<String, Option<Rc<rig::skin::Skin>>>> = RefCell::new(Default::default());
    static IMAGES: RefCell<std::collections::HashMap<std::path::PathBuf, Option<slint::Image>>> = RefCell::new(Default::default());
    static PANEL_LAST: RefCell<Option<rig::proto::PanelView>> = const { RefCell::new(None) };
    static S4_LAST: RefCell<Option<rig::proto::S4View>> = const { RefCell::new(None) };
    // The drawbar notches sent last (pulls::Pulls).
    static S4_PULLS: RefCell<pulls::Pulls> = RefCell::new(pulls::Pulls::default());
    // What the Q-Links turned when the panel was last drawn (their names).
    static S4_KNOBS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn argb(c: u32) -> slint::Color {
    slint::Color::from_argb_u8((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const MAX_SKIN_IMAGES: usize = 64;
const MAX_PNG_DIM: u32 = 4096;
const MAX_PNG_BYTES: usize = 64 * 1024 * 1024;

fn skin_image(path: &std::path::Path) -> Option<slint::Image> {
    IMAGES.with(|m| {
        let mut m = m.borrow_mut();
        if let Some(img) = m.get(path) {
            return img.clone();
        }
        if m.len() >= MAX_SKIN_IMAGES {
            m.clear();
        }
        let img = load_png(path);
        m.insert(path.to_path_buf(), img.clone());
        img
    })
}

/// A PNG of a skin as a Slint image (Slint's own loader is not built in: no image crate on the unit).
pub fn load_png(path: &std::path::Path) -> Option<slint::Image> {
    let mut limits = png::Limits::default();
    limits.bytes = MAX_PNG_BYTES;
    let mut dec = png::Decoder::new_with_limits(std::io::BufReader::new(std::fs::File::open(path).ok()?), limits);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let (iw, ih) = (r.info().width, r.info().height);
    if iw == 0 || ih == 0 || iw > MAX_PNG_DIM || ih > MAX_PNG_DIM {
        return None;
    }
    let expected_info = (iw as usize).checked_mul(ih as usize)?.checked_mul(4)?;
    if expected_info > MAX_PNG_BYTES {
        return None;
    }
    let out_len = r.output_buffer_size()?;
    if out_len > MAX_PNG_BYTES {
        return None;
    }
    let mut buf = vec![0; out_len];
    let info = r.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    if w == 0 || h == 0 || w > MAX_PNG_DIM || h > MAX_PNG_DIM {
        return None;
    }
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None, // EXPAND turns these into RGB(A)
    };
    if rgba.len() != expected {
        return None;
    }
    let pb = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, w, h);
    Some(slint::Image::from_rgba8(pb))
}

/// A device's own panel (src/s4.rs): its models, set again only when the view changed.
fn apply_s4(app: &App, v: &rig::proto::View) {
    let Some(p) = &v.s4 else {
        app.set_s4_open(false);
        S4_LAST.with(|l| *l.borrow_mut() = None);
        return;
    };
    app.set_s4_open(true);
    app.set_s4_page(v.page as i32);
    app.set_s4_pages(v.pages as i32);
    // (A fresh window, as in the screenshots, has empty models even when the view is the same.)
    let knobs: Vec<String> = v.knobs.iter().map(|k| k.name.clone()).collect();
    if S4_LAST.with(|l| l.borrow().as_ref() == Some(p))
        && S4_KNOBS.with(|k| *k.borrow() == knobs)
        && !app.get_s4_title().is_empty()
    {
        return;
    }
    // Another device or layer opens on its own first page.
    let same = S4_LAST.with(|l| {
        l.borrow()
            .as_ref()
            .is_some_and(|o| o.kind == p.kind && o.layer == p.layer)
    });
    if !same {
        app.set_s4_tab(0);
    }
    S4_LAST.with(|l| *l.borrow_mut() = Some(p.clone()));
    let mut l = s4::layout(p);
    // Badge what the Q-Links turn now (their names are the parameters' fields).
    let qs: Vec<i32> = knobs
        .iter()
        .map(|n| {
            p.params
                .iter()
                .find(|q| !n.is_empty() && &q.field == n)
                .map_or(-1, |q| q.index)
        })
        .collect();
    s4::mark_qlinks(&mut l, &qs);
    S4_KNOBS.with(|k| *k.borrow_mut() = knobs);
    let opt = |o: &s4::Opt| S4Opt {
        label: s(&o.label),
        param: o.param,
        value: o.value,
        param2: o.param2,
        value2: o.value2,
        on: o.on,
        path: s(&o.path),
    };
    let opts = |v: &[s4::Opt]| {
        slint::ModelRc::new(slint::VecModel::from(v.iter().map(opt).collect::<Vec<_>>()))
    };
    app.set_s4_kind(s(&l.look));
    app.set_s4_os(p.panel.look == "os" && l.look == "flow");
    app.set_s4_device(s(&p.kind.to_lowercase()));
    app.set_s4_title(s(&l.title));
    app.set_s4_playing(s(&p.playing));
    app.set_s4_status(s(&p.status));
    let cats: Vec<S4Row> = p
        .cats
        .iter()
        .enumerate()
        .map(|(i, c)| S4Row {
            name: s(&c.name),
            detail: s(&c.items.to_string()),
            index: i as i32,
            id: s(""),
            on: i == p.cat,
            installed: c.installed > 0,
        })
        .collect();
    app.set_s4_cats(keep(app.get_s4_cats(), cats));
    let items: Vec<S4Row> = p
        .items
        .iter()
        .map(|it| S4Row {
            name: s(&it.name),
            detail: s(&it.label),
            index: 0,
            id: s(&it.id),
            on: it.current,
            installed: it.installed,
        })
        .collect();
    app.set_s4_items(keep(app.get_s4_items(), items));
    let groups: Vec<S4Group> = l
        .groups
        .iter()
        .map(|g| S4Group {
            title: s(&g.title),
            cols: g.cols,
            options: opts(&g.options),
            q: g.q,
        })
        .collect();
    app.set_s4_groups(slint::ModelRc::new(slint::VecModel::from(groups)));
    let bars: Vec<S4Bar> = l
        .bars
        .iter()
        .map(|b| S4Bar {
            label: s(&b.label),
            param: b.param,
            plain: b.plain,
            tone: b.tone,
            q: b.q,
        })
        .collect();
    app.set_s4_bars(keep(app.get_s4_bars(), bars));
    app.set_s4_chips(keep(
        app.get_s4_chips(),
        l.chips.iter().map(opt).collect::<Vec<_>>(),
    ));
    app.set_s4_osc_cats(keep(
        app.get_s4_osc_cats(),
        l.osc_cats.iter().map(opt).collect::<Vec<_>>(),
    ));
    app.set_s4_waves(keep(
        app.get_s4_waves(),
        l.waves.iter().map(opt).collect::<Vec<_>>(),
    ));
    let sliders: Vec<S4Slider> = l
        .sliders
        .iter()
        .map(|x| S4Slider {
            title: s(&x.title),
            param: x.param,
            value: x.value,
            display: s(&x.display),
            q: x.q,
            ..Default::default()
        })
        .collect();
    app.set_s4_sliders(keep(app.get_s4_sliders(), sliders));
    if app.get_s4_tab() as usize >= l.tabs.len() {
        app.set_s4_tab(0);
    }
    app.set_s4_tabs(keep(
        app.get_s4_tabs(),
        l.tabs.iter().map(|t| s(t)).collect::<Vec<_>>(),
    ));
    let (cells, heights) = s4_cells(&l);
    app.set_s4_cells(keep(app.get_s4_cells(), cells));
    app.set_s4_page_heights(keep(app.get_s4_page_heights(), heights));
    // A signal-flow panel: the map, the sections and the Q-Links row.
    let slider = |x: &s4::Slider| S4Slider {
        title: s(&x.title),
        param: x.param,
        value: x.value,
        display: s(&x.display),
        q: x.q,
        steps: slint::ModelRc::new(slint::VecModel::from(x.steps.iter().map(|t| s(t)).collect::<Vec<_>>())),
        step: x.step,
        switch: x.switch,
    };
    let tiles: Vec<S4Tile> = l
        .tiles
        .iter()
        .map(|t| S4Tile { tab: t.tab, name: s(&t.name), value: s(&t.value), lane: t.lane, col: t.col, line: s(&t.line), fill: s(&t.fill), dim: t.dim })
        .collect();
    app.set_s4_tiles(keep(app.get_s4_tiles(), tiles));
    app.set_s4_wires(s(&l.wires));
    let sects: Vec<S4Sect> = l
        .sections
        .iter()
        .map(|x| S4Sect {
            tab: x.tab,
            kind: s(&x.kind),
            title: s(&x.title),
            line: s(&x.line),
            fill: s(&x.fill),
            ghost: s(&x.ghost),
            marker: s(&x.marker),
            marks: slint::ModelRc::new(slint::VecModel::from(x.marks.iter().map(|m| S4Mark { x: m.x, y: m.y, text: s(&m.text) }).collect::<Vec<_>>())),
            ops: slint::ModelRc::new(slint::VecModel::from(x.ops.iter().map(|o| S4Op { x: o.x, y: o.y, size: o.size, label: s(&o.label), carrier: o.carrier }).collect::<Vec<_>>())),
            wires: s(&x.wires),
            note: s(&x.note),
            dim: x.dim,
            groups: slint::ModelRc::new(slint::VecModel::from(
                x.groups.iter().map(|g| S4Group { title: s(&g.title), cols: g.cols, options: opts(&g.options), q: g.q }).collect::<Vec<_>>(),
            )),
        })
        .collect();
    app.set_s4_sects(slint::ModelRc::new(slint::VecModel::from(sects)));
    let tab = l.tabs.get(app.get_s4_tab() as usize).cloned().unwrap_or_default();
    let row: Vec<S4Slider> = if l.look == "flow" { s4::knob_row(p, &tab, &S4_KNOBS.with(|k| k.borrow().clone())).iter().map(slider).collect() } else { Vec::new() };
    app.set_s4_knobs(keep(app.get_s4_knobs(), row));
}

/// The tab pages' cells for Slint, each placed under the one before it in its column, and each
/// tab's height (index = tab).
fn s4_cells(l: &s4::Layout) -> (Vec<S4Cell>, Vec<f32>) {
    let mut heights = vec![0.0f32; l.tabs.len().max(1)];
    let mut tops = std::collections::HashMap::<(i32, i32), f32>::new();
    let cells = l
        .cells
        .iter()
        .map(|c| {
            let top = tops.entry((c.tab, c.col)).or_insert(0.0);
            let y = *top;
            *top += c.height() + 14.0;
            if let Some(h) = heights.get_mut(c.tab as usize) {
                *h = h.max(*top);
            }
            let group = c.group.as_ref().map_or_else(Default::default, |g| S4Group {
                title: s(&g.title),
                cols: g.cols,
                options: slint::ModelRc::new(slint::VecModel::from(
                    g.options
                        .iter()
                        .map(|o| S4Opt {
                            label: s(&o.label),
                            param: o.param,
                            value: o.value,
                            param2: o.param2,
                            value2: o.value2,
                            on: o.on,
                            path: s(&o.path),
                        })
                        .collect::<Vec<_>>(),
                )),
                q: g.q,
            });
            let slider = c
                .slider
                .as_ref()
                .map_or_else(Default::default, |x| S4Slider {
                    title: s(&x.title),
                    param: x.param,
                    value: x.value,
                    display: s(&x.display),
                    q: x.q,
                    ..Default::default()
                });
            S4Cell {
                tab: c.tab,
                col: c.col,
                y,
                is_group: c.group.is_some(),
                group,
                slider,
            }
        })
        .collect();
    (cells, heights)
}

/// The drawbar of the open organ panel under (x, y), and the value a finger there pulls it to.
pub fn s4_drawbar_at(x: f32, y: f32) -> Option<(i32, f32)> {
    S4_LAST.with(|l| {
        let l = l.borrow();
        let v = l.as_ref().filter(|v| v.panel.has_drawbars())?;
        s4::drawbar_at(&s4::layout(v), x, y)
    })
}

/// The drawbar a finger at (x, y) pulls, only when the pull moves it to another notch
/// (`pulls`): (parameter, 0..1). UI thread.
pub fn s4_drawbar_pull(x: f32, y: f32) -> Option<(i32, f32)> {
    let (param, value, shown) = S4_LAST.with(|l| {
        let l = l.borrow();
        let v = l.as_ref().filter(|v| v.panel.has_drawbars())?;
        let layout = s4::layout(v);
        let (param, value) = s4::drawbar_at(&layout, x, y)?;
        let shown = layout.bars.iter().find(|b| b.param == param).map(|b| b.plain);
        Some((param, value, shown))
    })?;
    S4_PULLS.with(|p| p.borrow_mut().wanted(param, value, shown, std::time::Instant::now())).then_some((param, value))
}

/// The selected sound's panel: drawn again only when its page or values changed.
fn apply_panel(app: &App, v: &rig::proto::View) {
    let sel = v.layers.get(v.selected);
    // An effect plugin's panel too, where it has one (2026-12-13: "no way to open an fx VST").
    let fx_panel = v.editing_fx.is_some() && v.fx_pedals.iter().any(|p| p.selected && p.plugin >= 0 && p.panel);
    app.set_panel_available(fx_panel || (v.editing_rack.is_none() && !v.editing_insert && v.editing_fx.is_none() && v.board_bus.is_none() && sel.is_some_and(|l| l.panel)));
    let Some(p) = &v.panel else {
        app.set_panel_open(false);
        PANEL_LAST.with(|l| *l.borrow_mut() = None);
        return;
    };
    app.set_panel_open(true);
    if PANEL_LAST.with(|l| l.borrow().as_ref() == Some(p)) {
        return;
    }
    PANEL_LAST.with(|l| *l.borrow_mut() = Some(p.clone()));
    let skin = SKINS.with(|m| m.borrow_mut().entry(p.folder.clone()).or_insert_with(|| rig::skin::load(std::path::Path::new(&p.folder)).map(Rc::new)).clone());
    let Some(skin) = skin else { return };
    let Some(tab) = skin.tabs.get(p.tab) else { return };
    app.set_panel_tabs(keep(app.get_panel_tabs(), skin.tabs.iter().map(|t| s(&t.name)).collect::<Vec<_>>()));
    app.set_panel_tab(p.tab as i32);
    app.set_panel_bg(argb(if tab.bg >> 24 == 0 { 0xff000000 } else { tab.bg }));
    let size = |f: &str| skin_image(&skin.dir.join(f)).map(|i| (i.size().width, i.size().height));
    let blank = slint::Image::default();
    let draws: Vec<PanelDraw> = panel::draws(tab, &p.params, size)
        .into_iter()
        .map(|d| {
            let mut out = PanelDraw { kind: 1, x: d.x, y: d.y, w: d.w, h: d.h, img: blank.clone(), clip_x: 0, clip_y: 0, clip_w: 0, clip_h: 0, color: argb(0), border: argb(0), text: s(""), size: 0.0, align: 0, bold: false };
            match d.shape {
                panel::Shape::Image { file, clip } => {
                    out.kind = 0;
                    out.img = skin_image(&skin.dir.join(&file)).unwrap_or_default();
                    (out.clip_x, out.clip_y, out.clip_w, out.clip_h) = (clip[0] as i32, clip[1] as i32, clip[2] as i32, clip[3] as i32);
                }
                panel::Shape::Fill { colour, border } => {
                    out.color = argb(colour);
                    out.border = argb(border);
                }
                panel::Shape::Dial { colour, border } => {
                    out.kind = 2;
                    out.color = argb(colour);
                    out.border = argb(border);
                }
                panel::Shape::Text { text, size, colour, align, bold } => {
                    out.kind = 3;
                    out.text = s(&text);
                    out.size = size;
                    out.color = argb(colour);
                    out.align = align as i32;
                    out.bold = bold;
                }
            }
            out
        })
        .collect();
    app.set_panel_items(keep(app.get_panel_items(), draws));
    let zones: Vec<PanelZone> = panel::zones(tab, &p.params).into_iter().map(|z| PanelZone { x: z.x, y: z.y, w: z.w, h: z.h, param: z.param, mode: z.mode, value: z.value, target: z.target }).collect();
    app.set_panel_zones(keep(app.get_panel_zones(), zones));
    match tab.frames.get(p.bank) {
        Some(f) if tab.banks.len() > 1 || !tab.banks.is_empty() => {
            app.set_panel_frame_on(true);
            app.set_panel_frame_x(f[0]);
            app.set_panel_frame_y(f[1]);
            app.set_panel_frame_w(f[2]);
            app.set_panel_frame_h(f[3]);
        }
        _ => app.set_panel_frame_on(false),
    }
}

/// Shows the store's page of the catalog.
fn store_item(c: &store::Card, thumbs: &std::collections::HashMap<String, slint::Image>) -> StoreItem {
    let thumb = thumbs.get(&c.id);
    StoreItem {
        id: s(&c.id),
        name: s(&c.name),
        maker: s(&c.maker),
        detail: s(&c.detail),
        state: match c.state {
            store::State::Get => 0,
            store::State::Installed => 1,
            store::State::Installing => 2,
            store::State::Failed => 3,
            store::State::Update => 4,
            store::State::Removing => 5,
            store::State::Queued => 6,
        },
        tested: c.tested,
        cpu: s(c.cpu),
        beta: c.beta,
        has_thumb: thumb.is_some(),
        thumb: thumb.cloned().unwrap_or_default(),
    }
}

/// Get plugins on the screen: the page of cards, the tabs and the open details. `thumbs`: the
/// screenshots decoded so far, by plugin id.
pub fn apply_store(app: &App, st: &store::Store, thumbs: &std::collections::HashMap<String, slint::Image>) {
    let items: Vec<StoreItem> = st.cards().iter().map(|c| store_item(c, thumbs)).collect();
    app.set_store_items(keep(app.get_store_items(), items));
    app.set_store_page(st.page as i32);
    app.set_store_pages(st.pages() as i32);
    app.set_store_filter(match st.filter {
        store::Filter::All => 0,
        store::Filter::Instruments => 1,
        store::Filter::Effects => 2,
    });
    app.set_store_tab(match st.tab {
        store::Tab::Discover => 0,
        store::Tab::Installed => 1,
        store::Tab::Updates => 2,
        store::Tab::Stage => 3,
    });
    app.set_store_stage_missing(st.stage_missing().len() as i32);
    app.set_store_updates(st.updates() as i32);
    app.set_store_installed(st.installed.len() as i32);
    app.set_store_sort(s(st.sort.label()));
    app.set_store_query(s(&st.query));
    let status = if st.loading {
        "Fetching the catalog…".to_string()
    } else if !st.status.is_empty() {
        st.status.clone()
    } else if st.tab == store::Tab::Stage {
        let missing = st.stage_missing();
        let bytes: u64 = missing.iter().filter_map(|id| st.entry(id)).map(|e| e.size).sum();
        if missing.is_empty() { "Free stage plugins: all installed".to_string() } else { format!("Free stage plugins: {} to get, {}", missing.len(), store::mb_text(bytes)) }
    } else {
        let n = st.shown().len();
        let what = if st.query.trim().is_empty() { format!("{n} plugins for this MPC") } else { format!("{n} found") };
        match st.free {
            Some(f) => format!("{what} · {}", store::free_text(f)),
            None => what,
        }
    };
    app.set_store_status(s(&status));
    match st.details() {
        Some(d) => {
            app.set_store_detail(store_item(&d.card, thumbs));
            app.set_store_facts(s(&d.facts));
            app.set_store_summary(s(&d.summary));
            app.set_store_notes(s(&d.notes));
            app.set_store_detail_installed(d.installed);
            app.set_store_confirm(d.confirm_remove);
            app.set_store_detail_open(true);
        }
        None => app.set_store_detail_open(false),
    }
}

/// Get sounds on the screen: the page of cards, the tab, the category and the status line.
pub fn apply_sounds(app: &App, st: &sounds::Sounds) {
    let items: Vec<SoundItem> = st
        .cards()
        .into_iter()
        .map(|c| SoundItem {
            id: s(&c.id),
            name: s(&c.name),
            kind: s(&c.kind),
            detail: s(&c.detail),
            size: s(&c.size),
            state: c.state as i32,
            progress: c.progress,
            can_hear: c.can_hear,
            hearing: c.hearing,
            confirm: c.confirm,
            piano: c.piano,
        })
        .collect();
    app.set_sounds_items(keep(app.get_sounds_items(), items));
    app.set_sounds_page(st.page as i32);
    app.set_sounds_pages(st.pages() as i32);
    app.set_sounds_tab(match st.tab {
        sounds::Tab::Discover => 0,
        sounds::Tab::Mine => 1,
    });
    app.set_sounds_category(s(&st.category_label()));
    app.set_sounds_mine(st.installed.len() as i32);
    app.set_sounds_query(s(&st.query));
    app.set_sounds_hearing(st.hearing.is_some());
    let status = if !st.status.is_empty() { st.status.clone() } else { st.summary() };
    app.set_sounds_status(s(&status));
}

thread_local! {
    static BALLISTICS: RefCell<mixer::Ballistics> = RefCell::new(mixer::Ballistics::default());
}

/// First setup (`welcome`): the packs and where it is. The two stores are its own state.
pub fn apply_welcome(app: &App, v: &welcome::View) {
    let packs: Vec<PackItem> = v
        .packs
        .iter()
        .map(|p| PackItem { name: s(p.name), what: s(p.what), detail: s(&p.detail), on: p.on, here: p.here, progress: p.progress })
        .collect();
    app.set_welcome_packs(keep(app.get_welcome_packs(), packs));
    app.set_welcome_phase(v.phase as i32);
    app.set_welcome_status(s(&v.status));
    app.set_welcome_install_label(s(&v.install));
    app.set_welcome_can_install(v.can_install);
    app.set_welcome_failed(v.failed as i32);
}

/// The engine's view into the Mixer page, with meter ballistics kept between views.
fn apply_mixer(app: &App, v: &rig::proto::View) {
    let now = std::time::Instant::now();
    BALLISTICS.with(|b| {
        let mut b = b.borrow_mut();
        let strips: Vec<StripItem> = mixer::strips(v, &mut b, now)
            .into_iter()
            .map(|st| StripItem {
                kind: match st.kind {
                    mixer::StripKind::Sound => 0,
                    mixer::StripKind::Line => 1,
                    mixer::StripKind::Fx => 2,
                },
                index: st.index as i32,
                name: s(&st.name),
                detail: s(&st.detail),
                color: rgb(st.color),
                level_db: st.level_db,
                lo_db: st.lo_db,
                hi_db: st.hi_db,
                fader: mixer::fader_pos(st.level_db, st.lo_db, st.hi_db),
                level_text: s(&mixer::level_text(st.level_db)),
                mute: st.mute,
                loading: st.status == "loading",
                failed: st.status == "stopped",
                meter: st.level.meter,
                hold: st.level.hold,
                clip: st.level.clip,
                send_r: st.sends[0],
                send_d: st.sends[1],
                send_3: st.sends[2],
                send_4: st.sends[3],
                in_ii: st.in_ii,
                in_i: st.in_i,
                solo: st.solo,
            })
            .collect();
        app.set_strip_sounds(v.layers.len() as i32);
        app.set_strips(keep(app.get_strips(), strips));
        let mix = b.update("mix", v.mix_peak, now);
        let out = b.update("out", v.out_peak, now);
        app.set_mix_meter(mix.meter);
        app.set_mix_hold(mix.hold);
        app.set_mix_clip(mix.clip);
        app.set_out_hold(out.hold);
        app.set_out_clip(out.clip);
        app.set_peak_text(s(&mixer::dbfs_text(mix.held_peak)));
    });
    app.set_reduction(mixer::reduction_pos(v.limit_db));
    app.set_reduction_text(s(&if v.limit_db <= -0.1 { format!("{:.1} dB", v.limit_db) } else { "0 dB".into() }));
    app.set_spectrum(keep(app.get_spectrum(), mixer::spectrum(v)));
    app.set_load_pct(v.load_pct as i32);
    app.set_dropouts(v.dropouts as i32);
    app.set_dropout_recent(v.dropout_recent);
    app.set_late(v.late.min(i32::MAX as u64) as i32);
    app.set_late_recent(v.late_recent);
    app.set_mem_short(s(&v.mem_free_mb.map(|mb| format!("{:.1} GB", mb as f32 / 1024.0)).unwrap_or_default()));
}

/// Shows a page. The Mixer is a sheet over the page that was up; any other page closes it.
pub fn set_page(app: &App, page: Page) {
    // A page asked for (a hardware button, a rack from Global) comes to the front: every window
    // over a page closes (2026-12-08: Rack 1 on Global seemed to do nothing; the panel,
    // Wi-Fi and the library stayed on top).
    app.invoke_close_all();
    app.set_mixer_open(page == Page::Mixer);
    match page {
        Page::Perform => app.set_page(0),
        Page::Setlist => app.set_page(1),
        Page::Sound => app.set_page(2),
        Page::Mixer => {}
    }
}

/// An RGB image, row-major, no padding.
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
}

/// HARDWARE.md, Seen 2026-12-06: landscape (lx, ly) is panel buffer pixel (x = ly, y = 1279 - lx).
pub fn landscape_to_panel(lx: u32, ly: u32) -> (u32, u32) {
    (ly, PANEL_H - 1 - lx)
}

thread_local! {
    // Slint's platform and windows are per thread; tests run on several threads.
    static WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct Offscreen;

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        WINDOW.with(|cell| *cell.borrow_mut() = Some(w.clone()));
        Ok(w)
    }
}

/// Installs the offscreen platform on this thread (no-op if one is already set).
pub fn use_offscreen_platform() {
    let _ = slint::platform::set_platform(Box::new(Offscreen));
}

/// Renders a page landscape, as the player sees it.
pub fn render(stage: &Stage, page: Page) -> Result<Snapshot, PlatformError> {
    render_rotated(stage, page, RenderingRotation::NoRotation)
}

/// Renders a page as the panel buffer holds it: 800x1280, rotated the way `KMS_ROTATION` asks.
pub fn render_panel(stage: &Stage, page: Page) -> Result<Snapshot, PlatformError> {
    render_rotated(stage, page, RenderingRotation::Rotate270)
}

/// Renders a page landscape with a finger held down at (x, y), after the press animation has run.
pub fn render_pressed(stage: &Stage, page: Page, x: f32, y: f32) -> Result<Snapshot, PlatformError> {
    render_with(stage, page, RenderingRotation::NoRotation, Some((x, y)))
}

/// Renders a page landscape after a tap (press and release) at (x, y): an overlay it opens shows.
pub fn render_tapped(stage: &Stage, page: Page, x: f32, y: f32) -> Result<Snapshot, PlatformError> {
    TAP_RELEASE.with(|t| t.set(true));
    let r = render_with(stage, page, RenderingRotation::NoRotation, Some((x, y)));
    TAP_RELEASE.with(|t| t.set(false));
    r
}

/// Renders a page after a tap at (x, y), with `extra` set on the app first.
pub fn render_tapped_extra(stage: &Stage, page: Page, x: f32, y: f32, extra: impl Fn(&App) + 'static) -> Result<Snapshot, PlatformError> {
    EXTRA.with(|e| *e.borrow_mut() = Some(Box::new(extra)));
    let r = render_tapped(stage, page, x, y);
    EXTRA.with(|e| *e.borrow_mut() = None);
    r
}

/// Renders a page after a double tap at (x, y), with `extra` set on the app first.
pub fn render_double_tapped(stage: &Stage, page: Page, x: f32, y: f32, extra: impl Fn(&App) + 'static) -> Result<Snapshot, PlatformError> {
    EXTRA.with(|e| *e.borrow_mut() = Some(Box::new(extra)));
    TAP_RELEASE.with(|t| t.set(true));
    TAP_TWICE.with(|t| t.set(true));
    let r = render_with(stage, page, RenderingRotation::NoRotation, Some((x, y)));
    TAP_TWICE.with(|t| t.set(false));
    TAP_RELEASE.with(|t| t.set(false));
    EXTRA.with(|e| *e.borrow_mut() = None);
    r
}

thread_local! {
    static TAP_RELEASE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TAP_TWICE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn render_rotated(stage: &Stage, page: Page, rotation: RenderingRotation) -> Result<Snapshot, PlatformError> {
    render_with(stage, page, rotation, None)
}

/// Renders a page landscape after `extra` has set more on the app (a sheet open, say).
pub fn render_extra(stage: &Stage, page: Page, extra: impl Fn(&App) + 'static) -> Result<Snapshot, PlatformError> {
    EXTRA.with(|e| *e.borrow_mut() = Some(Box::new(extra)));
    let r = render_with(stage, page, RenderingRotation::NoRotation, None);
    EXTRA.with(|e| *e.borrow_mut() = None);
    r
}

thread_local! {
    static EXTRA: RefCell<Option<Box<dyn Fn(&App)>>> = RefCell::new(None);
    static THEN: RefCell<Option<Box<dyn Fn(&App, &slint::Window)>>> = RefCell::new(None);
}

/// Renders a page with `extra` set on the app, then `then` done after a first frame (a sheet's
/// elements exist by then): a drag or a turn of the wheel on what shows.
pub fn render_then(stage: &Stage, page: Page, extra: impl Fn(&App) + 'static, then: impl Fn(&App, &slint::Window) + 'static) -> Result<Snapshot, PlatformError> {
    EXTRA.with(|e| *e.borrow_mut() = Some(Box::new(extra)));
    THEN.with(|e| *e.borrow_mut() = Some(Box::new(then)));
    let r = render_with(stage, page, RenderingRotation::NoRotation, None);
    EXTRA.with(|e| *e.borrow_mut() = None);
    THEN.with(|e| *e.borrow_mut() = None);
    r
}

/// A finger dragged on the window from one point to another, in small moves, and held there.
pub fn drag(window: &slint::Window, from: (f32, f32), to: (f32, f32)) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let at = |t: f32| slint::LogicalPosition::new(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
    window.dispatch_event(WindowEvent::PointerMoved { position: at(0.0) });
    window.dispatch_event(WindowEvent::PointerPressed { position: at(0.0), button: PointerEventButton::Left });
    for i in 1..=20 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        slint::platform::update_timers_and_animations();
        window.dispatch_event(WindowEvent::PointerMoved { position: at(i as f32 / 20.0) });
    }
}

/// Wires the typed Slint command callbacks so runtime strings (MIDI device names, sample ids,
/// plugin panel ids/tabs) are serialized as `rig::proto::Cmd` JSON and forwarded to `app.send`.
pub fn wire_typed_cmds(app: &App) {
    let emit = |weak: &slint::Weak<App>, cmd: &rig::proto::Cmd| {
        if let (Some(a), Ok(json)) = (weak.upgrade(), serde_json::to_string(cmd)) {
            a.invoke_send(json.into());
        }
    };
    let w = app.as_weak();
    app.on_send_midi_role(move |device, role| {
        emit(&w, &rig::proto::Cmd::MidiRole { device: device.into(), role: role.into() });
    });
    let w = app.as_weak();
    app.on_send_midi_panic(move |device| {
        emit(&w, &rig::proto::Cmd::MidiPanic { device: device.into() });
    });
    let w = app.as_weak();
    app.on_send_device_shape(move |device, field, delta| {
        emit(&w, &rig::proto::Cmd::DeviceShape { device: device.into(), field: field.into(), delta });
    });
    let w = app.as_weak();
    app.on_send_map_learn(move |device, target| {
        emit(&w, &rig::proto::Cmd::MapLearn { device: device.into(), target: target.into() });
    });
    let w = app.as_weak();
    app.on_send_map_remove(move |device, row| {
        emit(&w, &rig::proto::Cmd::MapRemove { device: device.into(), row: row.max(0) as usize });
    });
    let w = app.as_weak();
    app.on_send_s4_pick(move |id| {
        emit(&w, &rig::proto::Cmd::S4Pick { id: id.into() });
    });
    let w = app.as_weak();
    app.on_send_s4_tab(move |tab| {
        emit(&w, &rig::proto::Cmd::S4Tab { tab: tab.into() });
    });
    let w = app.as_weak();
    app.on_send_sample_source(move |source| {
        emit(&w, &rig::proto::Cmd::Samples { op: rig::samples::SampleOp::Source { source: source.into() } });
    });
    let w = app.as_weak();
    app.on_send_sample_edit(move |id| {
        emit(&w, &rig::proto::Cmd::Samples { op: rig::samples::SampleOp::Edit { id: id.into() } });
    });
    let w = app.as_weak();
    app.on_send_sample_delete(move |id| {
        emit(&w, &rig::proto::Cmd::Samples { op: rig::samples::SampleOp::Delete { id: id.into() } });
    });
}

fn render_with(
    stage: &Stage,
    page: Page,
    rotation: RenderingRotation,
    press: Option<(f32, f32)>,
) -> Result<Snapshot, PlatformError> {
    use_offscreen_platform();
    let app = App::new()?;
    forget_last_view();
    help::wire(&app);
    wire_typed_cmds(&app);
    app.set_sheet_anim(0); // headless: no time passes, so no animation
    let window = WINDOW.with(|cell| cell.borrow().clone()).ok_or(PlatformError::NoPlatform)?;
    window.set_size(PhysicalSize::new(LANDSCAPE_W, LANDSCAPE_H));
    apply(&app, stage);
    // SHOTS_TEXT=1 or 2: the shots at a larger text size (Settings > TEXT), whatever the view says.
    if let Some(t) = std::env::var("SHOTS_TEXT").ok().and_then(|t| t.parse::<i32>().ok()) {
        app.global::<Type>().set_size(t.clamp(0, 2));
    }
    set_page(&app, page);
    EXTRA.with(|e| {
        if let Some(f) = e.borrow().as_ref() {
            f(&app);
        }
    });
    app.show()?;
    if THEN.with(|t| t.borrow().is_some()) {
        window.draw_if_needed(|renderer| {
            let mut scratch = vec![Rgb8Pixel::new(0, 0, 0); (LANDSCAPE_W * LANDSCAPE_H) as usize];
            renderer.render(&mut scratch, LANDSCAPE_W as usize);
        });
        THEN.with(|t| {
            if let Some(f) = t.borrow().as_ref() {
                f(&app, &window);
            }
        });
        // Let what moved settle.
        std::thread::sleep(std::time::Duration::from_millis(400));
        slint::platform::update_timers_and_animations();
    }
    if let Some((x, y)) = press {
        use slint::platform::{PointerEventButton, WindowEvent};
        // Lay the window out once (a first frame) so the press finds its target.
        window.draw_if_needed(|renderer| {
            let mut scratch = vec![Rgb8Pixel::new(0, 0, 0); (LANDSCAPE_W * LANDSCAPE_H) as usize];
            renderer.render(&mut scratch, LANDSCAPE_W as usize);
        });
        let position = slint::LogicalPosition::new(x, y);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        for _ in 0..if TAP_TWICE.with(|t| t.get()) { 2 } else { 1 } {
            window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            if TAP_RELEASE.with(|t| t.get()) {
                window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            }
        }
        // The press animations run on the platform's clock, which is real time here.
        std::thread::sleep(std::time::Duration::from_millis(150));
        slint::platform::update_timers_and_animations();
    }
    let (w, h) = match rotation {
        RenderingRotation::NoRotation | RenderingRotation::Rotate180 => (LANDSCAPE_W, LANDSCAPE_H),
        _ => (PANEL_W, PANEL_H),
    };
    let mut buf = vec![Rgb8Pixel::new(0, 0, 0); (w * h) as usize];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.set_rendering_rotation(rotation);
        renderer.render(&mut buf, w as usize);
    });
    app.hide()?;
    Ok(Snapshot { width: w, height: h, pixels: buf.into_iter().map(|p| [p.r, p.g, p.b]).collect() })
}

/// Writes a binary PPM (P6).
pub fn write_ppm(snap: &Snapshot, path: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(f, "P6\n{} {}\n255\n", snap.width, snap.height)?;
    for p in &snap.pixels {
        f.write_all(p)?;
    }
    f.flush()
}

/// Drags a finger along `points` on a page (press at the first, moves, release at the last), the way the
/// touch reader feeds Slint, and returns every command the UI sent. `extra` sets more on the app first;
/// `between` runs after every move, as a view from the engine arrives mid-gesture on the unit (every 80 ms).
pub fn drag_sends(
    stage: &Stage,
    page: Page,
    extra: impl Fn(&App),
    between: impl Fn(&App),
    points: &[(f32, f32)],
) -> Result<Vec<String>, PlatformError> {
    use slint::platform::{PointerEventButton, WindowEvent};
    use_offscreen_platform();
    let app = App::new()?;
    forget_last_view();
    help::wire(&app);
    wire_typed_cmds(&app);
    app.set_sheet_anim(0); // headless: no time passes, so no animation
    let window = WINDOW.with(|cell| cell.borrow().clone()).ok_or(PlatformError::NoPlatform)?;
    window.set_size(PhysicalSize::new(LANDSCAPE_W, LANDSCAPE_H));
    apply(&app, stage);
    set_page(&app, page);
    extra(&app);
    let sent = std::rc::Rc::new(RefCell::new(Vec::new()));
    let s = sent.clone();
    app.on_send(move |c| s.borrow_mut().push(c.to_string()));
    app.show()?;
    let frame = || {
        window.draw_if_needed(|renderer| {
            let mut scratch = vec![Rgb8Pixel::new(0, 0, 0); (LANDSCAPE_W * LANDSCAPE_H) as usize];
            renderer.render(&mut scratch, LANDSCAPE_W as usize);
        });
        slint::platform::update_timers_and_animations();
    };
    frame();
    let (first, last) = (points[0], points[points.len() - 1]);
    let at = |p: (f32, f32)| slint::LogicalPosition::new(p.0, p.1);
    window.dispatch_event(WindowEvent::PointerMoved { position: at(first) });
    window.dispatch_event(WindowEvent::PointerPressed { position: at(first), button: PointerEventButton::Left });
    frame();
    for p in &points[1..] {
        window.dispatch_event(WindowEvent::PointerMoved { position: at(*p) });
        frame();
        between(&app);
        frame();
    }
    window.dispatch_event(WindowEvent::PointerReleased { position: at(last), button: PointerEventButton::Left });
    window.dispatch_event(WindowEvent::PointerExited);
    frame();
    app.hide()?;
    let out = sent.borrow().clone();
    Ok(out)
}

/// What the screen repaints for each view from the engine: shows `page`, draws a first frame, then
/// for each view applies it and draws the way the unit does (into a buffer kept between frames, so
/// only what changed is painted). Gives, per view, the painted area in pixels (0: no frame at all).
/// Seen 2026-12-16: the Mixer kept a core busy with the set silent; a few pixels changed per view, the
/// rest was the display path (vendor/i-slint-backend-linuxkms/renderer/sw/shadow.rs).
pub fn repaints(stage: &mut Stage, page: Page, views: &[rig::proto::View]) -> Result<Vec<u64>, PlatformError> {
    use_offscreen_platform();
    let app = App::new()?;
    forget_last_view();
    help::wire(&app);
    wire_typed_cmds(&app);
    app.set_sheet_anim(0);
    let window = WINDOW.with(|cell| cell.borrow().clone()).ok_or(PlatformError::NoPlatform)?;
    window.set_size(PhysicalSize::new(LANDSCAPE_W, LANDSCAPE_H));
    apply(&app, stage);
    set_page(&app, page);
    app.show()?;
    let mut buf = vec![Rgb8Pixel::new(0, 0, 0); (LANDSCAPE_W * LANDSCAPE_H) as usize];
    let mut frame = || {
        slint::platform::update_timers_and_animations();
        let mut area = 0u64;
        window.draw_if_needed(|renderer| {
            renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
            let region = renderer.render(&mut buf, LANDSCAPE_W as usize);
            area = region.iter().map(|(_, s)| s.width as u64 * s.height as u64).sum();
        });
        area
    };
    frame();
    frame();
    let mut out = Vec::new();
    for v in views {
        // As the unit does with each view (main.rs engine_view): into the stage, the stage applied.
        stage.sound = Some(v.clone());
        apply(&app, stage);
        out.push(frame());
    }
    app.hide()?;
    Ok(out)
}

/// Taps a page at each point in turn (press and release, a frame between), then returns what
/// `read` finds on the app and every command the UI sent. `extra` sets more on the app first;
/// `between` runs after each tap, as views from the engine arrive between taps on the unit.
pub fn taps_then<T>(
    stage: &Stage,
    page: Page,
    extra: impl Fn(&App),
    between: impl Fn(&App, usize),
    taps: &[(f32, f32)],
    read: impl Fn(&App) -> T,
) -> Result<(T, Vec<String>), PlatformError> {
    use slint::platform::{PointerEventButton, WindowEvent};
    use_offscreen_platform();
    let app = App::new()?;
    forget_last_view();
    help::wire(&app);
    wire_typed_cmds(&app);
    app.set_sheet_anim(0);
    let window = WINDOW.with(|cell| cell.borrow().clone()).ok_or(PlatformError::NoPlatform)?;
    window.set_size(PhysicalSize::new(LANDSCAPE_W, LANDSCAPE_H));
    apply(&app, stage);
    set_page(&app, page);
    extra(&app);
    let sent = std::rc::Rc::new(RefCell::new(Vec::new()));
    let s = sent.clone();
    app.on_send(move |c| s.borrow_mut().push(c.to_string()));
    app.show()?;
    let frame = || {
        window.draw_if_needed(|renderer| {
            let mut scratch = vec![Rgb8Pixel::new(0, 0, 0); (LANDSCAPE_W * LANDSCAPE_H) as usize];
            renderer.render(&mut scratch, LANDSCAPE_W as usize);
        });
        slint::platform::update_timers_and_animations();
    };
    frame();
    for (n, &(x, y)) in taps.iter().enumerate() {
        let position = slint::LogicalPosition::new(x, y);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        window.dispatch_event(WindowEvent::PointerExited);
        frame();
        between(&app, n);
        frame();
    }
    let out = read(&app);
    app.hide()?;
    let sent = sent.borrow().clone();
    Ok((out, sent))
}

/// The rows for a list on screen, kept in the model that is already there: changed rows are replaced one by
/// one, and the whole list only when its length changes. A fresh model makes Slint rebuild every row, which on
/// the unit (a view every 80 ms) dropped a finger's press before its release: taps and drags were lost.
/// The preset sheet: the counts, source pills, letters of the tab, and the page shown (presets.rs).
pub fn apply_presets(app: &App, lib: &[rig::proto::PresetView]) {
    let s = |x: &str| SharedString::from(x);
    let count = |kind: &str| lib.iter().filter(|p| p.kind == kind).count() as i32;
    app.set_step_presets_n(count("step"));
    app.set_sound_presets_n(count("sound"));
    let tab = app.get_bank_tab();
    let mut source = rig::library::Source::parse(&app.get_bank_source());
    let mut letter = app.get_bank_letter().chars().next();
    let raw_page = app.get_bank_page();
    let mut page = if raw_page < 0 {
        let trying = app.get_trying_name();
        if !trying.is_empty() {
            presets::page_of(lib, tab, source, letter, &trying).unwrap_or(0)
        } else {
            0
        }
    } else {
        raw_page as usize
    };
    let mut sh = presets::sheet(lib, tab, source, letter, page);
    if source != rig::library::Source::All && !sh.sources.iter().any(|(src, _)| *src == source) {
        source = rig::library::Source::All;
        app.set_bank_source("".into());
        page = 0;
        sh = presets::sheet(lib, tab, source, letter, page);
    }
    if letter.is_some_and(|l| !sh.letters.contains(&l)) {
        letter = None;
        app.set_bank_letter("".into());
        page = 0;
        sh = presets::sheet(lib, tab, source, letter, page);
    }
    let sources: Vec<BankSource> = sh
        .sources
        .iter()
        .map(|(src, n)| BankSource { id: s(src.word()), label: s(&format!("{} ({n})", src.label())) })
        .collect();
    app.set_bank_sources(keep(app.get_bank_sources(), sources));
    let letters: Vec<SharedString> = sh.letters.iter().map(|c| c.to_string().into()).collect();
    app.set_bank_letters(keep(app.get_bank_letters(), letters));
    app.set_bank_pages(sh.pages as i32);
    app.set_bank_page(sh.page as i32);
    let items: Vec<PresetItem> = sh.shown.iter().map(|p| PresetItem { name: s(&p.name), sounds: s(&p.sounds.join("  ·  ")), from: s(&p.from) }).collect();
    app.set_bank_shown(keep(app.get_bank_shown(), items));
}

/// Level match: the Settings button always, the sheet's rows while the engine sends them.
fn apply_levels(app: &App, v: &rig::proto::View) {
    app.set_levels_measured(v.levels_measured as i32);
    app.set_levels_pending(v.levels_pending);
    let Some(lv) = v.levels.as_ref() else { return };
    app.set_levels_summary(s(&levels::summary(lv)));
    let rows: Vec<LevelSongRow> = lv
        .songs
        .iter()
        .map(|r| {
            let l = levels::line(r, lv.target);
            LevelSongRow {
                song_id: s(&l.song_id),
                title: s(&l.title),
                current: l.current,
                measured: s(&l.measured),
                loudness: s(&l.loudness),
                off: l.off,
                off_text: s(&l.off_text),
                was: l.was.unwrap_or(0.0),
                has_was: l.was.is_some(),
                outlier: l.outlier,
                level: s(&l.level),
                proposed: s(&l.proposed),
                pending: l.pending,
                note: s(&l.note),
            }
        })
        .collect();
    app.set_levels_songs(keep(app.get_levels_songs(), rows));
}

/// The engine stats sheet's text (`enginestats`), while the engine sends it.
fn apply_engine_stats(app: &App, st: Option<&rig::proto::EngineStatsView>) {
    let Some(st) = st else {
        app.set_engine_summary(SharedString::new());
        return;
    };
    app.set_engine_summary(s(&enginestats::summary(st)));
    let (mem, low) = enginestats::memory(st);
    app.set_engine_memory(s(&mem));
    app.set_engine_memory_low(low);
    let cores: Vec<EngineCoreRow> = st
        .cores
        .iter()
        .map(|c| {
            let l = enginestats::core_line(c);
            EngineCoreRow { name: s(&l.name), hosts: s(&l.hosts), now_pct: l.now_pct as i32, now: s(&l.now), worst_pct: l.worst_pct as i32, worst: s(&l.worst), r#use: s(&l.use_) }
        })
        .collect();
    app.set_engine_cores(keep(app.get_engine_cores(), cores));
    let hosts: Vec<EngineHostRow> = st
        .hosts
        .iter()
        .map(|h| {
            let l = enginestats::host_line(h);
            EngineHostRow {
                name: s(&l.name),
                core: s(&l.core),
                playing: l.playing,
                now_pct: l.now_pct as i32,
                now: s(&l.now),
                worst_pct: l.worst_pct as i32,
                worst: s(&l.worst),
                p99: s(&l.p99),
                late: s(&l.late),
                late_warn: l.late_warn,
                mem: s(&l.mem),
                faults: s(&l.faults),
                faults_warn: l.faults_warn,
            }
        })
        .collect();
    app.set_engine_hosts(keep(app.get_engine_hosts(), hosts));
}

pub fn keep<T: Clone + PartialEq + 'static>(current: ModelRc<T>, rows: Vec<T>) -> ModelRc<T> {
    if let Some(m) = current.as_any().downcast_ref::<VecModel<T>>() {
        if m.row_count() == rows.len() {
            for (i, r) in rows.into_iter().enumerate() {
                if m.row_data(i).as_ref() != Some(&r) {
                    m.set_row_data(i, r);
                }
            }
        } else {
            m.set_vec(rows);
        }
        return current;
    }
    ModelRc::new(VecModel::from(rows))
}

/// The Wi-Fi networks into the Settings page and its Wi-Fi sheet.
pub fn apply_wifi(app: &App, nets: &[wifi::Net]) {
    let rows: Vec<WifiNet> = nets
        .iter()
        .map(|n| WifiNet { path: s(&n.path), name: s(&n.name), bars: wifi::bars(n.strength), secured: n.secured, saved: n.saved, connected: n.connected() })
        .collect();
    app.set_wifi_name(s(nets.iter().find(|n| n.connected()).map_or("", |n| n.name.as_str())));
    app.set_wifi_nets(keep(app.get_wifi_nets(), rows));
    app.set_wifi_can_join(wifi::JOIN_ALLOWED);
}

/// The Setups sheet's list and where Save goes (`setups`).
pub fn apply_setups(app: &App, rows: &[setups::Row], target: Option<&str>) {
    let r: Vec<SetupRow> = rows.iter().map(|r| SetupRow { name: s(&r.name), detail: s(&r.detail), place: s(&r.place), warn: s(&r.warn) }).collect();
    app.set_setups_rows(keep(app.get_setups_rows(), r));
    app.set_setups_target(s(target.unwrap_or("")));
}

#[cfg(test)]
mod keep_tests {
    use super::*;

    #[test]
    fn an_unchanged_set_leaves_every_row_as_it_was() {
        use_offscreen_platform();
        let app = App::new().unwrap();
        let stage = Stage::new(demo::demo_set(), Source::Cached, Position::start());
        apply(&app, &stage);
        let rows: Vec<Row> = app.get_rows().iter().collect();
        let songs: Vec<Row> = app.get_songs().iter().collect();
        let coming: Vec<Row> = app.get_coming().iter().collect();
        assert!(rows.iter().any(|r| r.kinds.row_count() > 0), "the demo has songs with steps");
        apply(&app, &stage);
        // Equal rows are not set again: a Row with a new `kinds` model compares unequal
        // (models compare by pointer), and every row would be redrawn each view.
        assert!(app.get_rows().iter().zip(&rows).all(|(a, b)| a == *b));
        assert!(app.get_songs().iter().zip(&songs).all(|(a, b)| a == *b));
        assert!(app.get_coming().iter().zip(&coming).all(|(a, b)| a == *b));
    }
}

#[cfg(test)]
mod chart_tests {
    use super::section_is_current;

    #[test]
    fn the_chart_marks_the_section_of_the_step_playing_now() {
        assert!(section_is_current("Verse", "Verse"));
        assert!(section_is_current("CHORUS", "Chorus 2"));
        assert!(!section_is_current("Verse", "Verse Two"));
        assert!(!section_is_current("Intro", "Verse"));
        assert!(!section_is_current("", "Verse"));
    }
}

#[cfg(test)]
mod pedal_tests {
    use super::plugin_family;

    #[test]
    fn a_plugins_pedal_colour_comes_from_whole_words_of_its_name() {
        assert_eq!(plugin_family("Roland Space Echo"), 2, "a delay");
        assert_eq!(plugin_family("Dragonfly Hall Reverb"), 1);
        assert_eq!(plugin_family("TriPhase Chorus"), 3);
        assert_eq!(plugin_family("FET Compressor"), 6);
        assert_eq!(plugin_family("EQ Artist"), 7);
        assert_eq!(plugin_family("Rodent Drive"), 5);
        assert_eq!(plugin_family("Champ"), 0, "no amp in Champ");
        assert_eq!(plugin_family("Spanish Guitar"), 0, "no pan in Spanish");
        assert_eq!(plugin_family("Frequency Shifter"), 0, "no eq in Frequency");
        assert_eq!(plugin_family("Mushroom"), 0, "no room in Mushroom");
    }
}

/// The sequencer: the Settings toggle and the Perform page's PARTS tab.
fn apply_parts(app: &App, v: &rig::proto::View) {
    app.set_sequencer(v.sequencer);
    let p = v.parts.clone().unwrap_or_default();
    app.set_parts_on(v.parts.is_some());
    app.set_parts_playing(p.playing);
    app.set_parts_grid(p.grid);
    app.set_parts_count_in(p.count_in as i32);
    app.set_parts_bar(p.bar);
    app.set_parts_beat(p.beat as i32);
    let lanes: Vec<PartLaneItem> = p
        .lanes
        .iter()
        .map(|l| PartLaneItem { name: s(&l.name), target: s(&l.target), clip: s(&l.clip), state: s(&l.state), permille: l.permille as i32, clips: l.clips as i32 })
        .collect();
    app.set_part_lanes(keep(app.get_part_lanes(), lanes));
    app.set_part_files(keep(app.get_part_files(), p.files.iter().map(|f| s(f)).collect()));
    let vars: Vec<i32> = if v.parts.is_some() { (0..4).map(|i| p.variations.get(i).copied().unwrap_or(-1)).collect() } else { Vec::new() };
    app.set_part_variations(keep(app.get_part_variations(), vars));
    app.set_part_variation(p.variation);
    app.set_parts_fill(p.fill);
    app.set_parts_vamp(p.vamp);
}

/// The selected sound's scale lock (the Touch page's SCALE LOCK row).
fn apply_lock(app: &App, sel: Option<&rig::proto::LayerView>) {
    use rig::harmony::{KeyFrom, LockMode, Scale, Wrong};
    let k = sel.and_then(|l| l.scale);
    app.set_lock_has(k.is_some());
    app.set_lock_label(s(sel.map_or("", |l| l.lock.as_str())));
    app.set_lock_key(s(sel.map_or("", |l| l.lock_key.as_str())));
    app.set_lock_mode(s(match k.map(|k| k.mode) {
        None => "Off",
        Some(LockMode::Scale) => "Scale",
        Some(LockMode::Chord) => "Chord",
        Some(LockMode::ChordScale) => "Chord + scale",
    }));
    app.set_lock_key_from(s(match k.map(|k| k.key_from) {
        Some(KeyFrom::Detected) => "Heard",
        Some(KeyFrom::Fixed) => "Own key",
        _ => "Song",
    }));
    app.set_lock_scale(s(k.map_or(Scale::Key, |k| k.scale).label()));
    app.set_lock_wrong(s(match k.map(|k| k.wrong) {
        Some(Wrong::Up) => "Next up",
        Some(Wrong::Mute) => "Silent",
        _ => "Nearest",
    }));
    app.set_lock_white(k.is_some_and(|k| k.white_keys));
    app.set_lock_notes(sel.map_or(0, |l| l.lock_notes as i32));
}

/// The selected sound's arp (the ARP tab) and the step's first arp (the strip while ARP is held).
fn apply_arp(app: &App, v: &rig::proto::View, sel: Option<&rig::proto::LayerView>) {
    let a = sel.and_then(|l| l.arp.as_ref());
    app.set_arp_has(a.is_some());
    app.set_song_grid(v.song_grid);
    app.set_arp_held(v.arp_held);
    app.set_shift_held(v.shift);
    let first = v.layers.iter().find_map(|l| l.arp.as_ref());
    app.set_arp_step_has(first.is_some());
    let hold: Vec<SharedString> = first.map(sound::arp_values).unwrap_or_default().iter().map(|x| s(x)).collect();
    app.set_hold_arp(keep(app.get_hold_arp(), hold));
    let patterns: Vec<ArpPatternItem> = rig::arp_lib::PATTERNS.iter().map(|p| ArpPatternItem { name: s(p.name), style: s(p.style) }).collect();
    app.set_arp_patterns(keep(app.get_arp_patterns(), patterns));
    let m = &v.arp_midi;
    app.set_arp_midi_files(keep(app.get_arp_midi_files(), m.files.iter().map(|f| s(f)).collect()));
    app.set_arp_midi_file(m.file.map_or(-1, |i| i as i32));
    let tracks: Vec<ArpTrackItem> = m.tracks.iter().map(|t| ArpTrackItem { track: t.track as i32, name: s(&t.name), notes: s(&format!("{} notes", t.notes)) }).collect();
    app.set_arp_midi_tracks(keep(app.get_arp_midi_tracks(), tracks));
    app.set_arp_midi_bar(m.bar.max(1) as i32);
    let Some(a) = a else {
        app.set_arp_lane(keep(app.get_arp_lane(), Vec::new()));
        return;
    };
    let [rate, gate, octaves, fill, swing] = sound::arp_values(a);
    app.set_arp_on(a.on);
    app.set_arp_mode(rig::arp::Mode::ALL.iter().position(|&m| m == a.mode).unwrap_or(0) as i32);
    app.set_arp_rate(s(&rate));
    app.set_arp_gate(s(&gate));
    app.set_arp_octaves(s(&octaves));
    app.set_arp_fill(s(&fill));
    app.set_arp_swing(s(&swing));
    app.set_arp_octave_dir(s(&a.octave_dir.label().to_uppercase()));
    app.set_arp_velocity(s(&a.velocity.label().to_uppercase()));
    app.set_arp_restart(s(&a.restart.label().to_uppercase()));
    app.set_arp_latch(a.latch);
    app.set_arp_pedal_latches(a.pedal_latches);
    let lane: Vec<ArpStep> = a
        .lane
        .iter()
        .map(|st| ArpStep {
            kind: match st.kind {
                rig::arp::Kind::Play => 0,
                rig::arp::Kind::Rest => 1,
                rig::arp::Kind::Tie => 2,
            },
            accent: st.accent as i32,
            octave: st.octave as i32,
            ratchet: st.ratchets() as i32,
            long: st.long,
            pick: s(&sound::pick_text(st.pick)),
        })
        .collect();
    app.set_arp_lane(keep(app.get_arp_lane(), lane));
}

/// What a sound is called on screen: the name the player gave it, else its plugin; a MIDI out
/// layer always by its own name ("Keys out").
fn layer_title(l: &rig::proto::LayerView) -> String {
    if renamed(l) || (l.midi_out.is_some() && !l.name.is_empty()) {
        l.name.clone()
    } else {
        sound::plugin_names(&l.plugin).0
    }
}

/// The line under a sound's name: its preset, after the plugin when the name no longer says it.
fn layer_detail(l: &rig::proto::LayerView) -> String {
    if renamed(l) {
        format!("{} · {}", sound::plugin_names(&l.plugin).0, l.preset)
    } else {
        l.preset.clone()
    }
}

/// The player gave the sound its own name: not its plugin's short name (what a new sound is
/// called), nor that with a device's number ("Keys Piano 2", `brain::devices::device_name`).
fn renamed(l: &rig::proto::LayerView) -> bool {
    let plugin = rig::sounds::short_name(&l.plugin);
    let base = match l.name.rsplit_once(' ') {
        Some((b, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => b,
        _ => l.name.as_str(),
    };
    l.midi_out.is_none() && !l.name.is_empty() && base != plugin
}

#[cfg(test)]
mod layer_title_tests {
    use super::{layer_detail, layer_title};
    use rig::proto::LayerView;

    fn layer(name: &str, plugin: &str) -> LayerView {
        LayerView { name: name.into(), plugin: plugin.into(), preset: "Strings 2".into(), ..Default::default() }
    }

    /// A sound the player renamed shows that name; the plugin moves to the line under it.
    #[test]
    fn a_renamed_sound_shows_its_own_name_with_the_plugin_below() {
        let l = layer("Pad lush", "Maker - VST - JN-106");
        assert_eq!(layer_title(&l), "Pad lush");
        assert_eq!(layer_detail(&l), "JN-106 · Strings 2");
    }

    /// Not renamed (the default name, or a device's numbered one): the plugin, as before.
    #[test]
    fn a_sound_not_renamed_shows_its_plugin() {
        for name in ["JN-106", "JN-106 2", ""] {
            let l = layer(name, "Maker - VST - JN-106");
            assert_eq!(layer_title(&l), "JN-106", "{name:?}");
            assert_eq!(layer_detail(&l), "Strings 2", "{name:?}");
        }
    }
}

#[cfg(test)]
mod safety_tests {
    use super::*;
    use rig::proto::Cmd;
    use rig::samples::SampleOp;

    #[test]
    fn typed_cmds_serialize_hostile_strings_as_valid_protocol_json() {
        use_offscreen_platform();
        let app = App::new().unwrap();
        wire_typed_cmds(&app);
        let sent = Rc::new(RefCell::new(Vec::<String>::new()));
        let rec = sent.clone();
        app.on_send(move |line| rec.borrow_mut().push(line.to_string()));

        let hostile = "Stage \"Keys\" \\ \n\r\t },{\"cmd\":\"panic\"}";
        app.invoke_send_midi_role(hostile.into(), "keys".into());
        app.invoke_send_midi_panic(hostile.into());
        app.invoke_send_device_shape(hostile.into(), "transpose".into(), -12);
        app.invoke_send_map_learn(hostile.into(), "next_step".into());
        app.invoke_send_map_remove(hostile.into(), 3);
        app.invoke_send_s4_pick(hostile.into());
        app.invoke_send_s4_tab(hostile.into());
        app.invoke_send_sample_source(hostile.into());
        app.invoke_send_sample_edit(hostile.into());
        app.invoke_send_sample_delete(hostile.into());

        let lines = sent.borrow();
        let parsed: Vec<Cmd> = lines
            .iter()
            .map(|l| serde_json::from_str::<Cmd>(l).unwrap_or_else(|e| panic!("invalid JSON {l:?}: {e}")))
            .collect();
        let h = hostile.to_string();
        assert_eq!(
            parsed,
            vec![
                Cmd::MidiRole { device: h.clone(), role: "keys".into() },
                Cmd::MidiPanic { device: h.clone() },
                Cmd::DeviceShape { device: h.clone(), field: "transpose".into(), delta: -12 },
                Cmd::MapLearn { device: h.clone(), target: "next_step".into() },
                Cmd::MapRemove { device: h.clone(), row: 3 },
                Cmd::S4Pick { id: h.clone() },
                Cmd::S4Tab { tab: h.clone() },
                Cmd::Samples { op: SampleOp::Source { source: h.clone() } },
                Cmd::Samples { op: SampleOp::Edit { id: h.clone() } },
                Cmd::Samples { op: SampleOp::Delete { id: h } },
            ]
        );
    }

    #[test]
    fn apply_chain_clamps_out_of_range_fx_unit_kind() {
        use_offscreen_platform();
        let app = App::new().unwrap();
        let mut v = sound::demo_view();
        v.editing_rack = Some(0);
        v.section = 0;
        v.units = vec![rig::proto::UnitView { kind: u16::MAX, on: true }; rig::fxunits::UNITS];
        apply_sound(&app, Some(&v));
        assert_eq!(app.get_fx_unit_name().as_str(), rig::fxunits::TYPES.last().unwrap().label);
    }

    #[test]
    fn apply_sound_clamps_extreme_keybed_octave() {
        use_offscreen_platform();
        let app = App::new().unwrap();
        let mut v = sound::demo_view();
        v.keybed_octave = -5;
        apply_sound(&app, Some(&v));
        assert_eq!(app.get_keybed_text().as_str(), "KEYS C-1 – C1");
        assert!(app.get_keybed_from() <= app.get_keybed_to());

        v.keybed_octave = 5;
        apply_sound(&app, Some(&v));
        assert_eq!(app.get_keybed_text().as_str(), "KEYS C8 – G9");
        assert!(app.get_keybed_from() <= app.get_keybed_to());
    }

    #[test]
    fn load_png_rejects_oversized_dimensions_and_skin_cache_is_bounded() {
        let dir = std::env::temp_dir().join(format!("ui-png-safety-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Craft a minimal PNG claiming 4097x4097 (exceeds MAX_PNG_DIM = 4096).
        let bomb = dir.join("bomb.png");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&bomb).unwrap();
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
            let mut ihdr = Vec::new();
            ihdr.extend_from_slice(&(MAX_PNG_DIM + 1).to_be_bytes());
            ihdr.extend_from_slice(&(MAX_PNG_DIM + 1).to_be_bytes());
            ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
            // Minimal chunk helper (length + type + data + CRC32).
            let crc = |kind: &[u8; 4], data: &[u8]| -> u32 {
                let mut c = 0xffff_ffffu32;
                for &b in kind.iter().chain(data.iter()) {
                    c ^= b as u32;
                    for _ in 0..8 {
                        c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
                    }
                }
                !c
            };
            let push_chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
                out.extend_from_slice(&(data.len() as u32).to_be_bytes());
                out.extend_from_slice(kind);
                out.extend_from_slice(data);
                out.extend_from_slice(&crc(kind, data).to_be_bytes());
            };
            push_chunk(&mut bytes, b"IHDR", &ihdr);
            push_chunk(&mut bytes, b"IDAT", &[]);
            push_chunk(&mut bytes, b"IEND", &[]);
            f.write_all(&bytes).unwrap();
        }
        assert!(load_png(&bomb).is_none(), "oversized PNG must be rejected");

        // A valid small PNG still loads cleanly.
        let ok = dir.join("ok.png");
        {
            let f = std::fs::File::create(&ok).unwrap();
            let mut enc = png::Encoder::new(f, 2, 2);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[255; 16]).unwrap();
        }
        assert!(load_png(&ok).is_some(), "valid small PNG must load");

        // The IMAGES cache never grows past MAX_SKIN_IMAGES.
        IMAGES.with(|m| m.borrow_mut().clear());
        for i in 0..(MAX_SKIN_IMAGES + 10) {
            let _ = skin_image(&dir.join(format!("missing-{i}.png")));
        }
        let len = IMAGES.with(|m| m.borrow().len());
        assert!(len <= MAX_SKIN_IMAGES, "skin image cache grew to {len} > {MAX_SKIN_IMAGES}");
        IMAGES.with(|m| m.borrow_mut().clear());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn close_all_resets_updates_help_and_rig_dev() {
        use_offscreen_platform();
        let app = App::new().unwrap();
        app.set_updates_open(true);
        app.set_upd_confirm(true);
        app.set_help_open(true);
        app.set_midi_open(true);
        app.set_rig_dev(2);
        app.invoke_close_all();
        assert!(!app.get_updates_open());
        assert!(!app.get_upd_confirm());
        assert!(!app.get_help_open());
        assert!(!app.get_midi_open());
        assert_eq!(app.get_rig_dev(), -1);
    }

    #[test]
    fn edges_free_blocks_swipes_for_every_open_sheet() {
        use_offscreen_platform();
        let app = App::new().unwrap();
        assert!(app.get_edges_free());
        let cases: Vec<(&str, Box<dyn Fn(&App, bool)>)> = vec![
            ("updates-open", Box::new(|a, v| a.set_updates_open(v))),
            ("feedback-open", Box::new(|a, v| a.set_feedback_open(v))),
            ("wifi-open", Box::new(|a, v| a.set_wifi_open(v))),
            ("midi-open", Box::new(|a, v| a.set_midi_open(v))),
            ("store-open", Box::new(|a, v| a.set_store_open(v))),
            ("welcome-open", Box::new(|a, v| a.set_welcome_open(v))),
            ("same-open", Box::new(|a, v| a.set_same_open(v))),
            ("help-open", Box::new(|a, v| a.set_help_open(v))),
            ("s4-open", Box::new(|a, v| a.set_s4_open(v))),
            ("panel-open", Box::new(|a, v| a.set_panel_open(v))),
        ];
        for (name, set) in cases {
            set(&app, true);
            assert!(!app.get_edges_free(), "edges-free must be false when {name} is open");
            set(&app, false);
            assert!(app.get_edges_free(), "edges-free must return to true after closing {name}");
        }
    }

    #[test]
    fn picker_my_presets_resets_letter_page_and_refreshes() {
        let mut st = Stage::new(demo::demo_set(), Source::Cached, Position::start());
        st.sound = Some(sound::demo_view());
        let refreshed = Rc::new(RefCell::new(0usize));
        let r = refreshed.clone();
        let (state, _) = taps_then(
            &st,
            Page::Sound,
            move |app| {
                let r = r.clone();
                app.on_bank_refresh(move || *r.borrow_mut() += 1);
                app.set_bank_letter("Z".into());
                app.set_bank_page(3);
                app.set_picker_replace(false);
                app.set_picker_open(true);
            },
            |_, _| {},
            &[(618.0, 118.0)],
            |app| (app.get_picker_open(), app.get_bank_open(), app.get_bank_tab(), app.get_bank_letter().to_string(), app.get_bank_page()),
        )
        .unwrap();
        assert_eq!(state, (false, true, 1, String::new(), 0));
        assert_eq!(*refreshed.borrow(), 1, "bank-refresh must be called when opening My presets from picker");
    }

    #[test]
    fn first_setup_leaves_a_pack_out_and_ends_on_the_factory_steps() {
        let st = Stage::new(setlist::Set::empty("No set yet"), Source::Demo, Position::start());
        let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let run = |phase: welcome::Phase, taps: &[(f32, f32)]| {
            let v = welcome::Welcome::default().view(&store::Store::default(), &sounds::Sounds::default());
            let v = welcome::View { phase, can_install: phase == welcome::Phase::Pick, ..v };
            let l = log.clone();
            taps_then(
                &st,
                Page::Setlist,
                move |app| {
                    let a = l.clone();
                    app.on_welcome_toggle(move |i| a.borrow_mut().push(format!("toggle {i}")));
                    let a = l.clone();
                    app.on_welcome_install(move || a.borrow_mut().push("install".into()));
                    let a = l.clone();
                    app.on_welcome_answered(move || a.borrow_mut().push("answered".into()));
                    let a = l.clone();
                    app.on_jam(move || a.borrow_mut().push("jam".into()));
                    apply_welcome(app, &v);
                    app.set_welcome_open(true);
                },
                |_, _| {},
                taps,
                |app| (app.get_welcome_open(), app.get_bank_open(), app.get_bank_tab(), app.get_bank_source().to_string()),
            )
            .unwrap()
            .0
        };
        // The second pack, then Install.
        let state = run(welcome::Phase::Pick, &[(900.0, 340.0), (1090.0, 680.0)]);
        assert_eq!(log.take(), ["toggle 1", "install"]);
        assert!(state.0, "it stays up to show how it goes");
        // Installing: Close and play is not an answer, the rest still comes.
        assert!(!run(welcome::Phase::Installing, &[(140.0, 680.0)]).0);
        assert!(log.take().is_empty());
        // Done, without a song yet: a Jam to hear the factory steps on.
        assert_eq!(run(welcome::Phase::Done, &[(1090.0, 680.0)]), (false, true, 0, "factory".into()));
        assert_eq!(log.take(), ["answered", "jam"]);
    }

    #[test]
    fn tapping_a_preset_card_auditions_live_without_closing_the_sheet() {
        let mut st = Stage::new(demo::demo_set(), Source::Cached, Position::start());
        let lib = vec![
            rig::proto::PresetView { kind: "sound".into(), name: "1984 Leap".into(), from: "Live OS · Factory".into(), sounds: vec!["Live Synth".into()], tags: vec!["factory".into()] },
            rig::proto::PresetView { kind: "sound".into(), name: "B3 Basic".into(), from: "Keyboard · Bank A".into(), sounds: vec!["Organ".into()], tags: vec!["import".into()] },
        ];
        let mut view = sound::demo_view();
        view.library = Some(lib.clone());
        st.sound = Some(view);
        let tried: Rc<RefCell<Vec<(i32, String, String, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let t = tried.clone();
        // Card 0 sits at x: 24..298, y: 72 + 180 = 252..356 -> tap (160, 300).
        let (still_open, _) = taps_then(
            &st,
            Page::Sound,
            move |app| {
                let t = t.clone();
                app.on_try_presets(move |tab, src, letter, name| {
                    t.borrow_mut().push((tab, src.to_string(), letter.to_string(), name.to_string()));
                });
                app.set_bank_tab(1);
                app.set_bank_source("factory".into());
                app.set_bank_open(true);
                apply_presets(app, &lib);
            },
            |_, _| {},
            &[(160.0, 300.0)],
            |app| app.get_bank_open(),
        )
        .unwrap();
        assert!(still_open, "tapping a preset card must keep My presets open for live audition");
        assert_eq!(tried.borrow().as_slice(), &[(1, "factory".into(), String::new(), "1984 Leap".into())]);
    }
}


#[cfg(test)]
mod rotation_tests {
    #[test]
    fn a_landscape_panel_is_not_turned() {
        assert_eq!(super::kms_rotation_for("800x1280\n"), "270", "the Key 37's portrait panel (Seen 2026-12-06)");
        assert_eq!(super::kms_rotation_for("1280x800\n"), "0");
        assert_eq!(super::kms_rotation_for("1920x1200i\n1280x800\n"), "0");
        assert_eq!(super::kms_rotation_for(""), "270", "nothing read: as on the Key 37");
    }
}
