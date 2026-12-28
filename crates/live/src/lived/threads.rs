// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! lived's threads beside the render loop: MIDI in and out, the surface, the screen socket, USB audio, the heartbeat.

use super::*;

/// How long without an incoming MIDI clock tick before `clock_in_bpm` reports None.
const CLOCK_IN_STALE_NS: u64 = 500_000_000;

/// A clock tick (0xF8) came in; the parser drops these, so the input threads look first.
fn clock_in_tick(m: &mut live::beat::ClockMeter, sh: &Shared) {
    clock_in_tick_at(m, sh, rt::now_ns());
}

pub(super) fn clock_in_tick_at(m: &mut live::beat::ClockMeter, sh: &Shared, now_ns: u64) {
    if let Some(bpm) = m.tick(now_ns as f64 * 1e-9) {
        sh.clock_in_bpm.store(bpm.to_bits(), Ordering::Relaxed);
    }
    sh.clock_in_ns.store(now_ns, Ordering::Relaxed);
}

/// The tempo of the MIDI clock coming in, while ticks keep coming (within half a second).
pub(super) fn clock_in_bpm(sh: &Shared) -> Option<f64> {
    clock_in_bpm_at(sh, rt::now_ns())
}

pub(super) fn clock_in_bpm_at(sh: &Shared, now_ns: u64) -> Option<f64> {
    let bpm = f64::from_bits(sh.clock_in_bpm.load(Ordering::Relaxed));
    let last = sh.clock_in_ns.load(Ordering::Relaxed);
    (bpm > 0.0 && last > 0 && now_ns.saturating_sub(last) < CLOCK_IN_STALE_NS).then_some(bpm)
}

/// Beats for the supervisor's watchdog: a new number in the file whenever the render loop has
/// moved since the last look, and while lived is leaving (the brain may take seconds to save).
/// A render loop that stands still stops the beats, and the supervisor restarts lived. Its own
/// thread, so the render loop never touches a file.
pub(super) fn heartbeat_thread(path: PathBuf) {
    let (mut seen, mut n) = (u64::MAX, 0u64);
    loop {
        let now = RENDERED.load(Ordering::Relaxed);
        if now != seen || LEAVING.load(Ordering::Relaxed) {
            seen = now;
            n += 1;
            let _ = std::fs::write(&path, n.to_string());
        }
        std::thread::sleep(HEARTBEAT_EVERY);
    }
}

/// How long the keybed and pads may be gone before lived exits for a restart.
pub(super) const MIDI_REOPEN_FOR: Duration = Duration::from_secs(10);

/// Opens `dev` again every 250 ms until it opens or `within` has passed.
/// How long the MPC's own ports may take to appear at power-on. Seen 9 Dec: the unit rebooted,
/// Live OS started before hw:1 (the keys and pads) was there, crashed three times on "No such
/// device" and fell back to the stock app.
pub(super) const START_WAIT: Duration = Duration::from_secs(30);

