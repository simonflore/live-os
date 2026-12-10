// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! livectl: talk to lived from a shell. Each argument is one command as JSON (or a bare name such
//! as `next`); the views that come back are printed as they arrive, for `--wait` seconds.
//! usage: livectl [--sock PATH] [--wait 1.5] ['{"cmd":"add_layer","plugin":"..."}' | next | prev ...]
//!        livectl --ask [--control PATH] '{"ask":"status"}' ...   questions on the control socket
//!        livectl --report [DIR]   writes a bug report (DIR/report-<time>.tar.gz, DIR defaults to
//!                                /storage/mpc-live-os) with nothing of the player's in it
//!        livectl --pipe [PATH]   stdin to the control socket and its answers to stdout (live-mcp
//!                                runs this over ssh; PATH defaults to the control socket)
//!        livectl --setup-export [--name NAME] [--no-samples] [DIR]   the setup to a folder
//!                                (DIR defaults to "Live OS Setups" on the SD card, else a stick)
//!        livectl --setup-list [DIR]   the setups on the cards and sticks, and the restore backups
//!        livectl --setup-restore FOLDER [--yes]   restores a setup (lived restarts for it); the
//!                                setup it replaces is kept as a backup. Without --yes: what it would do
//!        livectl --setup-cancel   drops a restore that has not started

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

fn main() {
    let mut sock = rig::proto::ENGINE_SOCK.to_string();
    let mut wait = 1.5f64;
    let mut cmds = Vec::new();
    let mut it = std::env::args().skip(1);
    // `livectl --ctl SOCKET JSON`: one request straight to a plugin host's control socket.
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.first().map(|s| s.as_str()) == Some("--ctl") {
        let req: hostlink::ctl::Req = serde_json::from_str(&all[2]).expect("a ctl request");
        let resp = hostlink::ctl::call(std::path::Path::new(&all[1]), &req, Duration::from_secs(3)).expect("ctl call");
        println!("{}", serde_json::to_string(&resp).unwrap());
        return;
    }
    if all.first().map(|s| s.as_str()) == Some("--pipe") {
        let path = all.get(1).cloned().unwrap_or_else(|| rig::control::CONTROL_SOCK.to_string());
        pipe(&path);
        return;
    }
    if all.first().map(|s| s.as_str()) == Some("--report") {
        report(all.get(1).map(String::as_str).unwrap_or(live::report::ROOT));
        return;
    }
    if all.first().is_some_and(|s| s.starts_with("--setup-")) {
        std::process::exit(setups(&all));
    }
    if all.first().map(|s| s.as_str()) == Some("--ask") {
        ask(&all[1..]);
        return;
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sock" => sock = it.next().expect("--sock PATH"),
            "--wait" => wait = it.next().and_then(|v| v.parse().ok()).expect("--wait SECONDS"),
            _ if a.starts_with('{') => cmds.push(a),
            _ => cmds.push(format!("{{\"cmd\":\"{a}\"}}")),
        }
    }
    let mut s = UnixStream::connect(&sock).unwrap_or_else(|e| panic!("{sock}: {e}"));
    let r = s.try_clone().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines() {
            let Ok(l) = line else { return };
            println!("{l}");
        }
    });
    for c in cmds {
        writeln!(s, "{c}").unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }
    let end = Instant::now() + Duration::from_secs_f64(wait);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Copies stdin to the socket and the socket to stdout until either ends.
fn pipe(path: &str) {
    let s = UnixStream::connect(path).unwrap_or_else(|e| {
        eprintln!("livectl: {path}: {e} (is lived running?)");
        std::process::exit(2)
    });
    live::control::relay(std::io::stdin().lock(), s, std::io::stdout());
}

/// Each argument one question on the control socket; each answer printed.
fn ask(args: &[String]) {
    let mut path = rig::control::CONTROL_SOCK.to_string();
    let mut it = args.iter();
    let mut asks = Vec::new();
    while let Some(a) = it.next() {
        if a == "--control" {
            path = it.next().expect("--control PATH").clone();
        } else if a.starts_with('{') {
            asks.push(a.clone());
        } else {
            asks.push(format!("{{\"ask\":\"{a}\"}}"));
        }
    }
    let mut s = UnixStream::connect(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut r = BufReader::new(s.try_clone().unwrap());
    for (i, a) in asks.iter().enumerate() {
        let mut v: serde_json::Value = serde_json::from_str(a).expect("a question as JSON");
        v["id"] = (i as u64 + 1).into();
        writeln!(s, "{v}").unwrap();
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        print!("{line}");
    }
}


/// `--report`: collects the report's files beside the live system and packs them.
fn report(dir: &str) {
    use std::path::Path;
    let stamp = live::report::run_command("date", &["-u", "+%Y%m%d-%H%M%S"]).trim().to_string();
    let work = std::env::temp_dir().join(format!("liveos-report-{stamp}"));
    let status = UnixStream::connect(rig::control::CONTROL_SOCK).ok().and_then(|mut s| {
        s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        writeln!(s, "{{\"ask\":\"status\",\"id\":1}}").ok()?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).ok()?;
        Some(line)
    });
    let files = live::report::collect(Path::new(live::report::ROOT), Path::new(live::report::PLUGINS), &work, status, &mut live::report::run_command)
        .unwrap_or_else(|e| {
            eprintln!("livectl: report: {e}");
            std::process::exit(2)
        });
    let out = live::report::path(Path::new(dir), &stamp);
    let tar = std::process::Command::new("tar").arg("czf").arg(&out).arg("-C").arg(&work).args(&files).status();
    let _ = std::fs::remove_dir_all(&work);
    match tar {
        Ok(s) if s.success() => {
            println!("report: {}", out.display());
            println!("holds: {}", files.join(", "));
            println!("No setlists, sounds, presets or keys. The journal can name songs and plugins: look before you send it.");
        }
        other => {
            eprintln!("livectl: tar failed: {other:?}");
            std::process::exit(2)
        }
    }
}

