// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `livectl --report`: one file a tester can send with a bug report (2026-12-09, tester plan step
//! 6). It holds what explains a fault: versions, the unit and its OS, live.conf, the recent
//! journal, the last exits, the status, memory and the plugin folders' names. It holds none of
//! the player's own things: no setlists, sounds, presets, samples, extension settings, keys or
//! plugin variables. The journal can still name a song or a plugin; `livectl --report` says so and
//! lists every file, so the player can look before sending.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Where Live OS lives on the unit.
pub const ROOT: &str = "/storage/mpc-live-os";
pub const PLUGINS: &str = "/storage/VST2 Plugins";
/// Journal lines kept.
pub const JOURNAL_LINES: &str = "3000";

/// Runs a command and gives its output (stdout, then stderr), or why it did not run.
pub type Run<'a> = dyn FnMut(&str, &[&str]) -> String + 'a;

/// Writes the report's files into `out` (made if missing): returns their names.
pub fn collect(root: &Path, plugins: &Path, out: &Path, status: Option<String>, run: &mut Run) -> std::io::Result<Vec<String>> {
    std::fs::create_dir_all(out)?;
    let mut files = Vec::new();
    let mut put = |name: &str, text: &str| -> std::io::Result<()> {
        std::fs::File::create(out.join(name))?.write_all(text.as_bytes())?;
        files.push(name.to_string());
        Ok(())
    };
    let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_else(|e| format!("({}: {e})\n", p.display()));
    let mut about = format!(
        "livectl {} {}\n\n",
        env!("CARGO_PKG_VERSION"),
        option_env!("LIVEOS_COMMIT").unwrap_or("(commit not recorded)")
    );
    about += &format!("model: {}\n", read(Path::new("/proc/device-tree/model")).trim_end_matches(['\0', '\n']));
    for (c, a) in [("uname", &["-a"][..]), ("uptime", &[][..]), ("df", &["-h", "/storage", "/run"][..])] {
        about += &format!("\n$ {c} {}\n{}", a.join(" "), run(c, a));
    }
    about += &format!("\n/etc/os-release:\n{}", read(Path::new("/etc/os-release")));
    about += &format!("\n/proc/meminfo:\n{}", read(Path::new("/proc/meminfo")).lines().take(8).collect::<Vec<_>>().join("\n"));
    put("about.txt", &about)?;
    put("live.conf", &read(&root.join("live/live.conf")))?;
    put("journal.txt", &run("journalctl", &["-u", "mpc-live", "-n", JOURNAL_LINES, "--no-pager", "-o", "short-iso"]))?;
    put(
        "exits.txt",
        &format!(
            "{}\n{}",
            run("systemctl", &["status", "--no-pager", "-n", "0", "mpc-live", "acvs"]),
            run("journalctl", &["-u", "mpc-live", "--no-pager", "-o", "short-iso", "-g", "exit|signal|panic|safe|stock"])
        ),
    )?;
    put("status.json", &status.unwrap_or_else(|| "(lived not running)\n".into()))?;
    put("plugins.txt", &names(plugins))?;
    // What is installed, by name only: the folders and files Live OS keeps, never their contents.
    put("installed.txt", &format!("{}\nlive/bin:\n{}", names(root), names(&root.join("live/bin"))))?;
    Ok(files)
}

/// The names in a folder, one per line, sorted.
fn names(dir: &Path) -> String {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v.iter().map(|n| format!("{n}\n")).collect()
}

/// The report's file: `<root>/report-<stamp>.tar.gz`.
pub fn path(root: &Path, stamp: &str) -> PathBuf {
    root.join(format!("report-{stamp}.tar.gz"))
}

/// A command's output, for `collect` on the unit.
pub fn run_command(cmd: &str, args: &[&str]) -> String {
    match std::process::Command::new(cmd).args(args).output() {
        Ok(o) => format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        Err(e) => format!("({cmd}: {e})\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_holds_the_config_and_journal_and_none_of_the_players_things() {
        let d = std::env::temp_dir().join(format!("live-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (root, plugins, out) = (d.join("root"), d.join("plugins"), d.join("out"));
        for (p, text) in [
            ("live/live.conf", "[normal]\n/run/mpc-live/bin/lived\n"),
            ("live/bin/lived", "ELF"),
            ("sounds/song-1.json", "SECRET SOUND"),
            ("library/steps/a.json", "SECRET PRESET"),
            ("setlist.json", "SECRET SETLIST"),
            ("extensions/example/service.key", "SECRET KEY"),
            ("plugin-env", "TOKEN=SECRET"),
        ] {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        std::fs::create_dir_all(plugins.join("Basic Keys")).unwrap();
        let mut ran = Vec::new();
        let files = collect(&root, &plugins, &out, Some("{\"ok\":true}".into()), &mut |c, a| {
            ran.push(format!("{c} {}", a.join(" ")));
            format!("output of {c}\n")
        })
        .unwrap();
        assert_eq!(files, ["about.txt", "live.conf", "journal.txt", "exits.txt", "status.json", "plugins.txt", "installed.txt"]);
        assert!(std::fs::read_to_string(out.join("live.conf")).unwrap().contains("lived"));
        assert!(std::fs::read_to_string(out.join("plugins.txt")).unwrap().contains("Basic Keys"));
        assert!(ran.iter().any(|r| r.starts_with("journalctl -u mpc-live -n")));
        for f in &files {
            let t = std::fs::read_to_string(out.join(f)).unwrap();
            assert!(!t.contains("SECRET"), "{f} holds the player's things: {t}");
        }
        assert_eq!(path(Path::new("/x"), "20261209-1200"), Path::new("/x/report-20261209-1200.tar.gz"));
    }
}
