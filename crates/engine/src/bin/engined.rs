// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! engined: runs the engine with one `vsthost` per plugin, plays the spike's chord pattern on
//! every slot, injects a fault schedule (kill or hang a host) and writes a JSON report and a WAV.
//! On the unit it can also play out of the codec (`--alsa-out hw:0,0`, the period write paces
//! the loop) and take the keybed from surface ports (`--midi-in hw:1,0,1`).
//!
//! Steps (`--steps "0,1;2"`) are sets of slots; the keybed plays the current step's slots through
//! `engine::keys::Router`. Every surface message is decoded by `engine::controls`. Next comes from
//! a surface button (`--next-button`, default `+`), a footswitch on DIN (`--next-din`) or
//! a `--script` line, through one 300 ms lockout, and takes effect in the period it arrives.
//! Panic is a surface button (`--panic-button`, default ERASE). MAIN VOLUME sets the master gain.
//! With `--surface-out` a surface-out thread owns both outputs: start-up set, heartbeat, lights.
//!
//! The render loop (this thread) never blocks and never allocates: every buffer is sized before
//! the run, and the WAV and the report are written after it. Spawning, killing and waiting
//! happen on the manager thread and the fault thread.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::pattern::Pattern;
use common::rt::{self, RtStatus};
use common::stats::{Report, Timings};
use engine::alsa::{MidiIn, MidiOut, Playback};
use engine::controls::{decode, Button, Event};
use engine::leds::{pad_hit, Led, Leds, Port};
use engine::next::NextGate;
use engine::midi::{Parsed, Parser};
use engine::pcm::to_s32_interleaved;
use engine::ring::{Fanin, Ring};
use engine::{Engine, HostManager};
use hostlink::spec::{HostSpec, RtSpec};
use hostlink::{HostState, SlotId};
use serde::Serialize;
use vst2::{MidiEvent, PluginState, MAX_EVENTS};

const SAMPLE_RATE: u32 = 44100;
const USAGE: &str = "usage: engined <plugin folder or .so>... [--block 64] [--seconds 10] [--voices 4] \
[--kill <slot>@<s>]... [--hang <slot>@<s>]... [--wav out.wav] [--report out.json] [--base-dir DIR] [--vsthost PATH] [--rt] \
[--alsa-out DEV] [--periods 3] [--midi-in DEV]... [--keys 0 | --steps \"0,1;2\"] [--next-button 54] [--script FILE] \
[--midi-log PATH] [--surface-out DEV] [--din-in DEV] [--next-din \"B0 40\"] [--panic-button 9] [--pattern-seconds S] [--live] [--status-led NOTE]";
/// The window of the report's per-slot `levels`: 10 ms.
const LEVEL_WINDOW: usize = 441;
/// `--rt` with `--midi-in`: the MIDI input threads run at MIDI_PRIO on the model's MIDI core (a
/// little core, as the MPC app's own MIDI threads do).
const MIDI_PRIO: i32 = 70;
/// `--rt`: the render thread runs SCHED_FIFO at ENGINE_PRIO on the engine's core; host n runs at
/// HOST_PRIO on the n-th host core (unpinned past the list). `common::device::CpuPlan`.
const ENGINE_PRIO: i32 = 80;
const HOST_PRIO: i32 = 75;

/// This model's control map (`common::device::Profile`).
fn surface() -> &'static common::device::SurfaceMap {
    common::device::Profile::here().surface
}

/// This model's cores.
fn cpus() -> &'static common::device::CpuPlan {
    common::device::Profile::here().cpus
}

/// A button given by the note it sends on this model (`--next-button 54`).
fn button_arg(flag: &str, note: u8) -> Result<Button, String> {
    surface().button(note).ok_or_else(|| format!("{flag}: note {note} is no button on this model"))
}
/// Not Running within this long after the start of the run: give up.
const START_DEADLINE: Duration = Duration::from_secs(25);
/// `--live`: the per-period logs are rings of this many seconds (`ENGINED_LIVE_WINDOW_S` overrides
/// it, for tests). The report covers the last window.
const LIVE_WINDOW_S: f64 = 60.0;
/// `--live` exit codes, read by `superd` (plan step 5).
const EXIT_TO_STOCK: u8 = 10;
const EXIT_SAFE_MODE: u8 = 11;
/// `--live`: SHIFT + MENU (stock) or SHIFT + STOP (safe mode) held this long ends the run.
const COMBO_HOLD_S: f64 = 2.0;

