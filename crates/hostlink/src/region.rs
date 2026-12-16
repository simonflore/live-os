// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The mapped layout and the file that backs it (on the unit, a file on /dev/shm).

use std::fs::OpenOptions;
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use vst2::MAX_EVENTS;

/// "MPLH".
pub const MAGIC: u32 = 0x4D50_4C48;
/// 2: audio in (`in_frames`, `in_left`, `in_right`), for FX hosts. 3: `ctl_busy`. 4: `woke_events`,
/// `woke_input`.
pub const LAYOUT_VERSION: u32 = 4;
/// Frames per block the layout has room for.
pub const MAX_BLOCK: usize = 128;
/// Entries in the host's process-time ring.
pub const RING_LEN: usize = 1024;

/// Marks a job slot whose input or output is being written (the seqlock's odd state).
pub(crate) const SEQ_WRITING: u64 = u64::MAX;
/// A sequence field that holds no job yet.
pub(crate) const SEQ_EMPTY: u64 = u64::MAX - 1;
/// Set in `in_seq` by the host when it has taken the job; job numbers stay below it.
pub(crate) const SEQ_TAKEN: u64 = 1 << 62;

/// The host process's state as the header records it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HostState {
    Empty,
    Starting,
    Running,
    Stopped,
}

impl HostState {
    pub fn from_raw(v: u32) -> HostState {
        match v {
            1 => HostState::Starting,
            2 => HostState::Running,
            3 => HostState::Stopped,
            _ => HostState::Empty,
        }
    }

    pub fn to_raw(self) -> u32 {
        match self {
            HostState::Empty => 0,
            HostState::Starting => 1,
            HostState::Running => 2,
            HostState::Stopped => 3,
        }
    }
}

/// One job: the engine writes the input half, the host the output half.
///
/// `in_seq` holds the job number (`SEQ_TAKEN` or-ed in once the host took it), `SEQ_WRITING`
/// while the engine rewrites the input, or `SEQ_EMPTY`. `out_seq` holds the job whose audio is
/// in `left`/`right`, `SEQ_WRITING` while the host writes output, or `SEQ_EMPTY`. Payload cells
/// are atomics accessed with `Relaxed` ordering under the seqlock, so speculative reads before
/// confirming the sequence never cause non-atomic data races.
#[repr(C)]
pub struct JobSlot {
    pub in_seq: AtomicU64,
    /// Generation of the host that published the output.
    pub(crate) generation: AtomicU32,
    pub(crate) n_events: AtomicU32,
    /// Packed `MidiEvent`s (`delta_frames` in low 32 bits, `data[0..3]` in high 32 bits).
    pub(crate) events: [AtomicU64; MAX_EVENTS],
    /// Audio in for the job (an FX host's input), `in_frames` of it; 0 for none.
    pub(crate) in_frames: AtomicU32,
    pub(crate) in_left: [AtomicU32; MAX_BLOCK],
    pub(crate) in_right: [AtomicU32; MAX_BLOCK],
    pub out_seq: AtomicU64,
    pub(crate) process_ns: AtomicU64,
    pub(crate) left: [AtomicU32; MAX_BLOCK],
    pub(crate) right: [AtomicU32; MAX_BLOCK],
}

/// The whole mapping.
#[repr(C)]
pub struct SlotShared {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    pub max_block: AtomicU32,
    /// A `HostState` as 0..=3.
    pub state: AtomicU32,
    /// Bumped by the manager on every host restart; results of other generations are ignored.
    pub generation: AtomicU32,
    pub misses_in_row: AtomicU32,
    /// The last job the host took.
    pub taken_seq: AtomicU64,
    pub jobs: [JobSlot; 2],
    /// Host process time per job in ns, written at `ns_head % RING_LEN`.
    pub ns: [AtomicU64; RING_LEN],
    /// Count of entries ever pushed to `ns`.
    pub ns_head: AtomicU64,
    /// 1 while the host runs a control request (`ctl`) between blocks: a program or state load
    /// can take longer than the stall rule allows, and is not a hang.
    pub ctl_busy: AtomicU32,
    /// Blocks the host ran its plugin with MIDI in them, and blocks it ran with audio in above
    /// silence and no MIDI: why a host that should idle does not (`vst2::idle`). Counted since
    /// the host started.
    pub woke_events: AtomicU64,
    pub woke_input: AtomicU64,
}

