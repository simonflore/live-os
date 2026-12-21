// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Piano in our own host, as Live OS loads it: kits found in its content folder, keys in,
//! stereo out, the kit and the controls kept in its state.

use std::path::PathBuf;
use std::sync::Mutex;

use live_piano::pack::{encode_sample, write_pack, PackRegion, Packed};
use live_piano::sfz::{Region, Trigger};
use vst2::abi::flags;
use vst2::{MidiEvent, Plugin, PluginState};

/// The kits folder is read from the environment when the plugin opens: one test at a time.
static ENV: Mutex<()> = Mutex::new(());

/// The cdylib cargo built with this test (see basic-keys' host test).
fn lib() -> PathBuf {
    let name = if cfg!(target_os = "macos") { "liblive_piano.dylib" } else { "liblive_piano.so" };
    let exe = std::env::current_exe().unwrap();
    let beside = exe.with_file_name(name);
    if beside.exists() {
        return beside;
    }
    let profile = exe
        .ancestors()
        .find(|a| a.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "target"))
        .or_else(|| exe.ancestors().filter(|a| a.join("build").is_dir()).last())
        .expect("the target profile folder above the test")
        .to_path_buf();
    let mut found = Vec::new();
    walk(&profile, name, &mut found);
    found.sort_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
    found.pop().unwrap_or(beside)
}

fn walk(dir: &std::path::Path, name: &str, found: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, name, found);
        } else if p.file_name().is_some_and(|n| n == name) {
            found.push(p);
        }
    }
}

/// A one-sample kit: key 60 recorded at `freq` Hz, playable from 48 to 72.
fn kit(freq: f32) -> Vec<u8> {
    let n = 48000;
    let ch: Vec<i16> = (0..n)
        .map(|i| {
            let t = i as f32 / 48000.0;
            (12000.0 * (-t * 2.0).exp() * (t * freq * std::f32::consts::TAU).sin()) as i16
        })
        .collect();
    let (data, offs) = encode_sample(&[ch.clone(), ch]);
    let s = Packed { name: "tone".into(), frames: n, channels: 2, rate: 48000, data, offs };
    let region = Region {
        sample: "tone".into(),
        lokey: 48,
        hikey: 72,
        lovel: 0,
        hivel: 127,
        pitch_keycenter: 60,
        pitch_keytrack: 100.0,
        tune_cents: 0.0,
        volume_db: 0.0,
        amp_veltrack: 50.0,
        ampeg_release: 0.3,
        trigger: Trigger::Attack,
        rt_decay: 0.0,
        lorand: 0.0,
        hirand: 1.0,
        group: 0,
        off_by: 0,
        loop_mode: Default::default(),
        loop_start: 0,
        loop_end: 0,
    };
    write_pack("tone", "", "", &[s], vec![PackRegion { sample: 0, region }])
}

fn content() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("live-piano-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("A Low.lpk"), kit(220.0)).unwrap();
    std::fs::write(dir.join("B High.lpk"), kit(440.0)).unwrap();
    std::fs::write(dir.join("not a kit.txt"), b"x").unwrap();
    dir
}

fn opened(state: Option<&PluginState>) -> Plugin {
    std::env::set_var("LIVE_PIANO_CONTENT", content());
    let mut p = Plugin::load(&lib()).expect("load Live Piano");
    p.open_like_mpc(48000.0, 128, state).expect("open");
    p
}

fn play(p: &mut Plugin, key: u8, blocks: usize) -> Vec<f32> {
    let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
    let mut out = Vec::new();
    p.process(&[MidiEvent { delta_frames: 0, data: [0x90, key, 100] }], &mut l, &mut r);
    out.extend_from_slice(&l);
    for _ in 1..blocks {
        p.process(&[], &mut l, &mut r);
        out.extend_from_slice(&l);
    }
    p.process(&[MidiEvent { delta_frames: 0, data: [0x80, key, 0] }], &mut l, &mut r);
    out
}

