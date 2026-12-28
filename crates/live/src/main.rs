// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! lived: the live engine. Sounds per setlist step, played from the keybed, switched by Next,
//! shaped with the Q-Links, pads and wheel, and shown on the screen through the engine socket.
//!
//! Two processes (Ours, 2026-12-10). The engine, `lived`: the render loop (real-time, its main
//! thread), one reader per MIDI input, the surface writer (heartbeat and lights), the DIN writer,
//! the host manager's ticker, and the link that serves the brain. The brain, `lived --brain`,
//! which the engine starts and starts again when it dies: the set, the sounds, the edits
//! (`brain.rs`), the screen socket and the control socket. They share the rings and meters in
//! mapped memory (`lived/shared.rs`) and speak over a socket for the rest (`live::link`). The
//! render loop never allocates, locks or waits on anything but the codec: everything reaches it
//! through rings, and a brain that is gone only means nothing new arrives.
//!
//! usage: lived [--rt] [--block 64] [--periods 3] [--alsa-out hw:0,0] [--alsa-in hw:0,0]
//!              [--midi-in DEV]... [--surface-out DEV] [--din-out DEV] [--set PATH]
//!              [--pedal-client WORD] [--sounds DIR] [--plugins DIR] [--sock PATH] [--control PATH] [--position PATH] [--vsthost PATH] [--footswitch-cc 69] [--plugin-env KEY=VALUE]...
//! Exit codes: 10 = back to the stock app (SHIFT + MENU held 2 s), 11 = safe mode (SHIFT + STOP).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use common::rt;
use engine::alsa::{Capture, MidiIn, MidiOut, Playback, UsbCapture, UsbReadError};
use engine::usbin::{Resampler, UsbIn};
use engine::usbout::UsbOut;
use engine::controls::{decode, Button, Event};
use engine::leds::{Led, Leds, Port};
use engine::midi::Parser;
use engine::next::NextGate;
use engine::pcm::to_s32_interleaved;
use engine::ring::{Fanin, Ring};
use engine::{Engine, HostManager};
use hostlink::ctl::{Req, Resp};
use hostlink::spec::{HostSpec, RtSpec};
use hostlink::{HostState, SlotId};
use live::brain::{Brain, FromRender, Hosts, Out, Paths, SlotStatus, ToRender, SLOTS};
use live::midiout::{Outs, MAX_OUT, MAX_PORTS};
use live::ports::PortTable;
use live::zone::{keybed_from, PORT_DIN, PORT_KEYS};
use rig::proto::{Cmd, ENGINE_SOCK};
use setlist::Position;
use vst2::{MidiEvent, PluginState, MAX_EVENTS};

#[path = "lived/args.rs"]
mod args;
#[path = "lived/hosts.rs"]
mod hosts;
#[path = "lived/meters.rs"]
mod meters;
#[path = "lived/threads.rs"]
mod threads;
#[path = "lived/brain_thread.rs"]
mod brain_thread;
#[path = "lived/shared.rs"]
mod shared;
#[path = "lived/engine_link.rs"]
mod engine_link;
#[path = "lived/stats.rs"]
mod stats;
use args::*;
use hosts::*;
use meters::*;
use threads::*;
use brain_thread::*;
use shared::*;
use engine_link::*;
use live::combos::EXIT_SAFE_MODE;

/// The channel the MPC's keys play on behind the decoder (`engine::controls::KEYS_CHANNEL`):
/// pads playing notes come on it too.
const KEYBED_CH: u8 = engine::controls::KEYS_CHANNEL;
const SAMPLE_RATE: u32 = 44100;
/// This model's profile (`common::device`): its control map, keys, cores and outputs.
fn profile() -> &'static common::device::Profile {
    common::device::Profile::here()
}

// Which core does what is the model's `CpuPlan`. On the Key 37 G2's RK3588S (Seen, 2026-12-13):
// the engine on 7; the instrument hosts on the other big ones (Cortex-A76, 2.4 GHz), 4-6. Cores
// 0-3 are little Cortex-A55s at 1.8 GHz: a device synth that took ~77% of a block on core 5
// took 126% on core 2 and was late nearly every block. Core 1 also runs the audio DMA's
// interrupt thread (fea10000.dma-controller, /proc/irq/34; PREEMPT_RT, FIFO 50, below the
// hosts' 75): hosts there starved it and the codec write failed within seconds. 0 stays for the
// screen, the brain and the system, 3 for MIDI and the keybed's USB. `Profile::problems` holds
// every plan to these rules.
const MIDI_PRIO: i32 = 70;
const ENGINE_PRIO: i32 = 80;
const HOST_PRIO: i32 = 75;

/// The light hosts' core: effects (FX racks, sounds' own chains, effect plugins) run beside the
/// engine, below its priority, in the time it waits for the codec; the big host cores are the
/// instruments'. Seen 2026-12-13: effect hosts took about a fifth of the host cores' time.
/// When the engine's core gets too busy (`stats::Balancer`) one moves to the plan's
/// `light_spare`, a little core nothing else real-time runs on; effects are light enough for
/// its 1.6x slower blocks.
fn light_cpus() -> (usize, usize) {
    let c = profile().cpus;
    (c.engine, c.light_spare)
}

/// The core a slot's host starts on: instruments spread across `c.hosts` (big cores 4, 5, 6),
/// and light FX hosts spread across ALL big cores (`c.engine` + `c.hosts` = 7, 4, 5, 6 on
/// RK3588S) so racks, rack tails and Own FX inserts never overflow CPU 7 alone (seen 2026-12-21
/// on Unwritten → Maniac: 82% FX + 19% render = 101% on CPU 7 while CPU 5 was 0.1% busy) nor
/// suffer the 4× slower little core CPU 2.
fn host_cpu(slot: usize, light: bool) -> usize {
    let c = profile().cpus;
    if light {
        let n = c.hosts.len() + 1;
        let k = slot % n;
        if k == 0 { c.engine } else { c.hosts[k - 1] }
    } else {
        c.hosts[slot % c.hosts.len()]
    }
}
/// The pads' Warp worker (`engine::warp`): on the plugins' big cores, below them and the audio,
/// above everything that is not real-time. It keeps about 140 ms ahead, so it can wait.
const WARP_PRIO: i32 = 20;
/// The MPC's keybed/pads stayed gone past `MIDI_REOPEN_FOR`: exit gracefully for a restart.
const EXIT_MIDI_GONE: u8 = 70;
/// Powering off, the sound fades to silence in this long.
const FADE_OUT_S: f32 = 0.3;
/// A footswitch press this long goes back a step instead of on.
const FOOTSWITCH_HOLD_S: f64 = 0.7;
/// A host control call waits this long at most (the host answers between two periods).
const CTL_TIMEOUT: Duration = Duration::from_millis(400);
/// With a screen connected, a view at least this often (the level meters).
const METER_EVERY: Duration = Duration::from_millis(80);

/// In the engine's folder: the memory it shares with the brain, and the link's socket.
const LINK_FILE: &str = "link";
const LINK_SOCK: &str = "link.sock";

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Non-zero when a background thread (e.g. `midi_thread`) asks for a graceful shutdown with this exit code.
static EXIT_REQUESTED: AtomicU8 = AtomicU8::new(0);

/// Periods the render loop has finished, and whether it has ended on purpose (a stop, an exit
/// code): what the heartbeat goes by.
static RENDERED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LEAVING: AtomicBool = AtomicBool::new(false);
/// No brain could be kept running (`brain_keeper`): the engine ends for safe mode (`final_code`).
static BRAIN_LOST: AtomicBool = AtomicBool::new(false);
/// The supervisor's hang watchdog names its heartbeat file here (`supervisor::watchdog`).
const HEARTBEAT_ENV: &str = "LIVE_HEARTBEAT";
const HEARTBEAT_EVERY: Duration = Duration::from_millis(500);

extern "C" fn on_stop_signal(_: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

type Inputs = Fanin<Event, 1024>;
type LedRing = Ring<Led, 512>;
/// Up to three bytes and how many count.
type DinRing = Ring<([u8; 3], u8), 512>;
/// Slots of the DIN ring that wheels and aftertouch leave free for notes and panics.
const DIN_RESERVE: usize = 128;
/// MIDI clock bytes to MIDI OUT, each with the CLOCK_MONOTONIC time it is due (ns).
type ClockRing = Ring<(u8, u64), 512>;
/// Pads' MIDI to a device, each message with the time it is due (`live::din::Timed`).
type TimedRing = Ring<live::din::TimedMsg, 256>;

fn main() -> ExitCode {
    // The device profile is read once, here, before any real-time thread asks for it.
    let _ = profile();
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    // `lived --brain <engine folder> <the engine's arguments>`: the brain's process, started by the engine.
    let brain_of = (argv.first().map(String::as_str) == Some("--brain") && argv.len() >= 2).then(|| {
        argv.remove(0);
        PathBuf::from(argv.remove(0))
    });
    let mut args = match parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("lived: {e}");
            return ExitCode::from(3);
        }
    };
    // The surface by name on any Gen 2 model (`common::device`): hw:SURFACE or the Key 37's hw:M37.
    for d in args.midi_in.iter_mut().chain(&mut args.surface_out).chain(&mut args.din_in).chain(&mut args.din_out) {
        *d = common::device::resolve_here(d);
    }
    common::panic::abort_unless_caught(&["brain"]);
    if let Some(base) = brain_of {
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
        return match brain_main(args, base) {
            Ok(code) => ExitCode::from(code),
            Err(e) => {
                eprintln!("lived brain: {e}");
                ExitCode::from(1)
            }
        };
    }
    // Before any thread or host starts: the hosts inherit these.
    common::plugin_env::apply();
    for (k, v) in &args.plugin_env {
        // SAFETY: no other thread yet (above).
        unsafe { std::env::set_var(k, v) };
    }
    let h = on_stop_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    unsafe {
        libc::signal(libc::SIGTERM, h);
        libc::signal(libc::SIGINT, h);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    match run(args, argv) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("lived: {e}");
            ExitCode::from(1)
        }
    }
}