/// Opens one of the MPC's own ports at start, waiting `START_WAIT` for it to appear.
pub(super) fn at_start<T>(dev: &str, open: impl Fn(&str) -> Result<T, String>) -> Result<T, String> {
    let t = Instant::now();
    let mut said = false;
    loop {
        match open(dev) {
            Ok(p) => {
                if said {
                    eprintln!("lived: {dev}: there after {:.1} s", t.elapsed().as_secs_f32());
                }
                return Ok(p);
            }
            Err(e) if t.elapsed() >= START_WAIT => return Err(format!("{dev}: {e}")),
            Err(e) => {
                if !said {
                    eprintln!("lived: {dev}: {e}: waiting up to {} s", START_WAIT.as_secs());
                    said = true;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

pub(super) fn reopen<T>(dev: &str, within: Duration, open: impl Fn(&str) -> Result<T, String>) -> Option<T> {
    let t = Instant::now();
    let mut said = false;
    loop {
        match open(dev) {
            Ok(p) => {
                eprintln!("lived: {dev}: open again");
                return Some(p);
            }
            Err(e) if !said => {
                eprintln!("lived: {dev}: {e}");
                said = true;
            }
            Err(_) => {}
        }
        if t.elapsed() >= within {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// `unmapped`: how many messages this OS does not understand to log, for a model nobody has
/// tried (its control map is not known: docs/OTHER-MODELS.md). 0 on the Key 37, whose Public
/// port repeats every button as a transport CC.
pub(super) fn midi_thread(dev: String, mut port: MidiIn, ring: Arc<Ring<Event, 1024>>, rt_on: bool, mut unmapped: u32) {
    if rt_on {
        rt::setup("lived-midi", Some(profile().cpus.midi), MIDI_PRIO);
    }
    let mut parser = Parser::default();
    let mut buf = [0u8; 256];
    loop {
        let n = match port.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                // A USB hiccup: open the port again. If it stays gone, end lived gracefully so
                // the brain saves edits and audio fades out before the supervisor restarts it.
                eprintln!("lived: {dev}: {e}: opening it again");
                parser = Parser::default();
                match reopen(&dev, MIDI_REOPEN_FOR, MidiIn::open) {
                    Some(p) => port = p,
                    None => {
                        eprintln!("lived: {dev}: gone for {MIDI_REOPEN_FOR:?}: stopping for a restart");
                        EXIT_REQUESTED.store(EXIT_MIDI_GONE, Ordering::Relaxed);
                        return;
                    }
                }
                continue;
            }
        };
        for &b in &buf[..n] {
            let Some(m) = parser.push(b) else { continue };
            match decode(profile().surface, m) {
                Some(e) => {
                    ring.push(e);
                }
                None if unmapped > 0 => {
                    unmapped -= 1;
                    eprintln!("lived: {dev}: unmapped control {m:02X?}");
                }
                None => {}
            }
        }
    }
}

/// Reads MIDI IN on DIN. Not real-time: a footswitch press is not timing-critical to the
/// period, and the render thread takes it through the Next lockout.
pub(super) fn din_in_thread(dev: String, mut port: MidiIn, ring: Arc<Ring<[u8; 3], 256>>, sh: &'static Shared) {
    let mut parser = Parser::default();
    let mut clock = live::beat::ClockMeter::default();
    let mut buf = [0u8; 256];
    let mut logged = 0u32;
    loop {
        let n = match port.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                // The DIN cable or the instrument's power: keep trying, the show goes on without it meanwhile.
                eprintln!("lived: {dev}: {e}: opening it again");
                parser = Parser::default();
                port = reopen(&dev, Duration::MAX, MidiIn::open).expect("retries for ever");
                continue;
            }
        };
        for &b in &buf[..n] {
            if b == 0xF8 {
                clock_in_tick(&mut clock, sh);
            }
            if let Some(engine::midi::Parsed::Channel(m)) = parser.push(b) {
                let m = m.0;
                if logged < 300 {
                    logged += 1;
                    eprintln!("lived: from MIDI IN: {:02X} {:02X} {:02X}", m[0], m[1], m[2]);
                }
                ring.push(m);
            }
        }
    }
}

pub(super) fn private_of(public: &str) -> String {
    match public.strip_suffix(",0") {
        Some(base) => format!("{base},1"),
        None => public.to_string(),
    }
}

/// How often pads are written again on a surface that puts them out by itself (Ours).
const REPAINT: Duration = Duration::from_millis(400);

fn send_to(port: Port, bytes: &[u8], public: &mut MidiOut, private: &mut MidiOut) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    match port {
        Port::Public => public.send(bytes),
        Port::Private => private.send(bytes),
        Port::Both => public.send(bytes).and_then(|()| private.send(bytes)),
    }
}

pub(super) fn surface_out_thread(dev: String, mut public: MidiOut, mut private: MidiOut, leds: &'static LedRing) {
    let surface = profile().surface;
    let mut state = Leds::new(surface);
    let mut bytes = Vec::with_capacity(16);
    let every = engine::surface::heartbeat_every(surface);
    let mut next_hb = Instant::now() + every;
    let mut next_paint = Instant::now() + REPAINT;
    let mut fresh = true;
    loop {
        if std::mem::take(&mut fresh) {
            bytes.clear();
            let port = state.at_rest(&mut bytes);
            if let Err(e) = send_to(port, &bytes, &mut public, &mut private) {
                eprintln!("lived: {dev}: lights: {e}");
            }
        }
        while let Some(led) = leds.pop() {
            bytes.clear();
            let sent = match state.update(led, &mut bytes) {
                Some(port) => send_to(port, &bytes, &mut public, &mut private),
                None => Ok(()),
            };
            if let Err(e) = sent {
                eprintln!("lived: {dev}: lights: {e}");
            }
        }
        if Instant::now() >= next_paint {
            bytes.clear();
            if let Some(port) = state.repaint(&mut bytes) {
                // A port that is gone shows at the next heartbeat, which opens it again.
                let _ = send_to(port, &bytes, &mut public, &mut private);
            }
            next_paint = Instant::now() + REPAINT;
        }
        if Instant::now() >= next_hb {
            if let Err(e) = public.send(surface.heartbeat) {
                // Without the heartbeat the surface stops; open both ports again.
                eprintln!("lived: {dev}: heartbeat: {e}: opening it again");
                public = reopen(&dev, Duration::MAX, MidiOut::open).expect("retries for ever");
                private = reopen(&private_of(&dev), Duration::MAX, MidiOut::open).expect("retries for ever");
                state = Leds::new(surface);
                fresh = true;
            }
            next_hb += every;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Drains program changes before notes into `send`, coalescing continuous controllers in each ring.
pub(super) fn drain_din(progs: &DinRing, keys: &DinRing, batch: &mut Vec<([u8; 3], u8)>, buf: &mut Vec<u8>, mut send: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    for r in [progs, keys] {
        batch.clear();
        while let Some(m) = r.pop() {
            batch.push(m);
        }
        live::din::coalesce(batch);
        live::din::bytes(batch, buf);
        if !buf.is_empty() {
            send(buf)?;
        }
    }
    Ok(())
}

/// The DIN port: the keybed (from the render loop) and program changes (from the brain).
/// The DIN out: program changes then keys as they come (polled each millisecond), clock bytes at
/// their deadlines (the thread sleeps until the next one when it is sooner).
pub(super) fn din_thread(dev: String, mut out: MidiOut, keys: Arc<DinRing>, progs: &'static DinRing, clock: Arc<ClockRing>, timed: Arc<TimedRing>) {
    let mut due: Option<(u8, u64)> = None;
    let (mut pads, mut pad_bytes) = (live::din::Timed::default(), Vec::with_capacity(64));
    let (mut batch, mut buf) = (Vec::with_capacity(512), Vec::with_capacity(1536));
    loop {
        // Program changes first, then keys, each continuous controller at its latest value
        // (`live::din`), so a wheel or aftertouch sweep never makes MIDI OUT lag the keys.
        if let Err(e) = drain_din(progs, &keys, &mut batch, &mut buf, |b| out.send(b)) {
            eprintln!("lived: {dev}: {e}: opening it again");
            out = reopen(&dev, Duration::MAX, MidiOut::open).expect("retries for ever");
            while keys.pop().is_some() || timed.pop().is_some() {}
            due = None;
            pads.clear();
        }
        let poll = rt::now_ns() + 1_000_000;
        let mut wake = poll;
        // The pads' MIDI at its time.
        while let Some(m) = timed.pop() {
            pads.push(m);
        }
        if let Some(at) = pads.due(rt::now_ns(), &mut pad_bytes) {
            wake = wake.min(at);
        }
        if !pad_bytes.is_empty() {
            if let Err(e) = out.send(&pad_bytes) {
                eprintln!("lived: {dev}: {e}: opening it again");
                out = reopen(&dev, Duration::MAX, MidiOut::open).expect("retries for ever");
                while keys.pop().is_some() || timed.pop().is_some() {}
                due = None;
                pads.clear();
            }
        }
        loop {
            if due.is_none() {
                due = clock.pop();
            }
            match due {
                Some((b, at)) if at <= rt::now_ns() + 20_000 => {
                    let _ = out.send(&[b]); // a lost tick is not worth a log line per tick
                    due = None;
                }
                Some((_, at)) => {
                    wake = wake.min(at);
                    break;
                }
                None => break,
            }
        }
        rt::sleep_until(wake);
    }
}

/// The screen socket: each connection sends `Cmd` lines and gets `View` lines.
pub(super) fn socket_thread(listener: UnixListener, cmds: mpsc::Sender<Cmd>, clients: Arc<Mutex<Vec<UnixStream>>>) {
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let _ = conn.set_write_timeout(Some(Duration::from_millis(100)));
        let Ok(reader) = conn.try_clone() else { continue };
        clients.lock().unwrap_or_else(|e| e.into_inner()).push(conn);
        let _ = cmds.send(Cmd::Hello);
        let cmds = cmds.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { return };
                match serde_json::from_str::<Cmd>(&line) {
                    Ok(c) => {
                        if cmds.send(c).is_err() {
                            return;
                        }
                    }
                    Err(e) => eprintln!("lived: screen sent {line:?}: {e}"),
                }
            }
        });
    }
}

/// The threads of USB MIDI devices: the scan, and a reader and a writer per device.
pub(super) struct PortThreads {
    pub(super) table: Arc<Mutex<PortTable>>,
    pub(super) ins: Vec<Arc<Ring<[u8; 3], 256>>>,
    pub(super) keys: Vec<Arc<DinRing>>,
    pub(super) progs: Vec<&'static DinRing>,
    pub(super) timed: Vec<Arc<TimedRing>>,
    /// Per port: its reader, its writer runs.
    pub(super) alive: Arc<[[AtomicBool; 2]; MAX_PORTS]>,
    pub(super) rt: bool,
    pub(super) sh: &'static Shared,
}

/// Looks for USB MIDI devices every two seconds and opens the new ones. One that fails to open
/// is tried again on the next look.
pub(super) fn ports_thread(skip: Vec<u32>, t: PortThreads) {
    let mut found = Vec::new();
    loop {
        found = live::ports::scan(Path::new("/proc/asound"), &skip, &found);
        let open = t.table.lock().unwrap_or_else(|e| e.into_inner()).update(&found);
        for (id, f) in open {
            let i = id as usize;
            eprintln!("lived: MIDI device {} ({}) as port {id}", f.name, f.dev);
            let mut failed = false;
            if f.input && !t.alive[i][0].load(Ordering::Acquire) {
                match MidiIn::open(&f.dev) {
                    Ok(port) => {
                        t.alive[i][0].store(true, Ordering::Release);
                        let (ring, alive, table, name, rt_on, sh) = (t.ins[i].clone(), t.alive.clone(), t.table.clone(), f.name.clone(), t.rt, t.sh);
                        std::thread::spawn(move || port_in_thread(id, name, port, ring, alive, table, rt_on, sh));
                    }
                    Err(e) => {
                        eprintln!("lived: {}: {e}", f.name);
                        failed = true;
                    }
                }
            }
            if f.output && !t.alive[i][1].load(Ordering::Acquire) {
                match MidiOut::open(&f.dev) {
                    Ok(out) => {
                        t.alive[i][1].store(true, Ordering::Release);
                        let (k, p, alive, table, name) = (t.keys[i].clone(), t.progs[i], t.alive.clone(), t.table.clone(), f.name.clone());
                        let tm = t.timed[i].clone();
                        std::thread::spawn(move || port_out_thread(id, name, out, k, p, tm, alive, table));
                    }
                    Err(e) => {
                        eprintln!("lived: {}: {e}", f.name);
                        failed = true;
                    }
                }
            }
            if failed {
                t.table.lock().unwrap_or_else(|e| e.into_inner()).lost(id);
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Looks for a USB audio input every two seconds; opens the first one found and reads it into
/// `src` until it is unplugged, stalls for two seconds, or fails, then looks again.
pub(super) fn usb_audio_thread(skip: Vec<u32>, src: Arc<UsbIn>, status: Arc<Mutex<live::usbaudio::Status>>, rt_on: bool) {
    if rt_on {
        rt::setup("lived-usbaudio", Some(profile().cpus.midi), MIDI_PRIO - 5);
    }
    let mut failed: Option<String> = None;
    let mut buf = Vec::with_capacity(8192);
    loop {
        let found = live::usbaudio::scan(Path::new("/proc/asound"), &skip);
        let Some(f) = found.into_iter().next() else {
            failed = None;
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let mut cap = match UsbCapture::open(&f.dev) {
            Ok(c) => c,
            Err(e) => {
                // Said once per device, tried again on the next look.
                if failed.as_deref() != Some(&f.dev) {
                    eprintln!("lived: USB audio {} ({}): {e}", f.name, f.dev);
                    failed = Some(f.dev.clone());
                }
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        failed = None;
        eprintln!("lived: USB audio in {} ({}): {} Hz, {} ch, {:?}, period {}", f.name, f.dev, cap.rate, cap.channels, cap.format, cap.period);
        src.connect(cap.rate, cap.period as u32);
        status.lock().unwrap_or_else(|e| e.into_inner()).set(Some(live::usbaudio::Device { name: f.name.clone(), rate: cap.rate, channels: cap.channels }));
        let mut quiet_since: Option<Instant> = None;
        loop {
            match cap.read(100, &mut buf) {
                Ok(_) => {
                    quiet_since = None;
                    src.push(&buf);
                }
                Err(UsbReadError::Timeout) => {
                    let t = *quiet_since.get_or_insert_with(Instant::now);
                    if t.elapsed() > Duration::from_secs(2) {
                        eprintln!("lived: USB audio {}: no audio for 2 s: closed", f.name);
                        break;
                    }
                }
                Err(UsbReadError::Gone(e)) => {
                    eprintln!("lived: USB audio {}: {e}: gone", f.name);
                    break;
                }
            }
        }
        src.disconnect();
        status.lock().unwrap_or_else(|e| e.into_inner()).set(None);
        drop(cap);
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The USB gadget's playback device ("hw:3,0"): what a computer plugged into the MPC records.
pub(super) fn usb_gadget_dev(cards: &str) -> Option<String> {
    cards.lines().find_map(|line| {
        let (num, rest) = line.trim_start().split_once(' ')?;
        let card: u32 = num.parse().ok()?;
        let (_, desc) = rest.split_once("]: ")?;
        desc.trim_start().starts_with("UAC2_Gadget").then(|| format!("hw:{card},0"))
    })
}

/// Writes the main mix to the USB gadget while a computer records from it. The gadget only
/// takes audio while the computer reads, so a write that fails (or times out) closes it; it is
/// opened again two seconds later. Said once per kind of failure.
pub(super) fn usb_out_thread(out: Arc<UsbOut>) {
    const CHANNELS: usize = engine::usbout::CHANNELS;
    // u_audio (the gadget's driver) takes a period of at most one page (4096 bytes) and 4..16 of
    // them: at 24 × 4 bytes a frame that is at most 42 frames ("period size: Invalid argument"
    // with 128 and 256, seen 9 Dec).
    const TRIES: [(usize, usize); 3] = [(32, 16), (40, 16), (16, 16)];
    let mut said: Option<String> = None;
    let mut buf = vec![0i32; 256 * CHANNELS];
    loop {
        let dev = std::fs::read_to_string("/proc/asound/cards").ok().and_then(|c| usb_gadget_dev(&c));
        let Some(dev) = dev else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let mut last = Err(String::new());
        for (period, periods) in TRIES {
            last = Playback::open_channels(&dev, CHANNELS, period, periods).map(|p| (p, period));
            if last.is_ok() {
                break;
            }
        }
        let (mut pb, period) = match last {
            Ok(p) => p,
            Err(e) => {
                if said.as_deref() != Some(&e) {
                    eprintln!("lived: USB out {dev}: {e}");
                    said = Some(e);
                }
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        // Said once: reopened every 2 s while the computer does not record, the open and the
        // failed write would otherwise fill the journal (seen 9 Dec).
        if said.is_none() || said.as_deref().is_some_and(|w| !w.starts_with("write ") && w != "open") {
            eprintln!("lived: USB out {dev}: main mix on 1-2, the mixer strips on 3-4 .. 23-24 (period {period})");
            said = Some("open".into());
        }
        out.set_open(true);
        loop {
            out.take(period, &mut buf);
            if let Err(e) = pb.write(&buf[..period * CHANNELS]) {
                let now = format!("write {e}");
                if said.as_deref() != Some(&now) {
                    eprintln!("lived: USB out {dev}: {e}: closed until the computer listens again");
                    said = Some(now);
                }
                break;
            }
        }
        out.set_open(false);
        drop(pb);
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// A USB device's MIDI in, to the render loop as port `id`, until it is unplugged.
#[allow(clippy::too_many_arguments)]
pub(super) fn port_in_thread(id: u8, name: String, mut port: MidiIn, ring: Arc<Ring<[u8; 3], 256>>, alive: Arc<[[AtomicBool; 2]; MAX_PORTS]>, table: Arc<Mutex<PortTable>>, rt_on: bool, sh: &'static Shared) {
    if rt_on {
        rt::setup("lived-usbmidi", Some(profile().cpus.midi), MIDI_PRIO);
    }
    let mut parser = Parser::default();
    let mut clock = live::beat::ClockMeter::default();
    let mut buf = [0u8; 256];
    loop {
        match port.read(&mut buf) {
            Ok(n) => {
                for &b in &buf[..n] {
                    if b == 0xF8 {
                        clock_in_tick(&mut clock, sh);
                    }
                    if let Some(engine::midi::Parsed::Channel(m)) = parser.push(b) {
                        ring.push(m.0);
                    }
                }
            }
            Err(e) => {
                eprintln!("lived: {name}: {e}: gone");
                alive[id as usize][0].store(false, Ordering::Release);
                table.lock().unwrap_or_else(|e| e.into_inner()).lost(id);
                return;
            }
        }
    }
}

/// A USB device's MIDI out: what queued for it, each continuous controller at its latest value
/// (`live::din`), until it is unplugged. What queued while it was away is dropped, not played late.
#[allow(clippy::too_many_arguments)]
pub(super) fn port_out_thread(id: u8, name: String, mut out: MidiOut, keys: Arc<DinRing>, progs: &'static DinRing, timed: Arc<TimedRing>, alive: Arc<[[AtomicBool; 2]; MAX_PORTS]>, table: Arc<Mutex<PortTable>>) {
    while keys.pop().is_some() || progs.pop().is_some() || timed.pop().is_some() {}
    let (mut batch, mut buf) = (Vec::with_capacity(512), Vec::with_capacity(1536));
    let (mut pads, mut pad_bytes) = (live::din::Timed::default(), Vec::with_capacity(64));
    loop {
        // The pads' MIDI at its time (this thread looks every millisecond).
        while let Some(m) = timed.pop() {
            pads.push(m);
        }
        pads.due(rt::now_ns(), &mut pad_bytes);
        if !pad_bytes.is_empty() {
            if let Err(e) = out.send(&pad_bytes) {
                eprintln!("lived: {name}: {e}: gone");
                alive[id as usize][1].store(false, Ordering::Release);
                table.lock().unwrap_or_else(|e| e.into_inner()).lost(id);
                return;
            }
        }
        for r in [progs, &*keys] {
            batch.clear();
            while let Some(m) = r.pop() {
                batch.push(m);
            }
            live::din::coalesce(&mut batch);
            live::din::bytes(&batch, &mut buf);
            if !buf.is_empty() {
                if let Err(e) = out.send(&buf) {
                    eprintln!("lived: {name}: {e}: gone");
                    alive[id as usize][1].store(false, Ordering::Release);
                    table.lock().unwrap_or_else(|e| e.into_inner()).lost(id);
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Removes the `lived-<pid>` dirs of runs that ended without cleaning up.
pub(super) fn sweep_stale(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix("lived-")).and_then(|p| p.parse::<i32>().ok()) else {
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
