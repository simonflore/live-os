// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `engined` end to end: two hosts running `testplug`, one killed and one hung on a schedule.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// The `vsthost` binary, built once per test process into its own target dir (as in faults.rs).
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

#[test]
fn survives_kill_and_hang() {
    let dir = std::env::temp_dir().join(format!("engined-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (wav, report) = (dir.join("out.wav"), dir.join("r.json"));
    let plug = vst2::testing::testplug_path();
    // A real plugin ignores testplug's fault CCs: the hang has to come from outside the plugin.
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .env("TESTPLUG_IGNORE_FAULT_CCS", "1")
        .arg(&plug)
        .arg(&plug)
        .args(["--seconds", "4", "--kill", "0@1", "--hang", "1@2", "--vsthost"])
        .arg(vsthost_path())
        .arg("--base-dir")
        .arg(dir.join("slots"))
        .arg("--wav")
        .arg(&wav)
        .arg("--report")
        .arg(&report)
        .output()
        .expect("run engined");
    assert!(out.status.success(), "engined failed: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr));

    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    let hosts = v["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 2);
    for (i, h) in hosts.iter().enumerate() {
        assert_eq!(h["restarts"], 1, "host {i}: {h}");
        let rec = h["recovery_ms"].as_array().unwrap();
        assert_eq!(rec.len(), 1, "host {i} recovery: {h}");
        let ms = rec[0].as_f64().expect("recovery_ms is a number, so the host came back");
        assert!(ms < 1000.0, "host {i} recovered in {ms} ms");
        assert_eq!(h["state"], "Running", "host {i}: {h}");
    }
    assert!(v["periods"].as_u64().unwrap() > 2000);
    assert!(v["engine"]["calls"].as_u64().unwrap() > 2000);

    let mut r = hound::WavReader::open(&wav).unwrap();
    let samples: Vec<f32> = r.samples::<f32>().map(|s| s.unwrap()).collect();
    let last_second = &samples[samples.len() - 2 * 44100..];
    let peak = last_second.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak > 0.005, "last second is silent (peak {peak}, at the -20 dB start volume)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rt_flag_reports_the_engine_setup_and_hands_each_host_its_own_cpu() {
    let dir = std::env::temp_dir().join(format!("engined-rt-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let report = dir.join("r.json");
    let plug = vst2::testing::testplug_path();
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .arg(&plug)
        .arg(&plug)
        .args(["--seconds", "1", "--rt", "--vsthost"])
        .arg(vsthost_path())
        .arg("--base-dir")
        .arg(dir.join("slots"))
        .arg("--report")
        .arg(&report)
        .output()
        .expect("run engined");
    assert!(out.status.success(), "engined failed: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr));

    // What is granted depends on the machine (the Mac grants no pinning); the report says what.
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    for k in ["fifo", "affinity", "mlocked"] {
        assert!(v["rt"][k].is_boolean(), "rt.{k} missing: {}", v["rt"]);
    }
    for (slot, cpu) in [(0, 4), (1, 5)] {
        let spec: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("slots").join(format!("slot-{slot}.json"))).unwrap()).unwrap();
        assert_eq!(spec["rt"]["cpu"], cpu, "slot {slot}: {spec}");
        assert_eq!(spec["rt"]["prio"], 75, "slot {slot}: {spec}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hardware_flags_fail_cleanly_where_there_is_no_alsa() {
    if cfg!(target_os = "linux") {
        return; // Linux may have a sound card; this checks the error path on the Mac.
    }
    let plug = vst2::testing::testplug_path();
    for flags in [["--alsa-out", "hw:0,0"], ["--midi-in", "hw:1,0,1"], ["--surface-out", "hw:1,0,0"], ["--din-in", "hw:1,0,2"]] {
        let dir = std::env::temp_dir().join(format!("engined-hw-test-{}-{}", std::process::id(), flags[0]));
        let out = Command::new(env!("CARGO_BIN_EXE_engined"))
            .arg(&plug)
            .args(["--seconds", "1", "--vsthost"])
            .arg(vsthost_path())
            .arg("--base-dir")
            .arg(&dir)
            .args(flags)
            .output()
            .expect("run engined");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{flags:?}: {err}");
        assert!(err.contains("libasound"), "{flags:?}: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn pattern_seconds_plays_then_releases_every_note() {
    let dir = std::env::temp_dir().join(format!("engined-ps-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("out.wav");
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .arg(vst2::testing::testplug_path())
        .args(["--seconds", "3", "--pattern-seconds", "1", "--vsthost"])
        .arg(vsthost_path())
        .arg("--base-dir")
        .arg(dir.join("slots"))
        .arg("--wav")
        .arg(&wav)
        .output()
        .expect("run engined");
    assert!(out.status.success(), "engined failed: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    let mut r = hound::WavReader::open(&wav).unwrap();
    let s: Vec<f32> = r.samples::<f32>().map(|x| x.unwrap()).collect();
    let peak = |a: &[f32]| a.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak(&s[..2 * 44100]) > 0.005, "the first second plays (at the -20 dB start volume)");
    assert!(peak(&s[s.len() - 2 * 44100..]) < 1e-4, "the last second is silent: every note was released");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Per slot, the peak of each 10 ms window from the report's `levels`.
fn levels(v: &serde_json::Value) -> Vec<Vec<f64>> {
    v["levels"].as_array().unwrap().iter().map(|s| s.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect()).collect()
}

#[test]
fn held_note_rings_across_the_change_without_a_gap() {
    let dir = std::env::temp_dir().join(format!("engined-steps-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (script, report) = (dir.join("script.txt"), dir.join("r.json"));
    std::fs::write(&script, "# hold C, change, play E over it, release both\n0.5 90 3C 64\n1.0 next\n1.5 90 40 64\n2.0 80 3C 00\n2.5 80 40 00\n").unwrap();
    let plug = vst2::testing::testplug_path();
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .arg(&plug)
        .arg(&plug)
        .args(["--voices", "0", "--seconds", "3", "--steps", "0;1", "--script"])
        .arg(&script)
        .arg("--vsthost")
        .arg(vsthost_path())
        .arg("--base-dir")
        .arg(dir.join("slots"))
        .arg("--report")
        .arg(&report)
        .output()
        .expect("run engined");
    assert!(out.status.success(), "engined failed: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    let lv = levels(&v);
    assert_eq!(lv.len(), 2);
    let w = |s: f64| (s * 100.0) as usize; // 10 ms windows
    let (a, b) = (&lv[0], &lv[1]);
    for i in w(0.6)..w(1.9) {
        assert!(a[i] > 0.01, "slot 0 silent at window {i}: {}", a[i]);
    }
    for i in w(2.1)..a.len() {
        assert!(a[i] < 1e-4, "slot 0 still sounding at window {i}: {}", a[i]);
    }
    for i in 0..w(1.45) {
        assert!(b[i] < 1e-4, "slot 1 sounding early at window {i}: {}", b[i]);
    }
    for i in w(1.6)..w(2.4) {
        assert!(b[i] > 0.01, "slot 1 silent at window {i}: {}", b[i]);
    }
    for i in w(0.6)..w(2.4) {
        assert!(a[i] > 0.01 || b[i] > 0.01, "gap at window {i}");
    }
    let taken = v["steps_taken"].as_array().unwrap();
    assert_eq!(taken.len(), 1, "{taken:?}");
    let at = taken[0].as_u64().unwrap() as i64;
    let want = (1.0 * 44100.0 / 64.0) as i64;
    assert!((at - want).abs() <= 1, "next took effect in period {at}, want {want}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_steps_are_refused() {
    let plug = vst2::testing::testplug_path();
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .arg(&plug)
        .arg(&plug)
        .args(["--steps", "0;5", "--vsthost"])
        .arg(vsthost_path())
        .output()
        .expect("run engined");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("slot 5"), "{err}");
}

#[test]
fn a_bad_script_line_is_refused_with_its_number() {
    let dir = std::env::temp_dir().join(format!("engined-badscript-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("s.txt");
    std::fs::write(&script, "0.5 next\n1.0 90 3C\n").unwrap();
    let plug = vst2::testing::testplug_path();
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .arg(&plug)
        .arg("--script")
        .arg(&script)
        .arg("--vsthost")
        .arg(vsthost_path())
        .output()
        .expect("run engined");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("line 2"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Runs two testplug slots on steps `0;1` with `script`, for `seconds`, and returns the report
/// and, with `wav`, the left channel.
fn run_surface(name: &str, script: &str, extra: &[&str], seconds: &str, wav: bool) -> (serde_json::Value, Vec<f32>) {
    let dir = std::env::temp_dir().join(format!("engined-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (s, report, w) = (dir.join("script.txt"), dir.join("r.json"), dir.join("out.wav"));
    std::fs::write(&s, script).unwrap();
    let plug = vst2::testing::testplug_path();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_engined"));
    cmd.arg(&plug).arg(&plug).args(["--voices", "0", "--seconds", seconds, "--steps", "0;1", "--script"]).arg(&s);
    cmd.args(extra).arg("--vsthost").arg(vsthost_path()).arg("--base-dir").arg(dir.join("slots")).arg("--report").arg(&report);
    if wav {
        cmd.arg("--wav").arg(&w);
    }
    let out = cmd.output().expect("run engined");
    assert!(out.status.success(), "engined failed: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    let left = if wav {
        hound::WavReader::open(&w).unwrap().samples::<f32>().map(|x| x.unwrap()).step_by(2).collect()
    } else {
        Vec::new()
    };
    let _ = std::fs::remove_dir_all(&dir);
    (v, left)
}

fn steps_taken(v: &serde_json::Value) -> Vec<i64> {
    v["steps_taken"].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect()
}

fn period_of(s: f64) -> i64 {
    (s * 44100.0 / 64.0).ceil() as i64
}

#[test]
fn two_presses_100_ms_apart_take_one_step() {
    // + pressed, released, pressed again within 300 ms (a bounce), then once more later.
    let script = "0.5 surface 90 36 7F\n0.52 surface 90 36 00\n0.6 surface 90 36 7F\n1.5 surface 90 36 7F\n";
    // Three steps, so the later press has somewhere to go once the lockout is over.
    let (v, _) = run_surface("bounce", script, &["--steps", "0;1;0"], "2", false);
    let taken = steps_taken(&v);
    assert_eq!(taken.len(), 2, "{taken:?}");
    assert!((taken[0] - period_of(0.5)).abs() <= 1, "step in period {}, want {}", taken[0], period_of(0.5));
    assert!((taken[1] - period_of(1.5)).abs() <= 1, "step in period {}, want {}", taken[1], period_of(1.5));
    assert_eq!(v["controls"]["buttons"], 4, "{}", v["controls"]);
}

#[test]
fn volume_knob_sets_the_output_level() {
    let script = "0.2 surface 9F 3C 64\n1.0 surface F0 47 7F 01 5B 00 01 7F F7\n";
    let (v, left) = run_surface("volume", script, &[], "2", true);
    let peak = |a: f64, b: f64| left[(a * 44100.0) as usize..(b * 44100.0) as usize].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let (quiet, loud) = (peak(0.5, 0.9), peak(1.2, 1.9));
    assert!(loud > 0.01, "silent after the knob: {loud}");
    let ratio = quiet / loud;
    assert!((ratio - 0.1).abs() < 0.01, "quiet {quiet} / loud {loud} = {ratio}, want 0.1");
    assert!((v["volume_final"].as_f64().unwrap() - 1.0).abs() < 1e-6, "{}", v["volume_final"]);
    assert_eq!(v["controls"]["volume"], 1);
}

#[test]
fn panic_button_silences_a_held_note() {
    let script = "0.2 surface 9F 3C 64\n1.0 surface 90 09 7F\n";
    let (v, _) = run_surface("panic", script, &[], "2", false);
    let a = &levels(&v)[0];
    let w = |s: f64| (s * 100.0) as usize;
    for i in w(0.4)..w(0.9) {
        assert!(a[i] > 0.01, "slot 0 silent before Panic at window {i}: {}", a[i]);
    }
    for i in w(1.1)..a.len() {
        assert!(a[i] < 1e-4, "slot 0 sounding after Panic at window {i}: {}", a[i]);
    }
}

#[test]
fn din_notes_do_not_play() {
    let (v, _) = run_surface("din-notes", "0.2 din 90 3C 64\n", &[], "1.5", false);
    for (s, lv) in levels(&v).iter().enumerate() {
        assert!(lv.iter().all(|&x| x < 1e-4), "slot {s} played a DIN note");
    }
    assert_eq!(v["controls"]["din"], 1);
}

#[test]
fn next_din_press_takes_a_step() {
    let (v, _) = run_surface("din-next", "0.5 din B0 40 7F\n0.6 din B0 40 00\n", &["--next-din", "B0 40"], "1.5", false);
    let taken = steps_taken(&v);
    assert_eq!(taken.len(), 1, "{taken:?}");
    assert!((taken[0] - period_of(0.5)).abs() <= 1, "step in period {}", taken[0]);
}

#[test]
fn a_panic_on_any_thread_aborts_engined_and_leaves_a_report() {
    // Safe mode runs engined with no lived beside it: a thread's panic must end the process (so
    // superd restarts it) and report itself, as lived's do.
    use std::os::unix::process::ExitStatusExt;
    let dir = std::env::temp_dir().join(format!("engined-panic-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (root, run) = (dir.join("root"), dir.join("run"));
    std::fs::create_dir_all(root.join("live")).unwrap();
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(root.join("live/reporting.json"), r#"{"crashes": true, "unit": "u"}"#).unwrap();
    std::fs::write(root.join("live/report.dsn"), "https://k@example.invalid/1\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_engined"))
        .env("ENGINED_TEST_PANIC", "1")
        .env("LIVEOS_ROOT", &root)
        .env("LIVEOS_RUN", &run)
        .output()
        .expect("run engined");
    assert_eq!(out.status.signal(), Some(6), "engined did not abort: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    let queued: Vec<_> = std::fs::read_dir(root.join("outbox")).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    assert_eq!(queued.len(), 1, "one panic report queued: {queued:?}");
    let notes: Vec<_> = std::fs::read_dir(&run).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(notes.iter().any(|n| n.starts_with("panic-")), "a note for superd: {notes:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