fn run(args: Args, argv: Vec<String>) -> Result<u8, String> {
    let vsthost = match &args.vsthost {
        Some(p) => p.clone(),
        None => std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("vsthost"),
    };
    if !vsthost.is_file() {
        return Err(format!("no vsthost at {} (use --vsthost)", vsthost.display()));
    }
    let root = if cfg!(target_os = "linux") { PathBuf::from("/dev/shm/mpc-live-os") } else { std::env::temp_dir() };
    let base = root.join(format!("lived-{}", std::process::id()));
    sweep_stale(&root);
    std::fs::create_dir_all(&base).map_err(|e| format!("cannot create {}: {e}", base.display()))?;

    // What the brain and the render loop share (`shared.rs`); the brain is started further down.
    let sh = Shared::create(&base.join(LINK_FILE))?;
    // MAIN VOLUME: the surface can't be asked where the knob is, so start where it was last.
    let saved_volume = VolumeFile::load(&args.volume);
    let volume_start = saved_volume.unwrap_or_else(live::volume::default_start);
    let knob = &sh.knob;
    knob.store(saved_volume.unwrap_or(live::volume::NONE), Ordering::Relaxed);
    // Out of memory the kernel stops a plugin host (they start at 900), not lived.
    let _ = std::fs::write("/proc/self/oom_score_adj", "-900");
    eprintln!("lived: MAIN VOLUME starts at {volume_start}{}", if saved_volume.is_some() { " (kept)" } else { " (nothing kept)" });

    // On the Key 37 a surface that does not open ends the run (superd starts it again). On a
    // model nobody has tried, Live OS plays on without it: touch, USB and DIN keyboards still work.
    eprintln!("lived: device profile {}", profile().id);
    if let Some(note) = common::device::Profile::untested_note_here() {
        eprintln!("lived: {note}");
    }
    // Keep all non-RT background threads (`ports`, `ticker`, `link`, `brain-keeper`, `heartbeat`,
    // `lived --brain`) and `lived`'s own `mlockall()` off the audio big cores (4–7) and DMA IRQ
    // core (1). RT threads (`warp`, `usb-audio`, `midi_thread`, and the render loop below) each
    // pin themselves explicitly to their dedicated cores.
    if args.rt {
        rt::pin_many(&rt::load_cpus(profile().cpus));
    }
    fn optional<T>(r: Result<T, String>, tested: bool) -> Result<Option<T>, String> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(e) if !tested => {
                eprintln!("lived: {e} (going on without it on this model)");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
    let tested = profile().tested();
    // On the Key 37 a port may still be appearing, so it is waited for (`START_WAIT`). On another
    // model a port that is not there now is most likely never there: one try, so a missing
    // surface doesn't eat superd's startup limit (45 s) over four ports and end in safe mode.
    fn open_port<T>(dev: &str, tested: bool, open: impl Fn(&str) -> Result<T, String>) -> Result<T, String> {
        if tested { at_start(dev, open) } else { open(dev).map_err(|e| format!("{dev}: {e}")) }
    }
    let mut midi_ports: Vec<(String, MidiIn)> = Vec::new();
    for d in &args.midi_in {
        if let Some(m) = optional(open_port(d, tested, MidiIn::open), tested)? {
            midi_ports.push((d.clone(), m));
        }
    }
    let leds: &'static LedRing = &sh.leds;
    if let Some(dev) = &args.surface_out {
        let both = open_port(dev, tested, MidiOut::open).and_then(|p| Ok((p, open_port(&private_of(dev), tested, MidiOut::open)?)));
        let opened = optional(both, tested)?;
        if let Some((mut public, private)) = opened {
            for w in profile().surface.startup {
                public.send(w).map_err(|e| format!("{dev}: {e}"))?;
                std::thread::sleep(Duration::from_millis(3));
            }
            let dev = dev.clone();
            std::thread::spawn(move || surface_out_thread(dev, public, private, leds));
        }
    }
    // MIDI IN on DIN (its footswitch): every message is logged at first, so what the
    // footswitch sends can be read from the journal and given to --next-din.
    let din_in: Arc<Ring<[u8; 3], 256>> = Arc::new(Ring::new([0; 3]));
    let (mut din_in_ok, mut din_out_ok) = (false, false);
    if let Some(dev) = &args.din_in {
        match MidiIn::open(dev) {
            Ok(port) => {
                din_in_ok = true;
                let (dev, ring) = (dev.clone(), din_in.clone());
                std::thread::spawn(move || din_in_thread(dev, port, ring, sh));
            }
            Err(e) => eprintln!("lived: MIDI IN {dev}: {e} (no MIDI IN this run)"),
        }
    }
    let din_keys: Arc<DinRing> = Arc::new(Ring::new(([0; 3], 0)));
    let din_progs: &'static DinRing = &sh.progs[PORT_DIN as usize];
    let din_clock: Arc<ClockRing> = Arc::new(Ring::new((0, 0)));
    let port_timed: Vec<Arc<TimedRing>> = (0..MAX_PORTS).map(|_| Arc::new(Ring::new(([0; 3], 0, 0)))).collect();
    if let Some(dev) = &args.din_out {
        match MidiOut::open(dev) {
            Ok(o) => {
                din_out_ok = true;
                let (dev, k, p, c, t) = (dev.clone(), din_keys.clone(), din_progs, din_clock.clone(), port_timed[PORT_DIN as usize].clone());
                std::thread::spawn(move || din_thread(dev, o, k, p, c, t));
            }
            Err(e) => eprintln!("lived: MIDI OUT {dev}: {e} (no MIDI OUT this run)"),
        }
    }
    // MIDI devices by port number (`live::ports`): DIN is port 1 on the rings above, USB devices
    // get theirs as they are plugged in. The cards lived opens by its flags are not scanned.
    let port_in: Vec<Arc<Ring<[u8; 3], 256>>> = (0..MAX_PORTS).map(|p| if p == PORT_DIN as usize { din_in.clone() } else { Arc::new(Ring::new([0; 3])) }).collect();
    let port_keys: Vec<Arc<DinRing>> = (0..MAX_PORTS).map(|p| if p == PORT_DIN as usize { din_keys.clone() } else { Arc::new(Ring::new(([0; 3], 0))) }).collect();
    let port_progs: Vec<&'static DinRing> = sh.progs.iter().collect();
    let ports = Arc::new(Mutex::new(PortTable::new(din_in_ok, din_out_ok)));
    {
        let skip: Vec<u32> = args.midi_in.iter().chain(&args.surface_out).chain(&args.din_in).chain(&args.din_out).filter_map(|d| live::ports::card_of(d)).collect();
        let threads = PortThreads { table: ports.clone(), ins: port_in.clone(), keys: port_keys.clone(), progs: port_progs.clone(), timed: port_timed.clone(), alive: Arc::new(std::array::from_fn(|_| [AtomicBool::new(false), AtomicBool::new(false)])), rt: args.rt, sh };
        std::thread::Builder::new().name("ports".into()).spawn(move || ports_thread(skip, threads)).expect("ports thread");
    }
    // A USB mic or interface (`live::usbaudio`, `engine::usbin`): its own thread opens and reads
    // it, the render loop only ever pulls from the ring.
    let usb_in = Arc::new(UsbIn::new());
    let usb_status = Arc::new(Mutex::new(live::usbaudio::Status::default()));
    {
        let skip: Vec<u32> = args.alsa_in.iter().chain(&args.alsa_out).chain(&args.midi_in).chain(&args.surface_out).chain(&args.din_in).chain(&args.din_out).filter_map(|d| live::ports::card_of(d)).collect();
        let (src, status, rt_on) = (usb_in.clone(), usb_status.clone(), args.rt);
        std::thread::Builder::new().name("usb-audio".into()).spawn(move || usb_audio_thread(skip, src, status, rt_on)).expect("usb audio thread");
    }
    // The main mix out over USB to a computer (`engine::usbout`): its own thread writes the gadget.
    let usb_out = Arc::new(UsbOut::new());
    {
        let out = usb_out.clone();
        std::thread::Builder::new().name("usb-out".into()).spawn(move || usb_out_thread(out)).expect("usb out thread");
    }

    let block = args.block as usize;
    // A stall is a second of misses in a row here, not the engine's 50 ms: hosts share three
    // cores at one FIFO priority, so one host busy in a long block (a load, a first block)
    // starves the others on its core, and those were killed as "stalled" while the busy one
    // lived (9 Dec: two synth plugins on core 6, at every start). The audio misses the
    // same blocks either way; killing a starved host only costs a reload of seconds.
    let timeouts = engine::Timeouts { stall_ms: 1000, ..engine::Timeouts::default() };
    let mut mgr = HostManager::with_timeouts(&base, &vsthost, args.block, timeouts);
    if let Some(caps) = engine::cgroup::Caps::here(engine::cgroup::default_max_mb()) {
        eprintln!("lived: each plugin host capped at {} MB", caps.max_mb());
        mgr.set_caps(caps);
    }
    let mut engine = Engine::new(args.block);
    engine.set_volume_now(engine::volume::gain(volume_start));
    let mut slots = Vec::with_capacity(SLOTS);
    for _ in 0..SLOTS {
        let (id, side) = mgr.add_idle(args.block).map_err(|e| format!("cannot make a slot: {e}"))?;
        engine.attach(id, side);
        slots.push(id);
    }
    let mgr = Arc::new(Mutex::new(mgr));
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (stop, mgr, slots, ports, usb) = (stop.clone(), mgr.clone(), slots.clone(), ports.clone(), usb_status.clone());
        let block = args.block;
        std::thread::spawn(move || {
            let mut bufs = stats::StatsBufs::new(slots.len());
            let mut balancer = stats::Balancer::new(slots.len());
            let mut stats_at = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                {
                    let mut m = mgr.lock().unwrap_or_else(|e| e.into_inner());
                    let now = Instant::now();
                    m.tick(now);
                    publish(&m, &slots, sh);
                    if now >= stats_at {
                        stats::publish(&m, &slots, block, sh, &mut bufs);
                        // Hosts without a core (no real-time) are left alone.
                        balancer.tick(&mut m, &slots, sh, profile().cpus.hosts, light_cpus(), now);
                        stats_at = now + stats::STATS_EVERY;
                    }
                }
                // The brain asks for these again when their count moves.
                sh.ports_gen.store(ports.lock().unwrap_or_else(|e| e.into_inner()).gen, Ordering::Relaxed);
                sh.usb_gen.store(usb.lock().unwrap_or_else(|e| e.into_inner()).gen, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };

    // The brain: its own process (`lived --brain`), kept running by the keeper and served by the
    // link. It stops first, while the audio still runs: the hosts answer its last state requests
    // between periods.
    let (to_render, from_render, meters) = (&sh.to_render, &sh.from_render, &sh.meters);
    let sock = base.join(LINK_SOCK);
    let listener = UnixListener::bind(&sock).map_err(|e| format!("{}: {e}", sock.display()))?;
    {
        let link = Link::new(mgr.clone(), slots.clone(), args.block, args.rt, sh, ports.clone(), usb_status.clone());
        std::thread::Builder::new().name("link".into()).spawn(move || link.run(listener)).expect("link thread");
    }
    let brain_done = Arc::new(AtomicBool::new(false));
    let brain_pid = Arc::new(AtomicU32::new(0));
    {
        let (base, done, pid) = (base.clone(), brain_done.clone(), brain_pid.clone());
        std::thread::Builder::new().name("brain-keeper".into()).spawn(move || brain_keeper(argv, base, sh, done, pid)).expect("brain keeper thread");
    }

    // Everything the loop touches is allocated here.
    let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut s32 = vec![0i32; block * 2];
    let mut usb_strips = [live::brain::USB_NONE; engine::usbout::PAIRS];
    let (mut rev_l, mut rev_r, mut dly_l, mut dly_r) = (vec![0f32; block], vec![0f32; block], vec![0f32; block], vec![0f32; block]);
    let mut cap = vec![0i32; block * 2];
    let (mut dry_l, mut dry_r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut inputs = Inputs::new(Event::Wheel(0));
    let mut gate = NextGate::new();
    let hold = (FOOTSWITCH_HOLD_S * SAMPLE_RATE as f64) as u64;
    let mut footswitch = live::footswitch::Footswitch::new(args.footswitch_cc, hold);
    let mut din_switch = args.next_din.map(|(st, d1)| live::footswitch::Footswitch::message(st, d1, hold));
    let mut router = engine::keys::Router::live();
    // MIDI IN's notes (an external keyboard) keep their own held notes and pedal: they play
    // only the sounds set to their channel (Zones::apply_from).
    // One per input port (index 0, the MPC's keys, is `router`): a note-off from one device never
    // ends another's note.
    let mut ext_routers: Vec<engine::keys::Router> = (0..MAX_PORTS).map(|_| engine::keys::Router::live()).collect();
    // What each port's MIDI is for (`ToRender::PortRoles`), until the brain says.
    let mut roles: [PortRole; MAX_PORTS] = std::array::from_fn(|p| PortRole { clock: p == PORT_DIN as usize, controller: p > PORT_DIN as usize, ..PortRole::default() });
    // MIDI out layers: where each sends, and the devices' rings (`live::midiout`).
    // The slots on the current step, as the arps last heard (`ToRender::Current`).
    let mut arp_current: u64 = 0;
    let mut mo = OutPorts { outs: Outs::default(), keys: port_keys.clone(), timed: port_timed.clone(), meters, arps: live::arp::Arps::new(SLOTS + MAX_OUT) };
    let mut keybed = live::zone::KeybedShift::default();
    // The keys held now, for the screen's keyboards (`Meters::keys`).
    let mut keys_down = live::zone::KeysDown::default();
    // The keybed standing in for the aux keyboard (`ToRender::KeybedAs`).
    let mut keybed_as: Option<(u8, u8)> = None;
    let mut zones = live::zone::Zones::new(SLOTS + MAX_OUT);
    // MIDI clock to MIDI OUT, counted in this loop's samples (live::clock).
    let mut clock = live::clock::MidiClock::new(SAMPLE_RATE);
    // The song transport the arps lock to in a Grid song (`live::transport`).
    let mut transport = live::transport::Transport::new(SAMPLE_RATE);
    let (mut dec_sum, mut dec_n, mut dec_count) = ((0.0f32, 0.0f32), 0usize, 0u64);
    let mut transport_grid = false;
    // The sequencer's parts (`live::parts`), on the transport; the MIDI clock waits for bar 1
    // after a count-in.
    let mut player = live::parts::Player::new();
    let mut clock_at_downbeat = false;
    let mut parts_told = 0u32;
    let mut anchor = live::clock::Anchor::new(SAMPLE_RATE, block);
    let mut line_gain = 1.0f32;
    // The line in to the mix too, or only to the sounds that take it (a vocoder's voice).
    let mut line_direct = true;
    let (mut line_l, mut line_r) = (vec![0.0f32; block], vec![0.0f32; block]);
    // The USB input at our rate (the brain gives it to the sounds that take it, `USB_IN_BUS`).
    let mut usb_rs = Resampler::new(SAMPLE_RATE);
    let (mut usb_l, mut usb_r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut limiter = engine::limiter::Limiter::new(SAMPLE_RATE as f32);
    let mut boost = engine::volume::Boost::new();
    // Level match: the song's level, and the meter just before it (`engine::loudness`).
    let mut song_level = engine::volume::SongLevel::new();
    let mut loud = engine::loudness::HopMeter::new(SAMPLE_RATE as f32);
    let mut loud_lost = false;
    let mut eq = engine::eq::Eq::new(SAMPLE_RATE as f32);
    let mut mono = engine::eq::Mono::new(SAMPLE_RATE as f32);
    // The FX units, their returns (gains) and the buffers their wet sound is built in.
    let mut reverb = engine::reverb::Reverb::new(SAMPLE_RATE as f32);
    let mut delay = engine::delay::Delay::new(SAMPLE_RATE as f32);
    let (mut reverb_gain, mut delay_gain) = (0.0f32, 0.0f32);
    // A step's reverb and delay ringing out with the notes held over a change (`ToRender::FxTail`):
    // the units as they were, their returns, and the buses the held sounds send to them on.
    let mut reverb_tail = engine::reverb::Reverb::new(SAMPLE_RATE as f32);
    let mut delay_tail = engine::delay::Delay::new(SAMPLE_RATE as f32);
    let (mut reverb_tail_gain, mut delay_tail_gain) = (0.0f32, 0.0f32);
    let (mut reverb_tail_bus, mut delay_tail_bus): (Option<usize>, Option<usize>) = (None, None);
    let (mut tail_in_l, mut tail_in_r) = (vec![0.0f32; block], vec![0.0f32; block]);
    // The units swapped in take the new step's settings with nothing of an older tail in them.
    let mut fx_fresh = false;
    // The tail units going off: their returns fade over a few blocks, no click.
    let mut tail_off = false;
    let (mut shift, mut menu, mut stop_btn) = (false, false, false);
    let mut combos = live::combos::Combos::new(SAMPLE_RATE);
    let mut exit_code = 0u8;
    // The sampler and what the pads do (`docs/samples.md`); the playhead last told the brain.
    let mut sampler = engine::sampler::Sampler::new();
    // Warp loops: stretched ahead on their own thread, only copied here.
    let warp = Arc::new(engine::warp::Lanes::new());
    sampler.set_warp(warp.clone());
    {
        let (lanes, rt_on) = (warp.clone(), args.rt);
        std::thread::Builder::new()
            .name("warp".into())
            .spawn(move || {
                if rt_on {
                    rt::helper("lived warp", profile().cpus.hosts, WARP_PRIO);
                }
                let mut w = engine::warp::Worker::new(lanes, SAMPLE_RATE as f32);
                loop {
                    w.step();
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
            })
            .expect("warp thread");
    }
    let mut pad_router = live::pads::PadRouter::default();
    let mut playhead_told: Option<u64> = None;
    let mut takeover = live::volume::Takeover::new(volume_start);
    let mut volume_told = false;
    let mut held_told = 0u64;
    let _ = MAX_EVENTS;
    leds.push(Led::Button { button: Button::Erase, value: 3 });
    leds.push(Led::Button { button: Button::Plus, value: 3 });

    // Spawn the watchdog heartbeat BEFORE `rt::setup` so it stays at normal SCHED_OTHER priority
    // on the housekeeping cores instead of inheriting SCHED_FIFO 80 on the engine's audio core.
    if let Some(path) = std::env::var_os(HEARTBEAT_ENV).filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        eprintln!("lived: heartbeat in {}", path.display());
        let _ = std::thread::Builder::new().name("heartbeat".into()).spawn(move || heartbeat_thread(path));
    }
    let rt_status = args.rt.then(|| {
        let st = rt::setup("lived", Some(profile().cpus.engine), ENGINE_PRIO);
        rt::flush_to_zero();
        st
    });
    if let Some(st) = &rt_status {
        eprintln!("lived: real-time {}", if st.all() { "on" } else { "partly on" });
    }
    let mut capture = match &args.alsa_in {
        None => None,
        Some(dev) => match Capture::open(dev, block, args.periods, args.line_channels) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("lived: line in {dev}: {e} (no line in this run)");
                None
            }
        },
    };
    let mut playback = match &args.alsa_out {
        None => None,
        Some(dev) => {
            let mut p = Playback::open(dev, block, args.periods)?;
            p.set_main(profile().audio.main_out as usize);
            Some(p)
        }
    };
    for (dev, port) in midi_ports {
        let (ring, rt_on) = (inputs.producer(), args.rt);
        let unmapped = if tested { 0 } else { 500 };
        std::thread::spawn(move || midi_thread(dev, port, ring, rt_on, unmapped));
    }
    eprintln!("lived: running, {SLOTS} slots, block {block}");
    let period = Duration::from_secs_f64(block as f64 / SAMPLE_RATE as f64);
    let mut next = Instant::now();
    let mut p = 0u64;
    let mut write_error = None;
    // Stopping: the wait for the brain's save (`SaveWait`), and why it ended if it did.
    let mut save_wait: Option<SaveWait> = None;
    let mut save_end: Option<SaveEnd> = None;
    let (mut fade, fade_step) = (1.0f32, 1.0 / (FADE_OUT_S * SAMPLE_RATE as f32));
    loop {
        let req_exit = EXIT_REQUESTED.load(Ordering::Relaxed);
        if exit_code == 0 && req_exit != 0 {
            exit_code = req_exit;
        }
        if STOP_REQUESTED.load(Ordering::Relaxed) || exit_code != 0 || BRAIN_LOST.load(Ordering::Relaxed) {
            match save_wait.as_mut() {
                None => {
                    sh.brain_stop.store(true, Ordering::Relaxed);
                    save_wait = Some(SaveWait::new(sh.brain_beat.load(Ordering::Relaxed), Instant::now()));
                    clock.stop(); // the instrument on DIN hears Stop in one of the last periods
                }
                Some(_) if brain_done.load(Ordering::Relaxed) => break,
                Some(w) => {
                    save_end = w.over(sh.brain_beat.load(Ordering::Relaxed), Instant::now());
                    if save_end.is_some() {
                        break;
                    }
                }
            }
        }
        if playback.is_none() {
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
            next += period;
            if Instant::now() > next + period * 4 {
                next = Instant::now();
            }
        }
        let frame = p * block as u64;
        // Panic, the same for the screen's PANIC and STOP (through the brain) and for ERASE (taken
        // here, so it works with a slow or dead brain): samples, clock, the song's parts, every
        // arp, then every sound and MIDI out.
        macro_rules! panic_now {
            () => {{
                sampler.stop_all();
                clock.stop();
                clock_at_downbeat = false;
                player.release_all(&mut |i, off, m| part_out(&mut engine, &slots, &mut mo, i as usize, off, m));
                player.panic();
                for i in 0..mo.arps.len() {
                    let OutPorts { outs, keys, meters, arps, .. } = &mut mo;
                    if let Some(a) = arps.get_mut(i) {
                        a.panic(&mut |off, m| deliver(&mut engine, &slots, outs, keys, meters, i, off, m));
                    }
                }
                panic_all(&mut engine, &slots, &mut zones, &mut mo, &mut router, &mut ext_routers);
                if keys_down.clear() {
                    store_keys(&meters.keys, keys_down.bits());
                }
            }};
        }
        // The sample pads keep the song's time: they wait for their beat or bar on the transport.
        macro_rules! pads_clock {
            () => {
                warp.tick(frame, transport.beat(), transport.samples_per_beat(), transport.running());
                sampler.set_clock(engine::sampler::Clock {
                    beat: transport.beat(),
                    spb: transport.samples_per_beat(),
                    bar_beats: transport.bar_beats(),
                    running: transport.running(),
                    free: !transport_grid && !player.playing(),
                })
            };
        }
        // What the pads asked for: MIDI to a device, the song's next step, or bar 1 now.
        macro_rules! pads_events {
            ($block_ns:expr) => {{
                let mut bar1 = None;
                sampler.events(|e| match e {
                    engine::sampler::Event::Midi { port, msg, len, frame } => {
                        // At its frame, a period later as the clock's bytes (`Anchor::deadline`),
                        // so it lines up with the pads' audio.
                        if let Some(r) = mo.timed.get(port as usize) {
                            r.push((msg, len, anchor.deadline($block_ns, frame as usize)));
                        }
                        if let Some(t) = meters.port_tx.get(port as usize) {
                            t.store(true, Ordering::Relaxed);
                        }
                    }
                    engine::sampler::Event::NextStep => {
                        from_render.push(FromRender::Next);
                    }
                    engine::sampler::Event::Bar1 { lead } => bar1 = Some(lead),
                });
                if let Some(lead) = bar1 {
                    transport.restart_ahead(lead as f64 / transport.samples_per_beat());
                    pads_clock!();
                }
            }};
        }
        pads_clock!();
        while let Some(c) = to_render.pop() {
            match c {
                ToRender::Current(mask) => {
                    // A latched arp lets go when its sound leaves the step (and latches again
                    // when it comes back): seen 13 Dec, Bad Name's arp ran on into later songs.
                    for i in 0..mo.arps.len().min(64) {
                        let (was, is) = (arp_current & (1 << i) != 0, mask & (1 << i) != 0);
                        if let Some(a) = mo.arps.get_mut(i) {
                            if was && !is {
                                a.leave();
                            } else if is && !was {
                                a.enter();
                            }
                        }
                    }
                    arp_current = mask;
                    let from = keybed_from([0x80, 0, 0], keybed_as).0;
                    router.set_current(mask, &mut |i, d| send_from(&mut engine, &slots, &mut zones, &mut mo, i, d, from));
                    for (p, r) in ext_routers.iter_mut().enumerate().skip(1) {
                        let from = roles[p].port(p);
                        r.set_current(mask, &mut |i, d| send_from(&mut engine, &slots, &mut zones, &mut mo, i, d, from));
                    }
                }
                ToRender::Zone { slot, zone } => {
                    let i = slot as usize;
                    zones.set_releasing(i, zone, &mut |d| {
                        let OutPorts { outs, keys, meters, arps, .. } = &mut mo;
                        if zone_release_to_arp(d, arps.get_mut(i)) {
                            return;
                        }
                        deliver(&mut engine, &slots, outs, keys, meters, i, 0, d);
                    });
                }
                ToRender::UsbStrips(s) => usb_strips = s,
                ToRender::PortRoles { port, keys, pedals, controller, clock, shape, mapped } => {
                    if let Some(r) = roles.get_mut(port as usize) {
                        if r.keys != keys || r.pedals != pedals || r.shape.transpose != shape.transpose {
                            // Notes held on the old way end before the device changes its job.
                            let p = port as usize;
                            panic_router(&mut engine, &slots, &mut zones, &mut mo, &mut ext_routers[p]);
                            if keys_down.clear() {
                                store_keys(&meters.keys, keys_down.bits());
                            }
                        }
                        *r = PortRole { keys, pedals, controller, clock, shape, mapped };
                    }
                }
                ToRender::Gain { slot, gain } => engine.set_slot_gain(slot as usize, gain),
                ToRender::Trim { slot, gain } => engine.set_slot_trim(slot as usize, gain),
                ToRender::Silence { slot } => {
                    let i = slot as usize;
                    router.forget_slot(i);
                    for r in ext_routers.iter_mut() {
                        r.forget_slot(i);
                    }
                    silence(&mut engine, &slots, &mut zones, &mut mo, i);
                }
                ToRender::Out { k, target } => {
                    let (outs, keys) = (&mut mo.outs, &mo.keys);
                    if outs.set(k as usize, target, &mut |p, m, n| push_to(keys, p, m, n)) {
                        zones.forget(SLOTS + k as usize);
                    }
                }
                ToRender::LineGain(g) => line_gain = g,
                ToRender::LineDirect(on) => line_direct = on,
                ToRender::Limiter(on) => limiter.on = on,
                ToRender::Boost(db) => boost.set_db(db),
                ToRender::SongLevel(db) => song_level.set_db(db),
                ToRender::Eq(db) => eq.set(db),
                ToRender::Hpf(hz) => eq.set_hpf(hz),
                ToRender::Mono(m) => mono.set(m),
                ToRender::Fx { reverb_gain: rg, reverb_decay, delay_gain: dg, delay_ms, delay_feedback } => {
                    reverb.set(reverb_decay);
                    delay.set(delay_ms, delay_feedback);
                    (reverb_gain, delay_gain) = (rg, dg);
                    if std::mem::take(&mut fx_fresh) {
                        delay.snap();
                    }
                }
                ToRender::FxTail { swap, reverb_bus, delay_bus } => {
                    if swap {
                        // The units playing ring out as they are; the spare ones take the step.
                        std::mem::swap(&mut reverb, &mut reverb_tail);
                        std::mem::swap(&mut delay, &mut delay_tail);
                        (reverb_tail_gain, delay_tail_gain) = (reverb_gain, delay_gain);
                        // Nothing of an older tail in the units the step takes (also if the
                        // `Fx` after is lost); their delay time snaps when it comes.
                        reverb.clear();
                        delay.clear();
                        fx_fresh = true;
                        tail_off = false;
                    } else if reverb_bus.is_none() && delay_bus.is_none() {
                        tail_off = true; // rung out: off
                    }
                    (reverb_tail_bus, delay_tail_bus) = (reverb_bus.map(usize::from), delay_bus.map(usize::from));
                }
                ToRender::Sends { slot, sends } => {
                    for (bus, g) in sends.into_iter().enumerate() {
                        engine.set_slot_send(slot as usize, bus, g);
                    }
                }
                ToRender::MoveSend { slot, from, to } => engine.move_slot_send(slot as usize, from as usize, to as usize),
                ToRender::Input { slot, bus } => engine.set_slot_input(slot as usize, bus.map(usize::from)),
                ToRender::Keys(m) => router.route(m, &mut |i, d| send(&mut engine, &slots, &mut zones, &mut mo, i, d)),
                ToRender::Clock { bpm, start: true } => clock.start(bpm),
                ToRender::Clock { bpm, start: false } => clock.set_tempo(bpm),
                ToRender::ClockStop => clock.stop(),
                ToRender::Arp { slot, arp } => {
                    let OutPorts { outs, keys, meters, arps, .. } = &mut mo;
                    arps.set(slot as usize, arp, &mut |off, m| deliver(&mut engine, &slots, outs, keys, meters, slot as usize, off, m));
                }
                ToRender::Transport { bpm, beats, unit, swing, grid, start } => {
                    transport.set_tempo(bpm);
                    transport.set_meter(beats, unit);
                    transport.set_swing(swing);
                    transport_grid = grid;
                    if start {
                        transport.restart();
                    }
                }
                ToRender::TransportStop => transport.stop(),
                ToRender::TransportNudge { beats } => transport.nudge(beats),
                ToRender::Parts { addr, transpose } => {
                    // SAFETY: the brain sent this address from `parts::to_addr`, once.
                    let data = (addr != 0).then(|| unsafe { live::parts::from_addr(addr) });
                    if data.is_none() {
                        player.release_all(&mut |i, off, m| part_out(&mut engine, &slots, &mut mo, i as usize, off, m));
                    }
                    if let Some(old) = player.set_data(data, transpose) {
                        from_render.push(FromRender::RetireParts(live::parts::to_addr(old)));
                    }
                }
                ToRender::PartSlots(s) => player.set_slots(s),
                ToRender::PartsCue(c) => player.cue(c, transport.beat(), transport.bar_beats()),
                ToRender::PartsPlay { clips, count_in } => {
                    player.release_all(&mut |i, off, m| part_out(&mut engine, &slots, &mut mo, i as usize, off, m));
                    transport.start(count_in);
                    // The drummer's click (MIDI clock out) starts over with bar 1.
                    if clock.running() {
                        if count_in == 0 {
                            clock.start(transport.bpm());
                        } else {
                            clock.stop();
                            clock_at_downbeat = true;
                        }
                    }
                    player.play(clips, 0.0);
                }
                ToRender::PartsStop { now } => {
                    if now {
                        player.release_all(&mut |i, off, m| part_out(&mut engine, &slots, &mut mo, i as usize, off, m));
                        clock_at_downbeat = false;
                    }
                    player.stop(now, transport.beat(), transport.bar_beats());
                }
                ToRender::PartsFill(on) => player.set_fill(on, transport.beat()),
                ToRender::PartsVamp(on) => player.set_vamp(on, transport.beat(), transport.bar_beats()),
                ToRender::PartMute { part, mute } => player.set_mute(part as usize, mute, transport.beat(), transport.bar_beats(), false),
                ToRender::KeybedOctave(k) => keybed.set(k),
                ToRender::KeybedAs(to) => {
                    if to != keybed_as {
                        // Notes held on the old way end before the keys change sides.
                        panic_router(&mut engine, &slots, &mut zones, &mut mo, &mut router);
                        if keys_down.clear() {
                            store_keys(&meters.keys, keys_down.bits());
                        }
                        keybed_as = to;
                    }
                }
                ToRender::Kit(addr) => {
                    // SAFETY: the brain sent this address from `kit_to_addr`, once.
                    let kit = unsafe { live::pads::kit_from_addr(addr) };
                    if let Some(old) = sampler.swap(kit) {
                        from_render.push(FromRender::Retire(live::pads::kit_to_addr(old)));
                    }
                }
                ToRender::Pads(code) => pad_router.role = live::pads::PadRole::from_code(code),
                ToRender::PadLayout(l) => pad_router.layout = l,
                ToRender::PadHit { pad, velocity } => sampler.hit(pad as usize, velocity),
                ToRender::Exit(code) => {
                    if exit_code == 0 {
                        exit_code = code;
                    }
                }
                ToRender::Panic => panic_now!(),
            }
        }
        // The setting may have changed since the last block (the brain writes it).
        footswitch.set_reversed(sh.footswitch_reversed.load(Ordering::Relaxed));
        pads_clock!();
        // A message on the MPC keys' path (the keybed after its octave move, or a pad playing
        // notes): the keys-down meter, the layers, learning a split, the brain's controls.
        macro_rules! keys_play {
            ($m:expr) => {{
                let m: [u8; 3] = $m;
                if keys_down.note(m) {
                    store_keys(&meters.keys, keys_down.bits());
                }
                // Standing in for the aux keyboard, they come as it (`ToRender::KeybedAs`).
                let (from, d) = keybed_from(m, keybed_as);
                router.route(d, &mut |i, d| send_from(&mut engine, &slots, &mut zones, &mut mo, i, d, from));
                let kind = m[0] & 0xF0;
                if kind == 0x90 && m[2] > 0 {
                    from_render.push_leaving(FromRender::Key(m[1]), FLOOD_RESERVE);
                }
                if (kind == 0xB0 && m[1] == 1) || kind == 0xD0 {
                    from_render.push_leaving(FromRender::Control(m), FLOOD_RESERVE);
                }
            }};
        }
        while let Some(e) = inputs.pop() {
            match e {
                Event::Keys(m) if footswitch.is_mine(m) => match footswitch.on_msg(m, frame) {
                    Some(live::footswitch::Action::Next) if gate.press(frame) => {
                        from_render.push(FromRender::Next);
                    }
                    _ => {}
                },
                Event::Keys(m) => {
                    // The keybed's octave move first: zones, learning and MIDI OUT see the note
                    // it plays now.
                    let Some(m) = keybed.apply(m) else { continue };
                    keys_play!(m);
                }
                Event::Button { button, down } => {
                    if let (true, Some(b)) = (down, [Button::BankA, Button::BankB, Button::BankC, Button::BankD].iter().position(|&x| x == button)) {
                        pad_router.bank_button(b as u8);
                    }
                    match button {
                        Button::Shift => {
                            shift = down;
                            pad_router.shift = down;
                        }
                        Button::Menu => menu = down,
                        Button::Stop => stop_btn = down,
                        _ => {}
                    }
                    use live::footswitch::ButtonRoute;
                    match live::footswitch::button_route(button, down, shift) {
                        ButtonRoute::Next => {
                            if gate.press(frame) {
                                from_render.push(FromRender::Next);
                            }
                        }
                        // SHIFT + plus: the brain makes it "next song", as SHIFT + minus.
                        ButtonRoute::ForwardGated => {
                            if gate.press(frame) {
                                from_render.push(FromRender::Button { button, down });
                            }
                        }
                        // ERASE: everything the screen's PANIC silences, here and at once; the
                        // brain is told so it does its own part (it sends no Panic back).
                        ButtonRoute::Panic => {
                            panic_now!();
                            from_render.push(FromRender::Button { button, down });
                        }
                        ButtonRoute::Forward => {
                            from_render.push(FromRender::Button { button, down });
                        }
                    }
                }
                Event::Volume(v) => match apply_volume_event(&mut takeover, knob, v) {
                    live::volume::Report::Set(x) => {
                        engine.set_volume(engine::volume::gain(x));
                        if volume_told {
                            volume_told = false;
                            from_render.push(FromRender::VolumeWaiting(None));
                        }
                    }
                    live::volume::Report::Waiting(at) => {
                        if !volume_told {
                            volume_told = true;
                            from_render.push(FromRender::VolumeWaiting(Some(at)));
                        }
                    }
                },
                Event::Pad { pad, velocity } => match pad_router.pad(pad, velocity) {
                    live::pads::PadAction::Play { pad, velocity } => {
                        sampler.hit(pad, velocity);
                        if velocity > 0 {
                            from_render.push_leaving(FromRender::SamplePad(pad as u8), FLOOD_RESERVE);
                        }
                    }
                    live::pads::PadAction::Forward { pad, velocity } => {
                        from_render.push(FromRender::Pad { pad, velocity });
                    }
                    live::pads::PadAction::Tap { pad, velocity } => {
                        from_render.push(FromRender::Tap { pad, velocity, at: sampler.preview_pos() });
                    }
                    // Pads playing notes: on the keys' path as the keybed's channel (no octave
                    // move: the banks are the pads' octaves, as in MPC OS).
                    live::pads::PadAction::Notes { pad, notes, velocity } => {
                        for &note in notes.as_slice() {
                            keys_play!([0x90 | KEYBED_CH, note, velocity]);
                        }
                        // A press may wait for room; a release may not, or its light stays on.
                        if velocity > 0 {
                            from_render.push_leaving(FromRender::NotePad { pad, down: true }, FLOOD_RESERVE);
                        } else {
                            from_render.push(FromRender::NotePad { pad, down: false });
                        }
                    }
                    live::pads::PadAction::Silent => {}
                },
                // A pad's pressure: polyphonic aftertouch on its note, as MPC OS's pads send.
                Event::PadPressure { pad, value } => {
                    if let Some(notes) = pad_router.pressure(pad) {
                        for &note in notes.as_slice() {
                            keys_play!([0xA0 | KEYBED_CH, note, value]);
                        }
                    }
                }
                Event::Knob { knob, delta } => {
                    from_render.push_leaving(FromRender::Knob { knob, delta }, FLOOD_RESERVE);
                }
                Event::KnobTouch { knob, down } => {
                    from_render.push_leaving(FromRender::KnobTouch { knob, down }, FLOOD_RESERVE);
                }
                Event::Wheel(d) => {
                    from_render.push_leaving(FromRender::Wheel(d), FLOOD_RESERVE);
                }
            }
        }
        while let Some(m) = din_in.pop() {
            let role = roles[PORT_DIN as usize];
            meters.port_rx[PORT_DIN as usize].store(packed(m), Ordering::Relaxed);
            if is_program(m) {
                from_render.push(FromRender::PortProgram { port: PORT_DIN, msg: m });
            }
            if !role.pedals && matches!(m[0] & 0xF0, 0x80 | 0x90 | 0xA0 | 0xB0 | 0xD0 | 0xE0) {
                if let Some(s) = role.shape.apply(m) {
                    let from = role.port(PORT_DIN as usize);
                    ext_routers[PORT_DIN as usize].route(s, &mut |i, d| send_from(&mut engine, &slots, &mut zones, &mut mo, i, d, from));
                    if keys_down.note(s) {
                        store_keys(&meters.keys, keys_down.bits());
                    }
                    if role.keys && s[0] & 0xF0 == 0x90 && s[2] > 0 {
                        from_render.push_leaving(FromRender::Key(s[1]), FLOOD_RESERVE); // learning a split
                    }
                }
            }
            if let Some(f) = din_switch.as_mut().filter(|f| f.is_mine(m)) {
                if f.on_msg(m, frame) == Some(live::footswitch::Action::Next) && gate.press(frame) {
                    from_render.push(FromRender::Next);
                }
            } else if matches!(m[0] & 0xF0, 0x80 | 0x90 | 0xB0 | 0xC0) {
                from_render.push(FromRender::MidiIn(m)); // pedals, and learning an instrument's knobs
            }
        }
        // USB devices: their notes to the layers that listen to them, their controllers to the
        // brain too (for morphs and learning).
        for (p, ring) in port_in.iter().enumerate().skip(PORT_DIN as usize + 1) {
            while let Some(m) = ring.pop() {
                let kind = m[0] & 0xF0;
                let role = roles[p];
                meters.port_rx[p].store(packed(m), Ordering::Relaxed);
                if is_program(m) {
                    from_render.push(FromRender::PortProgram { port: p as u8, msg: m });
                }
                // Learned controls see the message as the device sent it.
                let mapped = role.mapped && matches!(kind, 0x80 | 0x90 | 0xB0);
                if role.pedals {
                    // A pedal box: its presses are pedal actions (learned like MIDI IN's), never notes.
                    if mapped {
                        from_render.push_leaving(FromRender::PortCc { port: p as u8, msg: m }, FLOOD_RESERVE);
                    } else if matches!(kind, 0x80 | 0x90 | 0xB0 | 0xC0) {
                        from_render.push_leaving(FromRender::MidiIn(m), FLOOD_RESERVE);
                    }
                    continue;
                }
                if matches!(kind, 0x80 | 0x90 | 0xA0 | 0xB0 | 0xD0 | 0xE0) {
                    if let Some(s) = role.shape.apply(m) {
                        let from = role.port(p);
                        ext_routers[p].route(s, &mut |i, d| send_from(&mut engine, &slots, &mut zones, &mut mo, i, d, from));
                        if keys_down.note(s) {
                            store_keys(&meters.keys, keys_down.bits());
                        }
                        if role.keys && s[0] & 0xF0 == 0x90 && s[2] > 0 {
                            from_render.push_leaving(FromRender::Key(s[1]), FLOOD_RESERVE); // learning a split
                        }
                    }
                }
                if mapped || ((role.controller || role.keys) && matches!(kind, 0xB0 | 0xD0)) {
                    from_render.push_leaving(FromRender::PortCc { port: p as u8, msg: m }, FLOOD_RESERVE);
                }
            }
        }
        let held = [Some(&mut footswitch), din_switch.as_mut()].into_iter().flatten().any(|f| f.poll(frame) == Some(live::footswitch::Action::Prev));
        if held {
            from_render.push(FromRender::Prev);
        }
        if let Some(c) = combos.poll(frame, shift, menu, stop_btn) {
            exit_code = c;
        }
        let busy = Instant::now();
        let block_ns = anchor.block(rt::now_ns());
        if clock_at_downbeat && transport.running() && transport.beat() >= 0.0 {
            clock_at_downbeat = false;
            clock.start(transport.bpm());
        }
        clock.render(block, &mut |off, b| {
            // Start, continue and stop only to the devices that follow them.
            let transport = matches!(b, 0xFA | 0xFB | 0xFC);
            let din = roles[PORT_DIN as usize];
            if din.clock && (din.shape.transport || !transport) {
                din_clock.push((b, anchor.deadline(block_ns, off)));
            }
            // USB devices get it as it comes (their threads poll each millisecond).
            for (p, r) in roles.iter().enumerate().skip(PORT_DIN as usize + 1) {
                if r.clock && (r.shape.transport || !transport) {
                    push_to(&mo.keys, p as u8, [b, 0, 0], 1);
                }
            }
        });
        // The line in, read before the render so the sounds that take it hear this period's.
        let mut line_peak = None;
        if let Some(c) = capture.as_mut() {
            c.read(&mut cap);
            let mut peak = 0.0f32;
            for f in 0..block {
                let (a, b) = (cap[2 * f] as f32 / 2_147_483_648.0, cap[2 * f + 1] as f32 / 2_147_483_648.0);
                peak = peak.max(a.abs()).max(b.abs());
                line_l[f] = a;
                line_r[f] = b;
            }
            engine.set_line_in(&line_l, &line_r);
            line_peak = Some(peak);
            // Tempo following: one frame in DECIMATE (their mean) to the brain, with where the
            // transport stands at the newest.
            if meters.listen.load(Ordering::Relaxed) {
                for f in 0..block {
                    dec_sum.0 += line_l[f];
                    dec_sum.1 += line_r[f];
                    dec_n += 1;
                    if dec_n == live::beat::DECIMATE {
                        let k = 1.0 / live::beat::DECIMATE as f32;
                        // Left only with room for its right, so the pairs never come apart.
                        if meters.line_dec.push_leaving(dec_sum.0 * k, 1) {
                            meters.line_dec.push(dec_sum.1 * k);
                            dec_count += 1;
                        }
                        dec_sum = (0.0, 0.0);
                        dec_n = 0;
                    }
                }
                let at = if transport.running() { transport.beat() + block as f64 / transport.samples_per_beat() } else { f64::NAN };
                meters.dec_beat.store(at.to_bits(), Ordering::Relaxed);
                meters.dec_count.store(dec_count, Ordering::Relaxed);
            }
        }
        // The USB input, pulled every period so its ring never piles up (silence without one).
        if usb_rs.pull(&usb_in, &mut usb_l, &mut usb_r) {
            let peak = (0..block).fold(0f32, |m, f| m.max(usb_l[f].abs()).max(usb_r[f].abs()));
            Meters::hold(&meters.usb, peak);
        }
        engine.set_usb_in(&usb_l, &usb_r);
        pads_events!(block_ns);
        // The sequencer's notes for this period, each at its sample (into a slot's arp when it
        // has one), then the arps', then the transport moves on.
        let (beat, spb, running) = (transport.beat(), transport.samples_per_beat(), transport.running());
        player.render(block, beat, spb, running, &mut |i, off, m| part_out(&mut engine, &slots, &mut mo, i as usize, off, m));
        if p % 8 == 0 {
            for (k, a) in meters.parts.iter().enumerate() {
                a.store(player.report(k, beat).pack(), Ordering::Relaxed);
            }
            let told = player.playing() as u32 | (running as u32) << 1;
            if told != parts_told || player.playing() {
                parts_told = told;
                meters.beat.store(beat.to_bits(), Ordering::Relaxed);
                meters.seq.store(told, Ordering::Relaxed);
            }
        }
        let arp_clock = live::arp::Clock {
            sr: SAMPLE_RATE as f64,
            bpm: transport.bpm(),
            grid: if transport_grid { transport.grid() } else { None },
            bar_beats: transport.bar_beats(),
            song_swing: transport.swing(),
        };
        for i in 0..mo.arps.len() {
            let OutPorts { outs, keys, meters, arps, .. } = &mut mo;
            if let Some(a) = arps.get_mut(i) {
                a.render(block, &arp_clock, &mut |off, m| deliver(&mut engine, &slots, outs, keys, meters, i, off, m));
            }
        }
        transport.advance(block);
        engine.render(&mut l, &mut r);
        // The sample pads, at the master volume, with their sends to the reverb and the delay.
        let master = engine.volume();
        sampler.render((&mut l, &mut r), engine.fx_buses_mut(), master);
        pads_events!(block_ns);
        if let Some(old) = sampler.reap() {
            from_render.push(FromRender::Retire(live::pads::kit_to_addr(old)));
        }
        if p % 8 == 0 {
            // The slots the keys still sound, so the brain keeps a chord held over a song change
            // in the mix. Told only when it changes; a full ring tries again next time.
            let held = ext_routers.iter().fold(router.held_mask(), |m, r| m | r.held_mask());
            if held != held_told && from_render.push_leaving(FromRender::Held(held), FLOOD_RESERVE) {
                held_told = held;
            }
            let (playing, waiting) = sampler.state();
            meters.pads[0].store(playing, Ordering::Relaxed);
            meters.pads[1].store(waiting, Ordering::Relaxed);
            meters.pad_bank.store(pad_router.bank as u32, Ordering::Relaxed);
        }
        if p % 8 == 0 && sampler.preview_pos() != playhead_told {
            playhead_told = sampler.preview_pos();
            from_render.push(FromRender::Playhead(playhead_told));
        }
        for i in 0..SLOTS {
            Meters::hold(&meters.slots[i], engine.slot_pre_peak(i)); // the brain applies each strip's level
            meters.missed[i].store(engine.missed(i), Ordering::Relaxed);
            meters.missed_heard[i].store(engine.missed_heard(i), Ordering::Relaxed);
        }
        // The FX units: what the sounds sent, back in as reverb and echoes.
        // Each return is metered as what it added to the mix.
        {
            let ret_peak = |l: &[f32], r: &[f32], dl: &[f32], dr: &[f32]| (0..block).fold(0f32, |m, f| m.max((l[f] - dl[f]).abs()).max((r[f] - dr[f]).abs()));
            dry_l.copy_from_slice(&l);
            dry_r.copy_from_slice(&r);
            let (bl, br) = engine.fx_bus(0);
            reverb.process(bl, br, reverb_gain, &mut l, &mut r);
            // The sounds held over a change, on the reverb they had (their bus took no master
            // gain, unlike the units' own).
            if tail_off {
                // About 40 ms to silence at 64-frame blocks.
                for g in [&mut reverb_tail_gain, &mut delay_tail_gain] {
                    *g = if *g < 1e-4 { 0.0 } else { *g * 0.75 };
                }
                tail_off = reverb_tail_gain > 0.0 || delay_tail_gain > 0.0;
            }
            if reverb_tail_gain > 0.0 {
                tail_input(&engine, reverb_tail_bus, &mut tail_in_l, &mut tail_in_r);
                reverb_tail.process(&tail_in_l, &tail_in_r, reverb_tail_gain, &mut l, &mut r);
            }
            Meters::hold(&meters.fx[0], ret_peak(&l, &r, &dry_l, &dry_r));
            for f in 0..block {
                rev_l[f] = l[f] - dry_l[f];
                rev_r[f] = r[f] - dry_r[f];
            }
            dry_l.copy_from_slice(&l);
            dry_r.copy_from_slice(&r);
            let (bl, br) = engine.fx_bus(1);
            delay.process(bl, br, delay_gain, &mut l, &mut r);
            if delay_tail_gain > 0.0 {
                tail_input(&engine, delay_tail_bus, &mut tail_in_l, &mut tail_in_r);
                delay_tail.process(&tail_in_l, &tail_in_r, delay_tail_gain, &mut l, &mut r);
            }
            Meters::hold(&meters.fx[1], ret_peak(&l, &r, &dry_l, &dry_r));
            for f in 0..block {
                dly_l[f] = l[f] - dry_l[f];
                dly_r[f] = r[f] - dry_r[f];
            }
        }
        // Level match: the sounds, the pads and their FX are measured, then take the song's level.
        // The line in is neither (an outside keyboard keeps the level set on it), so it joins
        // after; no FX unit takes it, so where it joins changes nothing else. A hop the brain had
        // no room for marks the next one as not to be counted, so no block joins hops apart.
        loud.process(&l, &r, engine.volume(), |mut hop| {
            if loud_lost {
                hop.ms = f32::NAN;
            }
            loud_lost = !meters.loud.push(hop);
        });
        song_level.process(&mut l, &mut r);
        // The line in (a keyboard or any source), at its level and the master volume, unless the step gives it
        // only to a sound that takes it (a vocoder: its mic is not heard dry).
        let mut usb_line_gain = 0.0f32;
        if let Some(peak) = line_peak {
            if line_direct {
                let g = line_gain * engine.volume();
                usb_line_gain = g;
                for f in 0..block {
                    l[f] += line_l[f] * g;
                    r[f] += line_r[f] * g;
                }
            }
            Meters::hold(&meters.line, peak);
        }
        // The output boost (Settings), before the meter so MIX shows what the limiter gets.
        boost.process(&mut l, &mut r);
        let mut peak = 0.0f32;
        for f in 0..block {
            peak = peak.max(l[f].abs()).max(r[f].abs());
        }
        Meters::hold(&meters.mix, peak);
        // The global layer: the room's HPF and EQ, mono sum/left if set, then the last word:
        // nothing leaves above -1 dBFS.
        eq.process(&mut l, &mut r);
        mono.process(&mut l, &mut r);
        limiter.process(&mut l, &mut r);
        let cut_db = -limiter.take_reduction_db();
        if cut_db > 0.0 {
            Meters::hold(&meters.limit, cut_db); // never -0.0: its bits would order above all
        }
        let mut peak = 0.0f32;
        for f in 0..block {
            peak = peak.max(l[f].abs()).max(r[f].abs());
            meters.scope.push(0.5 * (l[f] + r[f]));
        }
        Meters::hold(&meters.out, peak);
        // Powering off or restarting after keybed loss: fade out over FADE_OUT_S while the brain
        // saves, so the unit goes quiet cleanly before closing the codec.
        if exit_code == live::power::EXIT_POWER_OFF || exit_code == EXIT_MIDI_GONE {
            for f in 0..block {
                fade = (fade - fade_step).max(0.0);
                l[f] *= fade;
                r[f] *= fade;
            }
        }
        Meters::hold(&meters.load, busy.elapsed().as_secs_f32() / period.as_secs_f32());
        let xr = playback.as_ref().map_or(0, |p| p.xruns()) + capture.as_ref().map_or(0, |c| c.xruns());
        meters.xruns.store(xr, Ordering::Relaxed);
        if usb_out.is_open() {
            // The FX returns are after the master volume already; the sounds get it here. Both
            // take the song's level, as in the main mix (the line in does not).
            let level = song_level.gain();
            let master = engine.volume() * level;
            let pairs: [(&[f32], &[f32], f32); engine::usbout::PAIRS] = std::array::from_fn(|p| match usb_strips[p] {
                live::brain::USB_REVERB => (&rev_l[..], &rev_r[..], level),
                live::brain::USB_DELAY => (&dly_l[..], &dly_r[..], level),
                live::brain::USB_LINE => (&line_l[..], &line_r[..], usb_line_gain),
                live::brain::USB_NONE => (&[][..], &[][..], 0.0),
                s => {
                    let (l, r) = engine.slot_mix(s as usize);
                    (l, r, master)
                }
            });
            usb_out.push((&l, &r), &pairs);
        }
        if let Some(pb) = playback.as_mut() {
            to_s32_interleaved(&l, &r, &mut s32);
            if let Err(e) = pb.write(&s32) {
                write_error = Some(e);
                break;
            }
        }
        p += 1;
        RENDERED.store(p, Ordering::Relaxed);
    }
    LEAVING.store(true, Ordering::Relaxed);
    sh.brain_stop.store(true, Ordering::Relaxed);
    // It writes every held song's edits: wait while that moves, then go on without it (a wedged
    // brain would keep lived alive past the supervisor's grace).
    let mut w = save_wait.unwrap_or_else(|| SaveWait::new(sh.brain_beat.load(Ordering::Relaxed), Instant::now()));
    while save_end.is_none() && !brain_done.load(Ordering::Relaxed) {
        save_end = w.over(sh.brain_beat.load(Ordering::Relaxed), Instant::now());
        std::thread::sleep(Duration::from_millis(20));
    }
    if !brain_done.load(Ordering::Relaxed) {
        match save_end {
            Some(SaveEnd::Stalled) => eprintln!("lived: the brain's save stood still for {} s: ending it; song edits not written yet are lost", SAVE_STALL.as_secs()),
            _ => eprintln!("lived: the brain's save took more than {} s: ending it; song edits not written yet are lost", SAVE_MAX.as_secs()),
        }
        let pid = brain_pid.load(Ordering::Relaxed);
        if pid != 0 {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
    drop(playback);
    drop(capture);
    stop.store(true, Ordering::Relaxed);
    let _ = ticker.join();
    let _ = std::fs::remove_file(&args.sock);
    {
        let mut m = mgr.lock().unwrap_or_else(|e| e.into_inner());
        for &s in &slots {
            m.release(s);
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    if let Some(e) = write_error {
        return Err(format!("codec: {e}"));
    }
    let code = final_code(exit_code, BRAIN_LOST.load(Ordering::Relaxed), STOP_REQUESTED.load(Ordering::Relaxed));
    if code != exit_code {
        eprintln!("lived: the brain could not be kept running: ending for safe mode");
    }
    Ok(code)
}

/// The MIDI out layers' side of the render loop: their targets, the devices' rings, and where
/// their activity is shown.
struct OutPorts {
    outs: Outs,
    keys: Vec<Arc<DinRing>>,
    /// The pads' MIDI per device, at the frame each message lands on.
    timed: Vec<Arc<TimedRing>>,
    meters: &'static Meters,
    /// Each slot's arpeggiator, between its zone and its sound.
    arps: live::arp::Arps,
}

/// A message to device `port`'s ring. Wheels, aftertouch and continuous controllers leave room
/// in it, so a note-off or a panic always fits.
fn push_to(keys: &[Arc<DinRing>], port: u8, m: [u8; 3], n: u8) {
    let Some(r) = keys.get(port as usize) else { return };
    let flood = match m[0] & 0xF0 {
        0xA0 | 0xD0 | 0xE0 => true,
        0xB0 => !matches!(m[1], 64 | 120 | 123),
        _ => false,
    };
    if flood {
        r.push_leaving((m, n), DIN_RESERVE);
    } else {
        r.push((m, n));
    }
}

/// What the brain made a port's MIDI for (`ToRender::PortRoles`).
#[derive(Clone, Copy, Default, PartialEq)]
struct PortRole {
    keys: bool,
    pedals: bool,
    controller: bool,
    clock: bool,
    shape: rig::midi::Shape,
    mapped: bool,
}

impl PortRole {
    /// The input its notes count as: the MPC's keys for a Keys device, else its own port.
    fn port(&self, p: usize) -> u8 {
        if self.keys {
            PORT_KEYS
        } else {
            p as u8
        }
    }
}

/// A program change or a bank select (CC 0, 32): Follow PC's (`FromRender::PortProgram`).
fn is_program(m: [u8; 3]) -> bool {
    m[0] & 0xF0 == 0xC0 || (m[0] & 0xF0 == 0xB0 && matches!(m[1], 0 | 32))
}

/// The held keys for `Meters::keys`.
fn store_keys(to: &[std::sync::atomic::AtomicU64; 2], bits: [u64; 2]) {
    to[0].store(bits[0], Ordering::Relaxed);
    to[1].store(bits[1], Ordering::Relaxed);
}

/// A message for `Meters::port_rx`: its bytes packed, plus 1 (0 is "none").
fn packed(m: [u8; 3]) -> u32 {
    ((m[0] as u32) << 16 | (m[1] as u32) << 8 | m[2] as u32) + 1
}

/// Keys to a slot, through its zone: notes outside it are dropped, inside it transposed; a
/// note-off goes to the note its note-on was sent as.
fn send(engine: &mut Engine, slots: &[SlotId], zones: &mut live::zone::Zones, mo: &mut OutPorts, i: usize, d: [u8; 3]) {
    send_from(engine, slots, zones, mo, i, d, PORT_KEYS)
}

/// Silences slot `i` on every channel, bypassing its zone (see `Zones::silence`); a MIDI out
/// layer on every device and channel it played (`Outs::silence`).
fn silence(engine: &mut Engine, slots: &[SlotId], zones: &mut live::zone::Zones, mo: &mut OutPorts, i: usize) {
    {
        let OutPorts { outs, keys, meters, arps, .. } = &mut *mo;
        if let Some(a) = arps.get_mut(i) {
            a.panic(&mut |off, m| deliver(engine, slots, outs, keys, meters, i, off, m));
        }
    }
    if i >= SLOTS {
        zones.forget(i);
        let (outs, keys) = (&mut mo.outs, &mo.keys);
        outs.silence(i - SLOTS, &mut |p, m, n| push_to(keys, p, m, n));
        return;
    }
    let slot = slots[i];
    zones.silence(i, &mut |m| engine.queue(slot, MidiEvent { delta_frames: 0, data: m }));
}

/// Feeds a MAIN VOLUME report through soft takeover, persisting `knob` only once the knob has
/// taken over (`Report::Set`), never while waiting (`Report::Waiting`).
fn apply_volume_event(takeover: &mut live::volume::Takeover, knob: &AtomicU8, v: u8) -> live::volume::Report {
    let report = takeover.feed(v);
    if let live::volume::Report::Set(x) = report {
        knob.store(x.min(127), Ordering::Relaxed);
    }
    report
}

/// Silences every slot known to one router on every channel, bypassing its zone (see `silence`).
fn panic_router(engine: &mut Engine, slots: &[SlotId], zones: &mut live::zone::Zones, mo: &mut OutPorts, router: &mut engine::keys::Router) {
    let mut mask = 0u64;
    router.panic(&mut |i, _| mask |= 1 << i);
    while mask != 0 {
        let i = mask.trailing_zeros() as usize;
        silence(engine, slots, zones, mo, i);
        mask &= mask - 1;
    }
}

/// Panic: every router forgets held notes and the pedal, and every slot they know is silenced
/// on every channel, so a sound with its own MIDI channel is reached too, and every MIDI out
/// layer on every channel it used.
fn panic_all(engine: &mut Engine, slots: &[SlotId], zones: &mut live::zone::Zones, mo: &mut OutPorts, router: &mut engine::keys::Router, ext_routers: &mut [engine::keys::Router]) {
    let mut mask = 0u64;
    let mut seen = |i: usize, _d: [u8; 3]| mask |= 1 << i;
    router.panic(&mut seen);
    for r in ext_routers.iter_mut() {
        r.panic(&mut seen);
    }
    while mask != 0 {
        let i = mask.trailing_zeros() as usize;
        silence(engine, slots, zones, mo, i);
        mask &= mask - 1;
    }
}

/// `send` for a message from input `port` (`live::ports`). A MIDI out layer's goes to its
/// device, filtered and on its channel.
fn send_from(engine: &mut Engine, slots: &[SlotId], zones: &mut live::zone::Zones, mo: &mut OutPorts, i: usize, d: [u8; 3], port: u8) {
    let Some(d) = zones.apply_from(i, d, port) else { return };
    let OutPorts { outs, keys, meters, arps, .. } = mo;
    // A slot with an arp: its keys go to the arp, which plays them (the pedal too when it latches).
    if let Some(a) = arps.get_mut(i) {
        let mut out = |off: usize, m: [u8; 3]| deliver(engine, slots, outs, keys, meters, i, off, m);
        let taken = match d[0] & 0xF0 {
            0x90 => {
                a.note_on(d[0] & 0x0F, d[1], d[2], &mut out);
                true
            }
            0x80 => {
                a.note_off(d[0] & 0x0F, d[1], &mut out);
                true
            }
            0xB0 if d[1] == 64 => a.pedal(d[2] >= 64),
            _ => false,
        };
        if taken {
            return;
        }
    }
    deliver(engine, slots, outs, keys, meters, i, 0, d);
}

/// A sequencer part's note for slot `i`: into its arp when it has one (the arp plays it on its
/// own grid), else straight to the sound at its sample. No zone: a part plays what it holds.
fn part_out(engine: &mut Engine, slots: &[SlotId], mo: &mut OutPorts, i: usize, off: usize, d: [u8; 3]) {
    if i >= SLOTS + MAX_OUT {
        return;
    }
    let OutPorts { outs, keys, meters, arps, .. } = mo;
    if let Some(a) = arps.get_mut(i) {
        let mut out = |o: usize, m: [u8; 3]| deliver(engine, slots, outs, keys, meters, i, o, m);
        match d[0] & 0xF0 {
            0x90 => return a.note_on(d[0] & 0x0F, d[1], d[2], &mut out),
            0x80 => return a.note_off(d[0] & 0x0F, d[1], &mut out),
            _ => {}
        }
    }
    deliver(engine, slots, outs, keys, meters, i, off, d);
}

/// A message for slot `i` after its zone (and arp), `off` samples into the period. A MIDI out
/// layer's goes to its device, filtered and on its channel, as the period starts.
#[allow(clippy::too_many_arguments)]
fn deliver(engine: &mut Engine, slots: &[SlotId], outs: &mut Outs, keys: &[Arc<DinRing>], meters: &Meters, i: usize, off: usize, d: [u8; 3]) {
    if i >= SLOTS {
        if let Some((p, m, n)) = outs.map(i - SLOTS, d) {
            push_to(keys, p, m, n);
            if let Some(t) = meters.port_tx.get(p as usize) {
                t.store(true, Ordering::Relaxed);
            }
            Meters::hold(&meters.slots[i], 0.5); // -6 dB on the strip: activity, never a clip light
        }
        return;
    }
    engine.queue(slots[i], MidiEvent { delta_frames: off as i32, data: d });
}

#[cfg(test)]
mod reopen_tests {
    use super::*;

    #[test]
    fn the_usb_gadget_is_found_by_its_driver() {
        let cards = " 0 [ACVR2          ]: simple-card - ACVR2\n                      ACVR2\n 1 [M37            ]: USB-Audio - MPC Key 37\n 3 [UAC2Gadget     ]: UAC2_Gadget - UAC2_Gadget\n                      UAC2_Gadget 0\n";
        assert_eq!(usb_gadget_dev(cards).as_deref(), Some("hw:3,0"));
        assert_eq!(usb_gadget_dev(" 0 [ACVR2 ]: simple-card - ACVR2\n"), None);
    }

    #[test]
    fn a_port_that_comes_back_is_opened_again() {
        let tries = std::cell::Cell::new(0);
        let got = reopen("x", Duration::from_secs(5), |_| {
            tries.set(tries.get() + 1);
            if tries.get() < 3 { Err("not yet".to_string()) } else { Ok(7) }
        });
        assert_eq!(got, Some(7));
        assert_eq!(tries.get(), 3);
    }

    #[test]
    fn a_port_that_stays_gone_gives_up_in_time() {
        let t = Instant::now();
        assert_eq!(reopen("x", Duration::from_millis(300), |_| Err::<(), _>("gone".to_string())), None);
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn midi_clock_bpm_crosses_shared_memory_mapping_and_expires() {
        let p = std::env::temp_dir().join(format!("lived-shared-clock-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let engine_sh = Shared::create(&p).unwrap();
        let brain_sh = Shared::open(&p).unwrap();
        let mut meter = live::beat::ClockMeter::default();
        assert_eq!(clock_in_bpm_at(brain_sh, 1_000_000_000), None);
        // 120 BPM = 24 ticks per 0.5 s => 20_833_333 ns per tick.
        let step_ns = 500_000_000u64 / 24;
        let mut t = 1_000_000_000u64;
        for _ in 0..30 {
            clock_in_tick_at(&mut meter, engine_sh, t);
            t += step_ns;
        }
        let bpm = clock_in_bpm_at(brain_sh, t).expect("brain sees engine clock BPM via Shared");
        assert!((bpm - 120.0).abs() < 0.5, "got {bpm}");
        assert_eq!(clock_in_bpm_at(brain_sh, t + 600_000_000), None, "stale clock expires");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn soft_volume_takeover_does_not_persist_knob_while_waiting() {
        let mut takeover = live::volume::Takeover::new(50);
        let knob = AtomicU8::new(50);
        // Bumped knob at 120: waiting -> must NOT overwrite knob.
        assert_eq!(apply_volume_event(&mut takeover, &knob, 120), live::volume::Report::Waiting(50));
        assert_eq!(knob.load(Ordering::Relaxed), 50);
        assert_eq!(apply_volume_event(&mut takeover, &knob, 118), live::volume::Report::Waiting(50));
        assert_eq!(knob.load(Ordering::Relaxed), 50);
        // Turning through 50 catches -> now persists.
        assert_eq!(apply_volume_event(&mut takeover, &knob, 50), live::volume::Report::Set(50));
        assert_eq!(apply_volume_event(&mut takeover, &knob, 62), live::volume::Report::Set(62));
        assert_eq!(knob.load(Ordering::Relaxed), 62);
    }

    #[test]
    fn din_drain_sends_program_changes_before_notes_and_propagates_errors() {
        let progs: DinRing = Ring::new(([0; 3], 0));
        let keys: DinRing = Ring::new(([0; 3], 0));
        keys.push(([0x90, 60, 100], 3));
        progs.push(([0xC0, 5, 0], 2));
        let mut sent = Vec::new();
        let (mut batch, mut buf) = (Vec::new(), Vec::new());
        drain_din(&progs, &keys, &mut batch, &mut buf, |b| {
            sent.push(b.to_vec());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, vec![vec![0xC0, 5], vec![0x90, 60, 100]]);

        progs.push(([0xC0, 7, 0], 2));
        let err = drain_din(&progs, &keys, &mut batch, &mut buf, |_| Err("gone".into()));
        assert!(err.is_err());
    }

    #[test]
    fn adopt_state_does_not_skip_set_state_after_kept_other_sound_failure() {
        let mut a = AdoptState::default();
        let st = PluginState { program: 0, params: vec![(0, 0.5)], chunk: None };
        a.on_assign(0);
        // KeptOtherSound's SetState failed:
        a.on_set_state_failed(0);
        // Subsequent remember sees engine spec already updated (same == true), but mismatch blocks skipping!
        a.on_remember(0, true, true, &st);
        assert!(!a.take_skip(0, &st), "must not skip SetState after initial SetState failed");
        // Once a later SetState succeeds, remember can skip normally on future adopts.
        a.on_set_state_ok(0);
        a.on_remember(0, true, true, &st);
        assert!(a.take_skip(0, &st));
    }

    #[test]
    fn midi_gone_exit_code_is_preserved_by_final_code() {
        assert_eq!(final_code(EXIT_MIDI_GONE, false, false), EXIT_MIDI_GONE);
        assert_eq!(final_code(EXIT_MIDI_GONE, true, false), EXIT_MIDI_GONE);
    }

    #[test]
    fn host_cpu_spreads_light_hosts_across_all_big_cores_without_little_core() {
        let c = profile().cpus;
        let big: Vec<usize> = std::iter::once(c.engine).chain(c.hosts.iter().copied()).collect();
        let cpus: Vec<usize> = (0..big.len() * 2).map(|s| host_cpu(s, true)).collect();
        for &core in &big {
            assert_eq!(cpus.iter().filter(|&&x| x == core).count(), 2, "core {core} in {cpus:?}");
        }
        assert!(!cpus.contains(&c.light_spare), "must not start FX on slow little core {}: {cpus:?}", c.light_spare);
    }

    #[test]
    fn zone_release_only_unlatches_arp_on_sustain_cc64_not_bend_mod_or_at() {
        let mut arp = live::arp::Arp::new(rig::arp::ArpSettings { on: true, pedal_latches: true, ..rig::arp::ArpSettings::default() });
        assert!(arp.pedal(true), "arp should take the sustain pedal");
        // Bend center, mod wheel 0 and channel AT 0 must NOT unlatch the arp or be swallowed.
        for reset in [[0xE0, 0, 64], [0xB0, 1, 0], [0xD0, 0, 0]] {
            assert!(!zone_release_to_arp(reset, Some(&mut arp)), "must pass {reset:?} through to plugin");
        }
        // Sustain-off (CC 64 = 0) IS consumed by the arp's pedal latch.
        assert!(zone_release_to_arp([0xB0, 64, 0], Some(&mut arp)));
    }
}

/// Only sustain-off (CC 64) from `zones.set_releasing` belongs to the slot's arpeggiator pedal
/// latch; bend/mod/AT return-to-rest messages must pass straight through to the plugin.
fn zone_release_to_arp(d: [u8; 3], arp: Option<&mut live::arp::Arp>) -> bool {
    d[0] & 0xF0 == 0xB0 && d[1] == 64 && arp.is_some_and(|a| a.pedal(false))
}

/// A tail unit's input: bus `bus` at the master volume (an FX unit's own bus has it already),
/// or silence. No allocation.
fn tail_input(engine: &engine::Engine, bus: Option<usize>, l: &mut [f32], r: &mut [f32]) {
    match bus {
        Some(b) => {
            let (bl, br) = engine.fx_bus(b);
            let g = engine.volume();
            for (o, x) in l.iter_mut().zip(bl) {
                *o = x * g;
            }
            for (o, x) in r.iter_mut().zip(br) {
                *o = x * g;
            }
        }
        None => {
            l.fill(0.0);
            r.fill(0.0);
        }
    }
}
