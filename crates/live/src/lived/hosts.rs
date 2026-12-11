// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The brain's hands in the real world, from its own process: the plugin hosts through the
//! engine's link, and its words to the render loop, DIN and the lights through the shared rings.

use super::*;
use live::link::{Ask, Client, Tell};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The brain's end of the link. The engine going away is the end of the brain too: there is
/// nothing left to play, and the supervisor starts both again.
/// Each ask is a beat (`Shared::brain_beat`): a brain busy with many of them is no hung brain.
pub(super) struct Asker(pub(super) Client, pub(super) &'static Shared);

impl Asker {
    pub(super) fn ask(&mut self, a: &Ask) -> Tell {
        self.1.beat();
        let told = self.0.ask(a);
        self.1.beat();
        match told {
            Ok(Tell::Failed(e)) => {
                eprintln!("lived brain: the engine refused: {e}");
                Tell::Failed(e)
            }
            Ok(t) => t,
            Err(e) => gone(e),
        }
    }
}

pub(super) fn gone(e: std::io::Error) -> ! {
    eprintln!("lived brain: the engine is gone ({e}): leaving");
    std::process::exit(0);
}

/// The real plugin hosts: the engine's manager, asked over the link; what each slot is doing is
/// read from the shared memory, and a host's control socket is spoken to directly.
pub(super) struct RealHosts {
    pub(super) link: Rc<RefCell<Asker>>,
    pub(super) sh: &'static Shared,
    /// The engine's folder of slot files, and the slots' ids there.
    pub(super) base: PathBuf,
    /// This brain started beside a playing engine and is still asking for what it plays: a slot
    /// that runs exactly what is asked is kept.
    pub(super) adopting: bool,
    /// While adopting: the slots whose host was to come back with the very sound just
    /// remembered. It has that sound; setting it again would only cut what is playing.
    pub(super) has: HashMap<usize, PluginState>,
}

impl RealHosts {
    fn assign_env(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: Option<Vec<(String, String)>>) {
        self.has.remove(&slot);
        let told = self.link.borrow_mut().ask(&Ask::Assign { slot, plugin: plugin.to_path_buf(), state: state.clone(), env, adopt: self.adopting });
        if told == Tell::KeptOtherSound {
            // The host plays an edit the old brain never saved: give it the saved sound without
            // restarting it, so what plays matches the screen and nothing is cut.
            self.call(slot, Req::SetState { state: state.clone() });
        }
    }

    /// The brain has asked for all it plays now.
    pub(super) fn adopted(&mut self) {
        if self.adopting {
            self.link.borrow_mut().ask(&Ask::Adopted);
            self.adopting = false;
            self.has.clear();
        }
    }
}

impl Hosts for RealHosts {
    fn assign(&mut self, slot: usize, plugin: &Path, state: &PluginState) {
        self.assign_env(slot, plugin, state, None);
    }
    fn assign_with(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)]) {
        self.assign_env(slot, plugin, state, Some(env.to_vec()));
    }
    fn release(&mut self, slot: usize) {
        self.has.remove(&slot);
        self.link.borrow_mut().ask(&Ask::Release { slot });
    }
    fn status(&self, slot: usize) -> SlotStatus {
        match self.sh.status.get(slot).map(|s| s.load(Ordering::Relaxed)) {
            Some(ST_OK) => SlotStatus::Ok,
            Some(ST_STOPPED) => SlotStatus::Stopped,
            Some(ST_LOADING) => SlotStatus::Loading,
            _ => SlotStatus::Empty,
        }
    }
    fn remember(&mut self, slot: usize, state: &PluginState) {
        let same = self.link.borrow_mut().ask(&Ask::Remember { slot, state: state.clone() }) == Tell::Same(true);
        if self.adopting && same {
            self.has.insert(slot, state.clone());
        } else {
            self.has.remove(&slot);
        }
    }
    fn rss_mb(&self, slot: usize) -> Option<u64> {
        let pid = self.sh.pid.get(slot).map(|p| p.load(Ordering::Relaxed)).filter(|&p| p != 0)?;
        let st = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let kb: u64 = st.lines().find_map(|l| l.strip_prefix("VmRSS:")?.trim().strip_suffix("kB")?.trim().parse().ok())?;
        Some(kb / 1024)
    }
    fn restart(&mut self, slot: usize) {
        self.has.remove(&slot);
        self.link.borrow_mut().ask(&Ask::Restart { slot });
    }
    fn engine_stats(&self) -> Option<live::brain::RawStats> {
        let st = &self.sh.stats;
        if st.gen.load(Ordering::Acquire) == 0 {
            return None; // the engine has not published yet
        }
        let slots = (0..SLOTS)
            .map(|i| {
                let pid = self.sh.pid[i].load(Ordering::Relaxed);
                let cpu = st.cpu[i].load(Ordering::Relaxed);
                live::brain::RawSlot {
                    cpu: (cpu != CPU_NONE).then_some(cpu as u32),
                    peak_us: st.peak_us[i].load(Ordering::Relaxed),
                    p99_us: st.p99_us[i].load(Ordering::Relaxed),
                    faults: (pid != 0).then(|| stats::proc_stat(pid).map(|(f, _)| f)).flatten(),
                    rss_mb: if pid != 0 { self.rss_mb(i) } else { None },
                }
            })
            .collect();
        Some(live::brain::RawStats {
            block: st.block.load(Ordering::Relaxed),
            period_us: st.period_us.load(Ordering::Relaxed),
            slots,
            core_us: (0..CPUS).map(|c| st.core_us[c].load(Ordering::Relaxed)).collect(),
            cpu_ticks: stats::cpu_busy(),
            mem: stats::meminfo(),
        })
    }
    fn mem_free_mb(&self) -> Option<u64> {
        let m = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = m.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().strip_suffix("kB")?.trim().parse().ok())?;
        Some(kb / 1024)
    }
    fn call(&mut self, slot: usize, req: Req) -> Option<Resp> {
        if let Req::SetState { state } = &req {
            if self.has.remove(&slot).is_some_and(|s| s == *state) {
                return Some(Resp::Ok); // it plays this already (see `has`)
            }
        }
        let path = hostlink::ctl::path_for(&HostManager::slot_file(&self.base, SlotId(slot as u32), "shm"));
        self.sh.beat();
        let answer = hostlink::ctl::call(&path, &req, CTL_TIMEOUT);
        self.sh.beat();
        match answer {
            Ok(Resp::Error { message }) => {
                eprintln!("lived: slot {slot}: {message}");
                None
            }
            Ok(r) => Some(r),
            Err(_) => None,
        }
    }
}

