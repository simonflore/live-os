// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `engined --live`: runs until SIGTERM or a held surface combination, with bounded memory.

use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// SHIFT, MENU and STOP as button notes on the surface (Seen 2026-12-07, control map).
const SHIFT: &str = "31";
const MENU: &str = "7B";
const STOP: &str = "51";

fn vsthost_path() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let target = root.join("target/vsthost");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "vsthost", "--target-dir"])
            .arg(&target)
            .current_dir(&root)
            .status()
            .expect("run cargo build -p vsthost");
        assert!(status.success(), "building vsthost failed");
        target.join("debug").join("vsthost")
    })
    .clone()
}

struct Run {
    child: Child,
    dir: PathBuf,
}

impl Run {
    fn start(name: &str, script: &str, extra: &[&str], env: &[(&str, &str)]) -> Run {
        let dir = std::env::temp_dir().join(format!("engined-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sp = dir.join("script.txt");
        std::fs::write(&sp, script).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_engined"));
        c.arg(vst2::testing::testplug_path())
            .arg("--live")
            .arg("--script")
            .arg(&sp)
            .arg("--vsthost")
            .arg(vsthost_path())
            .arg("--base-dir")
            .arg(dir.join("slots"))
            .arg("--report")
            .arg(dir.join("r.json"))
            .args(extra)
            .envs(env.iter().copied())
            .stdout(Stdio::null());
        Run { child: c.spawn().expect("run engined"), dir }
    }

    /// The exit status, or `None` if still running after `limit`.
    fn wait_for(&mut self, limit: Duration) -> Option<ExitStatus> {
        let t0 = Instant::now();
        while t0.elapsed() < limit {
            if let Some(st) = self.child.try_wait().unwrap() {
                return Some(st);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    fn term(&mut self) -> ExitStatus {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        self.wait_for(Duration::from_secs(10)).expect("engined did not end after SIGTERM")
    }

    fn report(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.dir.join("r.json")).unwrap()).unwrap()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn shift_menu_held_2_s_exits_10() {
    let mut r = Run::start("stock", &format!("0.3 surface 90 {SHIFT} 7F\n0.3 surface 90 {MENU} 7F\n"), &[], &[]);
    let st = r.wait_for(Duration::from_secs(20)).expect("still running with SHIFT + MENU held");
    assert_eq!(st.code(), Some(10), "{st:?}");
}

#[test]
fn shift_stop_held_2_s_exits_11() {
    let mut r = Run::start("safe", &format!("0.3 surface 90 {SHIFT} 7F\n0.4 surface 90 {STOP} 7F\n"), &[], &[]);
    let st = r.wait_for(Duration::from_secs(20)).expect("still running with SHIFT + STOP held");
    assert_eq!(st.code(), Some(11), "{st:?}");
}

#[test]
fn a_short_combo_does_nothing_and_sigterm_ends_with_0() {
    let script = format!("0.3 surface 90 {SHIFT} 7F\n0.3 surface 90 {MENU} 7F\n1.5 surface 90 {MENU} 00\n");
    let mut r = Run::start("short", &script, &[], &[]);
    // Hosts take a moment to load before the run starts; 6 s covers that and the combo's 2 s.
    assert!(r.wait_for(Duration::from_secs(6)).is_none(), "engined ended on a 1.2 s combo");
    assert_eq!(r.term().code(), Some(0));
}

#[test]
fn live_mode_wraps_its_logs() {
    let mut r = Run::start("wrap", "", &[], &[("ENGINED_LIVE_WINDOW_S", "1")]);
    assert!(r.wait_for(Duration::from_secs(6)).is_none(), "engined ended on its own");
    assert_eq!(r.term().code(), Some(0));
    let v = r.report();
    let window = (44100.0f64 / 64.0).ceil() as u64;
    assert_eq!(v["periods"].as_u64().unwrap(), window, "{}", v["periods"]);
    let calls = v["engine"]["calls"].as_u64().unwrap();
    assert!(calls > 0 && calls <= window, "{calls} calls in a {window}-period window");
}

#[test]
fn live_refuses_wav_faults_and_seconds() {
    for extra in [&["--wav", "x.wav"][..], &["--kill", "0@1"], &["--seconds", "5"]] {
        let st = Command::new(env!("CARGO_BIN_EXE_engined"))
            .arg("x.so")
            .arg("--live")
            .args(extra)
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(st.code(), Some(3), "{extra:?}");
    }
}
