// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `livetile` end to end: datagrams in, frames out, the flag file and the start command.

use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Tile {
    child: Child,
    dir: PathBuf,
}

impl Drop for Tile {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(name: &str) -> Tile {
    // Short: macOS caps socket paths at 104 bytes.
    let dir = std::env::temp_dir().join(format!("lt-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("page")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_livetile"))
        .arg("--page-dir")
        .arg(dir.join("page"))
        .arg("--flag")
        .arg(dir.join("autostart"))
        .arg("--start-cmd")
        .arg(format!("touch '{}'", dir.join("started").display()))
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let sock = dir.join("page/input.sock");
    wait_until("the socket", || sock.exists());
    Tile { child, dir }
}

fn send(dir: &Path, lines: &[&str]) {
    let s = UnixDatagram::unbound().unwrap();
    for l in lines {
        s.send_to(l.as_bytes(), dir.join("page/input.sock")).unwrap();
    }
}

fn png_size(p: &Path) -> Option<(u32, u32)> {
    let b = std::fs::read(p).ok()?;
    (b.len() > 24).then(|| (u32::from_be_bytes(b[16..20].try_into().unwrap()), u32::from_be_bytes(b[20..24].try_into().unwrap())))
}

#[test]
fn draws_at_the_reported_size_and_toggles_the_flag() {
    let t = start("flag");
    let frame = t.dir.join("page/frame.png");
    wait_until("a first frame", || png_size(&frame).is_some());
    send(&t.dir, &["enter", "size 1280 628"]);
    wait_until("a 1280×628 frame", || png_size(&frame) == Some((1280, 628)));
    let before = std::fs::read(&frame).unwrap();
    // Start at power-on sits at y 500..630 of 800, so 560 of 800 is 439.6 of 628.
    send(&t.dir, &["down 640 440", "up 640 440"]);
    wait_until("the flag file", || t.dir.join("autostart").exists());
    wait_until("a redrawn frame", || std::fs::read(&frame).unwrap() != before);
    send(&t.dir, &["down 640 440", "up 640 440"]);
    wait_until("the flag file gone", || !t.dir.join("autostart").exists());
    assert!(!t.dir.join("started").exists(), "the toggle started the live system");
}

#[test]
fn a_tap_on_start_runs_the_start_command_once() {
    let t = start("start");
    send(&t.dir, &["enter", "size 1280 800", "down 640 300", "up 640 300", "down 640 300", "up 640 300"]);
    wait_until("the start command", || t.dir.join("started").exists());
    std::fs::remove_file(t.dir.join("started")).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!t.dir.join("started").exists(), "a second tap while starting ran it again");
}
