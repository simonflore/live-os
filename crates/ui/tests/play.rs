// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Simple mode's Play page: what it shows, worked out from the engine's view.

use ui::view::{Row, RowKind};

fn row(kind: RowKind, title: &str, detail: &str) -> Row {
    Row { kind, number: String::new(), title: title.into(), detail: detail.into(), medley: String::new(), song: None, current: false, done: false, kinds: Vec::new(), not_gapless: false, run: None }
}

#[test]
fn the_next_song_says_when_a_break_comes_first() {
    let coming = [row(RowKind::Break, "Break", "15 min"), row(RowKind::Song, "Neon Tide", "A · 118")];
    assert_eq!(ui::next_song_line(&coming), ("Neon Tide".into(), "A · 118 · after the break".into()));
    let coming = [row(RowKind::Song, "Paper Moon", "Bm · 96")];
    assert_eq!(ui::next_song_line(&coming), ("Paper Moon".into(), "Bm · 96".into()));
    assert_eq!(ui::next_song_line(&[]), (String::new(), String::new()), "the end of the set");
}

#[test]
fn what_simple_cannot_edit_is_named_and_fits_one_line() {
    let mut v = ui::sound::demo_view();
    for l in &mut v.layers {
        l.insert = None;
        l.morphs.clear();
        l.arp = None;
        l.scale = None;
    }
    assert!(ui::play_extras(&v).is_empty());
    v.layers[0].arp = Some(Default::default());
    assert_eq!(ui::play_extras(&v).len(), 1);
    assert!(ui::play_extras(&v)[0].starts_with("Arp on "));
    // A scale lock plays other notes than the keys pressed: it is named too.
    v.layers[0].arp = None;
    v.layers[0].scale = Some(Default::default());
    assert_eq!(ui::play_extras(&v).len(), 1);
    assert!(ui::play_extras(&v)[0].starts_with("Scale lock on "));
    for l in &mut v.layers {
        l.morphs = "wheel".into();
        l.insert = Some("Hall".into());
    }
    v.scene = 1;
    let e = ui::play_extras(&v);
    assert_eq!(e.len(), ui::PLAY_EXTRAS, "{e:?}");
    assert!(e.last().unwrap().ends_with(" more"), "the rest are counted: {e:?}");
}

#[test]
fn q4_on_play_is_always_the_level() {
    let mut v = ui::sound::demo_view();
    v.selected = 1;
    let k = ui::play_knobs(&v);
    assert_eq!(k.len(), 4);
    assert_eq!(k[3].name.as_str(), "Level");
    assert_eq!(k[3].display.as_str(), ui::sound::level_text(v.layers[1].level_db));
    assert_eq!(k[0].name.as_str(), v.knobs[0].name);
}

