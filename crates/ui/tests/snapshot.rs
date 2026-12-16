// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Renders the stage screens offscreen with Slint's software renderer and checks the result. Hardware-free:
//! runs on the Mac. Snapshots land in the test's target tmp dir (perform.ppm, setlist.ppm, perform-panel.ppm).

use setlist::Position;
use ui::demo::demo_set;
use ui::{render, render_pressed, render_then, write_ppm, Page, Snapshot, Source, Stage, AMBER_RGB, LANDSCAPE_H, LANDSCAPE_W};

fn stage(pos: Position) -> Stage {
    Stage::new(demo_set(), Source::Cached, pos)
}

/// Where the Perform grid puts the stage's song tiles.
fn grid_of(st: &Stage) -> ui::view::Grid {
    let rows: Vec<ui::view::Row> = ui::view::setlist_rows(&st.set, st.pos).into_iter().filter(|r| r.kind == ui::view::RowKind::Song).collect();
    ui::view::song_grid(&rows)
}

fn save(snap: &Snapshot, name: &str) {
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    write_ppm(snap, &out).expect("write ppm");
}

/// Pixels in a landscape rectangle that are bright (text).
fn bright(snap: &Snapshot, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            if snap.pixels[(y * snap.width + x) as usize].iter().all(|c| *c > 180) {
                n += 1;
            }
        }
    }
    n
}

