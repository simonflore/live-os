// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The memory the engine and the brain both map: the rings between them, the meters, the plugin
//! slots' status. The engine makes it at start (`Shared::create`), each brain it starts opens it
//! (`Shared::open`). The slow path beside it is the socket of `live::link`.
//!
//! Both sides are this one binary (`lived` starts itself with `--brain`), so the layout is the
//! same on both; the size and a version are checked all the same. Nothing in it is a pointer: a
//! kit or a song's parts ride in the rings as handles the engine made (`live::link`).

use super::*;

/// Says the file is ours and which layout it has; raise it with any change to `Shared`.
const MAGIC: u64 = 0x4c49_5645_4c4e_4b06; // "LIVELNK", layout 6: loudness hops for Level match

/// What a plugin slot is doing, for `Hosts::status`, kept up by the engine's ticker.
pub(super) const ST_EMPTY: u8 = 0;
pub(super) const ST_LOADING: u8 = 1;
pub(super) const ST_OK: u8 = 2;
pub(super) const ST_STOPPED: u8 = 3;

#[repr(C)]
pub(super) struct Shared {
    magic: u64,
    size: u64,
    pub(super) to_render: Ring<ToRender, 512>,
    pub(super) from_render: Ring<FromRender, 1024>,
    pub(super) meters: Meters,
    pub(super) leds: LedRing,
    /// Each MIDI device's ring for messages outside the keys (programs, volumes).
    pub(super) progs: [DinRing; MAX_PORTS],
    /// MAIN VOLUME's last report (`VolumeFile`).
    pub(super) knob: AtomicU8,
    /// The engine is stopping: the brain saves what it should and leaves.
    pub(super) brain_stop: AtomicBool,
    /// Per slot: `ST_*` and its host's pid (0: none).
    pub(super) status: [AtomicU8; SLOTS],
    pub(super) pid: [AtomicU32; SLOTS],
    /// Count changes of the MIDI devices and of the USB audio input, so the brain asks again.
    pub(super) ports_gen: std::sync::atomic::AtomicU64,
    pub(super) usb_gen: std::sync::atomic::AtomicU64,
    /// Brains started so far: the second and later ones started beside a playing engine.
    pub(super) brains: AtomicU32,
    /// The brain's beat: one more at each pass of its loop and at each link ask or host call,
    /// so the keeper sees a hung brain (`engine_link::BRAIN_HANG`) and the engine a save on a
    /// stop that still moves (`engine_link::SaveWait`).
    pub(super) brain_beat: std::sync::atomic::AtomicU64,
    /// The brain has done its start and runs its loop; the keeper clears it before each start.
    pub(super) brain_ready: AtomicBool,
    /// The footswitch reads the wrong way round: the brain's setting
    /// (`sounds::Global::footswitch_reversed`), read by the engine for each footswitch message.
    pub(super) footswitch_reversed: AtomicBool,
    /// Incoming MIDI clock (`sounds::TempoSource::MidiClock`): the tempo of the last beat of
    /// ticks on any input (f64 bits, 0 none) and when the last tick came (`common::rt::now_ns()`).
    pub(super) clock_in_bpm: std::sync::atomic::AtomicU64,
    pub(super) clock_in_ns: std::sync::atomic::AtomicU64,
    /// The engine stats (`stats::publish`), kept up by the ticker.
    pub(super) stats: HostStats,
    /// The slots playing together, a bit each: the step playing and the next (`Hosts::together`).
    pub(super) together: [std::sync::atomic::AtomicU64; 2],
}

/// What the engine knows of its plugin hosts' timing, for the brain's stats sheet. Times are µs.
#[repr(C)]
pub(super) struct HostStats {
    /// Per slot: the CPU its host is pinned to (`CPU_NONE`: unpinned)...
    pub(super) cpu: [AtomicU8; SLOTS],
    /// ...its longest and its 99th percentile process call over its timing ring (the last
    /// `hostlink::region::RING_LEN` periods)...
    pub(super) peak_us: [AtomicU32; SLOTS],
    pub(super) p99_us: [AtomicU32; SLOTS],
    /// ...and how many of those took longer than a period.
    pub(super) over: [AtomicU32; SLOTS],
    /// Per CPU: the busiest block of the hosts pinned to it, their times added up.
    pub(super) core_us: [AtomicU32; CPUS],
    /// Frames per block, one period (the time a block may take), and how many stats were
    /// published so far.
    pub(super) block: AtomicU32,
    pub(super) period_us: AtomicU32,
    pub(super) gen: AtomicU32,
}

/// `HostStats::cpu` for a host that is not pinned.
pub(super) const CPU_NONE: u8 = u8::MAX;
/// CPUs the stats cover (the RK3588S has 8).
pub(super) const CPUS: usize = 8;

