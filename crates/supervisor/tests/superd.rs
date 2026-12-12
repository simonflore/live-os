// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `superd` end to end, with `sh` children standing in for `engined`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("superd-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A config whose sections run `sh -c SCRIPT`.
fn config(d: &Path, normal: &str, safe: &str) -> PathBuf {
    let p = d.join("live.conf");
    std::fs::write(&p, format!("[normal]\n/bin/sh\n-c\n{normal}\n[safe]\n/bin/sh\n-c\n{safe}\n")).unwrap();
    p
}

fn superd(conf: &Path, stock_flag: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_superd"));
    // The healthy mark and panic notes go beside the test's files, never to /run/mpc-live.
    c.env("LIVEOS_RUN", stock_flag.with_file_name("run"));
    c.arg(conf).arg("--stock-cmd").arg(format!("touch '{}'", stock_flag.display()));
    // Never the real `systemctl poweroff` from a test.
    c.arg("--poweroff-cmd").arg(format!("touch '{}'", poweroff_flag(stock_flag).display()));
    c
}

/// Where the test's power-off command leaves its mark: beside the stock app's.
fn poweroff_flag(stock_flag: &Path) -> PathBuf {
    stock_flag.with_file_name("poweroff")
}

#[test]
fn exit_12_powers_off_and_does_not_start_the_stock_app() {
    let d = dir("poweroff");
    let stock = d.join("stock");
    let ui_mark = d.join("ui-stopped");
    let conf = d.join("live.conf");
    // The screen notes that it was stopped before the power-off ran.
    std::fs::write(
        &conf,
        format!(
            "[ui]\n/bin/sh\n-c\ntrap 'touch {}; exit 0' TERM; while :; do sleep 0.05; done\n[normal]\n/bin/sh\n-c\nsleep 0.3; exit 12\n[safe]\n/bin/sh\n-c\nexit 0\n",
            ui_mark.display()
        ),
    )
    .unwrap();
    let out = superd(&conf, &stock).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}\n{err}", out.status);
    assert!(poweroff_flag(&stock).exists(), "the power-off command did not run\n{err}");
    assert!(ui_mark.exists(), "the screen was not stopped first\n{err}");
    assert!(!stock.exists(), "powering off must not start the stock app");
    assert!(err.contains("powering off"), "{err}");
}

#[test]
fn a_start_that_stays_up_is_marked_healthy_and_a_crash_loop_is_not() {
    let d = dir("healthy");
    let stock = d.join("stock");
    let run = d.join("run");
    std::fs::create_dir_all(&run).unwrap();
    // A mark left from an earlier start never counts.
    std::fs::write(run.join("healthy"), "old").unwrap();
    let conf = d.join("live.conf");
    std::fs::write(&conf, "[ui]\n/bin/sh\n-c\nsleep 5\n[normal]\n/bin/sh\n-c\nsleep 1.2; exit 0\n[safe]\n/bin/sh\n-c\nexit 0\n").unwrap();
    let out = superd(&conf, &stock).env("LIVEOS_HEALTHY_AFTER_MS", "400").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("healthy"), "{err}");
    let mark = std::fs::read_to_string(run.join("healthy")).unwrap();
    assert_ne!(mark, "old");

    let d = dir("unhealthy");
    let run = d.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(run.join("healthy"), "old").unwrap();
    let conf = config(&d, "exit 1", "sleep 1; exit 0");
    let out = superd(&conf, &d.join("stock")).env("LIVEOS_HEALTHY_AFTER_MS", "400").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("safe mode"), "{err}");
    assert!(!run.join("healthy").exists(), "a crash loop into safe mode is never healthy\n{err}");
}