const _: () = assert!(std::mem::size_of::<SlotShared>() < 64 * 1024);

/// A mapping of one slot file.
pub struct Region {
    ptr: *mut SlotShared,
}

// The mapping is only reached through atomics and the protocol in `proto`.
unsafe impl Send for Region {}
unsafe impl Sync for Region {}

const SIZE: usize = std::mem::size_of::<SlotShared>();

impl Region {
    /// Creates (or truncates) the file at `path`, sizes it to the layout and initialises the header.
    pub fn create(path: &Path, max_block: u32) -> io::Result<Region> {
        if max_block == 0 || max_block as usize > MAX_BLOCK {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("max_block {max_block} outside 1..={MAX_BLOCK}"),
            ));
        }
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        file.set_len(SIZE as u64)?;
        let region = Region { ptr: map(&file)? };
        let s = region.shared();
        s.version.store(LAYOUT_VERSION, Ordering::Relaxed);
        s.max_block.store(max_block, Ordering::Relaxed);
        s.state.store(HostState::Empty.to_raw(), Ordering::Relaxed);
        for job in &s.jobs {
            job.in_seq.store(SEQ_EMPTY, Ordering::Relaxed);
            job.out_seq.store(SEQ_EMPTY, Ordering::Relaxed);
        }
        s.magic.store(MAGIC, Ordering::Release);
        Ok(region)
    }

    /// Maps an existing slot file, checking its magic, layout version, and `max_block`.
    pub fn open(path: &Path) -> io::Result<Region> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        if file.metadata()?.len() < SIZE as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "slot file too small"));
        }
        let region = Region { ptr: map(&file)? };
        let s = region.shared();
        if s.magic.load(Ordering::Acquire) != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a slot file (bad magic)"));
        }
        let v = s.version.load(Ordering::Relaxed);
        if v != LAYOUT_VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("slot layout version {v}, want {LAYOUT_VERSION}")));
        }
        let mb = s.max_block.load(Ordering::Relaxed);
        if mb == 0 || mb as usize > MAX_BLOCK {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("slot max_block {mb} outside 1..={MAX_BLOCK}"),
            ));
        }
        Ok(region)
    }

    pub fn shared(&self) -> &SlotShared {
        unsafe { &*self.ptr }
    }

    pub fn max_block(&self) -> usize {
        self.shared().max_block.load(Ordering::Relaxed) as usize
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, SIZE);
        }
    }
}

fn map(file: &std::fs::File) -> io::Result<*mut SlotShared> {
    let p = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            SIZE,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    if p == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    Ok(p as *mut SlotShared)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_sees_what_create_wrote_and_rejects_other_files() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("hostlink-region-{}", std::process::id()));
        let a = Region::create(&path, 64).unwrap();
        a.shared().generation.store(7, Ordering::Release);
        let b = Region::open(&path).unwrap();
        assert_eq!(b.max_block(), 64);
        assert_eq!(b.shared().generation.load(Ordering::Acquire), 7);
        assert!(Region::create(&path, 129).is_err());

        // Corrupted max_block (0 or > MAX_BLOCK) must be rejected by Region::open.
        a.shared().max_block.store(0, Ordering::Release);
        assert!(Region::open(&path).is_err());
        a.shared().max_block.store((MAX_BLOCK + 1) as u32, Ordering::Release);
        assert!(Region::open(&path).is_err());
        a.shared().max_block.store(64, Ordering::Release);
        assert!(Region::open(&path).is_ok());

        let other = dir.join(format!("hostlink-region-bad-{}", std::process::id()));
        std::fs::write(&other, vec![0u8; SIZE]).unwrap();
        assert!(Region::open(&other).is_err());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&other);
    }
}
