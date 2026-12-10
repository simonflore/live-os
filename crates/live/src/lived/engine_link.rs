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
                    match m.adopt(id, &spec, env.as_deref()) {
                        engine::Adopt::Same => return Tell::Kept(true),
                        engine::Adopt::OtherSound => return Tell::KeptOtherSound,
                        engine::Adopt::No => {}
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

/// A brain that dies sooner than this after its start died young. Ours: its start (the set, the
/// first song's sounds, taking over the hosts) and its first passes are the same work for every
/// new brain, so a death there comes back at each start; a brain that lived longer died of
/// something it met while playing, which the next one need not meet.
const BRAIN_YOUNG: Duration = Duration::from_secs(10);
/// The wait before a brain is started again.
const BRAIN_AGAIN: Duration = Duration::from_millis(300);
/// A brain that could not be started at all (no process: out of memory, the binary gone) is
/// tried again after this, twice as long after each failure in a row up to the cap, and given
/// up (as `BRAIN_GIVE_UP`) at the last try: about 15 s of trying.
const BRAIN_SPAWN_AGAIN: Duration = Duration::from_millis(500);
const BRAIN_SPAWN_MAX_WAIT: Duration = Duration::from_secs(8);
const BRAIN_SPAWN_TRIES: u32 = 6;
/// After this many young deaths in a row no brain can be kept: the engine ends with the safe
/// mode code (`final_code`), and superd starts safe mode. Without long waits in between, so it
/// happens within seconds; superd itself would need three engine crashes within 30 s.
const BRAIN_GIVE_UP: u32 = 3;

/// What the keeper does after a brain ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Start a new brain after this wait.
    Again(Duration),
    /// No brain can be kept: the engine ends (`BRAIN_LOST`).
    GiveUp,
}

/// The keeper's count of brains that died young, in a row.
#[derive(Debug, Default)]
struct Deaths {
    young: u32,
    /// Starts that failed in a row.
    unstarted: u32,
}

impl Deaths {
    /// A brain ended; `young`: it died young (`young`).
    fn ended(&mut self, young: bool) -> Next {
        self.unstarted = 0;
        self.young = if young { self.young + 1 } else { 0 };
        if self.young >= BRAIN_GIVE_UP {
            Next::GiveUp
        } else {
            Next::Again(BRAIN_AGAIN)
        }
    }

    /// A brain could not be started.
    fn not_started(&mut self) -> Next {
        self.unstarted += 1;
        if self.unstarted >= BRAIN_SPAWN_TRIES {
            return Next::GiveUp;
        }
        Next::Again(BRAIN_SPAWN_AGAIN.saturating_mul(1 << (self.unstarted - 1).min(16)).min(BRAIN_SPAWN_MAX_WAIT))
    }
}

/// A brain that ended before it was ready (`Shared::brain_ready`: its start done), or this soon
/// after its start, died young. A brain killed as hung during its start died young however long
/// that took: the next one does the same start.
fn died_young(ready: bool, lived: Duration) -> bool {
    !ready || lived < BRAIN_YOUNG
}

/// A brain whose beat (`Shared::brain_beat`) stands still this long is hung, and is ended and
/// started again. Ours: it beats each pass of its loop (every 8 ms or so) and at every link ask
/// and host call, which take under a second each (a host call times out at `CTL_TIMEOUT`); its
/// longest step without a beat is reading a kit's samples from storage, which can hold minutes
/// of audio per pad and take seconds. 30 s is far above that, and a hung brain (screen, steps,
/// pedals and knobs dead, the sound playing on) is noticed within half a minute.
const BRAIN_HANG: Duration = Duration::from_secs(30);
/// How often the keeper looks at the brain.
const BRAIN_LOOK: Duration = Duration::from_millis(100);

/// Whether a beat has stood still for `limit`.
pub(super) struct Watch {
    beat: u64,
    since: Instant,
    limit: Duration,
}

impl Watch {
    pub(super) fn new(beat: u64, now: Instant, limit: Duration) -> Watch {
        Watch { beat, since: now, limit }
    }

