// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live Sampler in our own host, as Live OS loads it: kits found in its content folder, keys in,
//! stereo out, the kit and the controls kept in its state, and a kit from its catalog fetched
//! over HTTP (a little server in the test) when the panel picks it.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use live_kit::pack::{encode_sample, write_pack, PackRegion, Packed};
use live_kit::sfz::{LoopMode, Region, Trigger};
use vst2::abi::flags;
use vst2::{MidiEvent, Plugin, PluginState};

/// The folders are read from the environment when the plugin opens: one test at a time.
static ENV: Mutex<()> = Mutex::new(());

/// The cdylib cargo built with this test (see Live Piano's host test).
fn lib() -> PathBuf {
    let name = if cfg!(target_os = "macos") { "liblive_sampler.dylib" } else { "liblive_sampler.so" };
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

/// A one-sample kit: key 60 recorded at `freq` Hz, steady, looped through its last half.
fn kit(freq: f32, category: &str) -> Vec<u8> {
    let n = 48000;
    let ch: Vec<i16> = (0..n).map(|i| (12000.0 * (i as f32 / 48000.0 * freq * std::f32::consts::TAU).sin()) as i16).collect();
    let (data, offs) = encode_sample(&[ch.clone(), ch]);
    let s = Packed { name: "tone".into(), frames: n, channels: 2, rate: 48000, data, offs };
    // Whole periods, so the loop is seamless.
    let period = 48000.0 / freq;
    let start = (24000.0 / period).round() * period;
    let end = start + (20000.0 / period).round() * period;
    let region = Region {
        sample: "tone".into(),
        lokey: 36,
        hikey: 84,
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
        loop_mode: LoopMode::Sustain,
        loop_start: start.round() as u32,
        loop_end: end.round() as u32,
    };
    write_pack("tone", "Test tones (CC0)", category, &[s], vec![PackRegion { sample: 0, region }])
}

/// A 16-bit mono WAV of a steady tone, as a sample set on the internet would be.
fn wav(freq: f32, secs: f32) -> Vec<u8> {
    let rate = 44100u32;
    let n = (secs * rate as f32) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + n * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        let v = (10000.0 * (i as f32 / rate as f32 * freq * std::f32::consts::TAU).sin()) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Serves `Flute_C4.wav` (a 261.6 Hz tone) and `files.json` on 127.0.0.1 until the test ends;
/// gives the address of its folder.
fn server() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            let _ = r.read_line(&mut first);
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
            let (code, body) = match path.as_str() {
                "/set/files.json" => ("200 OK", br#"["Flute_C4"]"#.to_vec()),
                "/set/Flute_C4.wav" => ("200 OK", wav(261.63, 2.0)),
                _ => ("404 Not Found", b"no".to_vec()),
            };
            let mut s = s;
            let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(&body);
        }
    });
    format!("http://{addr}/set/")
}

fn folders(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("live-sampler-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let content = dir.join("Content");
    std::fs::create_dir_all(&content).unwrap();
    std::fs::write(content.join("A Low.lpk"), kit(220.0, "Pad")).unwrap();
    std::fs::write(content.join("B High.lpk"), kit(440.0, "Keys")).unwrap();
    std::fs::write(content.join("not a kit.txt"), b"x").unwrap();
    let base = server();
    let catalog = format!(
        r#"{{"version":1,"kits":[{{"name":"Test Flute","category":"Winds","credit":"Test (CC0)","licence":"CC0-1.0","mb":1,
            "base":"{base}","list":"{base}files.json","auto_loop":true}},
           {{"name":"Gone","category":"Winds","mb":1,"base":"{base}gone/","files":["X_C4.wav"]}}]}}"#
    );
    std::fs::write(dir.join("catalog.json"), catalog).unwrap();
    (content, dir.join("catalog.json"))
}

fn opened(tag: &str, state: Option<&PluginState>) -> (Plugin, PathBuf) {
    let (content, catalog) = folders(tag);
    std::env::set_var("LIVE_SAMPLER_CONTENT", &content);
    std::env::set_var("LIVE_SAMPLER_CATALOG", &catalog);
    std::env::set_var("LIVE_OS_SOUNDS", content.parent().unwrap().join("library"));
    let mut p = Plugin::load(&lib()).expect("load Live Sampler");
    p.open_like_mpc(48000.0, 128, state).expect("open");
    (p, content)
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
    for _ in 0..200 {
        p.process(&[], &mut l, &mut r);
    }
    out
}

fn freq(x: &[f32]) -> f32 {
    let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).collect();
    (ups.len() - 1) as f32 * 48000.0 / (ups[ups.len() - 1] - ups[0]) as f32
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

fn ask(p: &mut Plugin, q: &str) -> serde_json::Value {
    serde_json::from_str(&p.query(q).expect("an answer")).unwrap()
}

