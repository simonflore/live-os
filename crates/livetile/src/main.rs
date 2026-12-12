// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `livetile --page-dir DIR --flag PATH --start-cmd CMD`
//!
//! The "Live OS" page's app. Binds `DIR/input.sock`, draws `DIR/frame.png` (written whole, then
//! renamed) at the size the page host reports. A tap on Start runs CMD once (through `sh -c`; it
//! should detach, as `systemd-run` does); a tap on Start at power-on creates or removes PATH.

use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use livetile::{parse, render_png, Button, Msg, Taps, View};

const USAGE: &str = "usage: livetile --page-dir DIR --flag PATH --start-cmd CMD";
/// After a Start tap the button says "Starting…" this long: the MPC app is stopped well before.
const STARTING_FOR: Duration = Duration::from_secs(30);

fn log(msg: &str) {
    eprintln!("livetile: {msg}");
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (mut page_dir, mut flag, mut start_cmd) = (None, None, None);
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--page-dir" => &mut page_dir,
            "--flag" => &mut flag,
            "--start-cmd" => &mut start_cmd,
            _ => {
                log(&format!("unknown argument {a}\n{USAGE}"));
                return ExitCode::from(2);
            }
        };
        *slot = it.next().cloned();
    }
    let (Some(page_dir), Some(flag), Some(start_cmd)) = (page_dir, flag, start_cmd) else {
        log(USAGE);
        return ExitCode::from(2);
    };
    match run(Path::new(&page_dir), Path::new(&flag), &start_cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&e);
            ExitCode::from(1)
        }
    }
}

fn run(dir: &Path, flag: &Path, start_cmd: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let sock_path = dir.join("input.sock");
    let _ = std::fs::remove_file(&sock_path);
    let sock = UnixDatagram::bind(&sock_path).map_err(|e| format!("{}: {e}", sock_path.display()))?;
    sock.set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
    let mut size = (1280u32, 800u32);
    let mut taps = Taps::default();
    let mut starting: Option<Instant> = None;
    let mut drawn: Option<(View, (u32, u32))> = None;
    let mut buf = [0u8; 256];
    loop {
        if starting.is_some_and(|t| t.elapsed() > STARTING_FOR) {
            starting = None;
        }
        let view = View { autostart: flag.exists(), starting: starting.is_some() };
        if drawn != Some((view, size)) {
            match draw(dir, view, size) {
                Ok(()) => drawn = Some((view, size)),
                Err(e) => log(&format!("drawing: {e}")),
            }
        }
        let n = match sock.recv(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(format!("reading the socket: {e}")),
        };
        let Some(msg) = std::str::from_utf8(&buf[..n]).ok().and_then(parse) else { continue };
        if let Msg::Size(w, h) = msg {
            size = (w, h);
        }
        match taps.on(msg, size) {
            Some(Button::Start) if starting.is_none() => {
                starting = Some(Instant::now());
                log(&format!("start: {start_cmd}"));
                let cmd = start_cmd.to_string();
                std::thread::spawn(move || match Command::new("/bin/sh").arg("-c").arg(&cmd).status() {
                    Ok(st) if st.success() => {}
                    Ok(st) => log(&format!("'{cmd}' failed: {st}")),
                    Err(e) => log(&format!("cannot run '{cmd}': {e}")),
                });
            }
            Some(Button::Autostart) => {
                if let Err(e) = toggle(flag) {
                    log(&format!("{}: {e}", flag.display()));
                }
            }
            _ => {}
        }
    }
}

fn draw(dir: &Path, view: View, size: (u32, u32)) -> Result<(), String> {
    let png = render_png(view, size)?;
    let tmp: PathBuf = dir.join(".frame.png.new");
    std::fs::write(&tmp, png).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join("frame.png")).map_err(|e| e.to_string())
}

/// The flag file is written whole and renamed into place, so a power cut leaves it or not.
fn toggle(flag: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let parent = flag.parent().filter(|p| !p.as_os_str().is_empty());
    if flag.exists() {
        log("start at power-on: off");
        std::fs::remove_file(flag)?;
        if let Some(dir) = parent {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        return Ok(());
    }
    log("start at power-on: on");
    if let Some(dir) = parent {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp_name = flag.as_os_str().to_os_string();
    tmp_name.push(".new");
    let tmp = PathBuf::from(tmp_name);
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(b"1\n")?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, flag)?;
        if let Some(dir) = parent {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_creates_missing_parent_and_toggles_cleanly() {
        let base = std::env::temp_dir().join(format!("livetile-toggle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let flag = base.join("nested/dir/autostart");
        toggle(&flag).unwrap();
        assert_eq!(std::fs::read_to_string(&flag).unwrap(), "1\n");
        assert!(!base.join("nested/dir/autostart.new").exists());
        toggle(&flag).unwrap();
        assert!(!flag.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
