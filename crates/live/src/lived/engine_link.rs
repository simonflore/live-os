// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine's end of the link (`live::link`): what the brain asks of the plugin hosts, the
//! kits and parts it sends, and the brain itself, started as a child and started again when it
//! dies while the sound plays on.

use super::*;
use live::link::{Ask, KitReceiver, PortWire, Server, Tell};
use std::collections::HashSet;

pub(super) struct Link {
    pub(super) mgr: Arc<Mutex<HostManager>>,
    pub(super) slots: Vec<SlotId>,
    pub(super) block: u32,
    pub(super) rt: bool,
    pub(super) sh: &'static Shared,
    pub(super) ports: Arc<Mutex<PortTable>>,
    pub(super) usb: Arc<Mutex<live::usbaudio::Status>>,
    /// The kits and parts made here that the render loop has or will get: only these are freed.
    kits: HashSet<usize>,
    parts: HashSet<usize>,
}

impl Link {
    pub(super) fn new(mgr: Arc<Mutex<HostManager>>, slots: Vec<SlotId>, block: u32, rt: bool, sh: &'static Shared, ports: Arc<Mutex<PortTable>>, usb: Arc<Mutex<live::usbaudio::Status>>) -> Link {
        Link { mgr, slots, block, rt, sh, ports, usb, kits: HashSet::new(), parts: HashSet::new() }
    }

    /// One brain after another: each connects when it starts and is served until it is gone.
    pub(super) fn run(mut self, listener: UnixListener) {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            if let Err(e) = self.serve(conn) {
                eprintln!("lived: link: {e}");
            }
        }
    }

    fn serve(&mut self, conn: UnixStream) -> std::io::Result<()> {
        let mut srv = Server::new(conn)?;
        let mut kits = KitReceiver::default();
        // The slots this brain asked for while it was taking over a playing engine.
        let mut asked = [false; SLOTS];
        while let Some((ask, audio)) = srv.next()? {
            let tell = self.answer(ask, audio, &mut kits, &mut asked);
            srv.tell(&tell)?;
        }
        Ok(())
    }

    fn answer(&mut self, ask: Ask, audio: Vec<engine::sampler::Buf>, kits: &mut KitReceiver, asked: &mut [bool; SLOTS]) -> Tell {
        let slot_of = |slot: usize| self.slots.get(slot).copied().ok_or_else(|| Tell::Failed(format!("no slot {slot}")));
        match ask {
            Ask::Assign { slot, plugin, state, env, adopt } => {
                let id = match slot_of(slot) {
                    Ok(id) => id,
                    Err(t) => return t,
                };
                let rt = self.rt.then(|| RtSpec { cpu: Some(HOST_CPUS[slot % HOST_CPUS.len()]), prio: HOST_PRIO });
                let spec = HostSpec { plugin, state, block: self.block, rt };
                let mut m = self.mgr.lock().unwrap_or_else(|e| e.into_inner());
                if adopt {
                    asked[slot] = true;
                    if m.runs(id, &spec, env.as_deref()) {
                        return Tell::Kept(true);
                    }
                }
                if let Some(env) = env {
                    m.set_env(id, env); // kept for its restarts too
                }
                m.assign(id, spec);
                publish(&m, &self.slots, self.sh);
                Tell::Kept(false)
            }
            Ask::Release { slot } => self.with(slot, |m, id| m.release(id)),
            Ask::Restart { slot } => self.with(slot, |m, id| m.restart(id)),
            Ask::Remember { slot, state } => {
                let id = match slot_of(slot) {
                    Ok(id) => id,
                    Err(t) => return t,
                };
                let mut m = self.mgr.lock().unwrap_or_else(|e| e.into_inner());
                let same = m.spec(id).is_some_and(|s| s.state == state);
                m.set_state(id, state);
                Tell::Same(same)
            }
            Ask::Adopted => {
                let mut m = self.mgr.lock().unwrap_or_else(|e| e.into_inner());
                for (i, &id) in self.slots.iter().enumerate() {
                    if !asked[i] && m.spec(id).is_some_and(|s| !s.plugin.as_os_str().is_empty()) {
                        eprintln!("lived: slot {i}: the new brain does not use it: let go");
                        m.release(id);
                    }
                }
                publish(&m, &self.slots, self.sh);
                Tell::Done
            }
            Ask::Kit(w) => match kits.build(w, audio) {
                Ok(kit) => {
                    let h = live::pads::kit_to_addr(kit);
                    self.kits.insert(h);
                    Tell::Handle(h)
                }
                Err(e) => Tell::Failed(e),
            },
            Ask::Parts(p) => {
                let h = live::parts::to_addr(p);
                self.parts.insert(h);
                Tell::Handle(h)
            }
            Ask::FreeKit { handle } => {
                if self.kits.remove(&handle) {
                    // SAFETY: made by `kit_to_addr` above, and handed back by the render loop
                    // (through the brain) once it no longer plays from it; freed once.
                    drop(unsafe { live::pads::kit_from_addr(handle) });
                }
                Tell::Done
            }
            Ask::FreeParts { handle } => {
                if self.parts.remove(&handle) {
                    // SAFETY: as for the kits.
                    drop(unsafe { live::parts::from_addr(handle) });
                }
                Tell::Done
            }
            Ask::Ports => {
                let t = self.ports.lock().unwrap_or_else(|e| e.into_inner()).clone();
                Tell::Ports { ports: t.ports.into_iter().map(|p| PortWire { id: p.id, name: p.name, input: p.input, output: p.output, present: p.present }).collect(), gen: t.gen }
            }
            Ask::Usb => {
                let u = self.usb.lock().unwrap_or_else(|e| e.into_inner()).clone();
                Tell::Usb { device: u.device.map(|d| (d.name, d.rate, d.channels)), gen: u.gen }
            }
        }
    }

    fn with(&self, slot: usize, f: impl FnOnce(&mut HostManager, SlotId)) -> Tell {
        let Some(&id) = self.slots.get(slot) else { return Tell::Failed(format!("no slot {slot}")) };
        let mut m = self.mgr.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut m, id);
        publish(&m, &self.slots, self.sh);
        Tell::Done
    }
}

