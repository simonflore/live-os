// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! How other processes move the UI, and how the position survives a UI restart.
//!
//! - A Unix datagram socket (`CONTROL_SOCK` on the unit) takes one command per datagram: `next`, `prev`,
//!   `step <n>`, `song <n>`, `sync`. Ours: the engine sends `next` when it acts on the footswitch, so the
//!   screen follows the engine; a shell can do the same for tests (`socat - UNIX-SENDTO:/run/...`).
//! - The position is written to `POSITION_FILE` on tmpfs after each change (never to /storage during a
//!   show), and read back when the UI starts.

use std::io;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

use setlist::Position;

pub const RUN_DIR: &str = "/run/mpc-live-os";
pub const CONTROL_SOCK: &str = "/run/mpc-live-os/ui.sock";
pub const POSITION_FILE: &str = "/run/mpc-live-os/position";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Next,
    Prev,
    Step(usize),
    Song(usize),
    Sync,
}

impl Command {
    pub fn parse(s: &str) -> Option<Command> {
        let mut it = s.split_whitespace();
        let cmd = it.next()?;
        let arg = it.next();
        if it.next().is_some() {
            return None;
        }
        let num = || arg.and_then(|a| a.parse::<usize>().ok());
        match (cmd, arg) {
            ("next", None) => Some(Command::Next),
            ("prev", None) => Some(Command::Prev),
            ("sync", None) => Some(Command::Sync),
            ("step", Some(_)) => num().map(Command::Step),
            ("song", Some(_)) => num().map(Command::Song),
            _ => None,
        }
    }
}

/// The bound control socket. Dropping it removes the socket file.
pub struct Control {
    sock: UnixDatagram,
    path: PathBuf,
}

impl Control {
    /// Binds `path`, replacing a stale socket file left by a killed run.
    pub fn bind(path: &Path) -> io::Result<Control> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let sock = UnixDatagram::bind(path)?;
        Ok(Control { sock, path: path.to_path_buf() })
    }

    /// Blocks for the next well-formed command; malformed datagrams are skipped.
    pub fn recv(&self) -> io::Result<Command> {
        let mut buf = [0u8; 256];
        loop {
            let n = self.sock.recv(&mut buf)?;
            if let Some(c) = std::str::from_utf8(&buf[..n]).ok().and_then(Command::parse) {
                return Ok(c);
            }
        }
    }

    pub fn try_clone(&self) -> io::Result<UnixDatagram> {
        self.sock.try_clone()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Sends one command to a control socket (for tests and tools).
pub fn send(path: &Path, cmd: &str) -> io::Result<()> {
    UnixDatagram::unbound()?.send_to(cmd.as_bytes(), path).map(|_| ())
}

/// The position kept from an earlier run, if any.
pub fn read_position(path: &Path) -> Option<Position> {
    std::fs::read_to_string(path).ok().as_deref().and_then(Position::parse)
}

/// Writes the position: a temp file renamed over the old one, so a reader never sees half of it. On tmpfs
/// there is nothing to fsync.
pub fn write_position(path: &Path, pos: Position) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{pos}\n"))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mpc-ui-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn commands_parse() {
        assert_eq!(Command::parse("next\n"), Some(Command::Next));
        assert_eq!(Command::parse("prev"), Some(Command::Prev));
        assert_eq!(Command::parse("step 3"), Some(Command::Step(3)));
        assert_eq!(Command::parse("song 12"), Some(Command::Song(12)));
        assert_eq!(Command::parse("sync"), Some(Command::Sync));
        assert_eq!(Command::parse("step"), None);
        assert_eq!(Command::parse("step x"), None);
        assert_eq!(Command::parse("next 1"), None);
        assert_eq!(Command::parse("reboot"), None);
    }

    #[test]
    fn the_socket_takes_commands_and_skips_garbage() {
        let d = tmpdir("sock");
        let p = d.join("ui.sock");
        let c = Control::bind(&p).unwrap();
        send(&p, "nonsense").unwrap();
        send(&p, "step 2").unwrap();
        assert_eq!(c.recv().unwrap(), Command::Step(2));
        drop(c);
        assert!(!p.exists(), "the socket file goes with the Control");
        // A stale file from a killed run does not stop the next bind.
        std::fs::write(&p, b"").unwrap();
        let c = Control::bind(&p).unwrap();
        send(&p, "next").unwrap();
        assert_eq!(c.recv().unwrap(), Command::Next);
    }

    #[test]
    fn position_round_trips_through_its_file() {
        let d = tmpdir("pos");
        let p = d.join("sub/position");
        assert_eq!(read_position(&p), None);
        write_position(&p, Position { song: 4, step: 2 }).unwrap();
        assert_eq!(read_position(&p), Some(Position { song: 4, step: 2 }));
        std::fs::write(&p, "garbage").unwrap();
        assert_eq!(read_position(&p), None);
    }
}
