// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine and the brain as two processes (`lived` and `lived --brain`), against the real
//! binaries: a brain that is killed comes back, and what the engine plays goes on meanwhile.
//! Linux only (it reads /proc for the processes); needs no MPC and no sound card.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rig::proto::{Cmd, View};
use setlist::{EndRule, Entry, Set, Song, Step};

/// The `vsthost` binary, built once into its own target dir (as `engine`'s fault tests do).
fn vsthost_path() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let target = root.join("target/vsthost");
    let status = Command::new(env!("CARGO")).args(["build", "-q", "-p", "vsthost", "--target-dir"]).arg(&target).current_dir(&root).status().expect("run cargo build -p vsthost");
    assert!(status.success(), "building vsthost failed");
    target.join("debug").join("vsthost")
}

fn set() -> Set {
    let step = Step { step_id: "v".into(), name: Some("Verse".into()), program: None };
    let song = Song {
        entry_id: "e-s1".into(),
        song_id: "s1".into(),
        title: "Song one".into(),
        key: None,
        tempo: None,
        meter: None,
        count_in_bars: None,
        end_rule: EndRule::Stop,
        steps: vec![step],
        step_sequence: vec!["v".into()],
        program: None,
        chords: None,
        section_marker: None,
        group: None,
        medley_override: None,
    };
    Set { format: 1, setlist_id: "set".into(), name: "Test".into(), date: None, synced_at: None, medley_mode: false, device: "Keys".into(), entries: vec![Entry::Song(song)] }
}

struct Rig {
    dir: PathBuf,
    lived: Child,
}

