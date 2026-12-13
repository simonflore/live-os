// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Writes landscape PNG screenshots of the stage screens with the demo set (or a cached set).
//!
//!   cargo run -p ui --example shots -- OUTDIR [--set PATH]
//!
//! SHOTS_QUICK=1 writes only Perform, Setlist and Sound.

use setlist::Position;
use ui::{render, Page, Source, Stage};

fn write_png(snap: &ui::Snapshot, path: &std::path::Path) {
    let f = std::io::BufWriter::new(std::fs::File::create(path).expect("create"));
    let mut enc = png::Encoder::new(f, snap.width, snap.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().expect("png header");
    let data: Vec<u8> = snap.pixels.iter().flatten().copied().collect();
    w.write_image_data(&data).expect("png data");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::PathBuf::from(args.first().cloned().unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("cannot make {}: {e}", out.display()));
    let set_path = args.iter().position(|a| a == "--set").and_then(|i| args.get(i + 1));
    let (set, source) = match set_path {
        Some(p) => (setlist::Cache::new(p).load().expect("cached set"), Source::Cached),
        None => (ui::demo::demo_set(), Source::Cached),
    };
    let shots = [
        ("perform-song1-step1", Position { song: 0, step: 0 }, Page::Perform),
        ("perform-song1-last-step", Position { song: 0, step: 5 }, Page::Perform),
        ("perform-medley", Position { song: 3, step: 2 }, Page::Perform),
        ("perform-whole-song", Position { song: 4, step: 0 }, Page::Perform),
        ("setlist", Position { song: 3, step: 2 }, Page::Setlist),
        ("perform-engine", Position { song: 0, step: 1 }, Page::Perform),
        ("sound", Position { song: 0, step: 1 }, Page::Sound),
    ];
    for (name, pos, page) in shots {
        let mut st = Stage::new(set.clone(), source.clone(), pos);
        if name == "sound" || name == "perform-engine" {
            st.sound = Some(ui::sound::demo_view());
        }
        let snap = render(&st, page).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // A song with only its Default step (2026-12-12): the short band, no strip, songs, chords
    // and sounds moved up. SHOTS_ONE=1: only these.
    {
        let mut one = set.clone();
        if let setlist::Entry::Song(s) = &mut one.entries[0] {
            s.steps.truncate(1);
            s.steps[0].name = Some("Default".into());
            s.step_sequence = vec![s.steps[0].step_id.clone()];
        }
        let mut st = Stage::new(one, source.clone(), Position::start());
        st.sound = Some(ui::sound::demo_view());
        for (name, chords) in [("perform-one-step", false), ("perform-one-step-chords", true)] {
            let snap = ui::render_extra(&st, Page::Perform, move |app| app.set_perform_chords(chords)).expect("render");
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
        if std::env::var("SHOTS_ONE").is_ok() {
            return;
        }
    }
    // The keyboards (SHOTS_KEYS=1: only these): the KEYS tab with keys held, in both looks; a
    // whole-keybed sound while another reaches over 88 keys (2026-12-11, the photo that asked
    // for keys that look like keys); and simple mode's Play page with keys held.
    {
        let tap_keys = |name: &str, v: rig::proto::View| {
            let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
            st.sound = Some(v);
            let snap = ui::render_tapped(&st, Page::Sound, 890.0, 118.0).expect("render");
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        };
        let mut v = ui::sound::demo_view();
        v.keys_down = vec![60, 64, 67, 79];
        tap_keys("keys-held", v.clone());
        v.light = true;
        tap_keys("keys-held-light", v.clone());
        let mut w = ui::sound::demo_view();
        w.layers[0].lo = 21;
        w.layers[0].hi = 108;
        w.layers[w.selected].lo = 0;
        w.layers[w.selected].hi = 127;
        w.light = true;
        tap_keys("keys-wide-light", w);
        // A whole-keybed sound played by a 73-key aux keyboard (E1 to E7), its keys held.
        let mut a = ui::sound::demo_view();
        let sel = a.selected;
        a.layers[sel].lo = 0;
        a.layers[sel].hi = 127;
        a.layers[sel].aux = true;
        a.layers[sel].played_by = "Aux".into();
        a.layers[sel].keyboard = Some((28, 100));
        a.keys_down = vec![31, 40, 43, 64, 95];
        tap_keys("keys-aux-73", a.clone());
        a.light = true;
        tap_keys("keys-aux-73-light", a);
        let mut o = ui::sound::demo_view();
        o.keybed_octave = 1;
        o.layers[o.selected].lo = 72;
        o.layers[o.selected].hi = 103;
        o.keys_down = vec![74, 98];
        tap_keys("keys-past-keybed", o);
        let mut pv = ui::sound::demo_view();
        pv.simple = true;
        pv.touched = 0;
        pv.keys_down = vec![48, 52, 55, 72];
        for l in &mut pv.layers {
            l.insert = None;
        }
        let mut st = Stage::new(set.clone(), source.clone(), Position { song: 4, step: 0 });
        st.sound = Some(pv);
        let p = out.join("keys-play.png");
        write_png(&render(&st, Page::Perform).expect("render"), &p);
        println!("{}", p.display());
        if std::env::var("SHOTS_KEYS").is_ok() {
            return;
        }
    }
    // The PADS window (2026-12-13; SHOTS_PADS=1: only these): Chromatic, and Chords 1-3-5-7.
    {
        let names = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut v = ui::sound::demo_view();
        v.pads = rig::proto::PadsView {
            on: true,
            kind: "Chromatic".into(),
            root: "Song".into(),
            scale: "Key's own".into(),
            octave: 0,
            chord: String::new(),
            label: "Chromatic from C".into(),
            bank: 2,
            names: names(&["G#3", "A3", "A#3", "B3", "C4", "C#4", "D4", "D#4", "E4", "F4", "F#4", "G4", "G#4", "A4", "A#4", "B4"]),
        };
        let shot = |name: &str, v: rig::proto::View| {
            let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
            st.sound = Some(v);
            let p = out.join(format!("{name}.png"));
            write_png(&ui::render_extra(&st, Page::Perform, |app| app.set_pads_open(true)).expect("render"), &p);
            println!("{}", p.display());
        };
        shot("pads-chromatic", v.clone());
        v.pads.kind = "Chords".into();
        v.pads.root = "D".into();
        v.pads.scale = "Dorian".into();
        v.pads.chord = "1-3-5-7".into();
        v.pads.octave = 1;
        v.pads.bank = 0;
        v.pads.label = "Chords 1-3-5-7 in D dorian".into();
        v.pads.names = names(&["Dm7", "Em7", "Fmaj7", "G7", "Am7", "Bm7b5", "Cmaj7", "Dm7", "Em7", "Fmaj7", "G7", "Am7", "Bm7b5", "Cmaj7", "Dm7", "Em7"]);
        shot("pads-chords", v);
        if std::env::var("SHOTS_PADS").is_ok() {
            return;
        }
    }
    // Scale lock and chord detection (2026-12-11; SHOTS_LOCK=1: only these): the Touch page's
    // SCALE LOCK row on and off, Perform's readout with the chord held and a key heard, Settings.
    {
        let lock = rig::harmony::ScaleLock { key_from: rig::harmony::KeyFrom::Song, ..Default::default() };
        let mut v = ui::sound::demo_view();
        let sel = v.selected;
        v.layers[sel].scale = Some(lock);
        v.layers[sel].lock = "E minor".into();
        v.layers[sel].lock_key = "E minor".into();
        v.layers[sel].lock_notes = rig::harmony::Scale::Minor.mask(4);
        v.chord_detect = true;
        v.chord = "Am7".into();
        v.heard_key = "Em".into();
        let shot = |name: &str, v: rig::proto::View, page: Page, extra: fn(&ui::App)| {
            let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
            st.sound = Some(v);
            let p = out.join(format!("{name}.png"));
            write_png(&ui::render_extra(&st, page, extra).expect("render"), &p);
            println!("{}", p.display());
        };
        shot("lock-touch", v.clone(), Page::Sound, |app| app.set_touch_open(true));
        let mut off = ui::sound::demo_view();
        off.chord_detect = false;
        shot("lock-touch-off", off, Page::Sound, |app| app.set_touch_open(true));
        let mut chord = v.clone();
        let s = chord.selected;
        chord.layers[s].scale = Some(rig::harmony::ScaleLock { mode: rig::harmony::LockMode::Chord, white_keys: true, ..lock });
        chord.layers[s].lock = "Am7 chord, white keys".into();
        shot("lock-touch-chord", chord, Page::Sound, |app| app.set_touch_open(true));
        shot("lock-perform", v.clone(), Page::Perform, |_| {});
        shot("lock-settings", v.clone(), Page::Perform, |app| app.set_pedals_open(true));
        // Tempo following (2026-12-11): the readout locked, holding and searching; Settings' source.
        for (name, follow) in [("follow-lock", "lock"), ("follow-hold", "hold"), ("follow-search", "search")] {
            let mut f = v.clone();
            f.step_tempo = "follow".into();
            f.follow = follow.into();
            f.tempo_followed = if follow == "search" { 0.0 } else { 126.3 };
            f.tempo_source = "line_left".into();
            shot(name, f, Page::Perform, |_| {});
        }
        let mut f = v.clone();
        f.tempo_source = "midi_clock".into();
        shot("follow-settings", f, Page::Perform, |app| app.set_pedals_open(true));
        if std::env::var("SHOTS_LOCK").is_ok() {
            return;
        }
    }
    // Help (src/help.rs): the overview, a topic lit, an MPC button explained. SHOTS_HELP=1: only these.
    {
        let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st.sound = Some(ui::sound::demo_view());
        let help = |page: Page, at: i32, control: &'static str, extra: fn(&ui::App)| {
            let snap = ui::render_extra(&st, page, move |app| {
                extra(app);
                app.set_help_open(true);
                ui::help::show(app, &app.get_help_context());
                app.set_help_at(at);
                if !control.is_empty() {
                    ui::help::show_control(app, control);
                }
            })
            .expect("render");
            snap
        };
        let none: fn(&ui::App) = |_| {};
        for (name, page, at, control, extra) in [
            ("help-perform", Page::Perform, -1, "", none),
            ("help-perform-steps", Page::Perform, 2, "", none),
            ("help-perform-button", Page::Perform, -1, "TcOnOff", none),
            ("help-sound", Page::Sound, -1, "", none),
            ("help-sound-knobs", Page::Sound, 5, "", none),
            ("help-sound-pad", Page::Sound, -1, "pad:10", none),
            ("help-sound-arp", Page::Sound, 2, "", (|app: &ui::App| app.set_sound_tab(3)) as fn(&ui::App)),
            ("help-settings", Page::Perform, 2, "", (|app: &ui::App| app.set_pedals_open(true)) as fn(&ui::App)),
            ("help-mixer", Page::Perform, 0, "", (|app: &ui::App| app.set_mixer_open(true)) as fn(&ui::App)),
            ("help-panic", Page::Perform, 8, "", none),
            ("help-play", Page::Perform, 1, "", (|app: &ui::App| app.set_simple(true)) as fn(&ui::App)),
            ("help-parts-button", Page::Perform, -1, "TrackMute", (|app: &ui::App| { app.set_perform_parts(true); app.set_parts_on(true); }) as fn(&ui::App)),
        ] {
            let snap = help(page, at, control, extra);
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
        if std::env::var("SHOTS_HELP").is_ok() {
            return;
        }
    }
    // Simple mode's Play page (docs/simple-mode.md): at a glance on a one-step song, a sound open
    // on its Q-Links with an arp and a morph also on the step, and the song's chords.
    let mut v = ui::sound::demo_view();
    v.simple = true;
    v.touched = 0;
    for l in &mut v.layers {
        l.insert = None;
    }
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 4, step: 0 });
    st.sound = Some(v.clone());
    let snap = render(&st, Page::Perform).expect("render");
    write_png(&snap, &out.join("play-glance.png"));
    let mut v2 = v.clone();
    v2.touched = 1;
    v2.layers[1].arp = Some(Default::default());
    v2.layers[1].morphs = "wheel".into();
    v2.save_mode = rig::sounds::SaveMode::Manual;
    v2.dirty = true;
    v2.browse = Some("Strings 3".into());
    v2.shared_from = Some("Intro".into());
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(v2);
    let snap = render(&st, Page::Perform).expect("render");
    write_png(&snap, &out.join("play-open.png"));
    let mut v3 = v.clone();
    v3.notes = true;
    v3.save_mode = rig::sounds::SaveMode::Locked;
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(v3);
    let snap = render(&st, Page::Perform).expect("render");
    write_png(&snap, &out.join("play-notes.png"));
    // Phase 2: the FX row open, and the name sheet.
    let mut v4 = v.clone();
    v4.play_fx = true;
    v4.reverb_on = true;
    for l in &mut v4.layers {
        l.sends = vec![0.3, 0.0];
    }
    let kv = |name: &str, display: &str, value: f32| rig::proto::KnobView { name: name.into(), display: display.into(), value, ..Default::default() };
    v4.knobs = vec![kv("Reverb", "30%", 0.3), kv("Delay", "Off", 0.0), kv("Decay", "50%", 0.5), kv("Time", "1/4", 0.0)];
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 4, step: 0 });
    st.sound = Some(v4);
    let snap = render(&st, Page::Perform).expect("render");
    write_png(&snap, &out.join("play-fx.png"));
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 4, step: 0 });
    st.sound = Some(v.clone());
    let snap = ui::render_extra(&st, Page::Perform, |app| {
        app.set_rename_layer(1);
        app.set_rename_name("Ballad keys".into());
        app.set_rename_open(true);
    })
    .expect("render");
    write_png(&snap, &out.join("rename.png"));
    // The MPC's keys on aux (16 LEVELS): the KEYS key in the top bar, on Play and on Perform.
    let mut v5 = v.clone();
    v5.has_aux = true;
    v5.keybed_aux = true;
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 4, step: 0 });
    st.sound = Some(v5.clone());
    write_png(&render(&st, Page::Perform).expect("render"), &out.join("play-keys-aux.png"));
    v5.simple = false;
    v5.keybed_aux = false;
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(v5);
    write_png(&render(&st, Page::Perform).expect("render"), &out.join("perform-keys-main.png"));
    println!("{}", out.join("play-*.png").display());
    // The sequencer (SHOTS_SEQ=1: only these): Perform's PARTS tab playing and empty, and
    // Settings with the SEQUENCER toggle on.
    {
        use rig::proto::{PartLane, PartsView};
        let lane = |name: &str, target: &str, clip: &str, state: &str, permille: u16| PartLane { name: name.into(), target: target.into(), clip: clip.into(), state: state.into(), permille, clips: 4 };
        let mut v = ui::sound::demo_view();
        v.sequencer = true;
        v.parts = Some(PartsView {
            playing: true,
            grid: true,
            count_in: 1,
            bar: 9,
            beat: 3,
            lanes: vec![
                lane("Arp lead", "Synth", "Chorus", "playing", 620),
                lane("Bass", "Bass", "Chorus", "queued", 620),
                lane("Pad", "Strings", "", "stopped", 0),
                lane("Stabs", "Piano", "Chorus", "muted", 620),
                lane("Drums", "Kit", "", "no layer", 0),
            ],
            files: Vec::new(),
            variations: vec![0, 0b1000, -1, -1],
            variation: 1,
            vamp: true,
            ..Default::default()
        });
        let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st.sound = Some(v.clone());
        let snap = ui::render_extra(&st, Page::Perform, |app| app.set_perform_parts(true)).expect("render");
        let p = out.join("perform-parts.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        v.parts = Some(PartsView { grid: false, ..Default::default() });
        st.sound = Some(v.clone());
        let snap = ui::render_extra(&st, Page::Perform, |app| app.set_perform_parts(true)).expect("render");
        let p = out.join("perform-parts-empty.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        let snap = ui::render_tapped(&st, Page::Sound, 342.0, 768.0).expect("render");
        let p = out.join("settings-sequencer.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        if std::env::var("SHOTS_SEQ").is_ok() {
            return;
        }
    }
    // Trying presets one by one (Cmd::TryPresets): the bar over Perform. SHOTS_TRY=1: only this.
    let st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    let snap = ui::render_extra(&st, Page::Perform, |app| {
        app.set_trying_name("Gospel B3 Full".into());
        app.set_trying_sounds("Organ device  ·  Piano device".into());
        app.set_trying_from("Keyboard · Backup 2026-12-08 · Bank C".into());
        app.set_trying_count("124 / 511".into());
        app.set_trying_letter("G".into());
    })
    .expect("render");
    let p = out.join("trying-presets.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    if std::env::var("SHOTS_TRY").is_ok() {
        return;
    }
    // SHOTS_QUICK=1: only the main pages, for a fast look while working on the look.
    if std::env::var("SHOTS_QUICK").is_ok() {
        return;
    }
    // Perform with the CHORDS tab chosen instead of the songs.
    let st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    let snap = ui::render_extra(&st, Page::Perform, |app| app.set_perform_chords(true)).expect("render");
    let p = out.join("perform-chords.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The Sound page's KEYS and FX tabs, and the Touch sheet the KEYS tab opens.
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(ui::sound::demo_view());
    for (name, x) in [("sound-keys", 890.0), ("sound-fx", 962.0), ("sound-arp-empty", 1034.0)] {
        let snap = ui::render_tapped(&st, Page::Sound, x, 118.0).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // The ARP tab with an arp (a lane with rests, a tie, accents, an octave and a ratchet), one
    // step picked; and Perform while ARP is held.
    let mut v = ui::sound::demo_view();
    let mut a = rig::arp::Arp { mode: rig::arp::Mode::UpDown, octaves: 2, gate: 0.6, latch: true, ..Default::default() };
    for f in ["step:3:kind", "step:7:kind", "step:7:kind", "step:11:kind", "step:0:accent", "step:8:accent", "step:4:octave", "step:14:ratchet", "step:14:ratchet", "step:10:pick", "step:10:pick"] {
        a.edit(f, 1);
    }
    v.layers[1].arp = Some(a);
    v.song_grid = true;
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(v.clone());
    let snap = ui::render_extra(&st, Page::Sound, |app| {
        app.set_sound_tab(3);
        app.set_arp_step(14);
    })
    .expect("render");
    let p = out.join("sound-arp.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // Its library: patterns, and a MIDI file with its tracks.
    let snap = ui::render_extra(&st, Page::Sound, |app| {
        app.set_sound_tab(3);
        app.set_arp_lib(1);
    })
    .expect("render");
    let p = out.join("sound-arp-patterns.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    let mut vm = v.clone();
    vm.arp_midi = rig::proto::ArpMidiView {
        files: vec!["Harbour Lights.mid · KINGSTON".into(), "Paper Moon intro.mid".into(), "Neon Tide full.mid · KINGSTON".into()],
        file: Some(0),
        tracks: vec![
            rig::proto::ArpTrackView { track: 1, name: "Drums".into(), notes: 812 },
            rig::proto::ArpTrackView { track: 2, name: "Bass".into(), notes: 240 },
            rig::proto::ArpTrackView { track: 3, name: "Synth arp".into(), notes: 1024 },
        ],
        bar: 9,
    };
    st.sound = Some(vm);
    let snap = ui::render_extra(&st, Page::Sound, |app| {
        app.set_sound_tab(3);
        app.set_arp_lib(2);
    })
    .expect("render");
    let p = out.join("sound-arp-midi.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    v.arp_held = true;
    st.sound = Some(v);
    let snap = render(&st, Page::Perform).expect("render");
    let p = out.join("perform-arp-held.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // A sound from a library preset, changed since: the header says so, PRESET's lamp is lit;
    // the save sheet it opens (and a step from no preset).
    let mut v = ui::sound::demo_view();
    v.sound_preset = Some(rig::proto::PresetLink { name: "Warm Strings".into(), changed: true, gone: false });
    v.save_names = vec!["Warm Strings 2".into(), "Harbour Lights · Verse".into()];
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(v);
    let snap = render(&st, Page::Sound).expect("render");
    let p = out.join("sound-from-preset.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    for (name, tab) in [("save-sound", 1), ("save-step", 0)] {
        let snap = ui::render_extra(&st, Page::Sound, move |app| {
            app.set_save_tab(tab);
            app.set_save_name(if tab == 1 { "Warm Strings 2".into() } else { "Harbour Lights · Verse".into() });
            app.set_save_open(true);
        })
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Learning a morph: which source, then DONE.
    let mut v = ui::sound::demo_view();
    v.morph_learn = "pedal".into();
    let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st.sound = Some(v);
    let snap = render(&st, Page::Sound).expect("render");
    let p = out.join("sound-morph-learn.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The keybed an octave up, a sound reaching past its top.
    let mut v = ui::sound::demo_view();
    v.keybed_octave = 1;
    v.layers[v.selected].lo = 72;
    v.layers[v.selected].hi = 103;
    let mut st3 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st3.sound = Some(v);
    let snap = ui::render_tapped(&st3, Page::Sound, 890.0, 118.0).expect("render");
    let p = out.join("sound-keys-octave.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    let snap = ui::render_extra(&st, Page::Sound, |app| app.set_touch_open(true)).expect("render");
    let p = out.join("touch.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The Settings page (pedals, scenes and master) and the FX page, opened from the footer.
    for (name, x) in [("settings", 342.0), ("fx", 250.0)] {
        let snap = ui::render_tapped(&st, Page::Sound, x, 768.0).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Saving by hand: Save and Revert in the footer while the song has edits, and Settings.
    let mut v = ui::sound::demo_view();
    v.save_mode = rig::sounds::SaveMode::Manual;
    v.dirty = true;
    v.unsaved = vec!["Song 1".into()];
    let mut st4 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
    st4.sound = Some(v);
    let snap = render(&st4, Page::Sound).expect("render");
    let p = out.join("sound-save-by-hand.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    let snap = ui::render_tapped(&st4, Page::Sound, 342.0, 768.0).expect("render");
    let p = out.join("settings-save-by-hand.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // Locked (playing live): the LOCKED key in the footer, with Revert once the song has edits,
    // Settings, and the preset save sheet that can't save.
    for (name, dirty) in [("sound-locked", false), ("sound-locked-edited", true)] {
        let mut v = ui::sound::demo_view();
        v.save_mode = rig::sounds::SaveMode::Locked;
        v.dirty = dirty;
        let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st.sound = Some(v);
        let snap = render(&st, Page::Sound).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
        if !dirty {
            let snap = ui::render_tapped(&st, Page::Sound, 342.0, 768.0).expect("render");
            let p = out.join("settings-locked.png");
            write_png(&snap, &p);
            println!("{}", p.display());
            let snap = ui::render_extra(&st, Page::Sound, |app| {
                app.set_save_tab(1);
                app.set_save_name("Piano · Song 1".into());
                app.set_save_open(true);
            })
            .expect("render");
            let p = out.join("presets-save-locked.png");
            write_png(&snap, &p);
            println!("{}", p.display());
        }
    }
    // The Touch sheet of a vocoder: its audio in, here forced to the USB mic.
    {
        let mut v = ui::sound::demo_view();
        let sel = v.selected;
        v.layers[sel].takes_audio = true;
        v.layers[sel].audio_in = "usb".into();
        let mut st6 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st6.sound = Some(v);
        let snap = ui::render_extra(&st6, Page::Sound, |app| app.set_touch_open(true)).expect("render");
        let p = out.join("touch-audio-in.png");
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Settings with a USB mic plugged in, the vocoder's voice on Auto, then forced to the line in.
    for (name, voice) in [("settings-usb-mic", "auto"), ("settings-voice-line", "line")] {
        let mut v = ui::sound::demo_view();
        v.usb_audio = Some("Yeti Stereo Microphone · 48 kHz mono".into());
        v.usb_peak = 0.4;
        v.voice_in = voice.into();
        let mut st5 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st5.sound = Some(v);
        let snap = ui::render_tapped(&st5, Page::Sound, 342.0, 768.0).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // The power button's prompt: with a song not saved (autosave off), with all saved, and on
    // its way off.
    for (name, unsaved, power) in [("power-unsaved", true, 1u8), ("power", false, 1), ("power-off", false, 2)] {
        let mut v = ui::sound::demo_view();
        v.save_mode = if unsaved { rig::sounds::SaveMode::Manual } else { rig::sounds::SaveMode::Auto };
        v.unsaved = if unsaved { vec!["Song 1".into(), "Song 3".into()] } else { vec![] };
        v.power = power;
        v.power_left = 7;
        let mut st5 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st5.sound = Some(v);
        let snap = render(&st5, Page::Perform).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Presets on screen: an empty step offers "From a preset", and the preset sheet on both tabs.
    {
        use rig::proto::PresetView;
        let pv = |kind: &str, name: &str, from: &str, sounds: &[&str]| PresetView {
            kind: kind.into(),
            name: name.into(),
            from: from.into(),
            sounds: sounds.iter().map(|x| x.to_string()).collect(),
            tags: vec![],
        };
        let library = vec![
            pv("step", "Ballad piano + pad", "Song 1 · Verse", &["Piano", "OB-Xd"]),
            pv("step", "Brass stabs", "Song 2 · Chorus", &["Synth", "Synth"]),
            pv("step", "Church organ", "Song 4 · Intro", &["Organ"]),
            pv("step", "Jump", "Song 3 · Chorus", &["OB-Xd", "Acid-303"]),
            pv("step", "Rhodes & strings", "Song 5 · Bridge", &["Piano", "JN-106"]),
            pv("step", "Supersaw lead", "Song 6 · Drop", &["Synth"]),
            pv("sound", "Warm pad · Song 1", "Song 1 · Verse", &["OB-Xd"]),
            pv("sound", "Grand piano", "Song 2 · Intro", &["Piano"]),
            pv("sound", "303 bass", "Song 3 · Verse", &["Acid-303"]),
        ];
        // And ~370 imported programs.
        let mut library = library;
        let words = ["Analog", "Bright", "Classic", "Dark", "Electric", "Fat", "Glass", "Hammond", "Iris", "Jazz", "Krautrock", "Lush", "Mellow", "Noble", "Organ", "Pad", "Rhodes", "Strings", "Tine", "Velvet", "Wurli"];
        for i in 0..363 {
            let name = format!("{} {}", words[i % words.len()], ["Keys", "Lead", "Pad", "Split", "Layer"][i / words.len() % 5]);
            library.push(pv("step", &format!("{name} {}", i / 105 + 1), &format!("Import · {}{} · Live", ["A", "B", "C", "D"][i / 100 % 4], i % 25 + 1), &["Piano", "Synth"]));
        }
        let mut empty = ui::sound::demo_view();
        empty.layers.clear();
        empty.selected = 0;
        empty.library = Some(library.clone());
        let mut st5 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 2 });
        st5.sound = Some(empty);
        let snap = render(&st5, Page::Sound).expect("render");
        let p = out.join("sound-empty-step.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        for (name, tab, letter) in [("presets-steps", 0, ""), ("presets-steps-letter", 0, "I"), ("presets-sounds", 1, "")] {
            let lib = library.clone();
            let snap = ui::render_extra(&st5, Page::Sound, move |app| {
                app.set_bank_open(true);
                app.set_bank_tab(tab);
                app.set_bank_letter(letter.into());
                ui::apply_presets(app, &lib);
            })
            .expect("render");
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
        let mut full = ui::sound::demo_view();
        full.library = Some(library.clone());
        let mut st6 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st6.sound = Some(full);
        let snap = ui::render_extra(&st6, Page::Sound, move |app| {
            app.set_bank_open(true);
            app.set_bank_tab(0);
            app.set_bank_confirm(1);
            ui::apply_presets(app, &library);
        })
        .expect("render");
        let p = out.join("presets-replace.png");
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // The Sound page editing FX rack 1.
    let mut v = ui::sound::demo_rack_view();
    v.editing_rack = Some(0);
    st.sound = Some(v.clone());
    let snap = render(&st, Page::Sound).expect("render");
    let p = out.join("rack.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The FX picker on the amp (unit 2), and on a new unit.
    for (name, unit, fam) in [("fx-picker", 1, 5), ("fx-picker-new", -2, 1)] {
        let snap = ui::render_extra(&st, Page::Sound, move |app| {
            app.set_picker_unit(unit);
            app.set_picker_family(fam);
        })
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // An empty rack.
    v.units = vec![rig::proto::UnitView::default(); 8];
    v.knobs.clear();
    st.sound = Some(v);
    let snap = render(&st, Page::Sound).expect("render");
    let p = out.join("rack-empty.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The Sound page editing the selected sound's own chain.
    let mut v = ui::sound::demo_rack_view();
    v.editing_insert = true;
    st.sound = Some(v);
    let snap = render(&st, Page::Sound).expect("render");
    let p = out.join("own-fx.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The FX tab of a sound that plays through two effect plugins (the second bypassed), the
    // page of one of them, and the effect picker (with effects, and with none installed yet).
    let mut v = ui::sound::demo_view();
    v.layers[v.selected].fx_plugins = vec![
        rig::proto::FxPluginView { plugin: "Proxi - VST - TriPhase Chorus".into(), on: true },
        rig::proto::FxPluginView { plugin: "GreasyCratez - VST - Wobblez".into(), on: false },
    ];
    v.effects = ["gmorb - VST - Dragonfly Hall", "Adison - VST - Poli-delay", "Proxi - VST - TriPhase Chorus", "GreasyCratez - VST - Wobblez", "sd88me - VST - Phaser PHS-103", "gmorb - VST - Liminal Amp"].map(String::from).to_vec();
    st.sound = Some(v.clone());
    let snap = ui::render_tapped(&st, Page::Sound, 962.0, 118.0).expect("render");
    let p = out.join("sound-fx-plugins.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    let snap = ui::render_extra(&st, Page::Sound, |app| app.set_fx_picker_open(true)).expect("render");
    let p = out.join("effect-picker.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    let mut e = v.clone();
    e.effects.clear();
    st.sound = Some(e);
    let snap = ui::render_extra(&st, Page::Sound, |app| app.set_fx_picker_open(true)).expect("render");
    let p = out.join("effect-picker-empty.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    v.editing_fx = Some(0);
    st.sound = Some(v);
    let snap = render(&st, Page::Sound).expect("render");
    let p = out.join("fx-plugin-edit.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // A sound's panel, for each plugin folder in SHOTS_PANELS (colon-separated): every page of its
    // MPC skin at made-up values.
    for folder in std::env::var("SHOTS_PANELS").unwrap_or_default().split(':').filter(|f| !f.is_empty()) {
        let Some(skin) = rig::skin::load(std::path::Path::new(folder)) else { continue };
        let short = std::path::Path::new(folder).file_name().unwrap().to_string_lossy().replace(' ', "");
        for (t, tab) in skin.tabs.iter().enumerate() {
            let mut v = ui::sound::demo_view();
            let params = tab.params().into_iter().map(|i| {
                let value = ((i * 37) % 100) as f32 / 100.0;
                rig::proto::PanelParam { index: i, name: format!("P{i}"), value, display: format!("{:.0}", value * 100.0) }
            }).collect();
            v.panel = Some(rig::proto::PanelView { folder: folder.to_string(), tab: t, bank: 0, params });
            st.sound = Some(v);
            let snap = render(&st, Page::Sound).expect("render");
            let p = out.join(format!("panel-{short}-{t}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
    }
    // A device's own panel (src/s4.rs), from the stand-in device: piano, organ, the synth's
    // oscillator and its samples.
    for (name, kind, ty) in [("s4-piano", "piano", None), ("s4-organ", "organ", None), ("s4-synth", "synth", None), ("s4-synth-samples", "synth", Some(4)), ("s4-synth-fm", "synth", Some(1))] {
        let mut v = ui::sound::demo_view();
        v.s4 = Some(rig::s4demo::view(kind, "A", ty));
        v.knobs = qlinks(kind, "");
        v.pages = rig::s4demo::panel(kind).knob_pages("").len();
        v.page = 0;
        st.sound = Some(v);
        let snap = render(&st, Page::Sound).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
        // Its other tabs.
        if ty.is_none() {
            let tabs = ui::s4::layout(v_s4(&st)).tabs;
            for tab in 1..tabs.len() as i32 {
                if let Some(v) = st.sound.as_mut() {
                    v.knobs = qlinks(kind, &tabs[tab as usize]);
                    v.pages = rig::s4demo::panel(kind).knob_pages(&tabs[tab as usize]).len();
                }
                let snap = ui::render_extra(&st, Page::Sound, move |app| app.set_s4_tab(tab))
                    .expect("render");
                let p = out.join(format!("{name}-tab{tab}.png"));
                write_png(&snap, &p);
                println!("{}", p.display());
            }
        }
    }
    // A step with a scene II, on scene II: the organ muted there (Sound page and Perform).
    let mut v = ui::sound::demo_view();
    v.scene = 2;
    v.scenes = true;
    v.layers[2].mute = true;
    v.layers[2].in_ii = false;
    st.sound = Some(v);
    for (name, page) in [("sound-scene-ii", Page::Sound), ("perform-scene-ii", Page::Perform)] {
        let snap = render(&st, page).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Wi-Fi: the networks, then the keyboard for a new one's password.
    let nets = vec![
        ui::wifi::Net { path: "/a".into(), name: "Home".into(), state: "online".into(), strength: 78, secured: true, saved: true },
        ui::wifi::Net { path: "/b".into(), name: "Venue Backstage".into(), state: "idle".into(), strength: 55, secured: true, saved: false },
        ui::wifi::Net { path: "/c".into(), name: "Phone hotspot".into(), state: "idle".into(), strength: 30, secured: true, saved: true },
    ];
    for (name, pick) in [("wifi", -1), ("wifi-password", 1)] {
        let nets = nets.clone();
        let snap = ui::render_extra(&st, Page::Sound, move |app| {
            ui::apply_wifi(app, &nets);
            app.set_wifi_open(true);
            app.set_wifi_pick(pick);
            app.set_wifi_pass("backstage2".into());
            app.set_wifi_status("Connected to Home".into());
        })
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Feedback over Settings, and the crash report question on a first start (docs/reporting.md).
    for (name, state) in [("feedback", "on"), ("reports-ask", "ask")] {
        let snap = ui::render_extra(&st, Page::Perform, move |app| {
            app.set_reports_state(state.into());
            if state == "on" {
                app.set_feedback_open(true);
                app.set_reports_waiting(1);
                app.set_fb_text("The organ drawbars feel great. Could the arp follow the song's tempo? player@example.com".into());
            }
        })
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Settings > UPDATES: a downloaded update with its notes, and the sheet that asks first
    // (docs/updates.md).
    for (name, confirm) in [("updates", false), ("updates-confirm", true)] {
        let snap = ui::render_extra(&st, Page::Perform, move |app| {
            let m = update::Manifest { format: 1, version: "0.2.0".into(), file: String::new(), url: String::new(), sha256: String::new(), size: 0, notes: "Updates over Wi-Fi: new versions download in the background and install from Settings.\nFaster song changes with many plugins.\nThe arpeggiator follows the song's tempo.".into() };
            let last = update::state::Last { result: "ok".into(), from: "0.1.0".into(), to: "0.1.1".into(), at: 1_796_893_399, why: String::new() };
            let v = ui::updates::view(&ui::updates::Phase::Ready(m), "0.1.1", true, Some(&last));
            app.set_upd_state(v.state.into());
            app.set_upd_current(v.current.as_str().into());
            app.set_upd_line(v.line.as_str().into());
            app.set_upd_version(v.version.as_str().into());
            app.set_upd_notes(v.notes.as_str().into());
            app.set_upd_last(v.last.as_str().into());
            app.set_upd_auto(true);
            app.set_updates_open(true);
            app.set_upd_confirm(confirm);
        })
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // Setups: save to the card and the saved ones, then Restore asking first (a row tapped).
    let rows = vec![
        ui::setups::Row { name: "Wintermarkt band".into(), detail: "10 Dec 2026 15:31 · 24 songs · 412 presets · 6 samples · 186 MB".into(), place: "sd".into(), warn: String::new(), folder: "/a".into() },
        ui::setups::Row { name: "Cover trio".into(), detail: "2 Dec 2026 21:04 · 31 songs · 380 presets · no samples · 12 MB".into(), place: "sd".into(), warn: "Needs a plugin that is not installed: TAL - VST - U-NO-62".into(), folder: "/b".into() },
        ui::setups::Row { name: "Before Cover trio".into(), detail: "kept on the MPC · 9 Dec 2026 18:40 · 24 songs · 410 presets · 6 samples · 185 MB".into(), place: "keep".into(), warn: String::new(), folder: "/c".into() },
    ];
    for (name, tap) in [("setups", None), ("setups-restore", Some((800.0, 72.0 + 124.0 + 36.0)))] {
        let rows = rows.clone();
        let extra = move |app: &ui::App| {
            ui::apply_setups(app, &rows, Some("SD card 3333-6439 · 28 GB free"));
            app.set_setups_open(true);
            app.set_setups_name("Wintermarkt band".into());
        };
        let snap = match tap {
            None => ui::render_extra(&st, Page::Sound, extra),
            Some((x, y)) => ui::render_tapped_extra(&st, Page::Sound, x, y, extra),
        }
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // The engine stats sheet, as on the unit on 10 Dec (16 hosts on three cores, a heavy song).
    {
        use rig::proto::{CoreStat, EngineStatsView, HostStat};
        let host = |slot: u32, name: &str, cpu: u32, playing: bool, now: u32, worst: u32, late: (u64, u64), mb: u64| HostStat {
            slot,
            name: name.into(),
            cpu: Some(cpu),
            playing,
            late: late.0,
            late_minute: late.1,
            peak_pct: now,
            p99_pct: now / 3,
            worst_minute_pct: worst,
            rss_mb: Some(mb),
            faults_minute: 0,
        };
        let mut v = ui::sound::demo_view();
        v.late = 1134;
        v.late_recent = true;
        v.engine_stats = Some(EngineStatsView {
            block: 64,
            period_us: 1451,
            load_pct: 9,
            dropouts: 0,
            mem_available_mb: Some(880),
            mem_free_mb: Some(33),
            cores: vec![
                CoreStat { cpu: 4, hosts: 5, playing: 2, busiest_pct: 96, worst_minute_pct: 164, use_pct: 31 },
                CoreStat { cpu: 5, hosts: 6, playing: 2, busiest_pct: 71, worst_minute_pct: 122, use_pct: 27 },
                CoreStat { cpu: 6, hosts: 5, playing: 2, busiest_pct: 58, worst_minute_pct: 88, use_pct: 22 },
            ],
            hosts: vec![
                host(0, "Piano device", 4, true, 61, 128, (612, 40), 485),
                host(3, "Piano device", 6, true, 55, 97, (301, 0), 514),
                host(1, "Synth device", 5, true, 38, 84, (151, 6), 353),
                host(2, "Synth device", 6, true, 24, 41, (0, 0), 292),
                host(4, "FX rack 1", 4, true, 12, 19, (70, 0), 61),
                host(5, "FX rack 2", 5, true, 11, 17, (0, 0), 59),
                host(6, "Organ device", 4, false, 4, 6, (0, 0), 265),
                host(7, "Voxcoder Keys", 5, false, 2, 3, (0, 0), 15),
                host(8, "Organ device", 6, false, 3, 5, (0, 0), 265),
                host(9, "Synth device", 4, false, 3, 4, (0, 0), 265),
            ],
        });
        let mut st3 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st3.sound = Some(v);
        let snap = ui::render_extra(&st3, Page::Perform, |app| app.set_engine_open(true)).expect("render");
        let p = out.join("engine-stats.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        // Opened by a tap: on the Mixer's Engine card, and on the header's engine warning.
        for (name, x, y, mixer) in [("engine-stats-from-mixer", 1090.0, 690.0, true), ("engine-stats-from-header", 625.0, 37.0, false)] {
            let snap = ui::render_tapped_extra(&st3, Page::Perform, x, y, move |app| app.set_mixer_open(mixer)).expect("render");
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
    }
    // A later step set to play the same sounds as the chorus, with the chooser open.
    let mut v = ui::sound::demo_view();
    v.shared_from = Some("Chorus".into());
    v.same_as = true;
    v.sound_steps = vec![(0, "Intro".into()), (1, "Verse".into()), (2, "Chorus".into())];
    let mut st2 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 3 });
    st2.sound = Some(v);
    let snap = ui::render_extra(&st2, Page::Sound, |app| app.set_same_open(true)).expect("render");
    let p = out.join("same-as.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // A MIDI out layer selected (a keyboard on MIDI OUT, program 12, pedals not let through),
    // the picker with "MIDI out", and Touch on an aux layer played by Keys → Aux.
    {
        let mut v = ui::sound::demo_view();
        let i = v.selected;
        let l = &mut v.layers[i];
        l.name = "Keys out".into();
        l.status = "midi".into();
        l.preset = "MIDI · ch 2 · P 12".into();
        l.played_by = "Keys → Aux".into();
        l.aux = true;
        l.aux_keys = true;
        l.midi_out = Some(rig::proto::MidiOutView {
            device: "MIDI".into(),
            present: true,
            channel: 2,
            program: Some(12),
            msb: None,
            lsb: Some(3),
            volume: true,
            pass: vec![true, false, true, true, true, false, true],
            send: 2,
        });
        v.keys_as_aux = true;
        let mut st5 = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st5.sound = Some(v.clone());
        let snap = render(&st5, Page::Sound).expect("render");
        let p = out.join("sound-midi-out.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        if let Some(m) = v.layers[i].midi_out.as_mut() {
            m.device = "Prophet Rev2".into();
            m.present = false;
        }
        st5.sound = Some(v.clone());
        let snap = render(&st5, Page::Sound).expect("render");
        let p = out.join("sound-midi-out-unplugged.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        let snap = ui::render_extra(&st5, Page::Sound, |app| app.set_touch_open(true)).expect("render");
        let p = out.join("touch-aux.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        let snap = ui::render_extra(&st5, Page::Sound, |app| app.set_picker_open(true)).expect("render");
        let p = out.join("picker.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        let snap = render(&st5, Page::Mixer).expect("render");
        let p = out.join("mixer-midi-out.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        // The Rig page: a stage keyboard on DIN, a USB keyboard as the main keys, a pedal box, a synth
        // that is not plugged in (and so missing on the status bar).
        let dev = |name: &str, present: bool, input: bool, output: bool, rx: bool, tx: bool, last: &str, roles: &[&str]| rig::proto::MidiDeviceView {
            name: name.into(),
            present,
            input,
            output,
            roles: roles.iter().map(|r| r.to_string()).collect(),
            rx,
            tx,
            last: last.into(),
            ..Default::default()
        };
        v.midi_devices = vec![
            dev("MIDI", true, true, true, false, true, "CC 7 = 100 · ch 1", &["aux", "sound", "clock"]),
            dev("Keystation 88 MK3", true, true, true, true, false, "Note 60 on 92 · ch 1", &["keys"]),
            dev("FCB1010", true, true, false, false, false, "Program 3 · ch 1", &["pedals"]),
            dev("Prophet Rev2", false, true, true, false, false, "", &["sound"]),
        ];
        v.midi_missing = vec!["Prophet Rev2".into()];
        st5.sound = Some(v.clone());
        let snap = ui::render_extra(&st5, Page::Sound, |app| app.set_midi_open(true)).expect("render");
        let p = out.join("rig.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        // A big keyboard's sheet: an octave down, hard touch, a reversed switch pedal, two
        // controls learned and a third learning.
        v.midi_devices[1].shape = rig::midi::Shape { transpose: -12, touch: rig::midi::Touch::Hard, sustain_invert: true, half_damper: false, transport: true, keys: 88 };
        v.midi_devices[1].learning = "perform2".into();
        st5.sound = Some(v.clone());
        let snap = ui::render_extra(&st5, Page::Sound, |app| {
            app.set_midi_open(true);
            app.set_rig_dev(1);
            let m = |row: i32, control: &str, target: &str| ui::MapItem { device: "Keystation 88 MK3".into(), row, control: control.into(), target: target.into() };
            app.set_dev_maps(slint::ModelRc::new(slint::VecModel::from(vec![m(0, "CC 21 · ch 1", "Perform Q1"), m(1, "Note 36 · ch 10", "Next step"), m(2, "CC 7 · ch 1", "Sound 1 level")])));
        })
        .expect("render");
        let p = out.join("rig-device.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        // DIN: an output with the clock, clock only.
        v.midi_devices[0].shape.transport = false;
        st5.sound = Some(v.clone());
        let snap = ui::render_extra(&st5, Page::Sound, |app| {
            app.set_midi_open(true);
            app.set_rig_dev(0);
        })
        .expect("render");
        let p = out.join("rig-device-output.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        // Its program-change table: Follow PC on, one row learning, one for a song not in this set.
        let pv = |label: &str, target: &str, here: bool, learning: bool| rig::proto::PatchView { label: label.into(), target: target.into(), here, learning };
        v.follow_pc = true;
        v.patches = vec![
            pv("PC 1 · MIDI ch 2", "Harbour Lights · Intro", true, false),
            pv("PC 2 · MIDI ch 2", "Harbour Lights · Verse", true, false),
            pv("PC 12 · bank 0/3 · FCB1010 ch 1", "Paper Moon · Chorus", true, false),
            pv("PC –", "Neon Tide · Bridge", true, true),
            pv("PC 40 · MIDI ch 2", "Not in this set", false, false),
        ];
        st5.sound = Some(v.clone());
        let snap = ui::render_extra(&st5, Page::Sound, |app| {
            app.set_midi_open(true);
            app.set_rig_tab(1);
        })
        .expect("render");
        let p = out.join("rig-program-changes.png");
        write_png(&snap, &p);
        println!("{}", p.display());
        let snap = render(&st5, Page::Perform).expect("render");
        let p = out.join("perform-midi-missing.png");
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // The sample screens: a stick's folder of breaks, then a break in Chop, Clean and Send.
    for (tab, name) in [(0, "samples-import"), (1, "samples-chop"), (2, "samples-clean"), (3, "samples-send")] {
        let mut st = Stage::new(set.clone(), source.clone(), Position { song: 0, step: 1 });
        st.sound = Some(ui::samples::demo_view());
        let snap = ui::render_extra(&st, Page::Perform, move |app| {
            app.set_samples_open(true);
            app.set_samples_tab(tab);
        })
        .expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    // The Mixer page mid-chorus: the bass clipping on its own, the limiter catching the mix.
    st.sound = Some(ui::mixer::demo_view());
    let snap = render(&st, Page::Mixer).expect("render");
    let p = out.join("mixer.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The Mixer with scenes on: a II button by each sound's mute, the organ out of scene II.
    let mut v = ui::mixer::demo_view();
    v.scenes = true;
    v.scene = 1;
    v.layers[1].in_ii = false;
    v.layers[2].in_i = false;
    v.layers[0].solo = true;
    st.sound = Some(v);
    let snap = render(&st, Page::Mixer).expect("render");
    let p = out.join("mixer-scenes.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The Mixer on a step without sounds: only the + slots to add one, or an FX.
    let mut v = ui::mixer::demo_view();
    v.layers.clear();
    v.light = true;
    st.sound = Some(v);
    let snap = render(&st, Page::Mixer).expect("render");
    let p = out.join("mixer-empty.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // The light look (Global > LIGHT), for daylight stages.
    for (name, pos, page, mixer) in [
        ("light-perform", Position { song: 0, step: 1 }, Page::Perform, false),
        ("light-setlist", Position { song: 3, step: 2 }, Page::Setlist, false),
        ("light-sound", Position { song: 0, step: 1 }, Page::Sound, false),
        ("light-mixer", Position { song: 0, step: 1 }, Page::Mixer, true),
    ] {
        let mut v = if mixer { ui::mixer::demo_view() } else { ui::sound::demo_view() };
        v.light = true;
        let mut st = Stage::new(set.clone(), source.clone(), pos);
        st.sound = Some(v);
        let snap = render(&st, page).expect("render");
        let p = out.join(format!("{name}.png"));
        write_png(&snap, &p);
        println!("{}", p.display());
    }
    let mut v = ui::sound::demo_view();
    v.light = true;
    st.sound = Some(v);
    let snap = ui::render_tapped(&st, Page::Sound, 342.0, 768.0).expect("render");
    let p = out.join("light-settings.png");
    write_png(&snap, &p);
    println!("{}", p.display());
    // Get plugins, with the catalog at SHOTS_CATALOG (a downloaded catalog.json): a page of cards
    // with their screenshots, and one plugin's details.
    // The library sheet (ui/library.slint): groups, songs filtered to one letter, and the Global button.
    {
        use setlist::{Item, Shelf};
        let it = |id: &str, name: &str, info: &str| Item { id: id.into(), name: name.into(), info: info.into() };
        let groups = vec![
            it("group:a", "90s", "Medley · 9"),
            it("group:b", "Bis", "Medley · 3"),
            it("group:c", "Dance Floor", "Bundle · 4"),
            it("group:d", "Encore", "Bundle · 2"),
            it("group:e", "Opening", "Bundle · 4"),
            it("group:f", "Party Medley", "Medley · 6"),
        ];
        let songs = vec![
            it("song:1", "Freed From Desire", "Gala"),
            it("song:2", "The Final Countdown", "Europe"),
            it("song:3", "Fly Away", "Lenny Kravitz"),
            it("song:4", "Footloose", "Kenny Loggins"),
            it("song:5", "Maria", "Blondie"),
            it("song:6", "99 Luftballons", "Nena"),
            it("song:7", "Rhythm Of The Night", "Corona"),
        ];
        for (name, shelf, letter) in [("library-groups", Shelf::Groups, None), ("library-songs", Shelf::Songs, Some('F'))] {
            let (g, s2) = (groups.clone(), songs.clone());
            let snap = ui::render_extra(&Stage::new(set.clone(), source.clone(), Position { song: 0, step: 0 }), Page::Perform, move |app| {
                let mut sh = ui::library::Shelves::default();
                sh.show(Shelf::Groups);
                sh.listed(Shelf::Groups, Ok(g.clone()));
                sh.show(Shelf::Songs);
                sh.listed(Shelf::Songs, Ok(s2.clone()));
                sh.show(shelf);
                if let Some(l) = letter {
                    sh.pick_letter(l);
                }
                app.set_library_on(true);
                app.set_library_open(true);
                ui::library::apply(app, &sh, "group:b", false);
            })
            .expect("render");
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
        let snap = ui::render_extra(&Stage::new(set.clone(), source.clone(), Position { song: 0, step: 0 }), Page::Perform, |app| {
            app.set_library_on(true);
            app.set_pedals_open(true);
        })
        .expect("render");
        let p = out.join("library-global.png");
        write_png(&snap, &p);
        println!("{}", p.display());
    }

    if let Ok(path) = std::env::var("SHOTS_CATALOG") {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).expect("catalog")).expect("json");
        let mut store = ui::store::Store { entries: rig::catalog::parse(&v, rig::catalog::ARCH), ..Default::default() };
        let first = store.entries[0].id.clone();
        store.installed.insert(first.clone(), "0.1".into());
        store.installed.insert(store.entries[2].id.clone(), store.entries[2].version.clone());
        let cache = std::env::temp_dir().join("shots-thumbs");
        let thumbs: std::collections::HashMap<String, ui::thumbs::Thumb> = store
            .page_entries()
            .iter()
            .filter_map(|e| Some((e.id.clone(), ui::thumbs::thumb(&rig::catalog::screenshot(e, &cache).ok()?)?)))
            .collect();
        let st = std::rc::Rc::new(store);
        let thumbs = std::rc::Rc::new(thumbs);
        for (name, open, tab) in [("store", None, ui::store::Tab::Discover), ("store-details", Some(first.clone()), ui::store::Tab::Discover), ("store-stage", None, ui::store::Tab::Stage)] {
            let (st2, th) = (st.clone(), thumbs.clone());
            let snap = ui::render_extra(&Stage::new(set.clone(), source.clone(), Position { song: 0, step: 0 }), Page::Sound, move |app| {
                let images = th.iter().map(|(k, t)| (k.clone(), slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&t.rgba, t.w, t.h)))).collect();
                let mut s = ui::store::Store { entries: st2.entries.clone(), installed: st2.installed.clone(), ..Default::default() };
                s.open_details(open.clone());
                s.set_tab(tab);
                app.set_store_open(true);
                ui::apply_store(app, &s, &images);
            })
            .expect("render");
            let p = out.join(format!("{name}.png"));
            write_png(&snap, &p);
            println!("{}", p.display());
        }
    }
}

fn v_s4(st: &Stage) -> &rig::proto::S4View {
    st.sound
        .as_ref()
        .and_then(|v| v.s4.as_ref())
        .expect("s4 view")
}

/// The Q-Links' names on a device panel tab's first page, as the brain sends them.
fn qlinks(kind: &str, tab: &str) -> Vec<rig::proto::KnobView> {
    rig::s4demo::panel(kind).knob_pages(tab)[0]
        .iter()
        .map(|n| rig::proto::KnobView {
            name: n.to_string(),
            ..Default::default()
        })
        .collect()
}
