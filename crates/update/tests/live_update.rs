// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! tools/boot/live-update.sh end to end, hardware-free: a fake `systemctl`, a fake installed Live OS
//! whose live-start.sh marks itself healthy only when its lived says "good", and staged packages
//! whose install.sh copies themselves in as the real one does.

use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/boot/live-update.sh");

/// The fake systemctl: `is-active` answers from $RUN/active, `stop mpc-live` clears it, `start
/// acvs` leaves $RUN/stock; every call is logged.
const SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$LIVEOS_RUN/systemctl.log"
case "$*" in
  "is-active -q mpc-live") [ -f "$LIVEOS_RUN/active" ] ;;
  "stop mpc-live") rm -f "$LIVEOS_RUN/active" ;;
  "start acvs") touch "$LIVEOS_RUN/stock" ;;
esac
exit 0
"#;

/// The fake live-start.sh: runs; healthy when bin/lived says good, healthy for a second when it
/// says flaky.
const START: &str = r#"#!/bin/sh
touch "$LIVEOS_RUN/active"
echo "started $(cat "$LIVEOS_ROOT/live/VERSION")" >> "$LIVEOS_RUN/starts.log"
grep -q good "$LIVEOS_ROOT/live/bin/lived" && touch "$LIVEOS_RUN/healthy"
# flaky: healthy at first, then a crash (superd takes the mark away) a second later.
if grep -q flaky "$LIVEOS_ROOT/live/bin/lived"; then
    touch "$LIVEOS_RUN/healthy"
    (sleep 1; rm -f "$LIVEOS_RUN/healthy") > /dev/null 2>&1 &
fi
exit 0
"#;