impl Rig {
    fn start(name: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("live-split-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins/Test")).unwrap();
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        std::fs::copy(vst2::testing::testplug_path(), dir.join("plugins/Test").join(vst2::testing::lib_name())).unwrap();
        setlist::Cache::new(&dir.join("set.json")).save(&set()).unwrap();
        let p = |f: &str| dir.join(f);
        let lived = Command::new(env!("CARGO_BIN_EXE_lived"))
            .args(["--block", "64", "--vsthost"])
            .arg(vsthost_path())
            .arg("--set")
            .arg(p("set.json"))
            .arg("--sounds")
            .arg(p("sounds"))
            .arg("--plugins")
            .arg(p("plugins"))
            .arg("--sock")
            .arg(p("ui.sock"))
            .arg("--control")
            .arg(p("ctl.sock"))
            .arg("--position")
            .arg(p("position"))
            .arg("--volume")
            .arg(p("volume"))
            .env("LIVE_HEARTBEAT", p("beat"))
            .stderr(Stdio::from(std::fs::File::create(p("log")).unwrap()))
            .spawn()
            .expect("start lived");
        Rig { dir, lived }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }

    /// The screen's socket, once a brain serves it.
    fn screen(&self) -> Screen {
        let t = Instant::now();
        loop {
            if let Ok(s) = UnixStream::connect(self.dir.join("ui.sock")) {
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                return Screen { r: BufReader::new(s.try_clone().unwrap()), w: s };
            }
            assert!(t.elapsed() < Duration::from_secs(20), "no screen socket:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// lived's children: its brain, and its plugin hosts.
    fn children(&self) -> (Vec<u32>, Vec<u32>) {
        let (mut brains, mut hosts) = (Vec::new(), Vec::new());
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
            // "pid (comm) state ppid ...": comm may hold spaces, so count from its closing bracket.
            let Some(rest) = stat.rsplit_once(") ").map(|x| x.1) else { continue };
            let mut f = rest.split(' ');
            if f.next() == Some("Z") || f.next().and_then(|p| p.parse::<u32>().ok()) != Some(self.lived.id()) {
                continue;
            }
            let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            let args: Vec<&[u8]> = cmd.split(|b| *b == 0).collect();
            if args.get(1) == Some(&&b"--brain"[..]) {
                brains.push(pid);
            } else if args.first().is_some_and(|a| a.ends_with(b"vsthost")) {
                hosts.push(pid);
            }
        }
        hosts.sort_unstable();
        (brains, hosts)
    }

    fn beat(&self) -> u64 {
        std::fs::read_to_string(self.dir.join("beat")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
    }

    fn stop(mut self) {
        unsafe { libc::kill(self.lived.id() as libc::pid_t, libc::SIGTERM) };
        let t = Instant::now();
        loop {
            if let Some(st) = self.lived.try_wait().unwrap() {
                assert!(st.success(), "lived ended with {st}:\n{}", self.log());
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(15), "lived did not stop:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.lived.kill(); // a failed test leaves nothing running (its brain follows it)
        let _ = self.lived.wait();
    }
}

struct Screen {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

impl Screen {
    fn send(&mut self, c: &Cmd) {
        let mut line = serde_json::to_string(c).unwrap();
        line.push('\n');
        self.w.write_all(line.as_bytes()).unwrap();
    }

    /// Views until one passes `ok`, for at most `within`.
    fn until(&mut self, within: Duration, what: &str, ok: impl Fn(&View) -> bool) -> View {
        let t = Instant::now();
        let mut last = None;
        while t.elapsed() < within {
            let mut line = String::new();
            match self.r.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    let v: View = serde_json::from_str(&line).expect("a view");
                    if ok(&v) {
                        return v;
                    }
                    last = Some(v);
                }
                _ => break,
            }
        }
        panic!("no view where {what} within {within:?}; the last one: {:?}", last.map(|v| (v.message, v.layers)));
    }
}

fn wait_for<T>(within: Duration, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "{what}: not within {within:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn kill(pid: u32) {
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
}

#[test]
fn a_killed_brain_comes_back_and_the_engine_never_stops() {
    let rig = Rig::start("comes-back");
    rig.screen().until(Duration::from_secs(10), "a first view", |_| true);
    let first = wait_for(Duration::from_secs(5), "one brain", || Some(rig.children().0).filter(|b| b.len() == 1))[0];
    let beat = rig.beat();
    kill(first);
    let second = wait_for(Duration::from_secs(5), "another brain", || Some(rig.children().0).filter(|b| b.len() == 1 && b[0] != first))[0];
    let mut screen = rig.screen();
    let v = screen.until(Duration::from_secs(10), "the new brain says it started again", |v| v.message.contains("started again"));
    assert!(v.message.contains("sound played on"), "{}", v.message);
    assert_eq!(rig.children().0, [second]);
    wait_for(Duration::from_secs(3), "the render loop still beats", || (rig.beat() > beat).then_some(()));
    assert!(rig.log().contains("the sound plays on"), "{}", rig.log());
    rig.stop();
}

#[test]
fn a_sound_that_plays_keeps_its_host_through_a_brain_restart() {
    let rig = Rig::start("keeps-host");
    let mut screen = rig.screen();
    screen.until(Duration::from_secs(10), "a first view", |_| true);
    screen.send(&Cmd::AddLayer { plugin: "Test".into() });
    screen.until(Duration::from_secs(20), "the sound is in", |v| v.layers.len() == 1 && !v.message.contains("Loading"));
    screen.send(&Cmd::Save);
    wait_for(Duration::from_secs(10), "the song's sounds are written", || {
        std::fs::read_dir(rig.dir.join("sounds")).ok().and_then(|d| {
            d.flatten()
                .any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
                .then_some(())
        })
    });
    let (brains, hosts) = wait_for(Duration::from_secs(5), "a brain and a host", || Some(rig.children()).filter(|(b, h)| b.len() == 1 && h.len() == 1));

    kill(brains[0]);
    wait_for(Duration::from_secs(5), "another brain", || Some(rig.children().0).filter(|b| b.len() == 1 && b[0] != brains[0]));
    let mut screen = rig.screen();
    let v = screen.until(Duration::from_secs(10), "the new brain has the sound", |v| v.message.contains("started again") && v.layers.len() == 1);
    assert_eq!(v.layers[0].plugin, "Test");
    // The new brain has asked for what it plays: the host that played is the host that plays.
    std::thread::sleep(Duration::from_millis(500));
    let (brains2, hosts2) = rig.children();
    assert_eq!(hosts2, hosts, "the plugin's host was started again:\n{}", rig.log());
    assert_ne!(brains2, brains);
    rig.stop();
}

/// With no brain that stays up there is nobody to play the set: the engine gives up after three
/// young deaths and exits with the safe-mode code, so the supervisor goes to safe mode at once.
#[test]
fn an_engine_that_can_keep_no_brain_ends_as_failed() {
    let mut rig = Rig::start("no-brain");
    rig.screen().until(Duration::from_secs(10), "a first view", |_| true);
    let brain = wait_for(Duration::from_secs(5), "one brain", || Some(rig.children().0).filter(|b| b.len() == 1))[0];
    // Without the link's socket a new brain cannot reach the engine and ends at once.
    let sock = wait_for(Duration::from_secs(5), "the engine's folder", || {
        std::fs::read_dir("/dev/shm/mpc-live-os").ok()?.flatten().map(|e| e.path().join("link.sock")).find(|p| p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()) == Some(&format!("lived-{}", rig.lived.id())))
    });
    std::fs::remove_file(&sock).unwrap();
    kill(brain);
    let st = wait_for(Duration::from_secs(40), "lived ends", || rig.lived.try_wait().unwrap());
    assert_eq!(st.code(), Some(supervisor::policy::EXIT_SAFE_MODE), "{}", rig.log());
    assert!(rig.log().contains("giving up"), "{}", rig.log());
}