    /// The beat is `beat` now: true once it has not moved for the limit.
    pub(super) fn stalled(&mut self, beat: u64, now: Instant) -> bool {
        if beat != self.beat {
            self.beat = beat;
            self.since = now;
        }
        now.saturating_duration_since(self.since) >= self.limit
    }
}

/// On a stop, the brain writes every held song's edits: one host call per running sound (up to
/// `CTL_TIMEOUT` each, 32 slots) and a file per song, which can take longer than a fixed wait
/// (it was 8 s). The engine waits as long as the save moves (the brain's beat), and gives up
/// when it stands still for `SAVE_STALL` (one file written, or a pass of the loop that was busy
/// when the stop came, is well under that) or has taken `SAVE_MAX` in all, below superd's grace
/// after its SIGTERM (`supervisor::policy::TERM_GRACE`).
pub(super) const SAVE_STALL: Duration = Duration::from_secs(5);
pub(super) const SAVE_MAX: Duration = Duration::from_secs(25);

/// Why the engine stopped waiting for the brain's save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveEnd {
    Stalled,
    TooLong,
}

/// The engine's wait for a stopping brain (`SAVE_STALL`, `SAVE_MAX`).
pub(super) struct SaveWait {
    start: Instant,
    watch: Watch,
}

impl SaveWait {
    pub(super) fn new(beat: u64, now: Instant) -> SaveWait {
        SaveWait { start: now, watch: Watch::new(beat, now, SAVE_STALL) }
    }

    /// The brain's beat is `beat` now: Some once the wait is over.
    pub(super) fn over(&mut self, beat: u64, now: Instant) -> Option<SaveEnd> {
        if self.watch.stalled(beat, now) {
            Some(SaveEnd::Stalled)
        } else if now.saturating_duration_since(self.start) >= SAVE_MAX {
            Some(SaveEnd::TooLong)
        } else {
            None
        }
    }
}

/// lived's exit code: the one chosen, or safe mode when no brain could be kept (not on a stop
/// asked for: that is no failure).
pub(super) fn final_code(exit_code: u8, brain_lost: bool, stop_requested: bool) -> u8 {
    if brain_lost && exit_code == 0 && !stop_requested {
        EXIT_SAFE_MODE
    } else {
        exit_code
    }
}

