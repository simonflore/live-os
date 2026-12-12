// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A FIFO that wakes the host when the engine has posted a job.

use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::Path;

pub struct Wake {
    file: File,
}

impl Wake {
    /// Makes the FIFO at `path`; an existing FIFO there is fine.
    pub fn create(path: &Path) -> io::Result<()> {
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
        if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) && std::fs::metadata(path)?.file_type().is_fifo() {
            return Ok(());
        }
        Err(err)
    }

    /// The engine's end. Opened read-write and non-blocking: opening never waits for a reader,
    /// writes never block, and with our own read end open there is never a SIGPIPE.
    pub fn open_writer(path: &Path) -> io::Result<Wake> {
        Self::open_fifo(path)
    }

    /// The host's end. `wait` blocks until the engine has notified. Also opened read-write, so
    /// opening does not wait for the engine and reads never see end-of-file.
    pub fn open_reader(path: &Path) -> io::Result<Wake> {
        Self::open_fifo(path)
    }

    fn open_fifo(path: &Path) -> io::Result<Wake> {
        let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        if !file.metadata()?.file_type().is_fifo() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a FIFO"));
        }
        Ok(Wake { file })
    }

    /// Writes one byte. A full FIFO already holds a wake-up, so `EAGAIN` (and any other error)
    /// is ignored: this never blocks.
    pub fn notify(&self) {
        let b = 1u8;
        unsafe {
            libc::write(self.file.as_raw_fd(), &b as *const u8 as *const libc::c_void, 1);
        }
    }

    /// Blocks until at least one byte is there, then drains all of them.
    pub fn wait(&self) {
        let fd = self.file.as_raw_fd();
        let mut buf = [0u8; 512];
        loop {
            let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, -1) };
            if r < 0 {
                if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return;
            }
            if pfd.revents & (libc::POLLERR | libc::POLLNVAL | libc::POLLHUP) != 0 {
                return;
            }
            let mut got = false;
            loop {
                let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                if n > 0 {
                    got = true;
                    continue;
                }
                if n < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break; // EAGAIN: drained
            }
            if got {
                return;
            }
        }
    }
}
