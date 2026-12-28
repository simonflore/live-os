// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the installer does on the MPC, as shell commands over one SSH connection: look at the
//! unit, copy a package in and run its install.sh, start or stop Live OS, remove it. The same
//! commands docs/INSTALL.md has the player paste, so both ways end in the same place.

/// A shell on the MPC: runs `cmd` (with `stdin` fed to it), passes output lines to `out`, and
/// gives the exit status. The SSH connection in the app, a fake in the tests.
pub trait Remote {
    fn run(&mut self, cmd: &str, stdin: Option<&[u8]>, out: &mut dyn FnMut(&str)) -> Result<i32, String>;
}

/// Puts the internal drive on /storage where it is not (a Live III): run before the package is copied
/// there. The package's own scripts carry the same file.
pub const STORAGE: &str = include_str!("../../tools/boot/storage.sh");
/// Sets `$L` to the installed Live OS's `live` folder: on a Live III that was restarted it is still in
/// /data, and its scripts put the drive on /storage themselves.
const FIND: &str = "L=/storage/mpc-live-os/live; [ -d \"$L\" ] || [ ! -d /data/mpc-live-os/live ] || L=/data/mpc-live-os/live";
/// Where the package is copied to, and unpacked beside.
pub const UPLOAD: &str = "/storage/.liveos-installer.tar.gz";

/// What the MPC is and has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unit {
    /// From the device tree, e.g. "Akai Professional MPC Key 37 G2".
    pub model: String,
    /// The installed Live OS version, "" when none, "development" for a build without VERSION.
    pub installed: String,
    pub running: bool,
}

/// What the probe reports for a Live OS without a VERSION file: one put there by
/// tools/boot/deploy.sh, not by a release. Such a unit never updates itself.
pub const DEVELOPMENT: &str = "development";

impl Unit {
    /// What is on the MPC, for the line under Connect.
    pub fn describe(&self) -> String {
        let running = if self.running { " and running" } else { "" };
        match self.installed.as_str() {
            "" => "Live OS is not installed yet".to_string(),
            DEVELOPMENT => format!("A development build of Live OS is installed{running}"),
            v => format!("Live OS {v} is installed{running}"),
        }
    }
}

/// The Install button's words, from the installed version and the release found.
pub fn install_label(installed: Option<&str>, latest: Option<&str>) -> String {
    match (installed, latest) {
        (Some(DEVELOPMENT), Some(l)) => format!("Replace the development build with {l}"),
        (Some(i), Some(l)) if !i.is_empty() && i != l => format!("Update to {l}"),
        (Some(i), Some(l)) if i == l => format!("Install {l} again"),
        (_, Some(l)) => format!("Install Live OS {l}"),
        _ => "Install".to_string(),
    }
}

/// One command that says everything `Unit` holds, as key=value lines; fails on anything that is
/// not an arm64 MPC with the stock app.
pub const PROBE: &str = r#"[ "$(uname -m)" = aarch64 ] || { echo "error=This is not an MPC (not arm64)."; exit 3; }
systemctl cat acvs >/dev/null 2>&1 || { echo "error=No MPC app (acvs) here: is this an MPC?"; exit 3; }
echo "model=$(tr -d '\0' < /proc/device-tree/model 2>/dev/null)"
L=/storage/mpc-live-os/live; [ -d "$L" ] || L=/data/mpc-live-os/live
if [ -f "$L/VERSION" ]; then echo "installed=$(cat "$L/VERSION")"
elif [ -f "$L/bin/lived" ]; then echo "installed=development"; fi
systemctl is-active -q mpc-live && echo running=1
exit 0"#;

