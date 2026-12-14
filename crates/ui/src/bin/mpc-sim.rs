// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Mac simulator: the stage screens in a window (`mpc-ui`), the live brain behind them on
//! simulated sounds (no audio), and the hardware in a browser panel: pads, Q-Links, wheel, every
//! button with its light, and a keyboard.
//!
//!   sh tools/sim/run.sh            builds and starts it; the panel is http://127.0.0.1:7788
//!   mpc-sim [--dir DIR] [--port N]  DIR keeps the set, sounds and edits (default
//!                                   ~/Library/Application Support/mpc-live-os-sim), and the
//!                                   control socket live-mcp --sim talks to (DIR/control.sock)
//!
//! The set is the demo set until "Sync set" on the screen fetches the real one from its source.
//! Plugins are empty stand-ins named like the unit's: their parameters and presets are made up, so
//! everything can be clicked through, nothing sounds. The devices come from DIR/devices.json
//! ($MPC_SIM_DEVICES when there is none). With a device plugin's build at hand (MPC_SIM_SKINS: its
//! folder, with Plugin Skins and params.json) the stand-ins whose folder starts with that folder's
//! name get its real skin and parameter names, so its panel can be tried. Plugins installed from Get plugins land in DIR/plugins and
//! show their own panels on made-up values.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use engine::controls::Button;
use engine::leds::Led;
use hostlink::ctl::{Param, Req, Resp};
use live::brain::{Brain, FromRender, Hosts, Out, Paths, SlotStatus, ToRender};
use rig::proto::Cmd;
use setlist::Position;
use vst2::PluginState;

/// The plugin folders the simulator offers besides the device table's (`devices.json`).
const PLUGINS: &[&str] = &["Surge XT", "Dexed"];

/// The device table the simulator starts with when DIR has none: `$MPC_SIM_DEVICES`.
fn sim_devices() -> Option<PathBuf> {
    std::env::var_os("MPC_SIM_DEVICES").map(PathBuf::from).filter(|p| p.is_file())
}