fn count(snap: &Snapshot, rgb: [u8; 3], x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            if snap.pixels[(y * snap.width + x) as usize] == rgb {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn perform_has_landscape_size_and_is_not_blank() {
    let snap = render(&stage(Position::start()), Page::Perform).expect("render");
    assert_eq!((snap.width, snap.height), (LANDSCAPE_W, LANDSCAPE_H));
    save(&snap, "perform.ppm");
    let mut colours: Vec<[u8; 3]> = snap.pixels.clone();
    colours.sort();
    colours.dedup();
    assert!(colours.len() > 32, "only {} distinct colours: text probably missing", colours.len());
}

#[test]
fn title_key_and_tempo_draw_in_the_top_bar() {
    let with = render(&stage(Position::start()), Page::Perform).unwrap();
    let mut empty = demo_set();
    if let setlist::Entry::Song(s) = &mut empty.entries[0] {
        s.title = String::new();
        s.key = None;
        s.tempo = None;
    }
    let without = render(&Stage::new(empty, Source::Cached, Position::start()), Page::Perform).unwrap();
    assert!(bright(&with, 24, 28, 404, 64) > bright(&without, 24, 28, 404, 64) + 500, "title");
    // Key and tempo share one readout at x 690 (2026-12-10 top bar trim).
    assert!(bright(&with, 736, 12, 802, 60) > bright(&without, 736, 12, 802, 60) + 30, "key");
    assert!(bright(&with, 812, 12, 890, 60) > bright(&without, 812, 12, 890, 60) + 50, "tempo");
}

#[test]
fn the_current_step_is_amber_and_moves_with_next() {
    // Concept A v2 flush 56 px step rail (x: 0..1280, y: 72+72..72+126): active step lifts to
    // elevated slate (Palette.key-on #222733) with a 5 px bottom bar in its step-kind colour.
    const KEY_ON_RGB: [u8; 3] = [0x22, 0x27, 0x33];
    let cell = |i: u32| (i * 1280 / 6 + 6, (i + 1) * 1280 / 6 - 6);
    let lit_in = |snap: &Snapshot, i: u32| {
        let (x0, x1) = cell(i);
        count(snap, KEY_ON_RGB, x0, 148, x1, 188)
    };
    let mut st = stage(Position::start());
    let a = render(&st, Page::Perform).unwrap();
    assert!(st.next());
    let b = render(&st, Page::Perform).unwrap();
    save(&b, "perform-step2.ppm");
    assert!(lit_in(&a, 0) > 2000 && lit_in(&a, 1) < 200, "step 1 lit first");
    assert!(lit_in(&b, 1) > 2000 && lit_in(&b, 0) < 200, "step 2 lit after Next");
}

/// The demo song 1 with only its "Default" step, as a song with no parts in the setlist app arrives.
fn one_step_song() -> Stage {
    let mut set = demo_set();
    if let setlist::Entry::Song(s) = &mut set.entries[0] {
        s.steps.truncate(1);
        s.steps[0].name = Some("Default".into());
        let id = s.steps[0].step_id.clone();
        s.step_sequence = vec![id];
    }
    Stage::new(set, Source::Cached, Position::start())
}

#[test]
fn a_song_with_one_step_gives_the_step_band_back_to_the_songs() {
    // Concept A v2 flush grid: a multi-step song has a 128 px banner + step rail (tiles start at
    // y = 72 + 128 + 56 + 12 = 268); a one-step song reclaims all 128 px so tiles start at y = 140.
    let tile_edge = |s: &Snapshot, y: u32| count(s, AMBER_RGB, 16, y + 20, 22, y + 50);
    let many = render(&stage(Position::start()), Page::Perform).unwrap();
    // Song 5 has no steps at all; in the 2-column grid it sits at gy = 2 * 92 + 26 = 210.
    for (name, st, gy) in [("one", one_step_song(), 0u32), ("none", stage(Position { song: 4, step: 0 }), 210u32)] {
        let one = render(&st, Page::Perform).unwrap();
        save(&one, &format!("perform-{name}-step.ppm"));
        assert!(tile_edge(&one, 140 + gy) > 100 && tile_edge(&one, 268 + gy) == 0, "{name}: songs at y 140 + {gy}");
    }
    assert!(tile_edge(&many, 268) > 100, "steps: songs at y 268");
}

#[test]
fn chords_draw_in_their_area_and_a_song_without_a_chart_says_so() {
    // Chords sit behind the CHORDS tab; Perform opens on the songs.
    let chords = |pos| ui::render_extra(&stage(pos), Page::Perform, |app| app.set_perform_chords(true)).unwrap();
    let with = chords(Position::start());
    let area = |s: &Snapshot| bright(s, ui::CHORD_X, ui::CHORD_Y, ui::CHORD_X + 728, ui::CHORD_Y + 462);
    let song5 = chords(Position { song: 4, step: 0 });
    assert!(area(&with) > 3000, "chords {}", area(&with));
    assert!(area(&song5) < area(&with) / 4, "no chart: only a short line");
}

#[test]
fn setlist_page_lists_the_songs_and_marks_the_current_one() {
    let snap = render(&stage(Position { song: 3, step: 0 }), Page::Setlist).unwrap();
    save(&snap, "setlist.ppm");
    // Rows from y 72+84, 66 px apart: entries are songs 1, 2, break, 3, 4 ... so song 4 is row 4.
    let row_amber = |r: u32| count(&snap, AMBER_RGB, 24, 72 + 84 + r * 66, 1256, 72 + 84 + r * 66 + 60);
    assert!(row_amber(4) > 200, "current row outlined in amber: {}", row_amber(4));
    assert!(row_amber(1) < 20);
}

#[test]
fn accented_titles_draw() {
    // A glyph missing from the embedded set draws nothing; é and ü must draw like e and u do.
    let render_title = |t: &str| {
        let mut set = demo_set();
        if let setlist::Entry::Song(s) = &mut set.entries[0] {
            s.title = t.into();
        }
        bright(&render(&Stage::new(set, Source::Cached, Position::start()), Page::Perform).unwrap(), 24, 28, 614, 64)
    };
    let plain = render_title("eeeeuuuu");
    let accented = render_title("éééeüüüu");
    assert!(accented * 10 > plain * 9, "accented {accented} plain {plain}");
}

#[test]
fn landscape_maps_into_the_portrait_panel_as_the_app_does() {
    // HARDWARE.md, Seen 2026-12-06: landscape (lx, ly) -> panel buffer (x = ly, y = 1279 - lx).
    assert_eq!(ui::landscape_to_panel(0, 0), (0, 1279));
    assert_eq!(ui::landscape_to_panel(1279, 0), (0, 0));
    let st = stage(Position::start());
    let snap = render(&st, Page::Perform).unwrap();
    let panel = ui::render_panel(&st, Page::Perform).unwrap();
    assert_eq!((panel.width, panel.height), (800, 1280));
    save(&panel, "perform-panel.ppm");
    let mut mismatched = 0;
    for ly in 0..LANDSCAPE_H {
        for lx in 0..LANDSCAPE_W {
            let (x, y) = ui::landscape_to_panel(lx, ly);
            if panel.pixels[(y * 800 + x) as usize] != snap.pixels[(ly * LANDSCAPE_W + lx) as usize] {
                mismatched += 1;
            }
        }
    }
    // Anti-aliased edges sample slightly differently when rotated; a wrong rotation differs in ~350 000.
    assert!(mismatched < 5000, "{mismatched} pixels differ between the rotated render and the mapping");
}

#[test]
fn a_resync_keeps_the_player_on_the_same_song() {
    let mut st = stage(Position { song: 3, step: 2 });
    let mut fresh = demo_set();
    // The source moved a song to the front: the same placed song is now one further down.
    let moved = fresh.entries.remove(7);
    fresh.entries.insert(0, moved);
    st.replace_set(fresh, Source::Fresh);
    assert_eq!(st.pos, Position { song: 4, step: 2 });
    assert_eq!(st.set.song(st.pos.song).unwrap().title, "Satellite Hearts");
}

#[test]
fn a_touched_button_lights_up_and_shrinks() {
    // The Next box sits flush at landscape x 1008..1280, y 72..144; a press shows on it and nowhere else.
    let st = stage(Position::start());
    let idle = render(&st, Page::Perform).unwrap();
    let held = render_pressed(&st, Page::Perform, 1144.0, 108.0).unwrap();
    save(&held, "perform-pressed.ppm");
    let differ = |x0: u32, y0: u32, x1: u32, y1: u32| {
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * idle.width + x) as usize;
                if idle.pixels[i] != held.pixels[i] {
                    n += 1;
                }
            }
        }
        n
    };
    assert!(differ(1012, 76, 1276, 140) > 2500, "the Next box did not change while pressed");
    assert_eq!(differ(16, 266, 744, 700), 0, "the press changed the chords area");
}