pub(super) struct RealOut {
    pub(super) link: Rc<RefCell<Asker>>,
    pub(super) sh: &'static Shared,
}

impl RealOut {
    fn push(&mut self, c: ToRender) {
        if !self.sh.to_render.push(c) {
            eprintln!("lived: render ring full, dropped {c:?}");
        }
    }
}

impl Out for RealOut {
    fn render(&mut self, c: ToRender) {
        match c {
            // A kit and a song's parts are built in the engine's process; the ring carries the
            // engine's handle where the brain's own address was (`live::link`).
            ToRender::Kit(addr) => {
                // SAFETY: the brain made this address with `kit_to_addr` for this call, once.
                let kit = unsafe { live::pads::kit_from_addr(addr) };
                self.sh.beat();
                let told = self.link.borrow_mut().0.kit(&kit);
                self.sh.beat();
                match told {
                    Ok(Tell::Handle(h)) => self.push(ToRender::Kit(h)),
                    Ok(t) => eprintln!("lived brain: kit not sent: {t:?}"),
                    Err(e) => gone(e),
                }
            }
            ToRender::Parts { addr, transpose } if addr != 0 => {
                // SAFETY: as for the kit, from `live::parts::to_addr`.
                let parts = unsafe { live::parts::from_addr(addr) };
                let told = self.link.borrow_mut().ask(&Ask::Parts(parts));
                if let Tell::Handle(h) = told {
                    self.push(ToRender::Parts { addr: h, transpose });
                }
            }
            c => self.push(c),
        }
    }
    fn din(&mut self, b: &[u8]) {
        self.midi(PORT_DIN, b);
    }
    fn led(&mut self, l: Led) {
        self.sh.leds.push(l);
    }
    fn footswitch_reversed(&mut self, on: bool) {
        self.sh.footswitch_reversed.store(on, Ordering::Relaxed);
    }
    fn midi(&mut self, port: u8, b: &[u8]) {
        let Some(r) = self.sh.progs.get(port as usize) else { return };
        let mut m = [0u8; 3];
        let n = b.len().min(3);
        m[..n].copy_from_slice(&b[..n]);
        r.push((m, n as u8));
    }
}