fn names_for(kind: &str) -> Vec<String> {
    let list: Vec<String> = match kind {
        "organ" => {
            let mut v: Vec<String> = ["Volume", "Program", "Organ A On", "Organ A Volume"].iter().map(|s| s.to_string()).collect();
            for f in ["16'", "5 1/3'", "8'", "4'", "2 2/3'", "2'", "1 3/5'", "1 1/3'", "1'"] {
                v.push(format!("Organ A {f}"));
            }
            v.extend(
                ["Organ A Percussion", "Organ A Vibrato", "Rotary Speed", "Rotary Drive", "Rotary Stop", "Key Click", "Swell", "OA Delay On", "OA Delay Mix", "OA Reverb On", "OA Reverb Mix"]
                    .iter()
                    .map(|s| s.to_string()),
            );
            v
        }
        "piano" => [
            "Volume", "Program", "Piano A On", "Piano A Volume", "Piano A Timbre", "Piano A Dynamics", "Piano A String Res", "Piano A Pedal Noise",
            "PA EQ Bass", "PA EQ Mid", "PA EQ Treble", "PA Comp Amount", "PA Delay Mix", "PA Reverb Mix",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        "synth" => [
            "Volume", "Program", "Synth A On", "Synth A Volume", "Synth A Cutoff", "Synth A Resonance", "Synth A Attack", "Synth A Decay",
            "Synth A Sustain", "Synth A Release", "Synth A LFO Rate", "Synth A LFO Amount", "SA Chorus Mix", "SA Delay Mix", "SA Reverb Mix",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        "fx" => {
            let mut v = Vec::new();
            for u in 1..=8 {
                for p in ["Type", "On", "Mix", "Amount", "Rate"] {
                    v.push(format!("Unit {u} {p}"));
                }
            }
            v
        }
        _ => ["Volume", "Cutoff", "Resonance", "Env Amount", "Attack", "Decay", "Sustain", "Release", "LFO Rate", "LFO Depth", "Chorus", "Reverb"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    list
}

fn kind_of(plugin: &Path, env: &[(String, String)]) -> String {
    // The device table's kind variable (`shared.env`, "..._DEVICE"), else the folder's last word.
    if let Some((_, k)) = env.iter().find(|(k, _)| k.ends_with("_DEVICE")) {
        return k.clone();
    }
    let n = plugin.to_string_lossy().to_lowercase();
    for k in ["piano", "organ", "synth", "fx"] {
        if n.ends_with(&format!(" {k}")) {
            return k.into();
        }
    }
    "other".into()
}

/// A device plugin's parameters (name, choices) from its build's params.json.
fn real_params(plugin: &Path) -> Option<Vec<(String, Vec<String>)>> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(plugin.parent()?.join("params.json")).ok()?).ok()?;
    Some(
        v["params"]
            .as_array()?
            .iter()
            .map(|p| (p["name"].as_str().unwrap_or("").to_string(), p["choices"].as_array().map(|c| c.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()))
            .collect(),
    )
}

struct Slot {
    kind: String,
    choices: Vec<Vec<String>>,
    names: Vec<String>,
    values: Vec<f32>,
    program: i32,
    /// A device's query answers (its own panel), from `rig::s4demo`.
    demo: Option<rig::s4demo::Demo>,
}

#[derive(Default)]
struct SimHosts {
    slots: HashMap<usize, Slot>,
    remembered: HashMap<usize, PluginState>,
    /// The real device plugin's parameters, and its folder name (MPC_SIM_SKINS).
    real: Option<(String, Vec<(String, Vec<String>)>)>,
}

impl SimHosts {
    fn presets(kind: &str) -> Vec<String> {
        let base: &[&str] = match kind {
            "piano" => &["Grand Lady D", "Yamaha C7", "Bright Upright", "Mellow Grand", "Rhodes Mk I", "Wurli 200A", "Clav D6", "CP80"],
            "organ" => &["B3 Full", "Gospel 888", "Jazz 8'", "Vox Continental", "Farfisa", "Pipe Principal", "Rock Drawbars", "Ballad Soft"],
            "synth" => &["Warm Pad", "Saw Lead", "Brass Stab", "Strings 70s", "Bell Pluck", "Sub Bass", "Choir Ahh", "Sweep Pad"],
            "fx" => &["Empty rack", "Plate + Delay", "Rotary Rig", "Wide Chorus"],
            _ => &["Init", "Pad", "Lead", "Bass", "Keys", "Pluck", "FX", "Arp"],
        };
        base.iter().map(|s| s.to_string()).collect()
    }

    fn param(s: &Slot, i: usize) -> Param {
        let v = s.values[i];
        let name = s.names[i].clone();
        let choices = s.choices.get(i).filter(|c| !c.is_empty());
        let display = if let Some(c) = choices {
            c[((v * (c.len() - 1) as f32).round() as usize).min(c.len() - 1)].clone()
        } else if name == "Rotary Speed" {
            ["Slow", "Fast", "Stop"][((v * 3.0) as usize).min(2)].to_string()
        } else if name.ends_with(" On") {
            if v > 0.5 { "On".into() } else { "Off".into() }
        } else {
            format!("{:.0}", v * 100.0)
        };
        let label = if display.chars().all(|c| c.is_ascii_digit()) { "%".into() } else { String::new() };
        Param { index: i as i32, name, value: v, display, label }
    }
}

impl Hosts for SimHosts {
    fn assign(&mut self, slot: usize, plugin: &Path, state: &PluginState) {
        self.assign_with(slot, plugin, state, &[]);
    }
    fn assign_with(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)]) {
        let kind = kind_of(plugin, env);
        let folder = plugin.parent().and_then(|f| f.file_name()).map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let (names, choices): (Vec<String>, Vec<Vec<String>>) = match &self.real {
            Some((real, p)) if folder.starts_with(real.as_str()) => p.iter().cloned().unzip(),
            _ => {
                let mut n = names_for(&kind);
                // A plugin with a skin gets as many parameters as its panel shows.
                let most = rig::skin::load(plugin).map_or(0, |sk| sk.tabs.iter().flat_map(|t| t.params()).max().unwrap_or(-1) + 1) as usize;
                while n.len() < most {
                    n.push(format!("Param {}", n.len()));
                }
                let c = vec![Vec::new(); n.len()];
                (n, c)
            }
        };
        let mut values = vec![0.5; names.len()];
        for &(i, v) in &state.params {
            if let Some(x) = values.get_mut(i as usize) {
                *x = v;
            }
        }
        let layer = state.chunk.as_ref().and_then(|c| String::from_utf8_lossy(c).lines().find_map(|l| l.strip_prefix("layer=").map(|x| x.trim().to_string()))).unwrap_or_else(|| "A".into());
        let demo = ["piano", "organ", "synth"].contains(&kind.as_str()).then(|| rig::s4demo::Demo::new(&kind, &layer));
        self.slots.insert(slot, Slot { kind, choices, names, values, program: state.program, demo });
    }
    fn release(&mut self, slot: usize) {
        self.slots.remove(&slot);
    }
    fn status(&self, slot: usize) -> SlotStatus {
        if self.slots.contains_key(&slot) { SlotStatus::Ok } else { SlotStatus::Empty }
    }
    fn remember(&mut self, slot: usize, state: &PluginState) {
        self.remembered.insert(slot, state.clone());
    }
    fn call(&mut self, slot: usize, req: Req) -> Option<Resp> {
        let s = self.slots.get_mut(&slot)?;
        if let Some(d) = s.demo.as_mut() {
            match &req {
                Req::Query { q } => return Some(Resp::Answer { json: d.answer(q) }),
                Req::SetParam { index, value } => d.set(*index, *value),
                _ => {}
            }
        }
        let presets = SimHosts::presets(&s.kind);
        Some(match req {
            Req::Info => Resp::Info {
                name: s.kind.clone(),
                num_params: s.names.len() as i32,
                num_programs: presets.len() as i32,
                program: s.program,
                program_name: presets.get(s.program.max(0) as usize).cloned().unwrap_or_default(),
            },
            Req::Params { first, count } => Resp::Params {
                params: (first.max(0) as usize..(first + count).max(0) as usize).filter(|&i| i < s.names.len()).map(|i| SimHosts::param(s, i)).collect(),
            },
            Req::Programs => Resp::Programs { names: presets },
            Req::SetProgram { index } => {
                s.program = index.clamp(0, presets.len() as i32 - 1);
                Resp::Ok
            }
            Req::SetParam { index, value } => {
                let i = index as usize;
                if i >= s.values.len() {
                    return Some(Resp::Error { message: "no such parameter".into() });
                }
                s.values[i] = value.clamp(0.0, 1.0);
                Resp::Param { param: SimHosts::param(s, i) }
            }
            Req::Nudge { index, delta } => {
                let i = index as usize;
                if i >= s.values.len() {
                    return Some(Resp::Error { message: "no such parameter".into() });
                }
                s.values[i] = (s.values[i] + delta).clamp(0.0, 1.0);
                Resp::Param { param: SimHosts::param(s, i) }
            }
            Req::GetState => Resp::State {
                state: PluginState { program: s.program, chunk: None, params: s.values.iter().enumerate().map(|(i, &v)| (i as i32, v)).collect() },
            },
            Req::SetState { state } => {
                s.program = state.program;
                for &(i, v) in &state.params {
                    if let Some(x) = s.values.get_mut(i as usize) {
                        *x = v;
                    }
                }
                Resp::Ok
            }
            Req::Tempo { .. } => Resp::Ok,
            Req::Query { .. } => Resp::Error { message: "no queries".into() },
        })
    }
}

/// The panel drawn is the Key 37 G2's; its buttons are named by the notes they send there.
const SIM: &common::device::SurfaceMap = &common::device::models::key37_g2::SURFACE;

fn note(b: Button) -> u8 {
    SIM.note(b).expect("the simulated panel has every button")
}

/// What the brain would light on the surface.
#[derive(Default)]
struct Lights {
    buttons: HashMap<u8, u8>,
    pads: [[u8; 3]; 16],
}

struct SimOut {
    lights: Arc<Mutex<Lights>>,
}

impl Out for SimOut {
    fn render(&mut self, _c: ToRender) {}
    fn din(&mut self, _b: &[u8]) {}
    fn led(&mut self, l: Led) {
        let mut g = self.lights.lock().unwrap();
        match l {
            Led::Button { button, value } => {
                g.buttons.insert(note(button), value);
            }
            Led::Pad { index, rgb } => {
                if let Some(p) = g.pads.get_mut(index as usize) {
                    *p = rgb;
                }
            }
        }
    }
}

fn buttons() -> Vec<(Button, String)> {
    (0..=127u8)
        .filter_map(|n| SIM.button(n))
        .map(|b| {
            let raw = format!("{b:?}");
            let label = match b {
                Button::Levels16 => "16 LEVELS".to_string(),
                Button::TcOnOff => "TC ON/OFF".to_string(),
                Button::OctDown => "OCT −".to_string(),
                Button::OctUp => "OCT +".to_string(),
                Button::Minus => "−".to_string(),
                Button::Plus => "+".to_string(),
                Button::QLink => "Q-LINK".to_string(),
                Button::WheelPush => "WHEEL PUSH".to_string(),
                _ => {
                    let mut out = String::new();
                    for (i, c) in raw.chars().enumerate() {
                        if i > 0 && c.is_ascii_uppercase() {
                            out.push(' ');
                        }
                        out.push(c.to_ascii_uppercase());
                    }
                    out
                }
            };
            (b, label)
        })
        .collect()
}

enum Input {
    Surface(FromRender),
    Cmd(Cmd),
}

/// Stand-in levels for the Mixer page: notes played on the panel keyboard sound as a few
/// harmonics through each sound whose zone holds them, at its level, so meters, clip lights and
/// the spectrum move as they would on the unit. Nothing is heard.
#[derive(Default)]
struct SimMeters {
    /// Note -> velocity, when it started, when it was let go.
    notes: HashMap<u8, (u8, Instant, Option<Instant>)>,
}

impl SimMeters {
    fn note(&mut self, note: u8, velocity: u8, now: Instant) {
        if velocity > 0 {
            self.notes.insert(note, (velocity, now, None));
        } else if let Some(n) = self.notes.get_mut(&note) {
            n.2 = Some(now);
        }
    }

    /// Per-slot peaks, then the mix's peak, the FX returns and the spectrum.
    fn read(&mut self, v: Option<&rig::proto::View>, slots: &[Option<usize>], now: Instant) -> ([f32; live::brain::SLOTS], live::brain::MixMeters) {
        self.notes.retain(|_, n| n.2.is_none_or(|off| now.duration_since(off) < Duration::from_millis(1500)));
        let amp = |&(vel, on, off): &(u8, Instant, Option<Instant>)| {
            let held = (vel as f32 / 127.0) * 0.6 * (-now.duration_since(on).as_secs_f32() / 4.0).exp();
            off.map_or(held, |off| held * (-now.duration_since(off).as_secs_f32() / 0.25).exp())
        };
        let mut peaks = [0f32; live::brain::SLOTS];
        let mut an = engine::spectrum::Analyzer::new(44_100.0);
        let mut wave = vec![0f32; engine::spectrum::SIZE];
        let (mut rev, mut dly) = (0f32, 0f32);
        if let Some(v) = v {
            for (i, l) in v.layers.iter().enumerate() {
                if l.mute {
                    continue;
                }
                let g = 10f32.powf(l.level_db / 20.0);
                let mut sum = 0f32;
                for (&note, n) in &self.notes {
                    if note < l.lo || note > l.hi {
                        continue;
                    }
                    let a = amp(n) * g;
                    sum += a;
                    let hz = 440.0 * 2f32.powf((note as f32 + l.transpose as f32 - 69.0) / 12.0);
                    for k in 1..=6 {
                        let ak = a / k as f32;
                        let w = 2.0 * std::f32::consts::PI * hz * k as f32 / 44_100.0;
                        for (t, x) in wave.iter_mut().enumerate() {
                            *x += ak * (w * t as f32).sin();
                        }
                    }
                }
                if let Some(Some(s)) = slots.get(i) {
                    peaks[*s % 16] = sum;
                }
                rev += sum * l.sends.first().copied().unwrap_or(0.0) * 0.5 * 10f32.powf(v.reverb_db / 20.0);
                dly += sum * l.sends.get(1).copied().unwrap_or(0.0) * 0.6 * 10f32.powf(v.delay_db / 20.0);
            }
        }
        let mix = wave.iter().fold(0f32, |m, x| m.max(x.abs())) + rev + dly;
        for x in wave {
            an.push(x + 0.0003 * ((now.elapsed().as_nanos() % 7) as f32 - 3.0));
        }
        (peaks, live::brain::MixMeters { mix_peak: mix, fx_peaks: [rev, dly], spectrum: an.raw().to_vec() })
    }
}

fn query(path: &str) -> HashMap<String, String> {
    path.split_once('?')
        .map(|(_, q)| q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), v.replace("%20", " "))).collect())
        .unwrap_or_default()
}

