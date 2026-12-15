// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Real-time setup for the audio thread. Every step is best effort: a failure prints one
//! warning line on stderr and the run goes on, marked as not real-time.
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct RtStatus {
    pub fifo: bool,
    pub affinity: bool,
    pub mlocked: bool,
}

impl RtStatus {
    pub fn all(&self) -> bool {
        self.fifo && self.affinity && self.mlocked
    }
}

fn warn(who: &str, step: &str) {
    eprintln!("{who}: warning: {step} failed ({}); timings are not real-time", std::io::Error::last_os_error());
}

/// How `setup_with` locks the process's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// Every page mapped now and later, brought in at once (`MCL_CURRENT | MCL_FUTURE`). Each
    /// thread's whole stack is brought in and locked too: 8 MB for a C or C++ thread.
    All,
    /// Every page as it is first touched, and the pages in use now (adds `MCL_ONFAULT`): a page
    /// nobody touches takes no memory. Measured 2026-12-14 in a test process with four idle
    /// threads: 34 MB resident with `All`, 1 MB with this. But what was mapped and not touched
    /// yet (sample files, large zeroed buffers) faults in later, on whichever thread touches it
    /// first, the audio thread included: opt-in only. The calling thread's stack is touched first
    /// (`STACK_TOUCH`).
    OnFault,
}

/// How much of the calling thread's stack `Lock::OnFault` brings in up front.
const STACK_TOUCH: usize = 256 * 1024;

/// SCHED_FIFO at `prio` for the calling thread, pinned to `cpu` (when given), memory locked
/// for the whole process. `who` prefixes the warnings.
pub fn setup(who: &str, cpu: Option<usize>, prio: i32) -> RtStatus {
    setup_with(who, cpu, prio, Lock::All)
}

/// `setup`, locking memory the way `lock` says.
pub fn setup_with(who: &str, cpu: Option<usize>, prio: i32, lock: Lock) -> RtStatus {
    let rc = unsafe {
        let mut p: libc::sched_param = std::mem::zeroed();
        p.sched_priority = prio;
        libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_FIFO, &p)
    };
    let fifo = rc == 0;
    if !fifo {
        eprintln!(
            "{who}: warning: SCHED_FIFO failed ({}); timings are not real-time",
            std::io::Error::from_raw_os_error(rc)
        );
    }
    let affinity = match cpu {
        None => true,
        Some(c) => {
            let ok = pin(c);
            if !ok {
                warn(who, &format!("pinning to CPU {c}"));
            }
            ok
        }
    };
    let mlocked = lock_memory(lock);
    if !mlocked {
        warn(who, "mlockall");
    }
    RtStatus { fifo, affinity, mlocked }
}

/// A helper thread that must keep up but may wait for the audio: SCHED_FIFO at `prio` (below
/// the audio's) on any of `cpus`. Best effort: a failed step prints one warning line on stderr.
#[cfg(target_os = "linux")]
pub fn helper(who: &str, cpus: &[usize], prio: i32) -> bool {
    unsafe {
        let mut p: libc::sched_param = std::mem::zeroed();
        p.sched_priority = prio;
        let rc = libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_FIFO, &p);
        if rc != 0 {
            eprintln!("{who}: warning: SCHED_FIFO failed ({})", std::io::Error::from_raw_os_error(rc));
        }
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for &c in cpus.iter().filter(|&&c| c < libc::CPU_SETSIZE as usize) {
            libc::CPU_SET(c, &mut set);
        }
        let pinned = libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0;
        if !pinned {
            warn(who, "pinning");
        }
        rc == 0 && pinned
    }
}

#[cfg(not(target_os = "linux"))]
pub fn helper(_who: &str, _cpus: &[usize], _prio: i32) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn pin(cpu: usize) -> bool {
    if cpu >= libc::CPU_SETSIZE as usize {
        return false;
    }
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu, &mut set);
        libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0
    }
}