/// A brain that dies sooner than this after its start counts towards waiting longer.
const BRAIN_YOUNG: Duration = Duration::from_secs(10);
/// The wait before a brain is started again: short, and long after this many young deaths in a row.
const BRAIN_AGAIN: Duration = Duration::from_millis(300);
const BRAIN_AGAIN_SLOW: Duration = Duration::from_secs(5);
const BRAIN_YOUNG_DEATHS: u32 = 3;
/// After this many young deaths in a row no brain can be kept: the engine ends as failed, and
/// the supervisor's rules take over (a restart, then safe mode), as for any crash loop.
const BRAIN_GIVE_UP: u32 = 6;

/// Keeps a brain running beside the engine: `lived --brain <base>` with the engine's own
/// arguments. A brain that dies is started again, and takes over what plays (`Ask::Adopted`);
/// the engine goes on meanwhile. `done` is set once the brain has left after `brain_stop`.
pub(super) fn brain_keeper(argv: Vec<String>, base: PathBuf, sh: &'static Shared, done: Arc<AtomicBool>, pid: Arc<AtomicU32>) {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("lived: cannot find myself to start the brain: {e}");
            done.store(true, Ordering::Relaxed);
            return;
        }
    };
    let mut young = 0u32;
    loop {
        if sh.brain_stop.load(Ordering::Relaxed) {
            break;
        }
        let started = Instant::now();
        let mut child = match std::process::Command::new(&exe).arg("--brain").arg(&base).args(&argv).spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("lived: the brain did not start: {e}");
                std::thread::sleep(BRAIN_AGAIN_SLOW);
                continue;
            }
        };
        pid.store(child.id(), Ordering::Relaxed);
        eprintln!("lived: brain is pid {}", child.id());
        let status = child.wait();
        pid.store(0, Ordering::Relaxed);
        if sh.brain_stop.load(Ordering::Relaxed) {
            break;
        }
        young = if started.elapsed() < BRAIN_YOUNG { young + 1 } else { 0 };
        if young >= BRAIN_GIVE_UP {
            eprintln!("lived: the brain ended {young} times in a row right after its start: giving up");
            BRAIN_LOST.store(true, Ordering::Relaxed);
            break;
        }
        let wait = if young >= BRAIN_YOUNG_DEATHS { BRAIN_AGAIN_SLOW } else { BRAIN_AGAIN };
        match status {
            Ok(s) => eprintln!("lived: the brain ended ({s}): the sound plays on, a new brain starts in {} ms", wait.as_millis()),
            Err(e) => eprintln!("lived: the brain was lost ({e}): a new one starts in {} ms", wait.as_millis()),
        }
        std::thread::sleep(wait);
    }
    done.store(true, Ordering::Relaxed);
}