fn freq(x: &[f32]) -> f32 {
    let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).collect();
    (ups.len() - 1) as f32 * 48000.0 / (ups[ups.len() - 1] - ups[0]) as f32
}

#[test]
fn it_plays_the_first_kit_and_switches_kits_by_knob() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let mut p = opened(None);
    let i = p.info();
    assert!(i.flags & flags::IS_SYNTH != 0);
    assert_eq!((i.num_inputs, i.num_outputs, i.num_params), (0, 2, 11));
    assert_eq!(p.param_name(10), "Kit");
    assert_eq!(p.param_display(10), "A Low");
    let x = play(&mut p, 60, 40);
    assert!((freq(&x[1000..]) - 220.0).abs() < 1.0, "first kit: {}", freq(&x[1000..]));
    p.set_parameter(10, 1.0);
    assert_eq!(p.param_display(10), "B High");
    let x = play(&mut p, 60, 40);
    assert!((freq(&x[1000..]) - 440.0).abs() < 2.0, "second kit: {}", freq(&x[1000..]));
}

#[test]
fn its_state_keeps_the_kit_by_name_and_the_controls() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let mut a = opened(None);
    a.set_parameter(10, 1.0);
    a.set_parameter(1, 0.9);
    let st = a.state();
    let text = String::from_utf8_lossy(st.chunk.as_deref().unwrap()).into_owned();
    assert!(text.contains("kit=B High"), "{text}");
    let mut b = opened(Some(&st));
    assert!((b.get_parameter(1) - 0.9).abs() < 1e-6);
    assert_eq!(b.param_display(10), "B High");
    let x = play(&mut b, 60, 40);
    assert!((freq(&x[1000..]) - 440.0).abs() < 2.0);
}

/// The Live OS panel's questions (docs/EXTENSIONS.md): who it is, its settings, its kits by
/// category, and a pick that changes the kit.
#[test]
fn it_answers_the_live_os_panel() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let mut p = opened(None);
    let ask = |p: &mut Plugin, q: &str| -> serde_json::Value { serde_json::from_str(&p.query(q).expect("an answer")).unwrap() };
    let h = ask(&mut p, r#"{"q":"hello"}"#);
    assert_eq!((h["ok"].as_bool(), h["device"].as_str()), (Some(true), Some("Live Piano")));
    let ps = ask(&mut p, r#"{"q":"params","prefix":""}"#);
    let fields: Vec<&str> = ps["params"].as_array().unwrap().iter().map(|x| x["field"].as_str().unwrap()).collect();
    assert!(fields.contains(&"Timbre") && fields.contains(&"String Res") && !fields.contains(&"Kit"), "{fields:?}");
    let timbre = ps["params"].as_array().unwrap().iter().find(|x| x["field"] == "Timbre").unwrap();
    assert_eq!((timbre["type"].as_str(), timbre["display"].as_str()), (Some("choice"), Some("Natural")));
    let cats = ask(&mut p, r#"{"q":"catalog","kind":"kit"}"#);
    assert_eq!(cats["categories"][0]["name"], "Piano");
    assert_eq!(cats["categories"][0]["items"], 2);
    assert_eq!(cats["current"][""]["name"], "A Low");
    let items = ask(&mut p, r#"{"q":"catalog","kind":"kit","category":"Piano"}"#);
    assert_eq!(items["items"][1]["pick"], "B High");
    let picked = ask(&mut p, r#"{"q":"pick","kind":"kit","layer":"","id":"B High"}"#);
    assert_eq!(picked["ok"], true);
    assert_eq!(p.param_display(10), "B High");
    let x = play(&mut p, 60, 40);
    assert!((freq(&x[1000..]) - 440.0).abs() < 2.0);
    assert_eq!(ask(&mut p, r#"{"q":"pick","kind":"kit","id":"Nope"}"#)["ok"], false);
}
