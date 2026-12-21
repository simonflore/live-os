// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The brain's process (`lived --brain`): the set, the sounds, the screen's socket. Everything
//! that may allocate, lock or wait, or go wrong, kept away from the render loop, which the engine
//! runs in its own process and which plays on while a brain that died is started again.

use super::*;
use live::link::{Ask, Tell};
use std::cell::RefCell;
use std::rc::Rc;

#[allow(clippy::too_many_arguments)]
/// Slots of the render-to-brain ring kept free of streams that can flood it (aftertouch, wheels,
/// knobs) while the brain is busy, so Next, Prev, buttons and pedals always get through.
pub(super) const FLOOD_RESERVE: usize = 64;

/// The brain beside the engine whose folder is `base`. Ok: it was told to stop and has saved.
pub(super) fn brain_main(args: Args, base: PathBuf) -> Result<u8, String> {
    // The engine tells it to stop (`Shared::brain_stop`); the signals are the engine's. Without
    // the engine there is nothing to be the brain of.
    let parent = unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        libc::getppid()
    };
    // Out of memory the kernel takes a plugin host first (900), then the brain, and the engine
    // (-900, inherited here) last: a brain that goes comes back while the sound plays on.
    let _ = std::fs::write("/proc/self/oom_score_adj", "-500");
    // Its loop's panics are caught on a thread of this name, inside `common::panic::catch`
    // (`common::panic::abort_unless_caught`); one outside that catch aborts the brain.
    let t = std::thread::Builder::new().name("brain".into()).spawn(move || brain_run(args, base, parent)).map_err(|e| format!("brain thread: {e}"))?;
    t.join().map_err(|_| "the brain ended in a panic".to_string())?
}