/// A crash takes the healthy mark away, so an update that runs a while and then crashes (slower
/// than the crash-loop window) is still seen as broken by live-update.sh.
#[test]
fn a_crash_after_the_healthy_mark_takes_it_away() {
    let d = dir("healthy-crash");
    let run = d.join("run");
    std::fs::create_dir_all(&run).unwrap();
    let (once, stale) = (d.join("once"), d.join("stale"));
    // First run: healthy after 300 ms, then a crash at 700 ms. Second run: notes whether the
    // mark outlived the crash, then stops.
    let normal = format!(
        "if [ -f {o} ]; then [ -f {r}/healthy ] && touch {s}; exit 0; fi; touch {o}; sleep 0.7; exit 1",
        o = once.display(),
        r = run.display(),
        s = stale.display()
    );
    let conf = config(&d, &normal, "exit 0");
    let out = superd(&conf, &d.join("stock")).env("LIVEOS_HEALTHY_AFTER_MS", "300").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("healthy"), "the first run was marked healthy\n{err}");
    assert!(once.exists(), "{err}");
    assert!(!stale.exists(), "the healthy mark outlived a crash\n{err}");
}

#[test]
fn a_crash_loop_enters_safe_mode_and_safe_mode_can_ask_for_stock() {
    let d = dir("loop");
    let stock = d.join("stock");
    let conf = config(&d, "exit 1", "exit 10");
    let out = superd(&conf, &stock).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}\n{err}", out.status);
    assert!(err.contains("safe mode"), "{err}");
    assert!(stock.exists(), "the stock app was not started\n{err}");
}

#[test]
fn a_clean_stop_does_not_start_the_stock_app() {
    let d = dir("stop");
    let stock = d.join("stock");
    let out = superd(&config(&d, "exit 0", "exit 0"), &stock).output().unwrap();
    assert!(out.status.success());
    assert!(!stock.exists());
}

#[test]
fn a_missing_binary_counts_as_a_crash_and_ends_in_stock() {
    let d = dir("missing");
    let stock = d.join("stock");
    let conf = d.join("live.conf");
    std::fs::write(&conf, "[normal]\n/nonexistent/engined\n[safe]\n/nonexistent/engined\n").unwrap();
    let out = superd(&conf, &stock).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(stock.exists(), "safe mode that cannot start must end in the stock app");
}

#[test]
fn sigterm_stops_the_child_and_not_the_stock_app() {
    let d = dir("term");
    let (stock, pidfile) = (d.join("stock"), d.join("child.pid"));
    let conf = config(&d, &format!("echo $$ > '{}'; exec sleep 30", pidfile.display()), "exit 0");
    let mut s = superd(&conf, &stock).stderr(Stdio::null()).spawn().unwrap();
    let t0 = Instant::now();
    while !pidfile.exists() {
        assert!(t0.elapsed() < Duration::from_secs(5), "child never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(100));
    let child: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    unsafe { libc::kill(s.id() as i32, libc::SIGTERM) };
    let t1 = Instant::now();
    let status = loop {
        if let Some(st) = s.try_wait().unwrap() {
            break st;
        }
        assert!(t1.elapsed() < Duration::from_secs(7), "superd did not end after SIGTERM");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "{status:?}");
    assert!(!stock.exists());
    assert_ne!(unsafe { libc::kill(child, 0) }, 0, "the child outlived superd");
}

#[test]
fn check_validates_the_config_and_runs_nothing() {
    let d = dir("check");
    let stock = d.join("stock");
    let good = config(&d, "touch ran", "exit 0");
    let st = superd(&good, &stock).arg("--check").current_dir(&d).status().unwrap();
    assert!(st.success());
    assert!(!d.join("ran").exists());
    let bad = d.join("bad.conf");
    std::fs::write(&bad, "[normal]\na\n").unwrap();
    let st = superd(&bad, &stock).arg("--check").stderr(Stdio::null()).status().unwrap();
    assert_eq!(st.code(), Some(2));
}

#[test]
fn a_child_that_stops_beating_is_killed_and_started_again() {
    // The child beats once, then hangs. The watchdog kills it; the third kill in a row is a crash
    // loop, safe mode exits 10, and that ends in the stock app.
    let d = dir("watchdog");
    let (stock, beat, runs) = (d.join("stock"), d.join("beat"), d.join("runs"));
    let conf = d.join("live.conf");
    let normal = format!("echo run >> '{}'; echo 1 > \"$LIVE_HEARTBEAT\"; exec sleep 60", runs.display());
    std::fs::write(&conf, format!("[watchdog]\n1\n{}\n[normal]\n/bin/sh\n-c\n{normal}\n[safe]\n/bin/sh\n-c\nexit 10\n", beat.display())).unwrap();
    let t0 = Instant::now();
    let out = superd(&conf, &stock).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}\n{err}", out.status);
    assert!(err.contains("has not beaten"), "{err}");
    assert_eq!(std::fs::read_to_string(&runs).unwrap().lines().count(), 3, "{err}");
    assert!(stock.exists(), "{err}");
    assert!(t0.elapsed() < Duration::from_secs(20), "took {:?}", t0.elapsed());
}

#[test]
fn a_child_that_never_beats_is_not_killed_by_the_watchdog() {
    let d = dir("nobeat");
    let stock = d.join("stock");
    let conf = d.join("live.conf");
    std::fs::write(&conf, format!("[watchdog]\n1\n{}\n[normal]\n/bin/sh\n-c\nsleep 3; exit 0\n[safe]\n/bin/sh\n-c\nexit 10\n", d.join("beat").display())).unwrap();
    let out = superd(&conf, &stock).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !err.contains("has not beaten") && !stock.exists(), "{err}");
}