/// A brain that a signal killed (SIGSEGV, SIGABRT, the OOM killer's SIGKILL) runs no panic hook,
/// so the keeper reports how it died: the signal's name and number, as lived's crash on its
/// `brain` thread, through the same queue and under the same yes as a panic (docs/reporting.md).
/// How long that brain lived goes to the journal only: the report's text is what its issue is
/// grouped by, and the same death at another age is the same issue. A brain that panicked
/// reported itself before it aborted and left a note: the note is taken here, so that death is
/// not reported twice. A brain the keeper ended as hung (`hung`) is reported as a hang. Gives
/// the queued file, if one was queued.
fn report_brain_death(root: &Path, run: &Path, pid: u32, signal: Option<i32>, lived: Duration, hung: bool) -> Option<PathBuf> {
    use common::reports::{self, Kind, Report};
    // Taken whatever the end was, so no note stays behind in the run folder.
    let panicked = reports::take_panic(run, pid).is_some();
    let sig = signal?;
    if panicked {
        return None;
    }
    let what = if hung {
        format!("hang: no progress for {} s in the brain", BRAIN_HANG.as_secs())
    } else {
        format!("{} (signal {sig}) in the brain", reports::signal_name(sig))
    };
    let mut r = Report::new(Kind::Crash, "lived", &what);
    r.thread = "brain".into();
    let queued = reports::queue(root, &r).ok()?.ok()?;
    eprintln!("lived: the brain's death ({what}, after {} s) waits as a crash report", lived.as_secs());
    Some(queued)
}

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
    let mut deaths = Deaths::default();
    // A brain's death waiting to be reported.
    let mut death: Option<Death> = None;
    loop {
        if sh.brain_stop.load(Ordering::Relaxed) {
            break;
        }
        let started = Instant::now();
        sh.brain_ready.store(false, Ordering::Relaxed);
        let mut child = match std::process::Command::new(&exe).arg("--brain").arg(&base).args(&argv).spawn() {
            Ok(c) => c,
            Err(e) => match deaths.not_started() {
                Next::Again(w) => {
                    eprintln!("lived: the brain did not start: {e}: trying again in {} ms", w.as_millis());
                    nap(sh, w);
                    continue;
                }
                Next::GiveUp => {
                    eprintln!("lived: the brain did not start: {e}: {BRAIN_SPAWN_TRIES} times in a row, giving up, to safe mode");
                    BRAIN_LOST.store(true, Ordering::Relaxed);
                    break;
                }
            },
        };
        let child_pid = child.id();
        pid.store(child_pid, Ordering::Relaxed);
        eprintln!("lived: brain is pid {child_pid}");
        // The last brain's death, once the new one is on its way.
        report_pending(&mut death);
        // Until it ends: a brain whose beat stands still is ended (once the engine is stopping,
        // the engine's own wait for the save decides).
        let mut watch = Watch::new(sh.brain_beat.load(Ordering::Relaxed), Instant::now(), BRAIN_HANG);
        let mut hung = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s),
                Ok(None) => {}
                Err(e) => break Err(e),
            }
            if !hung && !sh.brain_stop.load(Ordering::Relaxed) && watch.stalled(sh.brain_beat.load(Ordering::Relaxed), Instant::now()) {
                eprintln!("lived: the brain made no progress for {} s: ending it", BRAIN_HANG.as_secs());
                hung = true;
                let _ = child.kill();
            }
            std::thread::sleep(BRAIN_LOOK);
        };
        pid.store(0, Ordering::Relaxed);
        if sh.brain_stop.load(Ordering::Relaxed) {
            break;
        }
        let lived = started.elapsed();
        if let Ok(s) = &status {
            use std::os::unix::process::ExitStatusExt;
            death = Some((child_pid, s.signal(), lived, hung));
        }
        let wait = match deaths.ended(died_young(sh.brain_ready.load(Ordering::Relaxed), lived)) {
            Next::Again(w) => w,
            Next::GiveUp => {
                eprintln!("lived: the brain died young {BRAIN_GIVE_UP} times in a row: giving up, to safe mode");
                BRAIN_LOST.store(true, Ordering::Relaxed);
                break;
            }
        };
        match status {
            Ok(s) => eprintln!("lived: the brain ended ({s}): the sound plays on, a new brain starts in {} ms", wait.as_millis()),
            Err(e) => eprintln!("lived: the brain was lost ({e}): a new one starts in {} ms", wait.as_millis()),
        }
        nap(sh, wait);
    }
    report_pending(&mut death);
    done.store(true, Ordering::Relaxed);
}

/// Reports a brain's death that waits (`report_brain_death`). This thread only keeps the brain:
/// the files a report takes hold up no sound, but they would hold up the next brain's start.
fn report_pending(death: &mut Option<Death>) {
    if let Some((pid, signal, lived, hung)) = death.take() {
        report_brain_death(&common::reports::root(), &common::reports::run_dir(), pid, signal, lived, hung);
    }
}

/// A brain's death: its pid, the signal, how long it lived, whether it was ended as hung.
type Death = (u32, Option<i32>, Duration, bool);