fn brain_run(args: Args, base: PathBuf, parent: libc::pid_t) -> Result<u8, String> {
    let sh = Shared::open(&base.join(LINK_FILE))?;
    sh.beat();
    let sock = base.join(LINK_SOCK);
    let client = live::link::Client::new(UnixStream::connect(&sock).map_err(|e| format!("{}: {e}", sock.display()))?).map_err(|e| e.to_string())?;
    let link = Rc::new(RefCell::new(Asker(client, sh)));
    // A second or later brain starts beside an engine that is playing.
    let again = sh.brains.fetch_add(1, Ordering::Relaxed) > 0;

    // A setup restore waits for this start, before the set and the sounds are read (`live::setups`).
    sh.beat();
    let restored = live::setups::at_start_beating(args.sounds.parent().unwrap_or(Path::new("/storage/mpc-live-os")), || sh.beat());
    sh.beat();
    // A setlist that is missing, damaged or too new is a data problem, not a reason to fail the
    // start (three failed starts would drop to safe mode): play an empty set and say why.
    let (set, set_error) = match setlist::Cache::new(&args.set).load() {
        Ok(s) => (s, None),
        Err(e) => {
            let why = format!("No setlist: {}: {e}", args.set.display());
            eprintln!("lived: {why}");
            (setlist::Set::empty("No setlist"), Some(why))
        }
    };
    let position = PositionFiles { run: base.parent().unwrap_or(&base).join("position"), storage: args.position.clone() };
    // After a restore the set is another one: from its start, not where the last one was.
    let pos = if restored.as_ref().is_some_and(|r| r.restored) { setlist::Position::start() } else { position.load() };
    let saved_volume = VolumeFile::load(&args.volume);
    let mut volume = VolumeFile {
        path: args.volume.clone(),
        knob: &sh.knob,
        saved: saved_volume.unwrap_or(live::volume::NONE),
        seen: saved_volume.unwrap_or(live::volume::NONE),
        since: Instant::now(),
    };

    let clients = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmds) = mpsc::channel();
    if let Some(dir) = args.sock.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&args.sock);
    match UnixListener::bind(&args.sock) {
        Ok(l) => {
            let (tx, c) = (cmd_tx.clone(), clients.clone());
            std::thread::spawn(move || socket_thread(l, tx, c));
        }
        Err(e) => eprintln!("lived: no screen socket at {}: {e}", args.sock.display()),
    }
    // Questions and edits from a sound-design helper (live-mcp, livectl --ask).
    let (ask_tx, asks) = mpsc::channel();
    if let Err(e) = live::control::serve(&args.control, ask_tx) {
        eprintln!("lived: no control socket at {}: {e}", args.control.display());
    }
    // The power button: each press to the brain, which asks "Power off?" (`live::power`).
    if cfg!(target_os = "linux") {
        let buttons = live::power::find_buttons();
        if buttons.is_empty() {
            eprintln!("lived: no power button found (it will do nothing this run)");
        }
        for dev in buttons {
            let tx = cmd_tx.clone();
            std::thread::spawn(move || {
                eprintln!("lived: power button on {dev}");
                if let Err(e) = live::power::watch(&dev, || {
                    let _ = tx.send(Cmd::PowerKey);
                }) {
                    eprintln!("lived: power button {dev}: {e}");
                }
            });
        }
    }
    // Foot controllers on the sequencer (Bluetooth MIDI): learned like any pedal.
    let (pedal_tx, pedals) = mpsc::channel();
    {
        let words = args.pedal_clients.clone();
        std::thread::spawn(move || {
            live::seq::run(words, |m| {
                let _ = pedal_tx.send(m);
            })
        });
    }

    let mut brain = Brain::new(Paths { sounds: args.sounds.clone(), plugins: args.plugins.clone(), set: args.set.clone() }, set, pos);
    let keyless = common::device::Profile::here().keys.is_none();
    brain.set_keyless(keyless);
    brain.set_pads_keyless(keyless);
    if let Some(note) = common::device::Profile::untested_note_here() {
        brain.say(&note);
    }
    if let Some(why) = set_error {
        brain.say(&why);
    }
    if let Some(r) = restored {
        brain.say(&r.say);
    }
    let mut hosts = RealHosts { link: link.clone(), sh, base: base.clone(), adopting: again, adopt: AdoptState::default(), anon_cache: Default::default(), regions: Default::default() };
    let mut out = RealOut { link: link.clone(), sh };
    let (from_render, meters, stop) = (&sh.from_render, &sh.meters, &sh.brain_stop);

    brain.start(&mut hosts, &mut out);
    hosts.adopted();
    if again {
        while meters.line_dec.pop().is_some() {}
        brain.sync_follow(meters.dec_count.load(Ordering::Relaxed));
        eprintln!("lived brain: started beside the playing engine");
        brain.say("The brain started again; the sound played on. Edits that were not saved are gone");
    }
    let mut ports_seen = 0u64;
    let mut usb_seen = 0u64;
    let mut remote = live::brain::Remote::new();
    let mut kept = brain.position();
    let mut last_view = Instant::now();
    let mut peaks = [0f32; SLOTS + MAX_OUT];
    let (mut line, mut outp, mut limit, mut load) = (0f32, 0f32, 0f32, 0f32);
    let (mut mix, mut fx) = (0f32, [0f32; 2]);
    let mut analyzer = engine::spectrum::Analyzer::new(SAMPLE_RATE as f32);
    let mut loud: Vec<engine::loudness::Hop> = Vec::with_capacity(256);
    let (mut line_buf, mut line_odd): (Vec<f32>, Option<f32>) = (Vec::with_capacity(8192), None);
    // Its start is done: a death from here on is no longer a death in the start.
    sh.brain_ready.store(true, Ordering::Relaxed);
    while !stop.load(Ordering::Relaxed) {
        // The keeper ends a brain whose beat stands still (`engine_link::BRAIN_HANG`).
        sh.beat();
        // A panic in the brain (a bug, bad data) is caught here: the render loop and the hosts
        // keep playing what they play, and the screen says what happened.
        let pass = common::panic::catch(|| {
            let mut force = false;
            while let Some(e) = from_render.pop() {
                match e {
                    // Built in the engine's process (`live::link`): freed there.
                    FromRender::Retire(handle) => {
                        link.borrow_mut().ask(&Ask::FreeKit { handle });
                    }
                    FromRender::RetireParts(handle) => {
                        link.borrow_mut().ask(&Ask::FreeParts { handle });
                    }
                    e => brain.surface(e, &mut hosts, &mut out),
                }
            }
            while let Ok(c) = cmds.try_recv() {
                force |= c == Cmd::Hello;
                brain.command(c, &mut hosts, &mut out);
            }
            // This pass's peaks: held for the control socket's meters (whether or not a screen
            // watches) before a question is answered, so a reset clears what came before it.
            let pass: [f32; SLOTS + MAX_OUT] = std::array::from_fn(|i| Meters::take(&meters.slots[i]));
            let (pass_out, pass_limit) = (Meters::take(&meters.out), Meters::take(&meters.limit));
            brain.hold_meters(&pass, pass_out, pass_limit);
            live::control::answer_next(&asks, |ask| remote.answer(&mut brain, ask, &mut hosts, &mut out));
            let now = Instant::now();
            remote.tick(&mut out, now);
            while let Ok(m) = pedals.try_recv() {
                brain.pedal(FromRender::Pedal(m), &mut hosts, &mut out, now);
            }
            brain.pedal_tick(&mut hosts, &mut out, now);
            brain.rest_tick(&mut hosts, &mut out, now);
            if sh.ports_gen.load(Ordering::Relaxed) != ports_seen {
                if let Tell::Ports { ports, gen } = link.borrow_mut().ask(&Ask::Ports) {
                    ports_seen = gen;
                    let ports = ports.into_iter().map(|p| live::ports::PortInfo { id: p.id, name: p.name, input: p.input, output: p.output, present: p.present }).collect();
                    brain.set_ports(ports, &mut out);
                }
            }
            if sh.usb_gen.load(Ordering::Relaxed) != usb_seen {
                if let Tell::Usb { device, gen } = link.borrow_mut().ask(&Ask::Usb) {
                    usb_seen = gen;
                    let device = device.map(|(name, rate, channels)| live::usbaudio::Device { name, rate, channels });
                    brain.set_usb_audio(device.as_ref().map(|d| d.label()), &mut hosts, &mut out);
                }
            }
            brain.set_usb_peak(Meters::take(&meters.usb));
            // Level match: the hops measured since the last pass.
            loud.clear();
            while let Some(hop) = meters.loud.pop() {
                loud.push(hop);
            }
            brain.loudness(&loud, now);
            brain.tick(&mut hosts, now);
            brain.rewarm(&mut hosts, &mut out, now);
            brain.revive(&mut hosts, now);
            brain.quiet_idle(&mut out, now);
            brain.end_tails(&mut hosts, &mut out, now);
            brain.poll_hosts(&mut hosts);
            volume.keep(now);
            if brain.position() != kept {
                // Kept on tmpfs during the show (no write to /storage per step), so a restarted
                // lived comes back at the same place; written to /storage on a clean stop.
                kept = brain.position();
                if let Err(e) = setlist::write_atomic(&position.run, kept.to_string().as_bytes()) {
                    eprintln!("lived: position not kept: {e}");
                }
            }
            // Kept at their highest for the next view.
            for (p, &x) in peaks.iter_mut().zip(&pass) {
                *p = p.max(x);
            }
            line = line.max(Meters::take(&meters.line));
            outp = outp.max(pass_out);
            limit = limit.max(pass_limit);
            brain.set_limit_db(-limit);
            load = load.max(Meters::take(&meters.load));
            mix = mix.max(Meters::take(&meters.mix));
            for (f, m) in fx.iter_mut().zip(&meters.fx) {
                *f = f.max(Meters::take(m));
            }
            while let Some(x) = meters.scope.pop() {
                analyzer.push(x);
            }
            brain.set_health(meters.xruns.load(Ordering::Relaxed), (load * 100.0).round() as u32, now);
            let missed: [u64; SLOTS] = std::array::from_fn(|i| meters.missed[i].load(Ordering::Relaxed));
            let heard: [u64; SLOTS] = std::array::from_fn(|i| meters.missed_heard[i].load(Ordering::Relaxed));
            brain.set_late(&missed, &heard, now);
            brain.stats_tick(&hosts, now);
            let rx: [u32; MAX_PORTS] = std::array::from_fn(|i| meters.port_rx[i].swap(0, Ordering::Relaxed));
            let tx: [bool; MAX_PORTS] = std::array::from_fn(|i| meters.port_tx[i].swap(false, Ordering::Relaxed));
            brain.set_port_activity(&rx, &tx);
            brain.set_keys_down([meters.keys[0].load(Ordering::Relaxed), meters.keys[1].load(Ordering::Relaxed)]);
            brain.harmony_tick(&mut out);
            let pads = [meters.pads[0].load(Ordering::Relaxed), meters.pads[1].load(Ordering::Relaxed)];
            brain.set_pad_state(pads, meters.pad_bank.load(Ordering::Relaxed) as u8, now, &mut out);
            // Tempo following: the line in the render loop left (always drained), MIDI clock in.
            // (Left and right in turn: a left whose right is not in yet waits for the next tick.)
            line_buf.clear();
            line_buf.extend(line_odd.take());
            while let Some(x) = meters.line_dec.pop() {
                line_buf.push(x);
            }
            if line_buf.len() % 2 == 1 {
                line_odd = line_buf.pop();
            }
            let count = meters.dec_count.load(Ordering::Relaxed);
            let at = f64::from_bits(meters.dec_beat.load(Ordering::Relaxed));
            let fin = live::brain::FollowInput { line: &line_buf, count, beat: at.is_finite().then_some(at), clock: clock_in_bpm(sh) };
            brain.follow_tick(fin, &mut hosts, &mut out, now);
            meters.listen.store(brain.listening(), Ordering::Relaxed);
            let seq = meters.seq.load(Ordering::Relaxed);
            let reports: [u32; rig::parts::MAX_PARTS] = std::array::from_fn(|i| meters.parts[i].load(Ordering::Relaxed));
            brain.set_parts_meters(&reports, f64::from_bits(meters.beat.load(Ordering::Relaxed)), seq & 1 != 0, seq & 2 != 0);
            let has_clients = !clients.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
            if has_clients && now.duration_since(last_view) >= METER_EVERY {
                force = true;
            }
            if has_clients && force {
                brain.set_meters(live::brain::MixMeters { mix_peak: mix, fx_peaks: fx, spectrum: analyzer.read().to_vec() });
            }
            if has_clients {
                if let Some(v) = brain.take_view(&hosts, &peaks, line, outp, force) {
                    last_view = now;
                    peaks = [0.0; SLOTS + MAX_OUT];
                    line = 0.0;
                    outp = 0.0;
                    limit = 0.0;
                    load = 0.0;
                    mix = 0.0;
                    fx = [0.0; 2];
                    if let Ok(mut text) = serde_json::to_string(&v) {
                        text.push('\n');
                        clients.lock().unwrap_or_else(|e| e.into_inner()).retain_mut(|c| {
                            // A screen that stopped reading is closed both ways: its reader
                            // thread holds a clone of the socket, which would keep it open, and
                            // the screen would never see EOF, reconnect, or get a view again.
                            let ok = c.write_all(text.as_bytes()).is_ok();
                            if !ok {
                                let _ = c.shutdown(std::net::Shutdown::Both);
                            }
                            ok
                        });
                    }
                }
            }
        });
        if let Err(p) = pass {
            let what = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            eprintln!("lived: brain panic caught: {what}");
            line_odd = None;
            while meters.line_dec.pop().is_some() {}
            brain.sync_follow(meters.dec_count.load(Ordering::Relaxed));
            brain.fault(&what);
        }
        // Not on Linux (no PDEATHSIG there): an engine that is gone takes its brain along.
        if unsafe { libc::getppid() } != parent {
            eprintln!("lived brain: the engine is gone: leaving");
            return Ok(0);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    // The engine waits while this moves (`engine_link::SaveWait`): each host call and link ask
    // beats.
    sh.beat();
    brain.leave_scratch(&mut hosts, &mut out); // the song's own sounds are what is saved
    brain.save_all(&mut hosts);
    sh.beat();
    volume.save();
    if let Err(e) = setlist::write_atomic(&position.storage, brain.position().to_string().as_bytes()) {
        eprintln!("lived: position not kept: {e}");
    }
    let _ = std::fs::remove_file(&args.sock);
    Ok(0)
}