#[test]
fn the_sound_page_shows_each_sound_in_its_pad_colour() {
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    let snap = render(&st, Page::Sound).unwrap();
    save(&snap, "sound.ppm");
    let c = |i: usize| count(&snap, ui::sound::layer_rgb(i), 0, 72 + 44, 370, 72 + 308);
    assert!(c(0) > 300 && c(1) > 300 && c(2) > 300, "layer colours {} {} {}", c(0), c(1), c(2));
    // The selected sound's section colour lights its geometric knob arcs.
    let ring = ui::sound::pad_to_screen([0, 90, 127]);
    assert!(count(&snap, ring, 388, 72 + 268, 1264, 72 + 596) > 400);
    // Without an engine the page says so and draws no sounds.
    let bare = render(&stage(Position { song: 0, step: 1 }), Page::Sound).unwrap();
    assert!(count(&bare, ui::sound::layer_rgb(0), 0, 72 + 44, 370, 72 + 308) < 20);
}


#[test]
fn panic_sits_in_the_top_bar_on_every_page() {
    // 2026-12-09: Panic and the OUT meter move from the footer to the top bar.
    // A tap at the right end of the top bar sends the panic, whatever page is up, and even
    // with the Samples sheet over the footer.
    let st = stage(Position { song: 0, step: 1 });
    for page in [Page::Perform, Page::Setlist, Page::Sound, Page::Mixer] {
        let sent = ui::drag_sends(&st, page, |_| {}, |_| {}, &[(1198.0, 36.0)]).unwrap();
        assert!(sent.iter().any(|c| c.contains("\"cmd\":\"panic\"")), "{page:?}: {sent:?}");
    }
    let sent = ui::drag_sends(&st, Page::Perform, |a| a.set_samples_open(true), |_| {}, &[(1198.0, 36.0)]).unwrap();
    assert!(sent.iter().any(|c| c.contains("\"cmd\":\"panic\"")), "samples: {sent:?}");
    // The footer's right end is the Mixer now, not Panic.
    let sent = ui::drag_sends(&st, Page::Perform, |_| {}, |_| {}, &[(1078.0, 768.0)]).unwrap();
    assert!(!sent.iter().any(|c| c.contains("\"cmd\":\"panic\"")), "footer: {sent:?}");
}