/// The staged package's install.sh, like the real one: binaries, scripts, VERSION, Basic Keys;
/// never live.conf.
const INSTALL: &str = r#"#!/bin/sh
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
LIVE="$LIVEOS_ROOT/live"
cp "$HERE"/bin/* "$LIVE/bin/"
cp "$HERE"/live/live-start.sh "$HERE"/live/live-update.sh "$LIVE/"
cp "$HERE/VERSION" "$LIVE/"
rm -rf "$LIVE/plugins/Basic Keys"
cp -R "$HERE/plugins/Basic Keys" "$LIVE/plugins/"
"#;

struct Unit {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

impl Unit {
    /// An installed Live OS `version` whose lived is `lived` ("good" or "bad").
    fn new(name: &str, version: &str, lived: &str) -> Unit {
        let d = std::env::temp_dir().join(format!("live-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (root, run, bin) = (d.join("storage"), d.join("run"), d.join("tools"));
        let live = root.join("live");
        write(&live.join("bin/lived"), &format!("{lived} {version}\n"));
        write(&live.join("bin/superd"), &format!("superd {version}\n"));
        write(&live.join("live-start.sh"), START);
        write(&live.join("live-update.sh"), &read(Path::new(SCRIPT)));
        write(&live.join("VERSION"), &format!("{version}\n"));
        write(&live.join("live.conf"), "the player's config\n");
        write(&live.join("report.dsn"), "https://key@example/1\n");
        write(&live.join("plugins/Basic Keys/plugin.json"), &format!("{{\"v\":\"{version}\"}}"));
        write(&root.join("sounds/My Song/sound.json"), "the player's sound\n");
        write(&bin.join("systemctl"), SYSTEMCTL);
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(bin.join("systemctl"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(&run).unwrap();
        write(&run.join("active"), "");
        Unit { root, run, bin }
    }

    /// A staged package of `version` with a lived that is `lived`.
    fn stage(&self, version: &str, lived: &str, install: &str) -> PathBuf {
        let s = self.root.join("update/staged");
        write(&s.join("bin/lived"), &format!("{lived} {version}\n"));
        write(&s.join("bin/superd"), &format!("superd {version}\n"));
        write(&s.join("live/live-start.sh"), START);
        write(&s.join("live/live-update.sh"), &read(Path::new(SCRIPT)));
        write(&s.join("VERSION"), &format!("{version}\n"));
        write(&s.join("plugins/Basic Keys/plugin.json"), &format!("{{\"v\":\"{version}\"}}"));
        write(&s.join("install.sh"), install);
        write(&self.root.join("update/ready.json"), "{}");
        s
    }

    fn run(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new("sh")
            .arg(SCRIPT)
            .args(args)
            .env("LIVEOS_ROOT", &self.root)
            .env("LIVEOS_RUN", &self.run)
            .env("LIVEOS_SYSTEMCTL", self.bin.join("systemctl"))
            .env("LIVEOS_UPDATE_WAIT", "2")
            .env("LIVEOS_UPDATE_SETTLE", "3")
            .output()
            .unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    fn live(&self, f: &str) -> String {
        read(&self.root.join("live").join(f))
    }

    fn last(&self) -> String {
        read(&self.root.join("update/last"))
    }

    fn player_data_kept(&self) {
        assert_eq!(self.live("live.conf"), "the player's config\n");
        assert_eq!(self.live("report.dsn"), "https://key@example/1\n");
        assert_eq!(read(&self.root.join("sounds/My Song/sound.json")), "the player's sound\n");
    }
}

#[test]
fn a_good_update_installs_starts_and_keeps_the_previous_version() {
    let u = Unit::new("good", "0.2.0", "good");
    let staged = u.stage("0.3.0", "good", INSTALL);
    let (ok, out) = u.run(&["apply", staged.to_str().unwrap()]);
    assert!(ok, "{out}");
    assert_eq!(u.live("VERSION"), "0.3.0\n");
    assert_eq!(u.live("bin/lived"), "good 0.3.0\n");
    assert!(u.live("plugins/Basic Keys/plugin.json").contains("0.3.0"));
    assert!(u.last().contains("result=ok") && u.last().contains("from=0.2.0") && u.last().contains("to=0.3.0"), "{}", u.last());
    assert_eq!(read(&u.root.join("update/previous/VERSION")), "0.2.0\n");
    assert_eq!(read(&u.root.join("update/previous/bin/lived")), "good 0.2.0\n");
    assert!(!staged.exists() && !u.root.join("update/installing").exists() && !u.root.join("update/ready.json").exists());
    let calls = read(&u.run.join("systemctl.log"));
    assert!(calls.contains("stop mpc-live-net.timer") && calls.contains("stop mpc-live"), "{calls}");
    assert!(!u.run.join("stock").exists());
    u.player_data_kept();
}

#[test]
fn an_update_that_does_not_start_is_rolled_back() {
    let u = Unit::new("bad", "0.2.0", "good");
    let staged = u.stage("0.3.0", "bad", INSTALL);
    // 0.3.0 brings a binary 0.2.0 does not have, and its Basic Keys for the stock app.
    write(&staged.join("bin/newd"), "newd 0.3.0\n");
    let vst = u.root.parent().unwrap().join("VST2 Plugins/Live OS - VST - Basic Keys/plugin.json");
    write(&vst, "{\"v\":\"0.2.0\"}");
    let install = format!("{INSTALL}cp \"$HERE/plugins/Basic Keys/plugin.json\" \"{}\"\n", vst.display());
    write(&staged.join("install.sh"), &install);
    let (ok, out) = u.run(&["apply", staged.to_str().unwrap()]);
    assert!(!ok, "{out}");
    assert_eq!(u.live("VERSION"), "0.2.0\n");
    assert_eq!(u.live("bin/lived"), "good 0.2.0\n");
    assert!(!u.root.join("live/bin/newd").exists(), "a binary only the new version had is removed");
    assert!(read(&vst).contains("0.2.0"), "the stock app's Basic Keys is put back: {}", read(&vst));
    assert_eq!(u.live("bin/superd"), "superd 0.2.0\n");
    assert!(u.live("plugins/Basic Keys/plugin.json").contains("0.2.0"));
    assert!(u.last().contains("result=rolled-back") && u.last().contains("to=0.3.0"), "{}", u.last());
    assert_eq!(read(&u.run.join("starts.log")), "started 0.3.0\nstarted 0.2.0\n");
    assert!(u.run.join("healthy").exists() && u.run.join("active").exists(), "the previous version runs again");
    assert!(!staged.exists(), "not offered again by itself");
    assert!(!u.root.join("update/installing").exists());
    assert!(!u.run.join("stock").exists());
    u.player_data_kept();
}

#[test]
fn an_update_that_is_healthy_and_then_crashes_is_rolled_back() {
    let u = Unit::new("flaky", "0.2.0", "good");
    let staged = u.stage("0.3.0", "flaky", INSTALL);
    let (ok, out) = u.run(&["apply", staged.to_str().unwrap()]);
    assert!(!ok, "{out}");
    assert_eq!(u.live("VERSION"), "0.2.0\n");
    assert!(u.last().contains("result=rolled-back"), "{}", u.last());
    u.player_data_kept();
}

#[test]
fn an_installer_that_fails_changes_nothing() {
    let u = Unit::new("install-fails", "0.2.0", "good");
    // Half an install, then a failure (a full disk, a refused live.conf).
    let staged = u.stage("0.3.0", "good", "#!/bin/sh\ncp \"$(dirname \"$0\")/bin/lived\" \"$LIVEOS_ROOT/live/bin/\"\nexit 1\n");
    let (ok, out) = u.run(&["apply", staged.to_str().unwrap()]);
    assert!(!ok, "{out}");
    assert_eq!(u.live("bin/lived"), "good 0.2.0\n");
    assert_eq!(u.live("VERSION"), "0.2.0\n");
    assert!(u.last().contains("result=failed") && u.last().contains("to=0.3.0"), "{}", u.last());
    assert!(u.run.join("active").exists(), "Live OS runs again");
    assert!(!staged.exists() && !u.root.join("update/ready.json").exists(), "not offered again by itself");
    u.player_data_kept();
}

#[test]
fn when_neither_version_starts_the_stock_app_comes_back() {
    let u = Unit::new("both-bad", "0.2.0", "bad");
    let staged = u.stage("0.3.0", "bad", INSTALL);
    let (ok, out) = u.run(&["apply", staged.to_str().unwrap()]);
    assert!(!ok, "{out}");
    assert!(u.run.join("stock").exists(), "{out}");
    assert!(!u.run.join("active").exists());
    assert!(u.last().contains("result=stock"), "{}", u.last());
    assert_eq!(u.live("VERSION"), "0.2.0\n");
}

#[test]
fn nothing_staged_is_a_failure_that_touches_nothing() {
    let u = Unit::new("none", "0.2.0", "good");
    let (ok, _) = u.run(&["apply", u.root.join("update/staged").to_str().unwrap()]);
    assert!(!ok);
    assert!(u.last().contains("result=failed"));
    assert_eq!(read(&u.run.join("systemctl.log")), "", "Live OS was not stopped");
}

#[test]
fn an_update_cut_short_is_put_back_by_the_next_start() {
    let u = Unit::new("recover", "0.2.0", "good");
    let staged = u.stage("0.3.0", "good", INSTALL);
    // As if the power went after the installer ran: previous kept, new files in, marker left.
    let (ok, out) = u.run(&["apply", staged.to_str().unwrap()]);
    assert!(ok, "{out}");
    write(&u.root.join("update/installing"), "0.2.0 0.3.0\n");
    let (ok, out) = u.run(&["recover"]);
    assert!(ok, "{out}");
    assert_eq!(u.live("VERSION"), "0.2.0\n");
    assert_eq!(u.live("bin/lived"), "good 0.2.0\n");
    assert!(!u.root.join("update/installing").exists());
    assert!(u.last().contains("result=rolled-back") && u.last().contains("cut short"), "{}", u.last());
    // Without a marker, recover does nothing.
    let before = u.last();
    assert!(u.run(&["recover"]).0);
    assert_eq!(u.last(), before);
}

/// The package carries what an update needs (stage::REQUIRED), and install.sh puts the update
/// script in place: otherwise the next update could not run.
#[test]
fn the_package_and_its_installer_carry_the_update_script() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let package = read(&repo.join("tools/release/package.sh"));
    let install = read(&repo.join("tools/release/install.sh"));
    let start = read(&repo.join("tools/boot/live-start.sh"));
    assert!(package.contains("tools/boot/live-update.sh"), "package.sh must pack live-update.sh");
    assert!(install.contains("/live/live-update.sh"), "install.sh must install live-update.sh");
    assert!(start.contains("live-update.sh\" recover"), "live-start.sh must recover a cut-short update");
    for r in update::stage::REQUIRED {
        if let Some(bin) = r.strip_prefix("bin/") {
            assert!(package.contains(&format!(" {bin}")), "package.sh does not pack {bin}");
        }
    }
}

/// The Launcher plugin's path (from the stock app, Live OS not running): keeps the previous
/// version, installs, starts and stops nothing.
#[test]
fn install_from_the_stock_app_keeps_the_previous_version_and_starts_nothing() {
    let u = Unit::new("launcher-ok", "0.2.0", "good");
    std::fs::remove_file(u.run.join("active")).unwrap();
    let staged = u.stage("0.3.0", "good", INSTALL);
    let (ok, out) = u.run(&["install", staged.to_str().unwrap()]);
    assert!(ok, "{out}");
    assert_eq!(u.live("VERSION"), "0.3.0\n");
    assert_eq!(read(&u.root.join("update/previous/VERSION")), "0.2.0\n");
    assert!(!u.root.join("update/installing").exists());
    assert!(u.last().contains("result=ok"), "{}", u.last());
    assert_eq!(read(&u.run.join("systemctl.log")), "", "nothing stopped or started");
    assert!(!u.run.join("starts.log").exists());
    u.player_data_kept();
}

#[test]
fn install_from_the_stock_app_puts_the_previous_version_back_when_the_installer_stops() {
    let u = Unit::new("launcher-fail", "0.2.0", "good");
    let half = format!("{}\nexit 1\n", INSTALL.replace("cp \"$HERE/VERSION\" \"$LIVE/\"\n", ""));
    let staged = u.stage("0.3.0", "good", &half);
    let (ok, out) = u.run(&["install", staged.to_str().unwrap()]);
    assert!(!ok, "{out}");
    assert_eq!(u.live("VERSION"), "0.2.0\n");
    assert_eq!(u.live("bin/lived"), "good 0.2.0\n", "the half-copied binaries are put back");
    assert!(!u.root.join("update/installing").exists());
    assert!(u.last().contains("result=failed"), "{}", u.last());
    assert_eq!(read(&u.run.join("systemctl.log")), "");
    u.player_data_kept();
}

/// First setup (crates/ui/src/welcome.rs) comes up after a fresh install only: install.sh looks
/// before it copies anything, and an update or a reinstall over kept sounds leaves it away.
#[test]
fn only_a_fresh_install_asks_for_first_setup() {
    let install = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/install.sh"));
    let from = install.find("fresh=1\n").expect("install.sh looks whether it is fresh");
    let to = from + install[from..].find("done\n").unwrap() + "done\n".len();
    assert!(from < install.find("mkdir -p \"$LIVE/bin\"").unwrap(), "before anything is made");
    let write_line = install.lines().find(|l| l.contains("welcome.json\"")).expect("install.sh writes welcome.json");
    let script = format!("set -eu\nROOT=\"$1\"\nLIVE=\"$ROOT/live\"\n{}{write_line}\n", &install[from..to]);
    let d = std::env::temp_dir().join(format!("live-fresh-{}", std::process::id()));
    for (name, kept, want) in [("fresh", None, true), ("update", Some("live/live.conf"), false), ("kept", Some("library/steps/a.json"), false), ("set", Some("setlist.json"), false)] {
        let root = d.join(name);
        std::fs::create_dir_all(root.join("live")).unwrap();
        if let Some(f) = kept {
            write(&root.join(f), "x");
        }
        let out = Command::new("sh").args(["-c", &script, "sh"]).arg(&root).output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(read(&root.join("live/welcome.json")).trim(), if want { "{\"state\":\"new\"}" } else { "" }, "{name}");
    }
    let _ = std::fs::remove_dir_all(&d);
}