fn stage_with_sounds() -> ui::Stage {
    let mut st = ui::Stage::new(ui::demo::demo_set(), ui::Source::Cached, setlist::Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    st
}

#[test]
fn a_sound_dragged_by_its_grip_on_the_sound_page_moves() {
    // Row 1's grip (the flush left number column, x 0..38) down past two 86 px rows: it goes last.
    let pts: Vec<(f32, f32)> = (0..=12).map(|i| (20.0, 152.0 + i as f32 * 16.0)).collect();
    let sent = ui::drag_sends(&stage_with_sounds(), ui::Page::Sound, |_| {}, |_| {}, &pts).unwrap();
    assert!(sent.iter().any(|c| c == r#"{"cmd":"move_layer","from":0,"to":2}"#), "{sent:?}");
    // A tap on the grip still picks the sound and moves nothing.
    let sent = ui::drag_sends(&stage_with_sounds(), ui::Page::Sound, |_| {}, |_| {}, &[(20.0, 152.0)]).unwrap();
    assert!(!sent.iter().any(|c| c.contains("move_layer")), "{sent:?}");
}

#[test]
fn a_strip_dragged_by_its_name_on_the_mixer_moves_its_sound() {
    let pts: Vec<(f32, f32)> = (0..=12).map(|i| (60.0 + i as f32 * 18.0, 160.0)).collect();
    let sent = ui::drag_sends(&stage_with_sounds(), ui::Page::Mixer, |_| {}, |_| {}, &pts).unwrap();
    assert!(sent.iter().any(|c| c.starts_with(r#"{"cmd":"move_layer","from":0,"to":"#) && !c.ends_with(r#""to":0}"#)), "{sent:?}");
}

#[test]
fn the_fx_row_says_how_much_of_the_lit_sounds_goes_to_reverb_and_delay() {
    let mut v = ui::sound::demo_view();
    v.reverb_on = true;
    v.delay_on = false;
    for l in &mut v.layers {
        l.sends = vec![0.2, 0.5];
        l.mute = false;
    }
    v.layers[0].sends = vec![0.5, 0.5];
    v.layers[0].mute = true;
    assert_eq!(ui::play_fx_line(&v), "Reverb 20%   ·   Delay off", "the sound that's off doesn't count; a unit that's off says off");
}

#[test]
fn a_new_engine_is_told_the_sheet_that_is_up_not_the_page_under_it() {
    // The brain starts again while the sound plays on (or the link reconnects): what the screen
    // tells it then must be what page-shown told the old one, or the Q-Links act for another page.
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let s = seen.clone();
    ui::drag_sends(
        &stage_with_sounds(),
        ui::Page::Perform,
        move |app| {
            let mut s = s.borrow_mut();
            s.push(ui::screen_now(app, false));
            s.push(ui::screen_now(app, true));
            app.set_mixer_open(true);
            s.push(ui::screen_now(app, true));
            app.set_mixer_open(false);
            app.set_samples_open(true);
            app.set_samples_tab(1);
            s.push(ui::screen_now(app, false));
            app.set_samples_open(false);
        },
        |_| {},
        &[(640.0, 5.0)],
    )
    .unwrap();
    assert_eq!(*seen.borrow(), ["perform", "play", "mixer", "chop"]);
}

/// Play with the second sound open (a hand on Q1), its preset and the name under the wheel.
fn play_open(preset: &str, browse: Option<&str>) -> ui::Snapshot {
    let mut v = ui::sound::demo_view();
    v.simple = true;
    v.selected = 1;
    v.touched = 1;
    v.layers[1].preset = preset.into();
    v.browse = browse.map(Into::into);
    let mut st = ui::Stage::new(ui::demo::demo_set(), ui::Source::Cached, setlist::Position { song: 0, step: 1 });
    st.sound = Some(v);
    ui::render(&st, ui::Page::Perform).unwrap()
}

#[test]
fn a_long_preset_name_on_play_stops_before_the_keys_beside_it() {
    // NAME came in beside the arrows (phase 2) and the name still ran to where the arrows begin:
    // under NAME, and through PUSH TO LOAD while the wheel browses.
    let long = "WarmAnalogStringsEnsembleWideMonoLayered";
    let differ = |a: &ui::Snapshot, b: &ui::Snapshot, x0: u32, x1: u32| {
        (226..290u32).flat_map(|y| (x0..x1).map(move |x| (y * a.width + x) as usize)).filter(|&i| a.pixels[i] != b.pixels[i]).count()
    };
    // The open row is at x 24, y 218: NAME from x 524, PUSH TO LOAD from x 390.
    let (short, wide) = (play_open("Strings 2", None), play_open(long, None));
    assert_eq!(differ(&short, &wide, 514, 602), 0, "the name runs up to and under NAME");
    let (short, wide) = (play_open("Strings 2", Some("Strings 3")), play_open("Strings 2", Some(long)));
    assert_eq!(differ(&short, &wide, 384, 602), 0, "the name under the wheel runs through PUSH TO LOAD");
}

/// Play with `n` sounds (the demo's three, repeated), `sel` picked, a hand on Q1 when `open`.
fn play_with(n: usize, sel: usize, open: bool) -> ui::Stage {
    let mut v = ui::sound::demo_view();
    v.simple = true;
    v.touched = if open { 1 } else { 0 };
    for l in &mut v.layers {
        l.insert = None;
        l.morphs.clear();
    }
    let base = v.layers.clone();
    while v.layers.len() < n {
        v.layers.push(base[v.layers.len() % base.len()].clone());
    }
    v.selected = sel;
    let mut st = ui::Stage::new(ui::demo::demo_set(), ui::Source::Cached, setlist::Position { song: 0, step: 1 });
    st.sound = Some(v);
    st
}

#[test]
fn many_sounds_on_play_keep_the_open_one_whole_and_count_the_rest() {
    // 2026-12-10: at eight sounds the rows were 41 px and from seven the open sound had no
    // height left: its knobs were drawn over the steps strip.
    let strip = |s: &ui::Snapshot| (76..148u32).flat_map(|y| (0..s.width).map(move |x| (y * s.width + x) as usize)).map(|i| s.pixels[i]).collect::<Vec<_>>();
    let few = ui::render(&play_with(3, 1, true), ui::Page::Perform).unwrap();
    for n in [7, 8] {
        let many = ui::render(&play_with(n, 1, true), ui::Page::Perform).unwrap();
        assert!(strip(&few) == strip(&many), "{n} sounds: nothing is drawn over the steps strip");
    }
    // What doesn't fit is a key on the FX row, and it opens the Mixer with every sound.
    let (mixer, _) = ui::taps_then(&play_with(8, 1, true), ui::Page::Perform, |_| {}, |_, _| {}, &[(822.0, 620.0)], |a| a.get_mixer_open()).unwrap();
    assert!(mixer, "+5 MORE opens the Mixer");
}

/// The name sheet open on sound 2 of Play, what Done sent (`Cmd::RenameLayer`) after `taps`,
/// with `between` run after each tap.
fn renames(taps: &[(f32, f32)], name: &str, between: impl Fn(&ui::App, usize)) -> (String, Vec<(i32, String)>) {
    let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let g = got.clone();
    let name = name.to_string();
    let (typed, _) = ui::taps_then(
        &play_with(3, 1, true),
        ui::Page::Perform,
        move |app| {
            let g = g.clone();
            app.on_rename(move |l, n| g.borrow_mut().push((l, n.to_string())));
            app.set_rename_layer(1);
            app.set_rename_from(name.clone().into());
            app.set_rename_name(name.clone().into());
            app.set_rename_open(true);
        },
        between,
        taps,
        |app| app.get_rename_name().to_string(),
    )
    .unwrap();
    let out = got.borrow().clone();
    (typed, out)
}

const DONE: (f32, f32) = (1186.0, 114.0);

#[test]
fn a_hand_resting_on_a_q_link_does_not_reopen_the_sound_a_tap_folded() {
    // The engine keeps `touched` while a hand rests on a Q-Link: every view reopened the sound.
    ui::use_offscreen_platform();
    let app = ui::App::new().unwrap();
    let mut st = play_with(3, 1, false);
    ui::apply(&app, &st);
    assert!(!app.get_play_open());
    st.sound.as_mut().unwrap().touched = 1;
    ui::apply(&app, &st);
    assert!(app.get_play_open(), "a new touch opens it");
    app.set_play_open(false); // a tap outside
    ui::apply(&app, &st);
    ui::apply(&app, &st);
    assert!(!app.get_play_open(), "the hand only rests");
    st.sound.as_mut().unwrap().knobs[0].value += 0.05;
    ui::apply(&app, &st);
    assert!(app.get_play_open(), "a turn opens it again");
    app.set_play_open(false);
    st.sound.as_mut().unwrap().layers[1].level_db += 1.0;
    st.sound.as_mut().unwrap().touched = 4;
    ui::apply(&app, &st);
    assert!(app.get_play_open(), "a hand moving to Q4 is a new touch");
    app.set_play_open(false);
    st.sound.as_mut().unwrap().layers[1].level_db += 1.0;
    ui::apply(&app, &st);
    assert!(app.get_play_open(), "turning Q4 (the level) opens it again");
}

#[test]
fn done_on_an_untouched_name_leaves_the_sound_unnamed() {
    // NAME then Done stored the plugin's name as the sound's own name.
    let (_, sent) = renames(&[DONE], "JN-106", |_, _| {});
    assert!(sent.is_empty(), "{sent:?}");
    let a = (310.0, 499.0);
    let (_, sent) = renames(&[a, DONE], "JN-106", |_, _| {});
    assert_eq!(sent, [(1, "JN-106a".to_string())], "a name typed is still sent");
}

#[test]
fn shift_on_the_screen_keyboard_lets_go_after_one_letter() {
    // It let go only after a bottom-row letter: "Pad" came out "PAD".
    // The keyboard sits at x 232, y 286, 816 x 426: keys 74.4 wide, 78.8 high, 8 apart.
    let (shift, p, a, d) = ((287.0, 586.0), (1010.0, 412.0), (310.0, 499.0), (475.0, 499.0));
    let (typed, _) = renames(&[shift, p, a, d], "", |_, _| {});
    assert_eq!(typed, "Pad");
}

#[test]
fn the_name_sheet_closes_when_the_step_changes_under_it() {
    // It kept only the row number: after a step change, Done renamed that step's sound 2.
    let mut other = play_with(3, 1, true);
    if let Some(v) = other.sound.as_mut() {
        v.step = 2;
    }
    other.pos = setlist::Position { song: 0, step: 2 };
    let (_, sent) = renames(&[(600.0, 140.0), DONE], "Strings", move |app, n| {
        if n == 0 {
            ui::apply(app, &other);
        }
    });
    assert!(sent.is_empty(), "Done renamed a sound of another step: {sent:?}");
}