#[test]
fn the_mixer_button_at_the_footers_right_end_pulls_up_the_mixer_sheet() {
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::mixer::demo_view());
    let idle = render(&st, Page::Perform).unwrap();
    // MIXER at the footer's right end, apart from the pages, brings the sheet up over the page.
    let up = ui::render_tapped(&st, Page::Perform, 1208.0, 768.0).unwrap();
    save(&up, "perform-mixer-sheet.ppm");
    let mut differ = 0;
    for y in 300..600 {
        for x in 24..900 {
            let i = (y * idle.width + x) as usize;
            if idle.pixels[i] != up.pixels[i] {
                differ += 1;
            }
        }
    }
    assert!(differ > 100_000, "the sheet did not come up ({differ} pixels changed)");
    // Flush console channels start at x = 0, y = 72 + 56 = 128, ~153 px wide for 6 strips; strip 2 is x 306..460.
    assert!(count(&up, ui::sound::layer_rgb(2), 306, 128, 460, 144) > 200);
}

#[test]
fn a_finger_dragged_up_a_mixer_capsule_raises_that_sounds_level() {
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::mixer::demo_view());
    let path: Vec<(f32, f32)> = (0..=10).map(|i| (60.0, 420.0 - i as f32 * 10.0)).collect();
    // Views keep arriving during the drag, as they do from the engine on the unit.
    let view = st.sound.clone();
    let sent = ui::drag_sends(&st, Page::Mixer, |_| {}, move |app| ui::apply_sound(app, view.as_ref()), &path).unwrap();
    let up: f32 = sent
        .iter()
        .filter(|c| c.contains("\"layer_level\""))
        .filter_map(|c| serde_json::from_str::<serde_json::Value>(c).ok()?["delta_db"].as_f64())
        .map(|d| d as f32)
        .sum();
    assert!(up > 3.0, "dragging 100 px up sent {sent:?}");
}

#[test]
fn a_tap_on_a_sound_selects_it_while_views_keep_arriving() {
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::mixer::demo_view());
    let view = st.sound.clone();
    // Press, a view arrives, release: the engine sends one every 80 ms while a finger is down.
    let sent = ui::drag_sends(&st, Page::Sound, |_| {}, move |app| ui::apply_sound(app, view.as_ref()), &[(200.0, 232.0), (200.0, 232.0)]).unwrap();
    assert!(sent.iter().any(|c| c.contains("\"select_layer\",\"layer\":1")), "the tap sent {sent:?}");
}

#[test]
fn the_light_look_turns_the_screen_light_and_keeps_now_amber() {
    let mut st = stage(Position { song: 0, step: 1 });
    let mut v = ui::sound::demo_view();
    v.light = true;
    st.sound = Some(v);
    let snap = render(&st, Page::Perform).unwrap();
    save(&snap, "perform-light.ppm");
    // The page surface is light (#f4f3ef), while the active song's 6 px spine stays vivid amber.
    let bg = snap.pixels[(400 * snap.width + 8) as usize];
    assert!(bg.iter().all(|c| *c > 200), "background {bg:?}");
    assert!(count(&snap, AMBER_RGB, 16, 268, 22, 350) > 400);
}