/// Set by SIGTERM or SIGINT in `--live`.
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop_signal(_: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Kind {
    Kill,
    Hang,
}

struct Fault {
    kind: Kind,
    slot: usize,
    at: Duration,
    /// Set by the fault thread when it is time (for a kill, after the kill).
    fired: AtomicBool,
    /// The period in which the fault took effect; `u64::MAX` until then.
    period: AtomicU64,
}

struct Args {
    plugins: Vec<PathBuf>,
    block: u32,
    seconds: f64,
    voices: usize,
    faults: Vec<(Kind, usize, f64)>,
    wav: Option<PathBuf>,
    report: Option<PathBuf>,
    base_dir: Option<PathBuf>,
    vsthost: Option<PathBuf>,
    rt: bool,
    alsa_out: Option<String>,
    periods: usize,
    midi_in: Vec<String>,
    /// Slot indices per step; `--keys N` is `--steps N`.
    steps: Vec<Vec<usize>>,
    next_button: Button,
    script: Vec<ScriptLine>,
    midi_log: Option<PathBuf>,
    surface_out: Option<String>,
    din_in: Option<String>,
    /// Status and first data byte of the DIN message that is the footswitch press.
    next_din: Option<(u8, u8)>,
    panic_button: Button,
    pattern_seconds: Option<f64>,
    /// Run until SIGTERM or a combination, with bounded logs.
    live: bool,
    /// A button LED lit for the whole run (safe mode's status light).
    status_led: Option<Button>,
}

fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args {
        plugins: Vec::new(),
        block: 64,
        seconds: 10.0,
        voices: 4,
        faults: Vec::new(),
        wav: None,
        report: None,
        base_dir: None,
        vsthost: None,
        rt: false,
        alsa_out: None,
        periods: 3,
        midi_in: Vec::new(),
        steps: vec![vec![0]],
        next_button: Button::Plus,
        script: Vec::new(),
        midi_log: None,
        surface_out: None,
        din_in: None,
        next_din: None,
        panic_button: Button::Erase,
        pattern_seconds: None,
        live: false,
        status_led: None,
    };
    let mut seconds_set = false;
    fn num<T: std::str::FromStr>(flag: &str, v: Option<&String>) -> Result<T, String> {
        let v = v.ok_or(format!("{flag} needs a value"))?;
        v.parse().map_err(|_| format!("{flag}: bad value '{v}'"))
    }
    fn fault(flag: &str, kind: Kind, v: Option<&String>) -> Result<(Kind, usize, f64), String> {
        let v = v.ok_or(format!("{flag} needs <slot>@<s>"))?;
        let bad = || format!("{flag}: bad value '{v}' (want <slot>@<s>)");
        let (slot, at) = v.split_once('@').ok_or_else(bad)?;
        let (slot, at): (usize, f64) = (slot.parse().map_err(|_| bad())?, at.parse().map_err(|_| bad())?);
        if !(at >= 0.0 && at.is_finite()) {
            return Err(bad());
        }
        Ok((kind, slot, at))
    }
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--block" => a.block = num("--block", it.next())?,
            "--seconds" => {
                a.seconds = num("--seconds", it.next())?;
                seconds_set = true;
            }
            "--voices" => a.voices = num("--voices", it.next())?,
            "--kill" => a.faults.push(fault("--kill", Kind::Kill, it.next())?),
            "--hang" => a.faults.push(fault("--hang", Kind::Hang, it.next())?),
            "--wav" => a.wav = Some(it.next().ok_or("--wav needs a path")?.into()),
            "--report" => a.report = Some(it.next().ok_or("--report needs a path")?.into()),
            "--base-dir" => a.base_dir = Some(it.next().ok_or("--base-dir needs a path")?.into()),
            "--vsthost" => a.vsthost = Some(it.next().ok_or("--vsthost needs a path")?.into()),
            "--rt" => a.rt = true,
            "--alsa-out" => a.alsa_out = Some(it.next().ok_or("--alsa-out needs a device")?.clone()),
            "--periods" => a.periods = num("--periods", it.next())?,
            "--midi-in" => a.midi_in.push(it.next().ok_or("--midi-in needs a device")?.clone()),
            "--keys" => a.steps = vec![vec![num("--keys", it.next())?]],
            "--steps" => a.steps = parse_steps(it.next().ok_or("--steps needs a value")?)?,
            "--next-button" => a.next_button = button_arg("--next-button", num("--next-button", it.next())?)?,
            "--script" => {
                let p = it.next().ok_or("--script needs a path")?;
                let text = std::fs::read_to_string(p).map_err(|e| format!("cannot read '{p}': {e}"))?;
                a.script = parse_script(&text).map_err(|e| format!("{p}: {e}"))?;
            }
            "--midi-log" => a.midi_log = Some(it.next().ok_or("--midi-log needs a path")?.into()),
            "--surface-out" => a.surface_out = Some(it.next().ok_or("--surface-out needs a device")?.clone()),
            "--din-in" => a.din_in = Some(it.next().ok_or("--din-in needs a device")?.clone()),
            "--next-din" => a.next_din = Some(parse_next_din(it.next().ok_or("--next-din needs \"<status> <d1>\"")?)?),
            "--panic-button" => a.panic_button = button_arg("--panic-button", num("--panic-button", it.next())?)?,
            "--pattern-seconds" => a.pattern_seconds = Some(num("--pattern-seconds", it.next())?),
            "--live" => a.live = true,
            "--status-led" => a.status_led = Some(button_arg("--status-led", num("--status-led", it.next())?)?),
            s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
            _ => a.plugins.push(PathBuf::from(arg)),
        }
    }
    if a.live && (a.wav.is_some() || !a.faults.is_empty() || seconds_set) {
        return Err("--live runs until stopped: no --wav, --kill, --hang or --seconds".into());
    }
    if a.live {
        a.seconds = std::env::var("ENGINED_LIVE_WINDOW_S").ok().and_then(|v| v.parse().ok()).unwrap_or(LIVE_WINDOW_S);
    }
    if a.plugins.is_empty() {
        return Err("no plugin given".into());
    }
    if a.block == 0 || a.block > 128 {
        return Err("--block must be 1..=128".into());
    }
    if !(a.seconds > 0.0 && a.seconds.is_finite()) {
        return Err("--seconds must be positive".into());
    }
    if let Some(s) = a.steps.iter().flatten().find(|&&s| s >= a.plugins.len()) {
        return Err(format!("slot {s} in --steps/--keys, but only {} plugins", a.plugins.len()));
    }
    if a.periods < 2 {
        return Err("--periods must be at least 2".into());
    }
    if let Some((_, slot, _)) = a.faults.iter().find(|(_, s, _)| *s >= a.plugins.len()) {
        return Err(format!("fault for slot {slot}, but only {} plugins", a.plugins.len()));
    }
    Ok(a)
}