/// `--setup-*` (docs/setups.md).
fn setups(all: &[String]) -> i32 {
    use std::path::{Path, PathBuf};
    let root = Path::new(live::report::ROOT);
    let plugins = Path::new(live::report::PLUGINS);
    let fail = |e: String| {
        eprintln!("livectl: {e}");
        2
    };
    let drive_dir = || {
        let d = samples::media::drives();
        d.iter().find(|d| d.kind == samples::media::Kind::Sd).or(d.first()).map(|d| d.path.join(setup::ON_DRIVE))
    };
    let mut name = None;
    let mut samples = true;
    let mut yes = false;
    let mut rest = Vec::new();
    let mut it = all[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--name" => name = it.next().cloned(),
            "--no-samples" => samples = false,
            "--yes" => yes = true,
            _ => rest.push(PathBuf::from(a)),
        }
    }
    match all[0].as_str() {
        "--setup-export" => {
            let Some(dir) = rest.first().cloned().or_else(drive_dir) else { return fail("no SD card or USB stick: give a folder".into()) };
            let name = name.unwrap_or_else(|| format!("Setup {}", setup::stamp()));
            let opts = setup::ExportOptions { with_samples: samples, made_by: made_by() };
            let mut last = 0;
            match setup::export(root, &dir, &name, &opts, &mut |done, total, _| {
                if done >= last + (50 << 20) {
                    last = done;
                    eprintln!("{} of {}", setup::size_text(done), setup::size_text(total));
                }
            }) {
                Ok(f) => {
                    let m = setup::read(&f).map(|m| m.summary()).unwrap_or_default();
                    println!("setup: {}\n{m}", f.display());
                    println!("What is saved went in: in Manual saving, unsaved edits did not.");
                    0
                }
                Err(e) => fail(e),
            }
        }
        "--setup-list" => {
            let mut places: Vec<PathBuf> = rest.clone();
            if places.is_empty() {
                places = samples::media::drives().iter().map(|d| d.path.join(setup::ON_DRIVE)).collect();
                places.push(root.join(setup::BACKUPS));
            }
            for p in places {
                for f in setup::list(&p) {
                    let m = &f.manifest;
                    println!("{}\n    {} · {} · {}", f.folder.display(), m.name, setup::when_text(&m.created), m.summary());
                }
            }
            if setup::pending(root) {
                println!("A restore is waiting for Live OS to restart.");
            }
            0
        }
        "--setup-restore" => {
            let Some(folder) = rest.first() else { return fail("--setup-restore FOLDER".into()) };
            let m = match setup::read(folder) {
                Ok(m) => m,
                Err(e) => return fail(e),
            };
            println!("{} · {} · {}", m.name, setup::when_text(&m.created), m.summary());
            let missing = setup::missing_plugins(&m, plugins);
            if !missing.is_empty() {
                println!("Plugins it uses that are not installed: {}", missing.join(", "));
            }
            println!("It replaces this unit's settings, songs' sounds, presets, set{}. The current ones are kept as a backup.", if m.has_samples() { " and samples" } else { "" });
            if !yes {
                println!("Add --yes to restore.");
                return 0;
            }
            if let Err(e) = setup::request(root, folder) {
                return fail(e);
            }
            match UnixStream::connect(rig::proto::ENGINE_SOCK) {
                Ok(mut s) => {
                    let _ = writeln!(s, "{{\"cmd\":\"restart\"}}");
                    println!("Live OS restarts and restores it.");
                }
                Err(_) => match live::setups::at_start(root) {
                    Some(r) => println!("{}", r.say),
                    None => println!("Nothing was restored."),
                },
            }
            0
        }
        "--setup-cancel" => match setup::cancel(root) {
            Ok(true) => {
                println!("The waiting restore is dropped.");
                0
            }
            Ok(false) => {
                println!("No restore is waiting.");
                0
            }
            Err(e) => fail(e),
        },
        other => fail(format!("unknown {other}")),
    }
}

fn made_by() -> String {
    format!("Live OS {} {}", env!("CARGO_PKG_VERSION"), option_env!("LIVEOS_COMMIT").unwrap_or(""))
}