#[cfg(not(target_os = "linux"))]
fn pin(_cpu: usize) -> bool {
    false
}

/// Moves the threads of process `pid` that are pinned to `from` alone (its audio thread) to
/// `to`. True when at least one moved. Needs the right to change the process's affinity (root
/// on the unit).
#[cfg(target_os = "linux")]
pub fn repin(pid: u32, from: usize, to: usize) -> bool {
    if from >= libc::CPU_SETSIZE as usize || to >= libc::CPU_SETSIZE as usize {
        return false;
    }
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return false };
    let mut moved = false;
    for t in tasks.flatten() {
        let Some(tid) = t.file_name().to_str().and_then(|s| s.parse::<libc::pid_t>().ok()) else { continue };
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            if libc::sched_getaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
                continue;
            }
            if libc::CPU_COUNT(&set) != 1 || !libc::CPU_ISSET(from, &set) {
                continue;
            }
            let mut to_set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(to, &mut to_set);
            moved |= libc::sched_setaffinity(tid, std::mem::size_of::<libc::cpu_set_t>(), &to_set) == 0;
        }
    }
    moved
}

#[cfg(not(target_os = "linux"))]
pub fn repin(_pid: u32, _from: usize, _to: usize) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn lock_memory(lock: Lock) -> bool {
    if lock == Lock::OnFault {
        if unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE | libc::MCL_ONFAULT) } == 0 {
            touch_stack();
            return true;
        }
        // A kernel without MCL_ONFAULT (before 4.4) refuses it: lock it all, as before.
    }
    unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) == 0 }
}

/// Writes `STACK_TOUCH` bytes of the calling thread's stack, so those pages are in and locked.
#[cfg(target_os = "linux")]
#[inline(never)]
fn touch_stack() {
    let mut buf = [0u8; STACK_TOUCH];
    for i in (0..STACK_TOUCH).step_by(4096) {
        // Volatile: the writes must happen, though nothing reads them.
        unsafe { std::ptr::write_volatile(buf.as_mut_ptr().add(i), 1) };
    }
    std::hint::black_box(&buf);
}

#[cfg(not(target_os = "linux"))]
fn lock_memory(_lock: Lock) -> bool {
    false
}

/// Denormals flush to zero on this thread (aarch64: FPCR bit 24).
pub fn flush_to_zero() {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let mut fpcr: u64;
        std::arch::asm!("mrs {0}, fpcr", out(reg) fpcr);
        fpcr |= 1 << 24;
        std::arch::asm!("msr fpcr, {0}", in(reg) fpcr);
    }
}

/// Sleep until `deadline_ns` on the monotonic clock.
#[cfg(target_os = "linux")]
pub fn sleep_until(deadline_ns: u64) {
    let ts = libc::timespec { tv_sec: (deadline_ns / 1_000_000_000) as _, tv_nsec: (deadline_ns % 1_000_000_000) as _ };
    unsafe {
        while libc::clock_nanosleep(libc::CLOCK_MONOTONIC, libc::TIMER_ABSTIME, &ts, std::ptr::null_mut()) == libc::EINTR {}
    }
}

/// macOS has no clock_nanosleep: a relative sleep on the same clock (Mac runs are tests only).
#[cfg(not(target_os = "linux"))]
pub fn sleep_until(deadline_ns: u64) {
    let now = now_ns();
    if deadline_ns > now {
        std::thread::sleep(std::time::Duration::from_nanos(deadline_ns - now));
    }
}

pub fn now_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repin_rejects_out_of_range_cpu_indices() {
        let pid = std::process::id();
        assert!(!repin(pid, usize::MAX, 0));
        assert!(!repin(pid, 0, usize::MAX));
        #[cfg(target_os = "linux")]
        {
            assert!(!repin(pid, libc::CPU_SETSIZE as usize, 0));
            assert!(!repin(pid, 0, libc::CPU_SETSIZE as usize));
        }
    }
}