/// `"0,1;2"`: steps separated by `;`, slot indices by `,`.
fn parse_steps(v: &str) -> Result<Vec<Vec<usize>>, String> {
    v.split(';')
        .map(|st| {
            let st: Vec<usize> = st
                .split(',')
                .filter(|x| !x.trim().is_empty())
                .map(|x| x.trim().parse().map_err(|_| format!("--steps: bad slot '{x}'")))
                .collect::<Result<_, _>>()?;
            if st.is_empty() {
                return Err(format!("--steps: empty step in '{v}'"));
            }
            if st.iter().any(|&s| s >= engine::keys::MAX_SLOTS) {
                return Err(format!("--steps: at most {} slots", engine::keys::MAX_SLOTS));
            }
            Ok(st)
        })
        .collect()
}

/// `"B0 40"`: the status and first data byte, in hex.
fn parse_next_din(v: &str) -> Result<(u8, u8), String> {
    let bad = || format!("--next-din: want \"<status hex> <d1 hex>\", got '{v}'");
    let f: Vec<u8> = v.split_whitespace().map(|x| u8::from_str_radix(x, 16).map_err(|_| bad())).collect::<Result<_, _>>()?;
    match f[..] {
        [st, d1] if st >= 0x80 && st < 0xF0 && d1 < 0x80 => Ok((st, d1)),
        _ => Err(bad()),
    }
}