/// Waits `d`, or less once the engine is stopping.
fn nap(sh: &Shared, d: Duration) {
    let t = Instant::now();
    while t.elapsed() < d && !sh.brain_stop.load(Ordering::Relaxed) {
        std::thread::sleep(d.saturating_sub(t.elapsed()).min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::reports::{self, Kind, Report};

    fn supervisor_grace() -> Duration {
        supervisor::policy::TERM_GRACE
    }

    #[test]
    fn three_young_deaths_in_a_row_give_up_at_once_and_an_old_brain_starts_the_count_again() {
        let mut d = Deaths::default();
        assert_eq!(d.ended(died_young(true, Duration::from_secs(1))), Next::Again(BRAIN_AGAIN));
        assert_eq!(d.ended(died_young(true, Duration::from_secs(2))), Next::Again(BRAIN_AGAIN));
        // No long waits on the way: superd must see the crash within its 30 s window.
        assert_eq!(d.ended(died_young(true, Duration::from_secs(3))), Next::GiveUp);
        // A brain that ran a while died of something it met while playing: the count starts over.
        let mut d = Deaths::default();
        d.ended(died_young(true, Duration::from_secs(1)));
        d.ended(died_young(true, Duration::from_secs(1)));
        assert_eq!(d.ended(died_young(true, Duration::from_secs(600))), Next::Again(BRAIN_AGAIN));
        assert_eq!(d.ended(died_young(true, Duration::from_secs(1))), Next::Again(BRAIN_AGAIN));
        assert_eq!(d.ended(died_young(true, Duration::from_secs(1))), Next::Again(BRAIN_AGAIN));
        assert_eq!(d.ended(died_young(true, Duration::from_secs(1))), Next::GiveUp);
        assert!(died_young(true, BRAIN_YOUNG - Duration::from_millis(1)) && !died_young(true, BRAIN_YOUNG));
    }

    #[test]
    fn a_stopping_brain_gets_as_long_as_its_save_moves_up_to_a_bound() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        // Many songs, each host's sound asked for in turn: the save moves all along and is not
        // cut at 8 s (the old fixed wait).
        let mut w = SaveWait::new(0, t0);
        for (i, ms) in (0..=12_000).step_by(400).enumerate() {
            assert_eq!(w.over(i as u64, at(ms)), None, "at {ms} ms");
        }
        // A save that stands still is given up after SAVE_STALL.
        assert_eq!(w.over(30, at(12_000) + SAVE_STALL - Duration::from_millis(1)), None);
        assert_eq!(w.over(30, at(12_000) + SAVE_STALL), Some(SaveEnd::Stalled));
        // One that keeps moving for ever still ends at SAVE_MAX.
        let mut w = SaveWait::new(0, t0);
        let mut b = 0;
        let mut end = None;
        for ms in (0..60_000).step_by(100) {
            b += 1;
            end = w.over(b, at(ms));
            if end.is_some() {
                assert_eq!(ms, SAVE_MAX.as_millis() as u64);
                break;
            }
        }
        assert_eq!(end, Some(SaveEnd::TooLong));
        // superd's grace after its SIGTERM is longer than the longest save.
        assert!(SAVE_MAX + Duration::from_secs(2) <= supervisor_grace());
    }

    #[test]
    fn a_brain_whose_beat_stands_still_too_long_is_hung() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut w = Watch::new(5, t0, BRAIN_HANG);
        assert!(!w.stalled(5, at(1)));
        // Each beat starts the wait again: a long load that keeps going is no hang.
        assert!(!w.stalled(6, at(25)));
        assert!(!w.stalled(7, at(50)));
        assert!(!w.stalled(7, at(50) + BRAIN_HANG - Duration::from_millis(1)));
        assert!(w.stalled(7, at(50) + BRAIN_HANG));
        // No longer than its busiest legitimate step, and long enough for it: one host call or
        // link ask is under a second, reading a kit's samples a few seconds.
        assert!(BRAIN_HANG >= Duration::from_secs(20) && BRAIN_HANG <= Duration::from_secs(60));
    }

    #[test]
    fn a_brain_that_dies_before_it_is_ready_died_young_however_long_it_took() {
        // Killed as hung during its start, 40 s after it: the next start does the same.
        assert!(died_young(false, Duration::from_secs(40)));
        assert!(died_young(true, Duration::from_secs(1)));
        assert!(!died_young(true, Duration::from_secs(40)));
    }

    #[test]
    fn a_brain_that_cannot_be_started_is_tried_less_and_less_often_then_given_up() {
        let mut d = Deaths::default();
        let waits: Vec<Next> = (0..BRAIN_SPAWN_TRIES).map(|_| d.not_started()).collect();
        let s = |ms| Next::Again(Duration::from_millis(ms));
        assert_eq!(waits, vec![s(500), s(1000), s(2000), s(4000), s(8000), Next::GiveUp]);
        // One that started (and ended old) starts the count again.
        let mut d = Deaths::default();
        d.not_started();
        d.not_started();
        d.ended(false);
        assert_eq!(d.not_started(), s(500));
        // The wait never grows past its cap.
        assert!(BRAIN_SPAWN_MAX_WAIT >= Duration::from_secs(8));
    }

    #[test]
    fn a_lost_brain_ends_the_engine_with_the_safe_mode_code() {
        // superd enters safe mode on exit 11 at once (supervisor::policy::EXIT_SAFE_MODE).
        assert_eq!(final_code(0, true, false), EXIT_SAFE_MODE);
        assert_eq!(i32::from(EXIT_SAFE_MODE), supervisor::policy::EXIT_SAFE_MODE);
        // A stop asked for, or a code already chosen (power off, stock), wins.
        assert_eq!(final_code(0, true, true), 0);
        assert_eq!(final_code(12, true, false), 12);
        assert_eq!(final_code(0, false, false), 0);
    }

    #[test]
    fn a_brain_killed_by_a_signal_is_reported_once_and_only_with_the_players_yes() {
        let d = std::env::temp_dir().join(format!("lived-brain-death-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (root, run) = (d.join("root"), d.join("run"));
        std::fs::create_dir_all(root.join("live")).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        // Reports are only queued for a unit that has somewhere to send them.
        std::fs::write(root.join("live/report.dsn"), "https://k@example.invalid/1\n").unwrap();
        // Not asked yet: nothing is queued.
        assert!(report_brain_death(&root, &run, 41, Some(11), Duration::from_secs(42), false).is_none());
        assert!(reports::pending(&root).is_empty());
        reports::set_crashes(&root, true).unwrap();
        // An end with an exit code is no death by signal.
        assert!(report_brain_death(&root, &run, 41, None, Duration::from_secs(42), false).is_none());
        assert!(reports::pending(&root).is_empty());
        // SIGSEGV after 42 s: one crash report with the signal's name and number, from the brain.
        assert!(report_brain_death(&root, &run, 41, Some(11), Duration::from_secs(42), false).is_some());
        let waiting = reports::pending(&root);
        assert_eq!(waiting.len(), 1);
        let r = waiting[0].1.clone();
        assert_eq!((r.kind, r.process.as_str(), r.thread.as_str()), (Kind::Crash, "lived", "brain"));
        assert!(r.what.starts_with("SIGSEGV") && r.what.contains("signal 11"), "{}", r.what);
        // The time it lived is no part of the text the reports group by: the same death at
        // another age is the same fault, which waits once in the outbox.
        assert!(!r.what.contains("42"), "{}", r.what);
        assert!(report_brain_death(&root, &run, 43, Some(11), Duration::from_secs(7), false).is_none());
        assert_eq!(reports::pending(&root).len(), 1);
        // A brain that panicked reported itself before it aborted: its SIGABRT is not a second
        // report, and the note it left is cleared.
        reports::leave_panic(&run, 42, &Report::new(Kind::Panic, "lived", "boom"));
        assert!(report_brain_death(&root, &run, 42, Some(6), Duration::from_secs(1), false).is_none());
        assert!(!reports::panic_note(&run, 42).exists());
        assert_eq!(reports::pending(&root).len(), 1);
        // A hung brain the keeper killed is reported as a hang, not as the SIGKILL it got.
        assert!(report_brain_death(&root, &run, 44, Some(9), Duration::from_secs(90), true).is_some());
        let hang = reports::pending(&root).into_iter().map(|(_, r)| r.what).find(|w| w.starts_with("hang")).unwrap_or_default();
        assert!(hang.contains("brain") && !hang.contains("90"), "{hang}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