impl Shared {
    /// Makes the file and fills it; it lives as long as the process.
    pub(super) fn create(path: &Path) -> Result<&'static Shared, String> {
        let p = map(path, true)?;
        // SAFETY: `p` is a fresh, zeroed, writable mapping of the size of `Shared`, aligned to a
        // page; each field is written in place before any reference to the whole is made.
        unsafe {
            use std::ptr::addr_of_mut as at;
            at!((*p).to_render).write(Ring::new(ToRender::Current(0)));
            at!((*p).from_render).write(Ring::new(FromRender::Next));
            at!((*p).meters).write(Meters::new());
            at!((*p).leds).write(Ring::new(Led::Pad { index: 0, rgb: [0; 3] }));
            for i in 0..MAX_PORTS {
                at!((*p).progs[i]).write(Ring::new(([0; 3], 0)));
            }
            at!((*p).knob).write(AtomicU8::new(live::volume::NONE));
            at!((*p).brain_stop).write(AtomicBool::new(false));
            for i in 0..SLOTS {
                at!((*p).status[i]).write(AtomicU8::new(ST_EMPTY));
                at!((*p).pid[i]).write(AtomicU32::new(0));
            }
            at!((*p).ports_gen).write(std::sync::atomic::AtomicU64::new(0));
            at!((*p).usb_gen).write(std::sync::atomic::AtomicU64::new(0));
            at!((*p).brains).write(AtomicU32::new(0));
            at!((*p).brain_beat).write(std::sync::atomic::AtomicU64::new(0));
            at!((*p).brain_ready).write(AtomicBool::new(false));
            at!((*p).footswitch_reversed).write(AtomicBool::new(false));
            at!((*p).clock_in_bpm).write(std::sync::atomic::AtomicU64::new(0));
            at!((*p).clock_in_ns).write(std::sync::atomic::AtomicU64::new(0));
            at!((*p).stats).write(HostStats {
                cpu: std::array::from_fn(|_| AtomicU8::new(CPU_NONE)),
                peak_us: std::array::from_fn(|_| AtomicU32::new(0)),
                p99_us: std::array::from_fn(|_| AtomicU32::new(0)),
                over: std::array::from_fn(|_| AtomicU32::new(0)),
                core_us: std::array::from_fn(|_| AtomicU32::new(0)),
                block: AtomicU32::new(0),
                period_us: AtomicU32::new(0),
                gen: AtomicU32::new(0),
            });
            at!((*p).together).write(std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)));
            at!((*p).size).write(std::mem::size_of::<Shared>() as u64);
            at!((*p).magic).write(MAGIC);
            Ok(&*p)
        }
    }

    /// Opens the engine's file. Err when it is not this build's.
    pub(super) fn open(path: &Path) -> Result<&'static Shared, String> {
        let p = map(path, false)?;
        // SAFETY: the mapping has the size of `Shared`; the engine filled every field before it
        // started a brain, and the two checked fields are plain numbers.
        unsafe {
            if (*p).magic != MAGIC || (*p).size != std::mem::size_of::<Shared>() as u64 {
                return Err(format!("{} is not this build's (the engine and the brain must be the same lived)", path.display()));
            }
            Ok(&*p)
        }
    }

    /// The brain is alive and moving (`brain_beat`).
    pub(super) fn beat(&self) {
        self.brain_beat.fetch_add(1, Ordering::Relaxed);
    }
}

fn map(path: &Path, create: bool) -> Result<*mut Shared, String> {
    use std::os::unix::io::AsRawFd;
    let size = std::mem::size_of::<Shared>();
    let f = std::fs::OpenOptions::new().read(true).write(true).create(create).truncate(create).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if create {
        f.set_len(size as u64).map_err(|e| format!("{}: {e}", path.display()))?;
    } else if f.metadata().map(|m| m.len()).unwrap_or(0) != size as u64 {
        return Err(format!("{} is not this build's (the engine and the brain must be the same lived)", path.display()));
    }
    // SAFETY: a shared mapping of a file we hold open; it is never unmapped.
    let p = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, f.as_raw_fd(), 0) };
    if p == libc::MAP_FAILED {
        return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
    }
    Ok(p as *mut Shared)
}

/// Writes each slot's status and pid where the brain reads them. Called under the manager's
/// lock: by the ticker after each tick, and by the link after each thing the brain asked for,
/// before it is answered.
pub(super) fn publish(m: &HostManager, slots: &[SlotId], sh: &Shared) {
    for (i, &id) in slots.iter().enumerate() {
        let st = if m.spec(id).is_none_or(|s| s.plugin.as_os_str().is_empty()) {
            ST_EMPTY
        } else {
            match m.state(id) {
                Some(HostState::Running) => ST_OK,
                Some(HostState::Stopped) => ST_STOPPED,
                _ => ST_LOADING,
            }
        };
        sh.status[i].store(st, Ordering::Relaxed);
        sh.pid[i].store(m.pid(id).unwrap_or(0), Ordering::Relaxed);
    }
}
