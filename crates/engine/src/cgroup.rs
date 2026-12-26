// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A memory cap per plugin host (cgroup v2), so a plugin that keeps growing is the one stopped
//! when it passes its cap, not whichever host the kernel picks when the whole MPC runs out.
//! Seen 14 Dec 2026: a piano plugin kept something of every sound it had (243 -> 533 MB
//! unshared over a set tour) and the kernel, out of memory, stopped it mid-song, three times
//! in one evening. The kernel on the unit has the memory controller (cgroup v2) on.
//!
//! Ours: Live OS runs as a systemd unit with `Delegate=yes` (`live-start.sh`). The engine moves
//! the unit's processes into a leaf (`live`), turns the memory controller on for the unit's
//! children, and starts each host in its own child (`host-<n>`) with `memory.max` set and
//! `memory.oom.group` on: over its cap, that host alone is stopped (and the manager starts it
//! again with its sound). Off the MPC, or where any step is refused, there are no caps and
//! hosts start as before.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where cgroup v2 is mounted.
pub const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// The engine's processes move here, a leaf: a cgroup that hands controllers to its children
/// can hold no processes itself.
const LEAF: &str = "live";

/// The systemd unit Live OS runs as (`live-start.sh`).
const UNIT: &str = "mpc-live.service";

pub struct Caps {
    /// The unit's own cgroup (`mpc-live.service`).
    base: PathBuf,
    max_mb: u64,
}

impl Caps {
    /// Caps for this process's cgroup, `max_mb` per host. None off the MPC, without the memory
    /// controller or without the right to manage the cgroup (said on stderr).
    pub fn here(max_mb: u64) -> Option<Caps> {
        let text = fs::read_to_string("/proc/self/cgroup").ok()?;
        Caps::at(Path::new(CGROUP_ROOT), &text, max_mb)
    }

    /// As `here`, with the cgroup filesystem at `root` and `/proc/self/cgroup`'s text (tests).
    pub fn at(root: &Path, self_cgroup: &str, max_mb: u64) -> Option<Caps> {
        if max_mb == 0 {
            return None;
        }
        // cgroup v2 has one line, "0::/path".
        let rel = self_cgroup.lines().find_map(|l| l.strip_prefix("0::"))?.trim();
        let mut base = root.join(rel.trim_start_matches('/'));
        // Started again (an engine restart): already in our leaf, its parent is the unit's.
        if base.file_name().is_some_and(|n| n == LEAF) {
            base.pop();
        }
        // Only the Live OS unit, which is delegated to us: an engine started by hand (from a
        // login shell) must not rearrange cgroups systemd keeps.
        if base.file_name().is_none_or(|n| n != UNIT) {
            return None;
        }
        let controllers = fs::read_to_string(base.join("cgroup.controllers")).ok()?;
        if !controllers.split_whitespace().any(|c| c == "memory") {
            eprintln!("engine: no memory controller for {}: hosts start without a memory cap", base.display());
            return None;
        }
        match prepare(&base) {
            Ok(()) => Some(Caps { base, max_mb }),
            Err(e) => {
                eprintln!("engine: hosts start without a memory cap ({}: {e})", base.display());
                None
            }
        }
    }

    /// The cap per host, MB.
    pub fn max_mb(&self) -> u64 {
        self.max_mb
    }

