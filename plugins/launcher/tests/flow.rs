// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The buttons against a Live OS folder in a temp dir: a signed feed and package served from
//! memory, the package's install.sh and the folder's scripts run for real with sh, systemd-run
//! stood in for by a plain sh.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use liveos_launcher::launcher::{Button, Launcher, NetFactory, PowerOn, Shell, Sys, HOOK_FILES};
use sha2::{Digest, Sha256};
use update::{Fetch, Manifest};

const SEED: [u8; 32] = [7; 32];

fn key() -> [u8; 32] {
    update::sig::unhex(&update::sig::public_key(&SEED)).unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("launcher-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A package like tools/release/package.sh makes, whose install.sh puts a VERSION and the start
/// and uninstall scripts into `root`.
fn package(version: &str, root: &Path) -> Vec<u8> {
    let live = root.join("live");
    let install = format!(
        "#!/bin/sh\nset -eu\nHERE=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nmkdir -p '{l}/bin'\ncp \"$HERE/VERSION\" '{l}/VERSION'\ncp \"$HERE/bin/superd\" '{l}/bin/superd'\ncp \"$HERE/live/live-start.sh\" '{l}/live-start.sh'\nprintf 'rm -rf \"%s\"\\n' '{l}' > '{l}/uninstall.sh'\necho \"installed Live OS $(cat \"$HERE/VERSION\")\"\n",
        l = live.display()
    );
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("install.sh".into(), install.into_bytes()),
        ("VERSION".into(), format!("{version}\n").into_bytes()),
    ];
    // The package's updater: the real one is tested in crates/update/tests/live_update.rs.
    files.push(("live/live-update.sh".into(), b"#!/bin/sh\necho \"updater $1\"\ncd \"$2\" && sh ./install.sh\n".to_vec()));
    for f in update::stage::REQUIRED {
        if !matches!(*f, "install.sh" | "VERSION" | "SHA256SUMS" | "live/live-update.sh") {
            files.push((f.to_string(), format!("#!/bin/sh\necho {f}\n").into_bytes()));
        }
    }
    let mut sums = String::new();
    for (n, b) in &files {
        sums.push_str(&format!("{}  ./{n}\n", update::sig::hex(&Sha256::digest(b))));
    }
    files.push(("SHA256SUMS".into(), sums.into_bytes()));
    let top = format!("live-os-{version}-aarch64");
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (n, b) in &files {
        let mut h = tar::Header::new_gnu();
        h.set_size(b.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        tar.append_data(&mut h, format!("{top}/{n}"), &b[..]).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

#[derive(Clone)]
struct Served {
    feed: Vec<u8>,
    sig: Vec<u8>,
    pkg: Vec<u8>,
}

fn served(version: &str, root: &Path, seed: [u8; 32]) -> Served {
    let pkg = package(version, root);
    let file = format!("live-os-{version}-aarch64.tar.gz");
    let m = Manifest {
        format: 1,
        version: version.into(),
        url: format!("https://example.org/{file}"),
        file,
        sha256: update::sig::hex(&Sha256::digest(&pkg)),
        size: pkg.len() as u64,
        notes: String::new(),
    };
    let feed = serde_json::to_vec(&m).unwrap();
    let sig = update::sig::sign(&seed, &feed).into_bytes();
    Served { feed, sig, pkg }
}

struct FakeNet(Served);

impl Fetch for FakeNet {
    fn get(&mut self, url: &str, _max: u64) -> Result<Vec<u8>, String> {
        Ok(if url.ends_with(".sig") { self.0.sig.clone() } else { self.0.feed.clone() })
    }
    fn download(&mut self, m: &Manifest, dest: &Path, progress: &mut dyn FnMut(u8)) -> Result<(), String> {
        update::net::save(&self.0.pkg[..], m, dest, progress)
    }
    fn ping(&mut self, _url: &str) {
        panic!("the Launcher counts nothing");
    }
}

/// sh for real; systemd-run stood in for by sh in the background.
struct TestSys;

impl Sys for TestSys {
    fn run(&self, script: &str, log: &Path) -> Result<(), String> {
        Shell.run(script, log)
    }
    fn detach(&self, _unit: &str, script: &str) -> Result<(), String> {
        std::process::Command::new("/bin/sh").arg("-c").arg(script).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

fn launcher(root: &Path, s: Served) -> Arc<Launcher> {
    let net: NetFactory = Box::new(move || Box::new(FakeNet(s.clone())));
    Launcher::new(root, &root.join("run"), Some(key()), Some("https://example.org/feed/".into()), Box::new(TestSys), net, Default::default())
}

fn settle(l: &Launcher) {
    let t = Instant::now();
    while l.busy() {
        assert!(t.elapsed() < Duration::from_secs(30), "job still running: {:?}", l.screen());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn tap(l: &Arc<Launcher>, b: Button) {
    l.tap(b, Instant::now());
    settle(l);
}

/// A release installed by hand: what install.sh leaves.
fn fake_install(root: &Path, version: Option<&str>) {
    let live = root.join("live");
    std::fs::create_dir_all(live.join("bin")).unwrap();
    std::fs::write(live.join("bin/superd"), "").unwrap();
    std::fs::write(live.join("live-start.sh"), "echo start\n").unwrap();
    std::fs::write(live.join("uninstall.sh"), format!("rm -rf '{}'\necho removed\n", live.display())).unwrap();
    if let Some(v) = version {
        std::fs::write(live.join("VERSION"), format!("{v}\n")).unwrap();
    }
}

#[test]
fn install_on_a_clean_mpc_downloads_checks_and_runs_the_package_installer() {
    let root = tmp("clean");
    let l = launcher(&root, served("0.3.0", &root, SEED));
    assert_eq!(l.screen().status, "Live OS is not installed");
    for b in [Button::Update, Button::Start, Button::Remove] {
        tap(&l, b);
        assert_eq!(l.screen().status, "Live OS is not installed", "{b:?}");
    }
    tap(&l, Button::Install);
    assert_eq!(l.screen().status, "Live OS 0.3.0 is installed", "{:?}", l.screen());
    assert_eq!(std::fs::read_to_string(root.join("live/VERSION")).unwrap().trim(), "0.3.0");
    assert!(!root.join("update/staged").exists() && !root.join("update/download").exists(), "nothing left over");
    assert!(std::fs::read_to_string(root.join("update/launcher-install.log")).unwrap().contains("installed Live OS 0.3.0"));
}

#[test]
fn update_installs_only_a_newer_release() {
    let root = tmp("update");
    fake_install(&root, Some("0.3.0"));
    let l = launcher(&root, served("0.3.0", &root, SEED));
    tap(&l, Button::Update);
    assert_eq!(l.screen().status, "Live OS 0.3.0 is up to date");

    let root = tmp("update-older");
    fake_install(&root, Some("0.2.1"));
    let l = launcher(&root, served("0.3.0", &root, SEED));
    assert_eq!(l.screen().status, "Live OS 0.2.1 is installed");
    tap(&l, Button::Update);
    assert_eq!(l.screen().status, "Live OS 0.3.0 is installed");
    assert_eq!(std::fs::read_to_string(root.join("live/VERSION")).unwrap().trim(), "0.3.0");
}

#[test]
fn a_feed_signed_with_another_key_installs_nothing() {
    let root = tmp("badkey");
    let l = launcher(&root, served("0.3.0", &root, [1; 32]));
    tap(&l, Button::Install);
    assert_eq!(l.screen().status, "Install did not work");
    assert!(!root.join("live").exists());
    assert!(!root.join("update/staged").exists());
}

#[test]
fn a_package_that_does_not_match_its_feed_is_not_run() {
    let root = tmp("badpkg");
    let mut s = served("0.3.0", &root, SEED);
    s.pkg = package("0.3.0", &tmp("other-root"));
    let l = launcher(&root, s);
    tap(&l, Button::Install);
    assert_eq!(l.screen().status, "Install did not work");
    assert!(!root.join("live").exists(), "install.sh never ran");
}

#[test]
fn over_a_development_build_install_asks_first() {
    let root = tmp("dev");
    fake_install(&root, None);
    let l = launcher(&root, served("0.3.0", &root, SEED));
    assert_eq!(l.screen().status, "A development build of Live OS is installed");
    tap(&l, Button::Update);
    assert_eq!(l.screen().status, "A development build is installed", "Update never replaces it");
    let t0 = Instant::now();
    l.tap(Button::Install, t0);
    assert_eq!(l.screen().status, "Replace the development build?");
    // Another button cancels; a late second tap asks again.
    l.tap(Button::Update, t0 + Duration::from_secs(1));
    l.tap(Button::Install, t0 + Duration::from_secs(2));
    l.tap(Button::Install, t0 + Duration::from_secs(11));
    assert_eq!(l.screen().status, "Replace the development build?");
    assert!(!l.busy());
    l.tap(Button::Install, t0 + Duration::from_secs(12));
    settle(&l);
    assert_eq!(l.screen().status, "Live OS 0.3.0 is installed");
}

#[test]
fn start_asks_first_and_shows_why_live_start_failed() {
    let root = tmp("start");
    fake_install(&root, Some("0.3.0"));
    std::fs::write(root.join("live/live-start.sh"), "echo checking\necho 'stock-check: MPC OS 3.11.0 was not tested with Live OS' >&2\nexit 1\n").unwrap();
    let l = launcher(&root, served("0.3.0", &root, SEED));
    let t0 = Instant::now();
    l.tap(Button::Start, t0);
    assert_eq!(l.screen().status, "Tap START again to start Live OS");
    assert!(!l.busy(), "nothing runs on the first tap");
    l.tap(Button::Start, t0 + Duration::from_secs(1));
    settle(&l);
    assert_eq!(l.screen().status, "Live OS did not start");
    assert!(l.screen().detail.contains("3.11.0 was not tested"), "{:?}", l.screen());
}

#[test]
fn remove_asks_first_then_runs_the_installed_uninstaller() {
    let root = tmp("remove");
    fake_install(&root, Some("0.3.0"));
    std::fs::create_dir_all(root.join("sounds")).unwrap();
    let l = launcher(&root, served("0.3.0", &root, SEED));
    let t0 = Instant::now();
    l.tap(Button::Remove, t0);
    assert_eq!(l.screen().status, "Tap REMOVE again to remove Live OS");
    assert!(root.join("live").exists());
    l.tap(Button::Remove, t0 + Duration::from_millis(900));
    settle(&l);
    assert_eq!(l.screen().status, "Live OS is removed", "{:?}", l.screen());
    assert!(!root.join("live").exists());
    assert!(root.join("sounds").exists(), "the player's files stay");
}

#[test]
fn a_failing_script_shows_its_last_line() {
    let root = tmp("fails");
    let log = root.join("x.log");
    let mut f = std::fs::File::create(root.join("fail.sh")).unwrap();
    writeln!(f, "echo one\necho 'no room on /storage' >&2\nexit 3").unwrap();
    let e = Shell.run(&format!("sh '{}'", root.join("fail.sh").display()), &log).unwrap_err();
    assert_eq!(e, "no room on /storage");
    assert!(Shell.run("true", &log).is_ok());
}

#[test]
fn two_launchers_in_one_process_never_run_two_jobs() {
    let root = tmp("two");
    fake_install(&root, Some("0.3.0"));
    std::fs::write(root.join("live/live-start.sh"), "sleep 1\necho 'not this time' >&2\nexit 1\n").unwrap();
    let any_job: Arc<std::sync::atomic::AtomicBool> = Default::default();
    let make = || {
        let s = served("0.3.0", &root, SEED);
        let net: NetFactory = Box::new(move || Box::new(FakeNet(s.clone())));
        Launcher::new(&root, &root.join("run"), Some(key()), Some("https://example.org/feed/".into()), Box::new(TestSys), net, Arc::clone(&any_job))
    };
    let (a, b) = (make(), make());
    let t0 = Instant::now();
    a.tap(Button::Start, t0);
    a.tap(Button::Start, t0 + Duration::from_secs(1));
    assert!(a.busy());
    b.tap(Button::Update, t0 + Duration::from_secs(1));
    assert_eq!(b.screen().status, "Another Launcher is busy");
    settle(&a);
    assert_eq!(a.screen().detail, "not this time");
    tap(&b, Button::Update);
    assert_eq!(b.screen().status, "Live OS 0.3.0 is up to date");
}

/// A plugin folder's start hook and an Addin Restore stand-in: `status` answers `state`, unless it
/// was installed by `install --confirmed`; `uninstall` takes that back. Returns the hook paths.
fn power_on(root: &Path, state: &str) -> PowerOn {
    let hook = root.join("plugin/boot/liveos");
    std::fs::create_dir_all(&hook).unwrap();
    for f in HOOK_FILES {
        std::fs::write(hook.join(f), f).unwrap();
    }
    let restore = root.join("plugin/addin-restore/addin-restore-patch.sh");
    std::fs::create_dir_all(restore.parent().unwrap()).unwrap();
    let d = root.join("restore-installed");
    std::fs::write(
        &restore,
        format!(
            "D='{d}'\ncase \"$1\" in\n status) if [ -e \"$D\" ]; then echo 'STATE state=patched supported=1'; else echo 'STATE state={state} supported=1'; fi ;;\n install) [ \"$2\" = --confirmed ] || exit 1; : > \"$D\"; echo 'STATE state=patched supported=1' ;;\n uninstall) rm -f \"$D\" ;;\nesac\n",
            d = d.display()
        ),
    )
    .unwrap();
    let addins = root.join("data/mpc-addins");
    std::fs::create_dir_all(&addins).unwrap();
    PowerOn { addins, hook, restore }
}

fn set_autostart(l: &Arc<Launcher>, on: bool) {
    l.set_autostart(on);
    settle(l);
}

#[test]
fn autostart_is_the_tiles_flag_and_turning_it_on_does_not_start_this_boot() {
    let root = tmp("autostart-toggle");
    let l = launcher(&root, served("0.3.0", &root, SEED));
    tap(&l, Button::Autostart);
    assert!(l.screen().detail.contains("INSTALL it first"), "{:?}", l.screen());
    assert!(!root.join("live/autostart").exists());

    fake_install(&root, Some("0.3.0"));
    tap(&l, Button::Autostart);
    assert_eq!(l.screen().status, "Start at power-on: on");
    assert!(l.autostart() && root.join("live/autostart").exists());
    // This boot counts as checked: the start hook and the tile start nothing more in it.
    assert!(root.join("mpc-live/boot-checked").exists());

    set_autostart(&l, false);
    assert_eq!(l.screen().status, "Start at power-on: off");
    assert!(!root.join("live/autostart").exists());
}

#[test]
fn autostart_puts_the_start_hook_and_addin_restore_in_place_and_remove_takes_both_away() {
    let root = tmp("autostart-hook");
    fake_install(&root, Some("0.3.0"));
    let l = launcher(&root, served("0.3.0", &root, SEED));
    let p = power_on(&root, "not-installed");
    l.set_power_on(p.clone());

    tap(&l, Button::Autostart);
    assert_eq!(l.screen().status, "Start at power-on: on", "{:?}", l.screen());
    for f in HOOK_FILES {
        assert!(p.addins.join("liveos").join(f).is_file(), "{f}");
    }
    assert!(root.join("restore-installed").exists(), "Addin Restore installed");
    assert!(!p.addins.join(".liveos.new").exists());

    // Off keeps the hook (it does nothing without the flag); on again changes nothing else.
    set_autostart(&l, false);
    assert!(p.addins.join("liveos").exists());
    set_autostart(&l, true);
    assert!(l.autostart());

    let t0 = Instant::now();
    l.tap(Button::Remove, t0);
    l.tap(Button::Remove, t0 + Duration::from_secs(1));
    settle(&l);
    assert_eq!(l.screen().status, "Live OS is removed", "{:?}", l.screen());
    assert!(!p.addins.join("liveos").exists(), "the hook goes");
    assert!(!root.join("restore-installed").exists(), "Addin Restore goes: we put it there, nothing else needs it");
}

#[test]
fn an_addin_restore_already_there_is_left_alone() {
    let root = tmp("autostart-existing");
    fake_install(&root, Some("0.3.0"));
    let l = launcher(&root, served("0.3.0", &root, SEED));
    let p = power_on(&root, "old-patch");
    std::fs::create_dir_all(p.addins.join("rig")).unwrap();
    l.set_power_on(p.clone());

    tap(&l, Button::Autostart);
    assert_eq!(l.screen().status, "Start at power-on: on", "{:?}", l.screen());
    assert!(!root.join("restore-installed").exists(), "an older Addin Restore is not replaced");

    let t0 = Instant::now();
    l.tap(Button::Remove, t0);
    l.tap(Button::Remove, t0 + Duration::from_secs(1));
    settle(&l);
    assert!(!p.addins.join("liveos").exists());
    assert!(p.addins.join("rig").exists(), "other add-ins stay");
}

#[test]
fn autostart_stays_off_where_addin_restore_cannot_run() {
    let root = tmp("autostart-unsupported");
    fake_install(&root, Some("0.3.0"));
    let l = launcher(&root, served("0.3.0", &root, SEED));
    l.set_power_on(power_on(&root, "unsupported"));
    tap(&l, Button::Autostart);
    assert_eq!(l.screen().status, "AUTOSTART did not change", "{:?}", l.screen());
    assert!(!l.autostart());
}