#[test]
fn perform_opens_on_the_songs_with_the_current_one_lit() {
    let snap = render(&stage(Position { song: 3, step: 2 }), Page::Perform).unwrap();
    save(&snap, "perform-songs.ppm");
    // 2-column grid from (16, 72 + 128 + 56 + 12 = 268), 368 px column pitch, 360x82 tiles.
    let grid = grid_of(&stage(Position { song: 3, step: 2 }));
    let tile = |i: usize| {
        let (col, y) = (grid.tiles[i].0 as u32 * 368 + 16, grid.tiles[i].1 as u32 + 268);
        count(&snap, AMBER_RGB, col, y, col + 360, y + 82)
    };
    assert!(tile(3) > 400, "the current song's tile is lit amber: {}", tile(3));
    assert!(tile(0) < 50 && tile(4) < 50);
}

#[test]
fn the_sound_page_scrolls_to_a_seventh_or_eighth_sound() {
    // Ours (2026-12-08): only the first six sounds showed on the Sound page.
    let mut st = stage(Position { song: 0, step: 1 });
    let mut v = ui::sound::demo_view();
    while v.layers.len() < 8 {
        let l = v.layers[0].clone();
        v.layers.push(l);
    }
    v.selected = 7;
    st.sound = Some(v);
    let snap = render(&st, Page::Sound).unwrap();
    let c = |i: usize| count(&snap, ui::sound::layer_rgb(i), 0, 72 + 44, 370, 72 + 536);
    assert!(c(7) > 300, "the eighth sound is in view ({})", c(7));
}

#[test]
fn the_sounds_card_on_perform_opens_the_sound_page() {
    // Concept A v2: SOUNDS NOW sits at the top of the right pane (x 762..1280, y 200..428).
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    let tapped = ui::render_tapped(&st, Page::Perform, 1020.0, 300.0).unwrap();
    let sound = render(&st, Page::Sound).unwrap();
    let differ = tapped.pixels.iter().zip(&sound.pixels).filter(|(a, b)| a != b).count();
    assert!(differ < tapped.pixels.len() / 100, "{differ} pixels differ from the Sound page");
}

#[test]
fn a_double_tap_on_a_mixer_strip_opens_its_sound() {
    // Ours (2026-12-08): double tap a sound to open its plugin, from the mixer or the Sound page.
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    let tapped = ui::render_double_tapped(&st, Page::Perform, 70.0, 175.0, |app| app.set_mixer_open(true)).unwrap();
    let sound = render(&st, Page::Sound).unwrap();
    let differ = tapped.pixels.iter().zip(&sound.pixels).filter(|(a, b)| a != b).count();
    assert!(differ < tapped.pixels.len() / 100, "{differ} pixels differ from the Sound page");
}