/// Whether DIN message `m` is a press of the Next footswitch `(status, d1)`: a note-on, or a CC
/// at 64 or more. Note-offs and CCs below 64 are releases (spec: "Next fires on the press").
fn din_is_press((status, d1): (u8, u8), m: [u8; 3]) -> bool {
    m[0] == status
        && m[1] == d1
        && match status & 0xF0 {
            0x90 => m[2] > 0,
            0xB0 => m[2] >= 64,
            _ => true,
        }
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum ScriptOp {
    /// Straight to the keys router, as if from the keybed.
    Midi([u8; 3]),
    Next,
    /// Decoded from bytes as if read from a surface port.
    Surface(Event),
    /// As if read from the DIN port.
    Din([u8; 3]),
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct ScriptLine {
    at: f64,
    op: ScriptOp,
}

/// Lines `<seconds> <hex> <hex> <hex>`, `<seconds> next`, `<seconds> surface <hex>...` (bytes
/// parsed and decoded like a surface port's, so several messages or a SysEx are fine) or
/// `<seconds> din <hex>...`; `#` starts a comment. Sorted by time, keeping the file's order for
/// equal times.
fn parse_script(text: &str) -> Result<Vec<ScriptLine>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let bad = || {
            format!(
                "line {}: want '<seconds> next', '<seconds> <hex> <hex> <hex>', '<seconds> surface <hex>...' or '<seconds> din <hex>...', got '{line}'",
                i + 1
            )
        };
        let f: Vec<&str> = line.split_whitespace().collect();
        let at: f64 = f[0].parse().map_err(|_| bad())?;
        if !(at >= 0.0 && at.is_finite()) {
            return Err(bad());
        }
        let h = |x: &&str| u8::from_str_radix(x, 16).map_err(|_| bad());
        match &f[1..] {
            ["next"] => out.push(ScriptLine { at, op: ScriptOp::Next }),
            [word @ ("surface" | "din"), bytes @ ..] if !bytes.is_empty() => {
                let bytes: Vec<u8> = bytes.iter().map(h).collect::<Result<_, _>>()?;
                let mut parser = Parser::default();
                for p in bytes.iter().filter_map(|&b| parser.push(b)) {
                    let op = match (*word, p) {
                        ("din", Parsed::Channel(m)) => Some(ScriptOp::Din(m.0)),
                        ("din", Parsed::Volume(_)) => None,
                        (_, p) => decode(surface(), p).map(ScriptOp::Surface),
                    };
                    out.extend(op.map(|op| ScriptLine { at, op }));
                }
            }
            [a, b, c] => out.push(ScriptLine { at, op: ScriptOp::Midi([h(a)?, h(b)?, h(c)?]) }),
            _ => return Err(bad()),
        }
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    Ok(out)
}

#[derive(Serialize)]
struct HostReport {
    slot: u32,
    plugin: String,
    /// Renders where the host was running but its block was missing (engine side `Missed`).
    misses: u64,
    restarts: u32,
    /// Per fault on this slot, in order: milliseconds from the fault to the first Ready block after
    /// the outage it caused. `null` if the host had not come back by the end of the run.
    recovery_ms: Vec<Option<f64>>,
    state: String,
    peak_us: u64,
    p99_us: u64,
}

#[derive(Serialize)]
struct Output {
    block: u32,
    seconds: f64,
    periods: usize,
    engine: Report,
    /// What the render thread got with `--rt`; null without it.
    rt: Option<RtStatus>,
    /// Codec underruns with `--alsa-out`; null without it.
    xruns: Option<u64>,
    /// MIDI messages from `--midi-in` ports: all, those routed to the keys slot, and those lost
    /// to a full queue; null without it.
    midi: Option<MidiReport>,
    /// The period in which each Next took effect.
    steps_taken: Vec<usize>,
    /// Per slot, the peak of its own output in each 10 ms window.
    levels: Vec<Vec<f32>>,
    /// The master gain at the end of the run.
    volume_final: f32,
    /// Surface and DIN events the render thread got, by kind.
    controls: ControlCounts,
    hosts: Vec<HostReport>,
}

#[derive(Serialize, Default)]
struct ControlCounts {
    buttons: u64,
    pads: u64,
    knobs: u64,
    wheel: u64,
    volume: u64,
    din: u64,
}

#[derive(Serialize)]
struct MidiReport {
    received: u64,
    playing: u64,
    dropped: u64,
}

#[derive(Default)]
struct MidiCounts {
    received: AtomicU64,
    playing: AtomicU64,
    dropped: AtomicU64,
}

/// What the MIDI threads hand the render thread. Next is decided there, where the frame clock
/// for the lockout lives.
#[derive(Copy, Clone)]
enum Input {
    Event(Event),
    Din([u8; 3]),
}

type MidiRing = Ring<Input, 1024>;
/// One `MidiRing` per input thread: a `Ring` has a single producer.
type Inputs = Fanin<Input, 1024>;
type LedRing = Ring<Led, 256>;

/// One input port: read, log every byte, parse, and queue for the render thread. A surface port's
/// messages are decoded by the control map. Seen 2026-12-07: the surface sends everything
/// (keybed, pads, buttons, knobs) on one of its two ports, the Private one (hw:1,0,1) in one boot
/// and the public one (hw:1,0,0) after the next; what decides it is not known. So every
/// `--midi-in` port is decoded the same. The DIN port (`din`) hands its channel messages on raw.
fn midi_thread(
    dev: String,
    mut port: MidiIn,
    ring: Arc<MidiRing>,
    counts: Arc<MidiCounts>,
    log: Option<Arc<Mutex<std::io::BufWriter<std::fs::File>>>>,
    rt_on: bool,
    t0: Instant,
    din: bool,
) {
    if rt_on {
        rt::setup("engined-midi", Some(cpus().midi), MIDI_PRIO);
    }
    let mut parser = Parser::default();
    let mut buf = [0u8; 256];
    loop {
        let n = match port.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("engined: {dev}: {e}");
                return;
            }
        };
        if let Some(log) = &log {
            use std::io::Write;
            let mut w = log.lock().unwrap();
            let _ = write!(w, "{:.3} {dev}", t0.elapsed().as_secs_f64());
            for b in &buf[..n] {
                let _ = write!(w, " {b:02X}");
            }
            let _ = writeln!(w);
            let _ = w.flush();
        }
        for &b in &buf[..n] {
            let Some(m) = parser.push(b) else { continue };
            counts.received.fetch_add(1, Ordering::Relaxed);
            let input = match (din, m) {
                (true, Parsed::Channel(m)) => Some(Input::Din(m.0)),
                (true, Parsed::Volume(_)) => None,
                (false, m) => decode(surface(), m).map(Input::Event),
            };
            if let Some(Input::Event(Event::Keys(_))) = input {
                counts.playing.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(input) = input {
                if !ring.push(input) {
                    counts.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}

/// `hw:1,0,0` → `hw:1,0,1`: the surface's Private port next to its Public one.
fn private_of(public: &str) -> String {
    match public.strip_suffix(",0") {
        Some(base) => format!("{base},1"),
        None => public.to_string(),
    }
}

/// The only writer of both surface outputs: the start-up set has been sent; this sends the
/// heartbeat every 4 s and the lights the render thread queues. Not real-time; it may block.
fn surface_out_thread(dev: String, mut public: MidiOut, mut private: MidiOut, leds: Arc<LedRing>) {
    let mut state = Leds::new(surface());
    let mut bytes = Vec::with_capacity(16);
    let every = engine::surface::heartbeat_every(surface());
    let mut next_hb = Instant::now() + every;
    loop {
        while let Some(led) = leds.pop() {
            bytes.clear();
            let sent = match state.update(led, &mut bytes) {
                Some(Port::Public) => public.send(&bytes),
                Some(Port::Private) => private.send(&bytes),
                Some(Port::Both) => public.send(&bytes).and_then(|()| private.send(&bytes)),
                None => Ok(()),
            };
            if let Err(e) = sent {
                eprintln!("engined: {dev}: lights: {e}");
            }
        }
        if Instant::now() >= next_hb {
            if let Err(e) = public.send(surface().heartbeat) {
                eprintln!("engined: {dev}: heartbeat: {e}");
                return;
            }
            next_hb += every;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn main() -> ExitCode {
    // The device profile is read once, here, before any real-time thread asks for it.
    let _ = common::device::Profile::here();
    // Before any thread or host starts: the hosts inherit it.
    common::plugin_env::apply();
    // The release profile unwinds; without this a thread's panic (the manager's ticker, a MIDI
    // or surface thread) would end only that thread and safe mode would play on without it,
    // unreported. No thread here catches its panics: every panic reports and aborts.
    common::panic::abort_unless_caught(&[]);
    if std::env::var_os("ENGINED_TEST_PANIC").is_some() {
        // For the test that a thread's panic aborts the process (tests/engined.rs).
        let _ = std::thread::Builder::new().name("test-panic".into()).spawn(|| panic!("a test panic"));
        std::thread::sleep(Duration::from_secs(5));
        return ExitCode::from(0);
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut args = match parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("engined: {e}\n{USAGE}");
            return ExitCode::from(3);
        }
    };
    // The surface by name on any Gen 2 model (`common::device`): hw:SURFACE or the Key 37's hw:M37.
    for d in args.midi_in.iter_mut().chain(&mut args.surface_out).chain(&mut args.din_in) {
        *d = common::device::resolve_here(d);
    }
    if args.live {
        let h = on_stop_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        unsafe {
            libc::signal(libc::SIGTERM, h);
            libc::signal(libc::SIGINT, h);
        }
    }
    match run(args) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("engined: {e}");
            ExitCode::from(1)
        }
    }
}

/// Ok with the exit code: 0, or in `--live` the code a held combination asks for.
fn run(args: Args) -> Result<u8, String> {
    let vsthost = match &args.vsthost {
        Some(p) => p.clone(),
        None => std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("vsthost"),
    };
    if !vsthost.is_file() {
        return Err(format!("no vsthost at {} (use --vsthost)", vsthost.display()));
    }
    let own_dir = args.base_dir.is_none();
    if own_dir {
        sweep_stale(&default_base_root());
    }
    let base = args.base_dir.clone().unwrap_or_else(|| default_base_root().join(format!("engined-{}", std::process::id())));
    std::fs::create_dir_all(&base).map_err(|e| format!("cannot create {}: {e}", base.display()))?;
    struct DirGuard(Option<PathBuf>);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                let _ = std::fs::remove_dir_all(p);
            }
        }
    }
    let _base_guard = DirGuard(own_dir.then(|| base.clone()));
    // Surface ports first: a missing one fails the run before any host starts.
    let midi_ports: Vec<(String, MidiIn)> =
        args.midi_in.iter().map(|d| MidiIn::open(d).map(|m| (d.clone(), m))).collect::<Result<_, _>>()?;
    let din_port = match &args.din_in {
        Some(d) => Some((d.clone(), MidiIn::open(d)?)),
        None => None,
    };
    // The surface next: the app's start-up set now (it asks where MAIN VOLUME is), then the
    // surface-out thread keeps the heartbeat and the lights going for the whole run.
    let leds: Arc<LedRing> = Arc::new(Ring::new(Led::Pad { index: 0, rgb: [0; 3] }));
    if let Some(dev) = &args.surface_out {
        let mut public = MidiOut::open(dev)?;
        let private = MidiOut::open(&private_of(dev))?;
        for w in surface().startup {
            public.send(w).map_err(|e| format!("{dev}: {e}"))?;
            std::thread::sleep(Duration::from_millis(3));
        }
        let (dev, leds) = (dev.clone(), leds.clone());
        std::thread::spawn(move || surface_out_thread(dev, public, private, leds));
    }
    let midi_log = match &args.midi_log {
        Some(p) => Some(Arc::new(Mutex::new(std::io::BufWriter::new(
            std::fs::File::create(p).map_err(|e| format!("cannot create '{}': {e}", p.display()))?,
        )))),
        None => None,
    };

    let block = args.block as usize;
    let mut mgr = HostManager::new(&base, &vsthost, args.block);
    if let Some(caps) = engine::cgroup::Caps::here(engine::cgroup::default_max_mb()) {
        eprintln!("engine: each plugin host capped at {} MB", caps.max_mb());
        mgr.set_caps(caps);
    }
    let mut engine = Engine::new(args.block);
    let mut slots: Vec<SlotId> = Vec::new();
    for (i, p) in args.plugins.iter().enumerate() {
        let rt = args.rt.then(|| RtSpec { cpu: cpus().hosts.get(i).copied(), prio: HOST_PRIO });
        let spec = HostSpec { plugin: p.clone(), state: PluginState { program: 0, chunk: None, params: Vec::new() }, block: args.block, rt };
        let (id, side) = mgr.add(spec).map_err(|e| format!("cannot start a host for {}: {e}", p.display()))?;
        engine.attach(id, side);
        slots.push(id);
    }
    let mgr = Arc::new(Mutex::new(mgr));
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (stop, mgr) = (stop.clone(), mgr.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                mgr.lock().unwrap().tick(Instant::now());
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };

    // Let every host load first, so the run starts from a settled state.
    let deadline = Instant::now() + START_DEADLINE;
    loop {
        let loads = mgr.lock().unwrap().loads();
        if loads.iter().all(|l| l.state == HostState::Running || l.state == HostState::Stopped) {
            break;
        }
        if Instant::now() >= deadline {
            stop.store(true, Ordering::Relaxed);
            let _ = ticker.join();
            return Err("hosts did not reach Running in time".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // Everything the loop touches is allocated here.
    let periods = ((args.seconds * SAMPLE_RATE as f64) / block as f64).ceil() as usize;
    let n_slots = slots.len();
    let mut ready_log = vec![0u8; periods * n_slots];
    let mut stamps = vec![0u64; periods];
    let mut timings = Timings::with_capacity(periods);
    let mut wav: Vec<f32> = Vec::with_capacity(if args.wav.is_some() { periods * block * 2 } else { 0 });
    let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut pattern = Pattern::new(args.voices, SAMPLE_RATE);
    let mut events = Vec::with_capacity(MAX_EVENTS);
    let mut s32 = vec![0i32; block * 2];
    let mut inputs = Inputs::new(Input::Din([0; 3]));
    let mut gate = NextGate::new();
    let mut controls = ControlCounts::default();
    // Panic is always findable: its light on. Seen 2026-12-07: value 1 shows nothing on ERASE.
    leds.push(Led::Button { button: args.panic_button, value: 3 });
    if let Some(button) = args.status_led {
        leds.push(Led::Button { button, value: 3 });
    }
    // `--live`: which buttons of the combinations are held, and since when a combination is.
    let (mut shift, mut menu, mut stop_btn) = (false, false, false);
    let mut combo: Option<(u64, u8)> = None;
    let combo_frames = (COMBO_HOLD_S * SAMPLE_RATE as f64) as u64;
    let mut exit_code = 0u8;
    let midi_counts = Arc::new(MidiCounts::default());
    let mut router = engine::keys::Router::new(&args.steps);
    // Script lines in periods: the first period starting at or after the line's time.
    let script: Vec<(usize, ScriptOp)> =
        args.script.iter().map(|l| (((l.at * SAMPLE_RATE as f64) / block as f64).ceil() as usize, l.op)).collect();
    let mut script_at = 0;
    let mut steps_taken: Vec<usize> = Vec::with_capacity(args.steps.len());
    let n_windows = (periods * block).div_ceil(LEVEL_WINDOW);
    let mut levels = vec![vec![0.0f32; n_windows]; n_slots];
    let pattern_end = args.pattern_seconds.map(|s| (s * SAMPLE_RATE as f64 / block as f64) as usize);
    let faults: Arc<Vec<Fault>> = Arc::new(
        args.faults
            .iter()
            .map(|&(kind, slot, at)| Fault {
                kind,
                slot,
                at: Duration::from_secs_f64(at),
                fired: AtomicBool::new(false),
                period: AtomicU64::new(u64::MAX),
            })
            .collect(),
    );
    let current = Arc::new(AtomicU64::new(0));
    let t_start = Instant::now() + Duration::from_millis(50);
    let fault_thread = (!faults.is_empty()).then(|| {
        let (faults, mgr, stop, current, slots) = (faults.clone(), mgr.clone(), stop.clone(), current.clone(), slots.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let now = Instant::now();
                for f in faults.iter().filter(|f| !f.fired.load(Ordering::Relaxed)) {
                    if now < t_start + f.at {
                        continue;
                    }
                    // Both act on the host process, so they work whatever plugin it hosts: a
                    // stopped host misses its blocks like a wedged one, and the manager's
                    // SIGKILL ends a stopped process as well.
                    let sig = match f.kind {
                        Kind::Kill => libc::SIGKILL,
                        Kind::Hang => libc::SIGSTOP,
                    };
                    let pid = mgr.lock().unwrap().pid(slots[f.slot]);
                    f.period.store(current.load(Ordering::Acquire), Ordering::Release);
                    if let Some(pid) = pid {
                        unsafe { libc::kill(pid as i32, sig) };
                    }
                    f.fired.store(true, Ordering::Release);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    });

    // Last, once everything the loop touches is allocated: mlockall then covers it all.
    let rt_status = args.rt.then(|| {
        let st = rt::setup("engined", Some(cpus().engine), ENGINE_PRIO);
        rt::flush_to_zero();
        st
    });
    // The codec last of all: once it is prefilled it plays, and the loop must keep it fed.
    let mut playback = match &args.alsa_out {
        None => None,
        Some(dev) => match Playback::open(dev, block, args.periods) {
            Ok(mut p) => {
                p.set_main(common::device::Profile::here().audio.main_out as usize);
                Some(p)
            }
            Err(e) => {
                stop.store(true, Ordering::Relaxed);
                if let Some(t) = fault_thread {
                    let _ = t.join();
                }
                let _ = ticker.join();
                return Err(e);
            }
        },
    };
    let ports = midi_ports.into_iter().map(|(d, p)| (d, p, false)).chain(din_port.map(|(d, p)| (d, p, true)));
    for (dev, port, din) in ports {
        let (ring, counts, log, rt_on) = (inputs.producer(), midi_counts.clone(), midi_log.clone(), args.rt);
        std::thread::spawn(move || midi_thread(dev, port, ring, counts, log, rt_on, t_start, din));
    }
    let period = Duration::from_secs_f64(block as f64 / SAMPLE_RATE as f64);
    let mut next = t_start;
    let mut write_error = None;
    let mut p = 0usize;
    loop {
        if args.live {
            if STOP_REQUESTED.load(Ordering::Relaxed) || exit_code != 0 {
                break;
            }
        } else if p >= periods {
            break;
        }
        // In `--live` the logs are rings: `q` is this period's place in them.
        let q = p % periods;
        if args.live && q == 0 && p > 0 {
            timings.clear();
            for lv in levels.iter_mut() {
                lv.fill(0.0);
            }
        }
        // With the codec, its blocking period write paces the loop. Without it, a deadline:
        // sleep most of the way, spin the rest.
        if playback.is_none() {
            let now = Instant::now();
            if next > now + Duration::from_micros(400) {
                std::thread::sleep(next - now - Duration::from_micros(400));
            }
            while Instant::now() < next {
                std::hint::spin_loop();
            }
            next += period;
            if Instant::now() > next + period * 4 {
                next = Instant::now(); // far behind: start over rather than render a burst
            }
        }

        events.clear();
        match pattern_end {
            Some(end) if p > end => {}
            // The last pattern period: release every note on channel 1, held or not.
            Some(end) if p == end => events.extend((0..128u8).map(|n| MidiEvent { delta_frames: 0, data: [0x80, n, 0] })),
            _ => pattern.events_for((p * block) as u64, block as u32, &mut events),
        }
        for &s in &slots {
            for &e in &events {
                engine.queue(s, e);
            }
        }
        let mut send = |i: usize, data: [u8; 3]| engine.queue(slots[i], MidiEvent { delta_frames: 0, data });
        let frame = (p * block) as u64;
        // Every Next source, script lines included, goes through the one lockout. Steps are
        // bounded, so `steps_taken` never grows past its capacity.
        let mut press = |router: &mut engine::keys::Router, send: &mut dyn FnMut(usize, [u8; 3])| {
            if gate.press(frame) && router.next(&mut |i, d| send(i, d)) {
                steps_taken.push(p);
            }
        };
        let mut volume = None;
        // Handles one input; returns true for a Next press.
        let mut take = |input: Input, router: &mut engine::keys::Router, send: &mut dyn FnMut(usize, [u8; 3])| -> bool {
            match input {
                Input::Event(Event::Keys(m)) => router.route(m, &mut |i, d| send(i, d)),
                Input::Event(Event::Button { button, down }) => {
                    controls.buttons += 1;
                    match button {
                        Button::Shift => shift = down,
                        Button::Menu => menu = down,
                        Button::Stop => stop_btn = down,
                        _ => {}
                    }
                    if down && button == args.next_button {
                        return true;
                    }
                    if down && button == args.panic_button {
                        router.panic(&mut |i, d| send(i, d));
                    }
                }
                Input::Event(Event::Volume(v)) => {
                    controls.volume += 1;
                    volume = Some(v);
                }
                Input::Event(Event::Pad { pad, velocity }) => {
                    controls.pads += 1;
                    leds.push(pad_hit(pad, velocity));
                }
                Input::Event(Event::PadPressure { .. }) => controls.pads += 1,
                Input::Event(Event::Knob { .. } | Event::KnobTouch { .. }) => controls.knobs += 1,
                Input::Event(Event::Wheel(_)) => controls.wheel += 1,
                Input::Din(m) => {
                    controls.din += 1;
                    return args.next_din.is_some_and(|nd| din_is_press(nd, m));
                }
            }
            false
        };
        while script_at < script.len() && script[script_at].0 <= p {
            let is_next = match script[script_at].1 {
                ScriptOp::Midi(m) => {
                    router.route(m, &mut |i, d| send(i, d));
                    false
                }
                ScriptOp::Next => true,
                ScriptOp::Surface(e) => take(Input::Event(e), &mut router, &mut send),
                ScriptOp::Din(m) => take(Input::Din(m), &mut router, &mut send),
            };
            if is_next {
                press(&mut router, &mut send);
            }
            script_at += 1;
        }
        while let Some(input) = inputs.pop() {
            if take(input, &mut router, &mut send) {
                press(&mut router, &mut send);
            }
        }
        if let Some(v) = volume {
            engine.set_volume(engine::volume::gain(v));
        }
        if args.live {
            let want = if shift && menu {
                Some(EXIT_TO_STOCK)
            } else if shift && stop_btn {
                Some(EXIT_SAFE_MODE)
            } else {
                None
            };
            match (want, combo) {
                (None, _) => combo = None,
                (Some(c), Some((since, held))) if c == held => {
                    if frame - since >= combo_frames {
                        exit_code = c;
                    }
                }
                (Some(c), _) => combo = Some((frame, c)),
            }
        }
        stamps[q] = t_start.elapsed().as_nanos() as u64;
        current.store(p as u64, Ordering::Release);
        let st = engine.render(&mut l, &mut r);
        timings.push(st.engine_ns);
        let w = q * block / LEVEL_WINDOW;
        for i in 0..n_slots {
            ready_log[q * n_slots + i] = engine.last_ready(i) as u8;
            levels[i][w] = levels[i][w].max(engine.slot_peak(i));
        }
        if args.wav.is_some() {
            for f in 0..block {
                wav.push(l[f]);
                wav.push(r[f]);
            }
        }
        if let Some(pb) = playback.as_mut() {
            to_s32_interleaved(&l, &r, &mut s32);
            if let Err(e) = pb.write(&s32) {
                write_error = Some(e);
                break;
            }
        }
        p += 1;
    }
    let xruns = playback.as_ref().map(|p| p.xruns());
    drop(playback);

    stop.store(true, Ordering::Relaxed);
    if let Some(t) = fault_thread {
        let _ = t.join();
    }
    let _ = ticker.join();
    if let Some(e) = write_error {
        return Err(format!("codec: {e}"));
    }

    // After the run: the WAV, the report, then the teardown.
    if let Some(path) = &args.wav {
        write_wav(path, &wav).map_err(|e| format!("cannot write '{}': {e}", path.display()))?;
    }
    let loads = mgr.lock().unwrap().loads();
    let hosts: Vec<HostReport> = slots
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            let load = loads.iter().find(|l| l.slot == id).expect("load for slot");
            let mut mine: Vec<&Fault> = faults.iter().filter(|f| f.slot == i).collect();
            mine.sort_by_key(|f| f.period.load(Ordering::Relaxed));
            let recovery_ms = mine
                .iter()
                .enumerate()
                .map(|(n, f)| {
                    let from = f.period.load(Ordering::Relaxed);
                    let to = mine.get(n + 1).map_or(u64::MAX, |g| g.period.load(Ordering::Relaxed)).min(periods as u64);
                    recovery(&ready_log, &stamps, n_slots, i, from, to)
                })
                .collect();
            HostReport {
                slot: id.0,
                plugin: args.plugins[i].display().to_string(),
                misses: engine.missed(i),
                restarts: load.restarts,
                recovery_ms,
                state: format!("{:?}", load.state),
                peak_us: load.peak_us,
                p99_us: load.p99_us,
            }
        })
        .collect();
    let warmup = (SAMPLE_RATE as usize).div_ceil(block).min(periods);
    let out = Output {
        block: args.block,
        seconds: args.seconds,
        periods,
        engine: timings.report(args.block, SAMPLE_RATE, warmup),
        xruns,
        midi: (!args.midi_in.is_empty()).then(|| MidiReport {
            received: midi_counts.received.load(Ordering::Relaxed),
            playing: midi_counts.playing.load(Ordering::Relaxed),
            dropped: midi_counts.dropped.load(Ordering::Relaxed),
        }),
        rt: rt_status,
        steps_taken,
        levels,
        volume_final: engine.volume(),
        controls,
        hosts,
    };
    let text = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    println!("{text}");
    if let Some(path) = &args.report {
        std::fs::write(path, &text).map_err(|e| format!("cannot write '{}': {e}", path.display()))?;
    }
    drop(engine);
    drop(mgr); // kills and reaps every host
    drop(_base_guard);
    Ok(exit_code)
}

/// Where the run's own base dir goes without `--base-dir`. On Linux that is
/// `/dev/shm/mpc-live-os/` (created if missing): the region files must sit on tmpfs, since the
/// audio thread writes their pages and a disk-backed page can fault and block. Elsewhere (macOS
/// for development) the temp dir.
/// Removes the `engined-<pid>` dirs of runs that ended without cleaning up (a SIGKILL from the
/// supervisor or a crash), so restarts don't pile them up in tmpfs. Anything else is left alone.
fn sweep_stale(root: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix("engined-")).and_then(|p| p.parse::<i32>().ok()) else {
            continue;
        };
        let gone = pid > 0
            && pid as u32 != std::process::id()
            && unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if gone {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn default_base_root() -> PathBuf {
    if cfg!(target_os = "linux") {
        PathBuf::from("/dev/shm/mpc-live-os")
    } else {
        std::env::temp_dir()
    }
}

/// Milliseconds from period `from` (the fault) to the first Ready block after the outage it
/// caused: the first period at or after `from` that was not Ready, then the first Ready after
/// that, before `to`. `None` if there was no outage or the host had not come back.
fn recovery(ready: &[u8], stamps: &[u64], n_slots: usize, slot: usize, from: u64, to: u64) -> Option<f64> {
    if from == u64::MAX {
        return None;
    }
    let (from, to) = (from as usize, to as usize);
    let mut q = (from..to).find(|&p| ready[p * n_slots + slot] == 0)?;
    q = (q..to).find(|&p| ready[p * n_slots + slot] != 0)?;
    Some((stamps[q] - stamps[from]) as f64 / 1e6)
}

fn write_wav(path: &Path, samples: &[f32]) -> Result<(), hound::Error> {
    let spec = hound::WavSpec { channels: 2, sample_rate: SAMPLE_RATE, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec)?;
    for s in samples {
        w.write_sample(*s)?;
    }
    w.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_removes_only_dead_engined_dirs() {
        let root = std::env::temp_dir().join(format!("engined-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // 99999999 is past any pid_max, so it is never alive.
        for d in ["engined-99999999", &format!("engined-{}", std::process::id()), "ui", "engined-x"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        sweep_stale(&root);
        assert!(!root.join("engined-99999999").exists());
        for d in [&format!("engined-{}", std::process::id())[..], "ui", "engined-x"] {
            assert!(root.join(d).exists(), "{d} was removed");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_din_press_is_a_note_on_or_a_cc_at_64_or_more() {
        assert!(din_is_press((0xB0, 0x40), [0xB0, 0x40, 0x7F]));
        assert!(din_is_press((0xB0, 0x40), [0xB0, 0x40, 64]));
        assert!(!din_is_press((0xB0, 0x40), [0xB0, 0x40, 63]), "release");
        assert!(!din_is_press((0xB0, 0x40), [0xB1, 0x40, 0x7F]), "other channel");
        assert!(!din_is_press((0xB0, 0x40), [0xB0, 0x41, 0x7F]), "other controller");
        assert!(din_is_press((0x90, 60), [0x90, 60, 1]));
        assert!(!din_is_press((0x90, 60), [0x90, 60, 0]), "velocity 0 is the release");
        assert!(!din_is_press((0x90, 60), [0x80, 60, 0]));
    }

    #[test]
    fn next_din_and_surface_script_lines_parse() {
        assert_eq!(parse_next_din("B0 40"), Ok((0xB0, 0x40)));
        assert!(parse_next_din("40 B0").is_err());
        assert!(parse_next_din("B0").is_err());
        let s = parse_script("1.0 surface F0 47 7F 01 5B 00 01 7F F7\n0.5 surface 90 36 7F 90 36 00\n2 din 90 3C 64\n").unwrap();
        let ops: Vec<ScriptOp> = s.iter().map(|l| l.op).collect();
        assert_eq!(ops, vec![
            ScriptOp::Surface(Event::Button { button: Button::Plus, down: true }),
            ScriptOp::Surface(Event::Button { button: Button::Plus, down: false }),
            ScriptOp::Surface(Event::Volume(127)),
            ScriptOp::Din([0x90, 0x3C, 0x64]),
        ]);
        assert!(parse_script("1 surface\n").is_err());
        assert!(parse_script("1 surface ZZ\n").unwrap_err().contains("line 1"));
    }

    #[test]
    fn the_private_port_sits_next_to_the_public_one() {
        assert_eq!(private_of("hw:1,0,0"), "hw:1,0,1");
    }
}