fn respond(mut c: TcpStream, kind: &str, body: &str) {
    let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len());
}

fn panel_thread(listener: TcpListener, tx: mpsc::Sender<Input>, lights: Arc<Mutex<Lights>>) {
    let all = buttons();
    for conn in listener.incoming() {
        let Ok(mut c) = conn else { continue };
        let mut line = String::new();
        if BufReader::new(&mut c).read_line(&mut line).is_err() {
            continue;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let q = query(&path);
        let num = |k: &str| q.get(k).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let route = path.split('?').next().unwrap_or("/");
        match route {
            "/" => respond(c, "text/html; charset=utf-8", &panel_html(&all)),
            "/state" => {
                let g = lights.lock().unwrap();
                let b: Vec<String> = all.iter().map(|(b, _)| format!("\"{}\":{}", note(*b), g.buttons.get(&note(*b)).copied().unwrap_or(0))).collect();
                let p: Vec<String> = g.pads.iter().map(|c| format!("[{},{},{}]", c[0], c[1], c[2])).collect();
                respond(c, "application/json", &format!("{{\"buttons\":{{{}}},\"pads\":[{}]}}", b.join(","), p.join(",")));
            }
            "/e" => {
                let kind = q.get("k").cloned().unwrap_or_default();
                let ev: Vec<Input> = match kind.as_str() {
                    "button" => all
                        .iter()
                        .find(|(b, _)| note(*b) as i32 == num("n"))
                        .map(|&(button, _)| vec![Input::Surface(FromRender::Button { button, down: num("d") == 1 })])
                        .unwrap_or_default(),
                    "pad" => vec![Input::Surface(FromRender::Pad { pad: num("n") as u8, velocity: num("v").clamp(0, 127) as u8 })],
                    "knob" => vec![Input::Surface(FromRender::Knob { knob: num("n") as u8, delta: num("d").clamp(-63, 63) as i8 })],
                    "touch" => vec![Input::Surface(FromRender::KnobTouch { knob: num("n") as u8, down: num("d") == 1 })],
                    "wheel" => vec![Input::Surface(FromRender::Wheel(num("d").clamp(-63, 63) as i8))],
                    "key" => {
                        let (n, v) = (num("n").clamp(0, 127) as u8, num("v").clamp(0, 127) as u8);
                        let mut e = vec![Input::Cmd(Cmd::Note { note: n, velocity: v })];
                        if v > 0 {
                            e.push(Input::Surface(FromRender::Key(n)));
                        }
                        e
                    }
                    "mod" => vec![Input::Surface(FromRender::Control([0xB0, 1, num("v").clamp(0, 127) as u8]))],
                    "pedal" => vec![Input::Surface(FromRender::Control([0xB0, 11, num("v").clamp(0, 127) as u8]))],
                    _ => Vec::new(),
                };
                for e in ev {
                    let _ = tx.send(e);
                }
                respond(c, "text/plain", "ok");
            }
            _ => {
                let mut sink = Vec::new();
                let _ = c.read_to_end(&mut sink);
            }
        }
    }
}

fn socket_thread(listener: UnixListener, tx: mpsc::Sender<Input>, clients: Arc<Mutex<Vec<UnixStream>>>) {
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let _ = conn.set_write_timeout(Some(Duration::from_millis(100)));
        let Ok(reader) = conn.try_clone() else { continue };
        clients.lock().unwrap().push(conn);
        let _ = tx.send(Input::Cmd(Cmd::Hello));
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { return };
                match serde_json::from_str::<Cmd>(&line) {
                    Ok(c) => {
                        if tx.send(Input::Cmd(c)).is_err() {
                            return;
                        }
                    }
                    Err(e) => eprintln!("mpc-sim: screen sent {line:?}: {e}"),
                }
            }
        });
    }
}