#[test]
fn going_to_another_page_closes_a_plugins_panel() {
    // Ours (2026-12-08): the panel stayed on top of the page he went to.
    use std::{cell::RefCell, rc::Rc};
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    let sent = Rc::new(RefCell::new(Vec::<String>::new()));
    let rec = sent.clone();
    ui::render_tapped_extra(&st, Page::Sound, 66.0, 768.0, move |app| {
        app.set_panel_open(true);
        let rec = rec.clone();
        app.on_send(move |line| rec.borrow_mut().push(line.to_string()));
    })
    .unwrap();
    assert!(sent.borrow().iter().any(|l| l == r#"{"cmd":"panel","tab":null}"#), "sent {:?}", sent.borrow());
}

#[test]
fn every_window_closes_when_going_to_a_page() {
    // Ours (2026-12-08): Wi-Fi, the library and others stayed on top of the page he went to.
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    let perform = render(&st, Page::Perform).unwrap();
    let tapped = ui::render_tapped_extra(&st, Page::Sound, 66.0, 768.0, |app| {
        app.set_pedals_open(true);
        app.set_wifi_open(true);
        app.set_library_open(true);
        app.set_touch_open(true);
        app.set_presets_open(true);
    })
    .unwrap();
    let differ = tapped.pixels.iter().zip(&perform.pixels).filter(|(a, b)| a != b).count();
    assert!(differ < tapped.pixels.len() / 100, "{differ} pixels differ from the Perform page");
}

#[test]
fn the_name_and_save_sheets_close_when_going_to_a_page() {
    // They are windows over a page too: a footer tab or a hardware page button left them up
    // (2026-12-10: NAME on Play, then MAIN, still showed "Name this sound").
    let mut st = stage(Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    let perform = render(&st, Page::Perform).unwrap();
    for sheet in ["name", "save"] {
        let tapped = ui::render_tapped_extra(&st, Page::Sound, 66.0, 768.0, move |app| match sheet {
            "name" => app.set_rename_open(true),
            _ => app.set_save_open(true),
        })
        .unwrap();
        let differ = tapped.pixels.iter().zip(&perform.pixels).filter(|(a, b)| a != b).count();
        assert!(differ < tapped.pixels.len() / 100, "the {sheet} sheet stayed up: {differ} pixels differ from the Perform page");
    }
}

#[test]
fn the_last_song_tile_adds_a_song() {
    // Ours (2026-12-12): adding a song to the set wasn't clear. The Perform grid ends with an
    // ADD A SONG tile, the size of a song, that opens the NEW song sheet (a Jam when left empty,
    // the library from there).
    use std::{cell::RefCell, rc::Rc};
    let st = stage(Position::start());
    let add = grid_of(&st).add;
    let snap = render(&st, Page::Perform).unwrap();
    save(&snap, "perform-add-song.ppm");
    // The tile's centre in the 2-column grid: starts at (16, 268), 368 px col pitch, 360x82 tiles.
    let (x, y) = (16 + add.0 as u32 * 368 + 180, 268 + add.1 as u32 + 41);
    let opened = Rc::new(RefCell::new(None::<i32>));
    let rec = opened.clone();
    ui::render_tapped_extra(&st, Page::Perform, x as f32, y as f32, move |app| {
        let rec = rec.clone();
        app.on_name_open(move |layer, _| *rec.borrow_mut() = Some(layer));
    })
    .unwrap();
    assert_eq!(*opened.borrow(), Some(-1), "the tile at ({x}, {y}) opens the new song sheet");
}

/// The instrument picker with more plugins than fit on the screen (five rows of four).
fn many_plugins(app: &ui::App) {
    let items: Vec<ui::PluginItem> = (1..=30).map(|i| ui::PluginItem { name: format!("Plugin {i}").into(), maker: "Maker".into() }).collect();
    app.set_plugins(std::rc::Rc::new(slint::VecModel::from(items)).into());
    app.set_picker_open(true);
}

/// The picker's cards, below its title.
fn picker_cards(snap: &Snapshot) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    for y in 200..LANDSCAPE_H - 80 {
        for x in 24..1260 {
            out.push(snap.pixels[(y * snap.width + x) as usize]);
        }
    }
    out
}

#[test]
fn the_instrument_picker_scrolls_by_touch_to_plugins_below_the_screen() {
    // Seen 2026-12-13: with more plugins than fit, the ones below could not be reached.
    let still = render_then(&stage(Position::start()), Page::Sound, many_plugins, |_, _| {}).unwrap();
    let dragged = render_then(&stage(Position::start()), Page::Sound, many_plugins, |_, w| ui::drag(w, (640.0, 600.0), (640.0, 250.0))).unwrap();
    save(&dragged, "picker-dragged.ppm");
    assert_ne!(picker_cards(&still), picker_cards(&dragged), "a finger dragged up moves the list");
}

#[test]
fn the_big_wheel_scrolls_the_instrument_picker() {
    let still = render_then(&stage(Position::start()), Page::Sound, many_plugins, |_, _| {}).unwrap();
    let turned = render_then(&stage(Position::start()), Page::Sound, many_plugins, |a, _| a.invoke_list_wheel(3)).unwrap();
    save(&turned, "picker-wheel.ppm");
    assert_ne!(picker_cards(&still), picker_cards(&turned), "the wheel moves the list");
    // Back up past the top stops at the top.
    let back = render_then(&stage(Position::start()), Page::Sound, many_plugins, |a, _| {
        a.invoke_list_wheel(3);
        slint::platform::update_timers_and_animations();
        a.invoke_list_wheel(-9);
    })
    .unwrap();
    assert_eq!(picker_cards(&still), picker_cards(&back));
}

#[test]
fn a_medley_gets_its_own_line_under_its_name_and_its_songs_beside_the_steps() {
    // Ours (2026-12-13): a medley starts its own line under its name, lit amber while one of its
    // songs plays; in the strip, its song before and after sit beside the steps.
    let st = stage(Position { song: 3, step: 2 });
    let snap = render(&st, Page::Perform).unwrap();
    save(&snap, "perform-medley.ppm");
    let band = &grid_of(&st).bands[0];
    let y = 268 + band.y as u32;
    // The 2 px rule under the name, amber because a medley song plays.
    assert!(count(&snap, AMBER_RGB, 16, y + 20, 16 + 2 * 368 - 8, y + 22) > 400, "the medley's rule is lit");
    // Not playing: the same rule is grey.
    let off = render(&stage(Position::start()), Page::Perform).unwrap();
    assert!(count(&off, AMBER_RGB, 16, y + 20, 16 + 2 * 368 - 8, y + 22) < 20, "the rule is grey when no medley song plays");
    // A tap on the flush step rail's first cell (Neon Tide, x 0..196, y 144..198) goes to that song.
    use std::{cell::RefCell, rc::Rc};
    let picked = Rc::new(RefCell::new(None::<i32>));
    let rec = picked.clone();
    ui::render_tapped_extra(&st, Page::Perform, 100.0, 171.0, move |app| {
        let rec = rec.clone();
        app.on_pick(move |i| *rec.borrow_mut() = Some(i));
    })
    .unwrap();
    assert_eq!(*picked.borrow(), Some(2), "the cell before the steps goes to the medley's previous song");
}

#[test]
fn edge_swipes_rest_while_the_morphs_or_pads_window_is_up() {
    // A swipe in from an edge closed the window and changed page under it (MORPHS, 2026-12-13).
    let opens: [fn(&ui::App); 2] = [|a| a.set_morphs_open(true), |a| a.set_pads_open(true)];
    for (i, open) in opens.into_iter().enumerate() {
        let free = std::rc::Rc::new(std::cell::Cell::new(true));
        let f = free.clone();
        render_then(&stage(Position::start()), Page::Sound, open, move |a, _| f.set(a.get_edges_free())).unwrap();
        assert!(!free.get(), "window {i}: the edges swipe while it is up");
    }
}

#[test]
fn on_the_light_look_a_gold_chorus_band_prints_dark_ink() {
    // Seen 2026-12-16: white type on the light look's gold Chorus band was hard to read.
    let mut st = stage(Position { song: 2, step: 1 });
    let mut v = ui::sound::demo_view();
    v.light = true;
    st.sound = Some(v);
    let snap = render(&st, Page::Perform).unwrap();
    let dark = |x0: u32, y0: u32, x1: u32, y1: u32| {
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                if snap.pixels[(y * snap.width + x) as usize].iter().all(|c| *c < 60) {
                    n += 1;
                }
            }
        }
        n
    };
    // "CHORUS" sits at x 294.., y 80..116 on the band.
    assert!(dark(290, 80, 500, 116) > 300, "dark ink on the band: {}", dark(290, 80, 500, 116));
}
