// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use std::path::PathBuf;
use std::process::{Command, Output};
use vst2::testing::testplug_path;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("plughost-cli-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plughost")).args(args).output().unwrap()
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("{e}: stdout {} stderr {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    })
}

#[test]
fn renders_and_reports() {
    let plug = testplug_path();
    let (wav, rep) = (tmp("render.wav"), tmp("render.json"));
    let out = run(&[plug.to_str().unwrap(), "--seconds", "1", "--block", "64",
        "--wav", wav.to_str().unwrap(), "--report", rep.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r = json(&out);
    assert_eq!(r["calls"], 690); // ceil(44100 / 64): whole blocks covering the second
    assert_eq!(r["block"], 64);
    assert_eq!(r["plugin"], "TestPlug");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&rep).unwrap()).unwrap();
    assert_eq!(saved, r);
    let w = hound::WavReader::open(&wav).unwrap();
    assert_eq!((w.spec().channels, w.spec().sample_rate), (2, 44100));
    assert_eq!(w.duration(), 690 * 64);
    assert!(w.into_samples::<f32>().any(|s| s.unwrap().abs() > 0.01));
}

#[test]
fn unprivileged_run_says_not_rt() {
    let out = run(&[testplug_path().to_str().unwrap(), "--seconds", "0.2"]);
    assert!(out.status.success());
    let r = json(&out);
    assert_eq!(r["rt"], false);
    assert_eq!(r["trustworthy"], false);
    assert!(!out.stderr.is_empty(), "a warning says which RT step failed");
}

#[test]
fn bad_library_exits_2() {
    let f = tmp("not a plugin.so");
    std::fs::write(&f, "hello").unwrap();
    let out = run(&[f.to_str().unwrap(), "--seconds", "0.1"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a plugin.so"));
}

#[test]
fn bad_arguments_exit_3() {
    let p = testplug_path();
    let p = p.to_str().unwrap();
    for args in [vec![], vec![p, "--block", "256"], vec![p, "--block", "0"], vec![p, "--frobnicate"], vec![p, "--seconds", "x"]] {
        assert_eq!(run(&args).status.code(), Some(3), "{args:?}");
    }
}

#[test]
fn injected_spike_shows_in_max() {
    let out = run(&[testplug_path().to_str().unwrap(), "--seconds", "1", "--free-run", "--set-param", "1=0.5"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r = json(&out);
    assert!(r["max_us"].as_f64().unwrap() >= 1000.0, "{r}");
    assert_eq!(r["paced"], false);
}

fn run_env(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_plughost"));
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

#[test]
fn plugin_opens_before_rt_setup() {
    // Threads a plugin starts while opening must not inherit SCHED_FIFO and the pinning.
    let f = tmp("sched.txt");
    let _ = std::fs::remove_file(&f);
    let out = run_env(&[testplug_path().to_str().unwrap(), "--seconds", "0.1"], &[("TESTPLUG_SCHED_FILE", f.to_str().unwrap())]);
    assert!(out.status.success());
    if !json(&out)["rt_detail"]["fifo"].as_bool().unwrap() {
        // Without the right to SCHED_FIFO (a plain user, a CI runner) there is nothing to inherit.
        eprintln!("skipped: this check needs SCHED_FIFO, which this user may not set");
        return;
    }
    let policy: i32 = std::fs::read_to_string(&f).unwrap().trim().parse().unwrap();
    assert_ne!(policy, libc::SCHED_FIFO, "effOpen ran under SCHED_FIFO");
}

#[test]
fn report_and_wav_survive_a_crash_on_close() {
    let (wav, rep) = (tmp("crash.wav"), tmp("crash.json"));
    let _ = (std::fs::remove_file(&wav), std::fs::remove_file(&rep));
    let out = run_env(
        &[testplug_path().to_str().unwrap(), "--seconds", "0.1", "--wav", wav.to_str().unwrap(), "--report", rep.to_str().unwrap()],
        &[("TESTPLUG_CRASH_ON_CLOSE", "1")],
    );
    assert!(!out.status.success(), "the plugin was supposed to crash on close");
    assert!(rep.exists() && wav.exists());
    assert!(!out.stdout.is_empty());
}

#[test]
fn bad_magic_exits_2() {
    for kind in ["magic", "resvd2"] {
        let out = run_env(&[testplug_path().to_str().unwrap(), "--seconds", "0.1"], &[("TESTPLUG_BAD_MAGIC", kind)]);
        assert_eq!(out.status.code(), Some(2), "{kind}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("bad magic"), "{kind}");
    }
}