fn arg_after(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let dir = PathBuf::from(arg_after(&args, "--dir").unwrap_or_else(|| format!("{home}/Library/Application Support/mpc-live-os-sim")));
    let port: u16 = arg_after(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(7788);
    let plugins = dir.join("plugins");
    let sounds = dir.join("sounds");
    let set_path = dir.join("setlist.json");
    let run = std::env::temp_dir().join(format!("mpc-sim-{}", std::process::id()));
    for d in [&plugins, &sounds, &run] {
        std::fs::create_dir_all(d).expect("cannot create the simulator's folders");
    }
    let real = std::env::var("MPC_SIM_SKINS").ok().map(PathBuf::from).filter(|p| p.join("Plugin Skins").is_dir());
    if !dir.join(rig::devices::DEVICES_FILE).exists() {
        if let Some(src) = sim_devices() {
            let _ = std::fs::copy(&src, dir.join(rig::devices::DEVICES_FILE));
        }
    }
    let table = rig::devices::DeviceTable::load(&dir).unwrap_or_default();
    // A device's panel file, where its `panel` path points (as on the unit): the stand-in
    // device's of the same name (crates/rig/panels) when DIR has none.
    for d in table.devices.iter().chain(table.rack.iter()) {
        let Some(p) = d.panel.as_ref() else { continue };
        let to = if Path::new(p).is_absolute() { PathBuf::from(p) } else { dir.join(p) };
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rig/panels").join(to.file_name().unwrap_or_default());
        if !to.exists() && from.is_file() {
            let _ = std::fs::create_dir_all(to.parent().unwrap_or(&dir));
            let _ = std::fs::copy(&from, &to);
        }
    }
    let mut folders: Vec<String> = PLUGINS.iter().map(|p| p.to_string()).collect();
    for d in table.devices.iter().chain(table.rack.iter()) {
        folders.push(d.folder.clone());
        folders.extend(d.shared.iter().map(|s| s.folder.clone()));
    }
    folders.sort();
    folders.dedup();
    for p in &folders {
        let f = plugins.join(p);
        let _ = std::fs::create_dir_all(&f);
        let lib = f.join("sim.dylib");
        if !lib.exists() {
            let _ = std::fs::write(&lib, b"");
        }
        let real_name = real.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if let (Some(real), true) = (&real, !real_name.is_empty() && p.starts_with(&real_name)) {
            // Each single-device plugin has its own skin beside the whole one (its own pages and the
            // effects); the whole one's is the fallback.
            let own = real.with_file_name(p).join("Plugin Skins");
            let target = if own.is_dir() { own } else { real.join("Plugin Skins") };
            let skins = f.join("Plugin Skins");
            match std::fs::symlink_metadata(&skins) {
                Ok(m) if m.file_type().is_symlink() && std::fs::read_link(&skins).ok().as_ref() != Some(&target) => {
                    let _ = std::fs::remove_file(&skins);
                    let _ = std::os::unix::fs::symlink(&target, &skins);
                }
                Err(_) => {
                    let _ = std::os::unix::fs::symlink(&target, &skins);
                }
                _ => {}
            }
        }
    }
    let real_params = real.as_deref().and_then(|r| Some((r.file_name()?.to_string_lossy().to_string(), real_params(r)?)));
    if real_params.is_some() {
        println!("mpc-sim: device skin and parameters from {}", real.as_ref().unwrap().display());
    }
    let cache = setlist::Cache::new(&set_path);
    let set = match cache.load() {
        Ok(s) => s,
        Err(_) => {
            let s = ui::demo::demo_set();
            let _ = cache.save(&s);
            s
        }
    };
    let engine_sock = run.join("engine.sock");
    let ui_sock = run.join("ui.sock");
    let position = run.join("position");

    let (tx, rx) = mpsc::channel::<Input>();
    let clients: Arc<Mutex<Vec<UnixStream>>> = Arc::default();
    let lights: Arc<Mutex<Lights>> = Arc::default();
    {
        let l = UnixListener::bind(&engine_sock).expect("cannot open the engine socket");
        let (tx, c) = (tx.clone(), clients.clone());
        std::thread::spawn(move || socket_thread(l, tx, c));
    }
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => {
            let (tx, li) = (tx.clone(), lights.clone());
            std::thread::spawn(move || panel_thread(l, tx, li));
            println!("mpc-sim: hardware panel at http://127.0.0.1:{port}");
        }
        Err(e) => eprintln!("mpc-sim: no hardware panel on port {port} ({e})"),
    }

    // Questions and edits from a sound-design helper (live-mcp --sim), at a fixed place.
    let control = dir.join("control.sock");
    let (ask_tx, ask_rx) = mpsc::channel::<live::control::Asked>();
    match live::control::serve(&control, ask_tx) {
        Ok(()) => println!("mpc-sim: control socket at {}", control.display()),
        Err(e) => eprintln!("mpc-sim: no control socket at {} ({e})", control.display()),
    }

    // The brain, as lived runs it, on simulated hosts.
    {
        let paths = Paths { sounds, plugins, set: set_path.clone() };
        let (clients, lights) = (clients.clone(), lights.clone());
        std::thread::spawn(move || {
            let mut brain = Brain::new(paths, set, Position::start());
            let mut hosts = SimHosts { real: real_params, ..Default::default() };
            let mut out = SimOut { lights };
            brain.start(&mut hosts, &mut out);
            let mut remote = live::brain::Remote::new();
            let mut last_view = Instant::now();
            let mut last_save = Instant::now();
            let mut meters = SimMeters::default();
            let mut shown: Option<rig::proto::View> = None;
            loop {
                let mut force = false;
                while let Ok(i) = rx.try_recv() {
                    match i {
                        Input::Surface(e) => brain.surface(e, &mut hosts, &mut out),
                        Input::Cmd(c) => {
                            force |= c == Cmd::Hello;
                            if let Cmd::Note { note, velocity } = c {
                                meters.note(note, velocity, Instant::now());
                            }
                            brain.command(c, &mut hosts, &mut out);
                        }
                    }
                }
                if live::control::answer_next(&ask_rx, |ask| remote.answer(&mut brain, ask, &mut hosts, &mut out)) {
                    force = true;
                }
                let now = Instant::now();
                remote.tick(&mut out, now);
                brain.pedal_tick(&mut hosts, &mut out, now);
                brain.tick(&mut hosts, now);
                brain.quiet_idle(&mut out, now);
                brain.poll_hosts(&mut hosts);
                // As often as lived sends views to a screen, so the meters move.
                if now.duration_since(last_view) >= Duration::from_millis(40) {
                    force = true;
                }
                if now.duration_since(last_save) >= Duration::from_secs(10) {
                    brain.save_all(&mut hosts);
                    last_save = now;
                }
                let has_clients = !clients.lock().unwrap().is_empty();
                if has_clients {
                    // Stand-in slots: each sound of the step its own meter, in order.
                    let n = shown.as_ref().map_or(0, |v| v.layers.len());
                    let slots: Vec<Option<usize>> = (0..n).map(Some).collect();
                    let (peaks, mix) = meters.read(shown.as_ref(), &slots, now);
                    let out = if shown.as_ref().is_some_and(|v| v.limiter) { mix.mix_peak.min(0.89) } else { mix.mix_peak };
                    brain.set_limit_db(if out < mix.mix_peak { -20.0 * (mix.mix_peak / out).log10() } else { 0.0 });
                    brain.set_meters(mix);
                    if let Some(mut v) = brain.take_view(&hosts, &[0.0; live::brain::SLOTS], 0.0, out, force) {
                        last_view = now;
                        for (i, l) in v.layers.iter_mut().enumerate() {
                            l.peak = peaks[i % 16];
                        }
                        shown = Some(v.clone());
                        if let Ok(mut text) = serde_json::to_string(&v) {
                            text.push('\n');
                            clients.lock().unwrap().retain_mut(|c| c.write_all(text.as_bytes()).is_ok());
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(8));
            }
        });
    }

    // The screens: mpc-ui, built next to this binary with the same feature.
    let ui_bin = std::env::current_exe().expect("own path").with_file_name("mpc-ui");
    let status = std::process::Command::new(&ui_bin)
        .arg("--set")
        .arg(&set_path)
        .arg("--sock")
        .arg(&ui_sock)
        .arg("--position")
        .arg(&position)
        .arg("--engine")
        .arg(&engine_sock)
        .status();
    if let Err(e) = status {
        eprintln!("mpc-sim: could not start {} ({e})", ui_bin.display());
    }
    let _ = std::fs::remove_dir_all(&run);
}

fn panel_html(all: &[(Button, String)]) -> String {
    let buttons: String = all
        .iter()
        .map(|(b, label)| format!("<button class=\"hw\" data-n=\"{}\">{}</button>", note(*b), label))
        .collect();
    PANEL.replace("{{BUTTONS}}", &buttons)
}

const PANEL: &str = r#"<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>MPC Key 37 · simulated hardware</title>
<style>
body{background:#111214;color:#ddd;font:13px -apple-system,system-ui,sans-serif;margin:20px;user-select:none}
h1{font-size:16px;font-weight:700;margin:0 0 4px} p{color:#888;margin:0 0 16px}
.row{display:flex;gap:28px;align-items:flex-start;flex-wrap:wrap}
section{background:#1b1c1f;border:1px solid #2c2d31;border-radius:10px;padding:14px;margin-bottom:16px}
h2{font-size:11px;letter-spacing:1px;color:#888;margin:0 0 10px;font-weight:600}
.pads{display:grid;grid-template-columns:repeat(4,64px);gap:8px}
.pad{width:64px;height:64px;border-radius:8px;border:1px solid #333;background:#222;color:#777;font-size:11px}
.btns{display:grid;grid-template-columns:repeat(8,104px);gap:6px}
.hw{height:38px;border-radius:6px;border:1px solid #333;background:#26272b;color:#999;font-size:11px;font-weight:600;letter-spacing:.5px}
.hw.l1{color:#e8e8e8;border-color:#666} .hw.l3{background:#e0a020;color:#140700;border-color:#e0a020}
.hw.shift.on{background:#4a8ef0;color:#fff}
.knobs{display:flex;gap:10px} .knob{width:92px;text-align:center;background:#222;border:1px solid #333;border-radius:8px;padding:8px}
.knob b{display:block;margin-bottom:6px} .knob button{width:38px;height:30px;margin:2px;border-radius:5px;border:1px solid #444;background:#2c2d31;color:#ddd}
.keys{position:relative;height:120px;width:740px}
.w{position:absolute;top:0;width:34px;height:118px;background:#eee;border:1px solid #999;border-radius:0 0 4px 4px}
.b{position:absolute;top:0;width:22px;height:72px;background:#222;border:1px solid #000;z-index:2;border-radius:0 0 3px 3px}
.w.down{background:#e0a020}.b.down{background:#e0a020}
input[type=range]{width:220px}
</style></head><body>
<h1>MPC Key 37 · simulated hardware</h1>
<p>Click to press. Lit buttons do something; bright means on. SHIFT stays held until you click it again.</p>
<div class="row">
<section><h2>PADS</h2><div class="pads" id="pads"></div></section>
<section><h2>Q-LINKS · CLICK THE NAME TO TOUCH</h2><div class="knobs" id="knobs"></div>
<h2 style="margin-top:14px">DATA WHEEL</h2>
<button class="hw" onclick="send('wheel',{d:-1})">◀ WHEEL</button> <button class="hw" onclick="send('wheel',{d:1})">WHEEL ▶</button>
<h2 style="margin-top:14px">MOD WHEEL · EXPRESSION PEDAL</h2>
<input type="range" min="0" max="127" value="0" oninput="send('mod',{v:this.value})"> <input type="range" min="0" max="127" value="127" oninput="send('pedal',{v:this.value})">
</section>
</div>
<section><h2>BUTTONS</h2><div class="btns">{{BUTTONS}}</div></section>
<section><h2>KEYBED · 37 KEYS, C2-C5</h2><div class="keys" id="keys"></div></section>
<script>
function send(k,a){const q=new URLSearchParams(Object.assign({k},a));fetch('/e?'+q).then(()=>setTimeout(poll,60));}
const order=[13,14,15,16,9,10,11,12,5,6,7,8,1,2,3,4];
const pads=document.getElementById('pads');
for(const n of order){const b=document.createElement('button');b.className='pad';b.id='pad'+n;b.textContent=n;
 b.onmousedown=()=>send('pad',{n,v:100});b.onmouseup=()=>send('pad',{n,v:0});pads.appendChild(b);}
const knobs=document.getElementById('knobs');
for(let n=1;n<=4;n++){const d=document.createElement('div');d.className='knob';
 d.innerHTML=`<b>Q${n}</b><button data-d="-10">−</button><button data-d="10">+</button><br><button data-d="-1">‹</button><button data-d="1">›</button>`;
 d.querySelector('b').onmousedown=()=>send('touch',{n,d:1});d.querySelector('b').onmouseup=()=>send('touch',{n,d:0});
 d.querySelectorAll('button').forEach(x=>x.onclick=()=>{send('touch',{n,d:1});send('knob',{n,d:x.dataset.d});send('touch',{n,d:0});});
 knobs.appendChild(d);}
let shift=false;
document.querySelectorAll('.hw[data-n]').forEach(b=>{const n=b.dataset.n;
 if(b.textContent==='SHIFT'){b.classList.add('shift');b.onclick=()=>{shift=!shift;b.classList.toggle('on',shift);send('button',{n,d:shift?1:0});};return;}
 b.onmousedown=()=>send('button',{n,d:1});b.onmouseup=()=>send('button',{n,d:0});});
const keys=document.getElementById('keys');let x=0;
for(let n=36;n<=72;n++){const black=[1,3,6,8,10].includes(n%12);const k=document.createElement('div');
 if(black){k.className='b';k.style.left=(x-12)+'px';}else{k.className='w';k.style.left=x+'px';x+=34;}
 k.onmousedown=()=>{k.classList.add('down');send('key',{n,v:100});};
 k.onmouseup=k.onmouseleave=()=>{if(k.classList.contains('down')){k.classList.remove('down');send('key',{n,v:0});}};
 keys.appendChild(k);}
function poll(){fetch('/state').then(r=>r.json()).then(s=>{
 document.querySelectorAll('.hw[data-n]').forEach(b=>{if(b.classList.contains('shift'))return;const v=s.buttons[b.dataset.n]||0;
  b.classList.toggle('l1',v>0&&v<3);b.classList.toggle('l3',v>=3);});
 s.pads.forEach((c,i)=>{const p=document.getElementById('pad'+(i+1));const lit=c[0]+c[1]+c[2]>0;
  p.style.background=lit?`rgb(${c[0]*2},${c[1]*2},${c[2]*2})`:'#222';p.style.color=lit?'#000':'#777';});}).catch(()=>{});}
setInterval(poll,400);poll();
</script></body></html>"#;