pub fn probe(r: &mut dyn Remote) -> Result<Unit, String> {
    let mut lines = Vec::new();
    let code = r.run(PROBE, None, &mut |l| lines.push(l.to_string()))?;
    let mut u = Unit::default();
    for l in &lines {
        match l.split_once('=') {
            Some(("error", e)) => return Err(e.to_string()),
            Some(("model", m)) => u.model = m.trim().to_string(),
            Some(("installed", v)) => u.installed = v.trim().to_string(),
            Some(("running", _)) => u.running = true,
            _ => {}
        }
    }
    if code != 0 {
        return Err(format!("The MPC answered with an error ({code})."));
    }
    Ok(u)
}

/// The package's folder name: `live-os-<version>-aarch64` from its file name, when it is one.
pub fn package_dir(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".tar.gz")?;
    let ok = stem.starts_with("live-os-") && stem.ends_with("-aarch64") && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b));
    ok.then(|| stem.to_string())
}

/// Copies the package in, unpacks it next to it, runs its install.sh, and removes both again.
pub fn install(r: &mut dyn Remote, file: &str, package: &[u8], out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let dir = package_dir(file).ok_or_else(|| format!("{file} is not a Live OS package (live-os-<version>-aarch64.tar.gz)."))?;
    if r.run("sh -s", Some(STORAGE.as_bytes()), &mut |l| out(l))? != 0 {
        return Err("The MPC's internal drive cannot be written to. The lines above say why.".into());
    }
    out(&format!("Copying {file} to the MPC ({} MB)…", package.len() / 1_000_000));
    // Moved into place only whole: a connection that drops mid-copy ends `cat` like a finished one.
    let cmd = format!(
        "cat > {UPLOAD}.part && [ \"$(wc -c < {UPLOAD}.part)\" -eq {} ] && mv {UPLOAD}.part {UPLOAD} || {{ rc=$?; rm -f {UPLOAD}.part; exit $rc; }}",
        package.len()
    );
    let code = match r.run(&cmd, Some(package), &mut |l| out(l)) {
        Ok(c) => c,
        Err(e) => {
            let _ = r.run(&format!("rm -f {UPLOAD}.part"), None, &mut |_| {});
            return Err(e);
        }
    };
    if code != 0 {
        let _ = r.run(&format!("rm -f {UPLOAD}.part"), None, &mut |_| {});
        return Err("Copying to the MPC failed or was cut short. Try again; if it fails again, is the MPC's storage full?".into());
    }
    out("Installing…");
    let cmd = format!("cd /storage && rm -rf '{dir}' && tar xzf {UPLOAD} && sh '{dir}/install.sh'; rc=$?; rm -rf '/storage/{dir}' {UPLOAD}; exit $rc");
    let code = r.run(&cmd, None, &mut |l| out(l))?;
    if code != 0 {
        return Err(format!("The installer on the MPC stopped ({code}). The lines above say why."));
    }
    Ok(())
}

/// Starts Live OS, with no timer: SHIFT + MENU for 2 s, a crash loop or a restart brings the MPC
/// app back (live-start.sh --net is for development only). When it runs
/// already, it is restarted (a fresh install only runs after a restart).
pub fn start(r: &mut dyn Remote, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let cmd = format!("systemctl stop mpc-live 2>/dev/null; {FIND}; sh \"$L/live-start.sh\"");
    match r.run(&cmd, None, &mut |l| out(l))? {
        0 => Ok(()),
        c => Err(format!("Live OS did not start ({c}). The lines above say why.")),
    }
}

/// Back to the MPC app.
pub fn stop(r: &mut dyn Remote, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    match r.run(&format!("{FIND}; sh \"$L/live-stop.sh\""), None, &mut |l| out(l))? {
        0 => Ok(()),
        c => Err(format!("Stopping failed ({c}).")),
    }
}