#[test]
fn healthy_mark_waits_for_a_heartbeat_when_watchdog_is_enabled() {
    // Stays up past LIVEOS_HEALTHY_AFTER_MS without beating: must NOT be marked healthy.
    let d = dir("healthy-no-beat");
    let run = d.join("run");
    std::fs::create_dir_all(&run).unwrap();
    let conf = d.join("live.conf");
    std::fs::write(
        &conf,
        format!("[watchdog]\n5\n{}\n[normal]\n/bin/sh\n-c\nsleep 0.9; exit 0\n[safe]\n/bin/sh\n-c\nexit 0\n", d.join("beat").display()),
    )
    .unwrap();
    let out = superd(&conf, &d.join("stock")).env("LIVEOS_HEALTHY_AFTER_MS", "300").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(!run.join("healthy").exists(), "healthy mark must wait for a heartbeat\n{err}");

    // Once it beats and stays up past LIVEOS_HEALTHY_AFTER_MS, it IS marked healthy.
    let d = dir("healthy-with-beat");
    let run = d.join("run");
    std::fs::create_dir_all(&run).unwrap();
    let conf = d.join("live.conf");
    std::fs::write(
        &conf,
        format!(
            "[watchdog]\n5\n{}\n[normal]\n/bin/sh\n-c\necho 1 > \"$LIVE_HEARTBEAT\"; sleep 0.9; exit 0\n[safe]\n/bin/sh\n-c\nexit 0\n",
            d.join("beat").display()
        ),
    )
    .unwrap();
    let out = superd(&conf, &d.join("stock")).env("LIVEOS_HEALTHY_AFTER_MS", "300").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(run.join("healthy").exists(), "a beating start must be marked healthy\n{err}");
}

#[test]
fn a_child_that_hangs_at_startup_without_beating_is_killed() {
    let d = dir("startup-hang");
    let (stock, beat, runs) = (d.join("stock"), d.join("beat"), d.join("runs"));
    let conf = d.join("live.conf");
    let normal = format!("echo run >> '{}'; exec sleep 60", runs.display());
    std::fs::write(&conf, format!("[watchdog]\n1\n{}\n[normal]\n/bin/sh\n-c\n{normal}\n[safe]\n/bin/sh\n-c\nexit 10\n", beat.display())).unwrap();
    let t0 = Instant::now();
    let out = superd(&conf, &stock).env("LIVEOS_WATCHDOG_STARTUP_MS", "1000").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}\n{err}", out.status);
    assert!(err.contains("has not beaten"), "{err}");
    assert_eq!(std::fs::read_to_string(&runs).unwrap().lines().count(), 3, "{err}");
    assert!(stock.exists(), "{err}");
    assert!(t0.elapsed() < Duration::from_secs(20), "took {:?}", t0.elapsed());
}