    /// Prepares slot `slot`'s cgroup with its memory cap and returns the path to its
    /// `cgroup.procs` file. Passing this path to `vsthost --cgroup` lets the child join its own
    /// cgroup at startup before loading any plugin, so `HostManager::spawn` can use `posix_spawn`
    /// instead of `fork()` (avoiding COW faults and `mmap_write_lock` stalls in `mlockall()` `lived`).
    pub fn slot_procs_path(&self, slot: usize) -> io::Result<PathBuf> {
        let dir = self.base.join(format!("host-{slot}"));
        match fs::create_dir(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        fs::write(dir.join("memory.max"), (self.max_mb * 1024 * 1024).to_string())?;
        // Over its cap, the whole host goes (not one of its threads).
        let _ = fs::write(dir.join("memory.oom.group"), "1");
        Ok(dir.join("cgroup.procs"))
    }

    /// Slot `slot`'s cgroup with its cap set, and its `cgroup.procs` open for writing.
    pub fn slot(&self, slot: usize) -> io::Result<fs::File> {
        let procs = self.slot_procs_path(slot)?;
        fs::OpenOptions::new().write(true).open(procs)
    }

    /// How often slot `slot`'s host was stopped out of memory in its cgroup since Live OS
    /// started (at its cap, or by the kernel for the whole system).
    pub fn oom_kills(&self, slot: usize) -> u64 {
        oom_kills_in(&self.base.join(format!("host-{slot}")))
    }
}

/// Moves the calling process into the cgroup whose `cgroup.procs` is `procs` (cgroup v2: writing
/// "0" moves the writer). Async-signal-safe: for `CommandExt::pre_exec`.
pub fn join(procs: &fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: a plain write of two bytes to an open descriptor; no allocation.
    let n = unsafe { libc::write(procs.as_raw_fd(), b"0\n".as_ptr().cast(), 2) };
    if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The unit's processes go to the leaf, then its children get the memory controller. A process
/// started between the two makes the second step fail (EBUSY): tried a few times.
fn prepare(base: &Path) -> io::Result<()> {
    let leaf = base.join(LEAF);
    match fs::create_dir(&leaf) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let mut last = None;
    for _ in 0..5 {
        for pid in fs::read_to_string(base.join("cgroup.procs"))?.split_whitespace() {
            // One that has exited meanwhile is no error.
            let _ = fs::OpenOptions::new().write(true).open(leaf.join("cgroup.procs")).and_then(|mut f| f.write_all(pid.as_bytes()));
        }
        let on = fs::read_to_string(base.join("cgroup.subtree_control")).unwrap_or_default();
        if on.split_whitespace().any(|c| c == "memory") {
            return Ok(());
        }
        match fs::OpenOptions::new().write(true).open(base.join("cgroup.subtree_control")).and_then(|mut f| f.write_all(b"+memory")) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Err(last.unwrap_or_else(|| io::Error::other("memory controller not turned on")))
}

fn oom_kills_in(dir: &Path) -> u64 {
    fs::read_to_string(dir.join("memory.events"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("oom_kill ")?.trim().parse().ok()))
        .unwrap_or(0)
}

/// The cap per host when none is set: a third of the memory (Ours: on 4 GB, 1.3 GB; the largest
/// host seen on the unit held about 900 MB, the one that kept growing was stopped by the kernel
/// at about 950). `LIVE_HOST_MAX_MB` sets another, 0 none.
pub fn default_max_mb() -> u64 {
    if let Some(mb) = std::env::var("LIVE_HOST_MAX_MB").ok().and_then(|v| v.trim().parse().ok()) {
        return mb;
    }
    let total_kb: u64 = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemTotal:")?.trim().strip_suffix("kB")?.trim().parse().ok()))
        .unwrap_or(0);
    total_kb / 1024 / 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cgroup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("system.slice/mpc-live.service")).unwrap();
        d
    }

    fn unit(root: &Path) -> PathBuf {
        root.join("system.slice/mpc-live.service")
    }

    #[test]
    fn hosts_get_their_own_cgroup_with_a_cap() {
        let root = tmp("caps");
        let u = unit(&root);
        fs::write(u.join("cgroup.controllers"), "cpuset cpu io memory pids").unwrap();
        fs::write(u.join("cgroup.procs"), "100\n101\n").unwrap();
        fs::write(u.join("cgroup.subtree_control"), "").unwrap();
        let caps = Caps::at(&root, "0::/system.slice/mpc-live.service\n", 1300).expect("caps");
        assert_eq!(fs::read_to_string(u.join("cgroup.subtree_control")).unwrap(), "+memory");
        assert!(u.join("live").is_dir(), "a leaf for the unit's processes");
        fs::create_dir_all(u.join("host-3")).unwrap();
        fs::write(u.join("host-3/cgroup.procs"), "").unwrap();
        let procs = caps.slot_procs_path(3).unwrap();
        assert_eq!(procs, u.join("host-3/cgroup.procs"));
        caps.slot(3).unwrap();
        assert_eq!(fs::read_to_string(u.join("host-3/memory.max")).unwrap(), (1300u64 << 20).to_string());
        assert_eq!(fs::read_to_string(u.join("host-3/memory.oom.group")).unwrap(), "1");
        fs::write(u.join("host-3/memory.events"), "low 0\nhigh 0\nmax 4\noom 1\noom_kill 1\n").unwrap();
        assert_eq!(caps.oom_kills(3), 1);
        assert_eq!(caps.oom_kills(4), 0);
        // An engine started again finds itself in the leaf: the unit's cgroup is still the base.
        let again = Caps::at(&root, "0::/system.slice/mpc-live.service/live\n", 1300).expect("caps");
        assert_eq!(again.base, u);
    }

    #[test]
    fn no_caps_without_the_memory_controller_or_when_off() {
        let root = tmp("nocaps");
        let u = unit(&root);
        fs::write(u.join("cgroup.controllers"), "cpu pids").unwrap();
        assert!(Caps::at(&root, "0::/system.slice/mpc-live.service\n", 1300).is_none());
        fs::write(u.join("cgroup.controllers"), "memory").unwrap();
        assert!(Caps::at(&root, "0::/system.slice/mpc-live.service\n", 0).is_none(), "0: no caps");
        assert!(Caps::at(&root, "12:cpu:/x\n", 1300).is_none(), "cgroup v1: no caps");
        fs::create_dir_all(root.join("user.slice/session-1.scope")).unwrap();
        fs::write(root.join("user.slice/session-1.scope/cgroup.controllers"), "memory").unwrap();
        assert!(Caps::at(&root, "0::/user.slice/session-1.scope\n", 1300).is_none(), "started by hand: left alone");
    }
}