#[test]
fn it_plays_the_first_kit_and_holds_a_looped_note() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (mut p, _) = opened("play", None);
    let i = p.info();
    assert!(i.flags & flags::IS_SYNTH != 0);
    assert_eq!((i.num_inputs, i.num_outputs, i.num_params), (0, 2, 37));
    assert_eq!(p.param_name(0), "Volume");
    // 3 s held: past the 1 s sample, so the loop carries it.
    let x = play(&mut p, 60, 1125);
    assert!((freq(&x[2000..20000]) - 220.0).abs() < 1.0, "first kit: {}", freq(&x[2000..20000]));
    let (early, late) = (rms(&x[10000..30000]), rms(&x[120000..140000]));
    assert!(late > early * 0.7, "the loop keeps it sounding: {early} -> {late}");
    // An octave up plays an octave up.
    let x = play(&mut p, 72, 100);
    assert!((freq(&x[2000..]) - 440.0).abs() < 2.0, "key 72: {}", freq(&x[2000..]));
}

#[test]
fn its_state_keeps_the_kit_by_name_and_the_controls() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (mut a, _) = opened("state", None);
    assert_eq!(ask(&mut a, r#"{"q":"pick","kind":"kit","layer":"","id":"B High"}"#)["ok"], true);
    a.set_parameter(0, 0.9);
    let st = a.state();
    let text = String::from_utf8_lossy(st.chunk.as_deref().unwrap()).into_owned();
    assert!(text.contains("kit=B High"), "{text}");
    drop(a);
    let (mut b, _) = opened("state2", Some(&st));
    assert!((b.get_parameter(0) - 0.9).abs() < 1e-6);
    let x = play(&mut b, 60, 40);
    assert!((freq(&x[1000..]) - 440.0).abs() < 2.0);
    drop(b);
    // A song whose kit is not on this MPC: silent, but the kit stays its kit.
    let text = text.replace("kit=B High", "kit=Test Flute");
    let st = PluginState { chunk: Some(text.into_bytes()), ..st };
    let (mut c, _) = opened("state3", Some(&st));
    let x = play(&mut c, 60, 40);
    assert!(rms(&x) < 1e-6, "nothing plays");
    let again = String::from_utf8_lossy(c.state().chunk.as_deref().unwrap()).into_owned();
    assert!(again.contains("kit=Test Flute"), "{again}");
    let cur = ask(&mut c, r#"{"q":"catalog","kind":"kit"}"#);
    assert_eq!(cur["current"][""]["name"], "Test Flute");
}

/// The Live OS panel's questions (docs/EXTENSIONS.md): who it is, its settings, its kits by
/// category with the catalog's still to get, and a pick that loads one or gets it.
#[test]
fn it_answers_the_panel_and_gets_a_kit_from_its_catalog() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (mut p, content) = opened("panel", None);
    let h = ask(&mut p, r#"{"q":"hello"}"#);
    assert_eq!((h["ok"].as_bool(), h["device"].as_str()), (Some(true), Some("Live Sampler")));
    let ps = ask(&mut p, r#"{"q":"params","prefix":""}"#);
    let fields: Vec<&str> = ps["params"].as_array().unwrap().iter().map(|x| x["field"].as_str().unwrap()).collect();
    assert!(fields.contains(&"Cutoff") && fields.contains(&"Tape") && fields.contains(&"LFO Sync"), "{fields:?}");
    let cats = ask(&mut p, r#"{"q":"catalog","kind":"kit"}"#);
    let names: Vec<&str> = cats["categories"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Pad", "Keys", "Winds"], "installed kits first, by kit name");
    assert_eq!(cats["categories"][2]["installed"], 0);
    let winds = ask(&mut p, r#"{"q":"catalog","kind":"kit","category":"Winds"}"#);
    assert_eq!(winds["items"][0]["name"], "Test Flute");
    assert_eq!(winds["items"][0]["installed"], false);
    // A kit nobody has.
    assert_eq!(ask(&mut p, r#"{"q":"pick","kind":"kit","id":"Nope"}"#)["ok"], false);
    // One whose files are gone: the panel says so.
    assert_eq!(ask(&mut p, r#"{"q":"pick","kind":"kit","id":"Gone"}"#)["ok"], true);
    let t = Instant::now();
    let status = loop {
        let c = ask(&mut p, r#"{"q":"catalog","kind":"kit"}"#);
        let s = c["current"][""]["status"].as_str().unwrap_or("").to_string();
        if s.starts_with("Couldn't") || t.elapsed() > Duration::from_secs(20) {
            break s;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.starts_with("Couldn't get Gone"), "{status}");
    // The flute: fetched, packed, installed and playing.
    assert_eq!(ask(&mut p, r#"{"q":"pick","kind":"kit","id":"Test Flute"}"#)["ok"], true);
    let t = Instant::now();
    while ask(&mut p, r#"{"q":"catalog","kind":"kit"}"#)["current"][""]["name"] != "Test Flute" {
        assert!(t.elapsed() < Duration::from_secs(30), "the flute never came");
        std::thread::sleep(Duration::from_millis(20));
    }
    let library = content.parent().unwrap().join("library").join("sampler");
    assert!(library.join("Test Flute.lpk").exists(), "it goes to the sound library");
    let left: Vec<String> = std::fs::read_dir(&library).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
    assert!(left.is_empty(), "the downloads are cleared: {left:?}");
    let winds = ask(&mut p, r#"{"q":"catalog","kind":"kit","category":"Winds"}"#);
    assert_eq!(winds["items"][0]["installed"], true);
    let x = play(&mut p, 60, 40);
    assert!((freq(&x[2000..]) - 261.63).abs() < 2.0, "the flute's C4: {}", freq(&x[2000..]));
}