/// Removes Live OS; `all` also removes sounds, presets and samples.
pub fn uninstall(r: &mut dyn Remote, all: bool, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let cmd = format!("{FIND}; sh \"$L/uninstall.sh\"{}", if all { " --all" } else { "" });
    match r.run(&cmd, None, &mut |l| out(l))? {
        0 => Ok(()),
        c => Err(format!("Removing failed ({c}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each command with canned lines and a code; keeps what it was asked.
    struct Fake {
        answers: Vec<(&'static str, Vec<&'static str>, i32)>,
        asked: Vec<(String, usize)>,
    }

    impl Remote for Fake {
        fn run(&mut self, cmd: &str, stdin: Option<&[u8]>, out: &mut dyn FnMut(&str)) -> Result<i32, String> {
            self.asked.push((cmd.to_string(), stdin.map_or(0, <[u8]>::len)));
            let (_, lines, code) = self.answers.iter().find(|(k, _, _)| cmd.contains(k)).cloned().ok_or("no answer")?;
            for l in lines {
                out(l);
            }
            Ok(code)
        }
    }

    fn fake(answers: Vec<(&'static str, Vec<&'static str>, i32)>) -> Fake {
        Fake { answers, asked: Vec::new() }
    }

    #[test]
    fn probe_reads_the_unit() {
        let mut f = fake(vec![("uname", vec!["model=Akai Professional MPC Key 37 G2", "installed=0.2.0", "running=1"], 0)]);
        assert_eq!(probe(&mut f).unwrap(), Unit { model: "Akai Professional MPC Key 37 G2".into(), installed: "0.2.0".into(), running: true });
        let mut f = fake(vec![("uname", vec!["model=x"], 0)]);
        assert_eq!(probe(&mut f).unwrap().installed, "");
        let mut f = fake(vec![("uname", vec!["error=This is not an MPC (not arm64)."], 3)]);
        assert_eq!(probe(&mut f).unwrap_err(), "This is not an MPC (not arm64).");
    }

    #[test]
    fn only_package_names_are_installed() {
        assert_eq!(package_dir("live-os-0.2.0-aarch64.tar.gz").as_deref(), Some("live-os-0.2.0-aarch64"));
        for bad in ["live-os-0.2.0-aarch64.zip", "x.tar.gz", "live-os-'; rm -rf /'-aarch64.tar.gz", "live-os-0.2.0-x86.tar.gz"] {
            assert_eq!(package_dir(bad), None, "{bad}");
        }
        let mut f = fake(vec![]);
        assert!(install(&mut f, "evil.tar.gz", b"x", &mut |_| {}).is_err());
        assert!(f.asked.is_empty(), "nothing sent");
    }

    #[test]
    fn install_copies_then_runs_the_packages_installer_and_cleans_up() {
        let mut f = fake(vec![("sh -s", vec![], 0), ("cat >", vec![], 0), ("install.sh", vec!["installed Live OS 0.2.0 in /storage/mpc-live-os"], 0)]);
        let mut log = Vec::new();
        install(&mut f, "live-os-0.2.0-aarch64.tar.gz", &[1, 2, 3], &mut |l| log.push(l.to_string())).unwrap();
        assert_eq!(f.asked[0], ("sh -s".to_string(), STORAGE.len()), "the internal drive first");
        assert_eq!(f.asked[1].1, 3, "the package goes as the first command's input");
        assert!(f.asked[1].0.contains("-eq 3 ] && mv"), "a copy cut short is not moved into place: {}", f.asked[1].0);
        assert!(f.asked[2].0.contains("tar xzf /storage/.liveos-installer.tar.gz && sh 'live-os-0.2.0-aarch64/install.sh'"));
        assert!(f.asked[2].0.contains("rm -rf '/storage/live-os-0.2.0-aarch64' /storage/.liveos-installer.tar.gz"));
        assert!(log.iter().any(|l| l.contains("installed Live OS 0.2.0")));
    }

    #[test]
    fn nothing_is_copied_when_the_drive_cannot_be_written() {
        let mut f = fake(vec![("sh -s", vec!["Live OS cannot write to /storage"], 1)]);
        assert!(install(&mut f, "live-os-0.2.0-aarch64.tar.gz", b"x", &mut |_| {}).unwrap_err().contains("internal drive"));
        assert_eq!(f.asked.len(), 1);
    }

    #[test]
    fn a_failing_step_says_so() {
        let mut f = fake(vec![("sh -s", vec![], 0), ("cat >", vec![], 1)]);
        assert!(install(&mut f, "live-os-0.2.0-aarch64.tar.gz", b"x", &mut |_| {}).unwrap_err().contains("storage full"));
        let mut f = fake(vec![("sh -s", vec![], 0), ("cat >", vec![], 0), ("install.sh", vec!["install.sh: not an arm64 MPC"], 1)]);
        assert!(install(&mut f, "live-os-0.2.0-aarch64.tar.gz", b"x", &mut |_| {}).unwrap_err().contains("stopped"));
    }

    #[test]
    fn start_restarts_live_os_without_a_timer() {
        let mut f = fake(vec![("live-start.sh", vec![], 0)]);
        start(&mut f, &mut |_| {}).unwrap();
        assert!(f.asked[0].0.starts_with("systemctl stop mpc-live"));
        assert!(f.asked[0].0.ends_with("live-start.sh\""), "no --net: a timer would stop a healthy Live OS");
        let mut f = fake(vec![("uninstall.sh", vec![], 0), ("live-stop.sh", vec![], 0)]);
        uninstall(&mut f, true, &mut |_| {}).unwrap();
        stop(&mut f, &mut |_| {}).unwrap();
        assert!(f.asked[0].0.ends_with("uninstall.sh\" --all"));
    }

    #[test]
    fn a_development_build_is_named_and_never_called_an_update() {
        let dev = Unit { model: "MPC".into(), installed: DEVELOPMENT.into(), running: true };
        assert_eq!(dev.describe(), "A development build of Live OS is installed and running");
        assert_eq!(install_label(Some(&dev.installed), Some("0.2.0")), "Replace the development build with 0.2.0");
        let rel = Unit { installed: "0.1.0".into(), ..Unit::default() };
        assert_eq!(rel.describe(), "Live OS 0.1.0 is installed");
        assert_eq!(install_label(Some("0.1.0"), Some("0.2.0")), "Update to 0.2.0");
        assert_eq!(install_label(Some("0.2.0"), Some("0.2.0")), "Install 0.2.0 again");
        assert_eq!(install_label(Some(""), Some("0.2.0")), "Install Live OS 0.2.0");
        assert_eq!(install_label(None, None), "Install");
        assert_eq!(Unit::default().describe(), "Live OS is not installed yet");
    }

    #[test]
    fn failed_upload_cleans_up_part_file() {
        // Non-zero exit from upload command: both inline cleanup and fallback rm -f run.
        let mut f = fake(vec![("sh -s", vec![], 0), ("cat >", vec![], 1), ("rm -f", vec![], 0)]);
        assert!(install(&mut f, "live-os-0.2.0-aarch64.tar.gz", b"abc", &mut |_| {}).is_err());
        assert!(f.asked[1].0.contains(&format!("rm -f {UPLOAD}.part")), "inline cleanup missing: {}", f.asked[1].0);
        assert_eq!(f.asked.get(2).map(|(c, _)| c.as_str()), Some(format!("rm -f {UPLOAD}.part").as_str()));

        // Transport error during upload: fallback rm -f still runs.
        struct FailFirst {
            asked: Vec<String>,
        }
        impl Remote for FailFirst {
            fn run(&mut self, cmd: &str, _stdin: Option<&[u8]>, _out: &mut dyn FnMut(&str)) -> Result<i32, String> {
                self.asked.push(cmd.to_string());
                if self.asked.len() == 2 {
                    Err("connection reset".into())
                } else {
                    Ok(0)
                }
            }
        }
        let mut ff = FailFirst { asked: Vec::new() };
        assert_eq!(install(&mut ff, "live-os-0.2.0-aarch64.tar.gz", b"abc", &mut |_| {}).unwrap_err(), "connection reset");
        assert_eq!(ff.asked.get(2).map(String::as_str), Some(format!("rm -f {UPLOAD}.part").as_str()));
    }
}
