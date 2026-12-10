// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Extensions: what is personal to one player or a small group (a band app, an importer) lives outside the
//! app, in a folder of its own under `EXTENSIONS_DIR`, and talks to Live OS through a command and JSON. Ours
//! (2026-12-09): out of process, so a private extension keeps its own licence, a broken one cannot take the
//! sound down, and it can be written in any language. The contract is `docs/EXTENSIONS.md`.
//!
//! A folder holds `extension.toml`:
//!
//! ```toml
//! name = "Band app"          # shown on screen
//! version = "1.0"
//! api = 1                    # this contract's version; others are skipped
//! provides = ["setlist", "library"]
//! command = "bin/band-app"   # relative to the folder
//! ```
//!
//! A `setlist` extension is a `Source` here (`CommandSource`): `command fetch --today D [--wanted W]`, with
//! the cached set as JSON on stdin (empty when there is none), prints one `Set` as JSON. A `library` one also
//! answers `command list setlists|groups|songs --today D` with a JSON array of `{id, name, info}`. The command
//! runs in its folder, with `LIVEOS_EXTENSION_DIR` set to it. Exit 0 is success; otherwise the last line on
//! stderr is the message shown.

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::library::{Item, Library, Shelf};
use crate::model::Set;
use crate::source::{Source, SourceError};

/// Where extensions live on the MPC.
pub const EXTENSIONS_DIR: &str = "/storage/mpc-live-os/extensions";
/// The contract version this app speaks.
pub const API: u32 = 1;
/// How long a command may take before it is stopped. A band app may make dozens of requests for one set.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The most a command may print, so a runaway one cannot fill the memory.
const MAX_OUTPUT: u64 = 32 << 20;

/// An extension's `extension.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    pub api: u32,
    #[serde(default)]
    pub provides: Vec<String>,
    pub command: String,
}

/// An extension found on the drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Extension {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Extension {
    /// Reads `dir/extension.toml`.
    pub fn load(dir: &Path) -> Result<Extension, String> {
        let p = dir.join("extension.toml");
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let manifest: Manifest = toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(Extension { dir: dir.to_path_buf(), manifest })
    }

    pub fn provides(&self, what: &str) -> bool {
        self.manifest.provides.iter().any(|p| p == what)
    }

    /// The command's path: `command` relative to the folder.
    pub fn command(&self) -> PathBuf {
        self.dir.join(&self.manifest.command)
    }
}

/// The extensions under `root` that speak this app's `API`, by folder name. Unreadable ones are left out.
pub fn discover(root: &Path) -> Vec<Extension> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.iter().filter_map(|d| Extension::load(d).ok()).filter(|e| e.manifest.api == API).collect()
}

/// The first extension under `root` that provides `what` ("setlist", "library").
pub fn find_extension(root: &Path, what: &str) -> Option<Extension> {
    discover(root).into_iter().find(|e| e.provides(what))
}

/// What went wrong with a command. Shown on screen as "<name>: <what>".
#[derive(Debug)]
pub struct CommandError {
    pub name: String,
    pub what: String,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.what)
    }
}

impl std::error::Error for CommandError {}

/// A setlist (and library) extension as a `Source`.
#[derive(Debug, Clone)]
pub struct CommandSource {
    ext: Extension,
    timeout: Duration,
}

impl CommandSource {
    pub fn new(ext: Extension) -> CommandSource {
        CommandSource { ext, timeout: TIMEOUT }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> CommandSource {
        self.timeout = timeout;
        self
    }

    pub fn extension(&self) -> &Extension {
        &self.ext
    }

    fn err(&self, what: impl Into<String>) -> SourceError {
        Box::new(CommandError { name: self.ext.manifest.name.clone(), what: what.into() })
    }

    /// Runs the command with `args` and `stdin`, and returns what it printed on stdout.
    fn run(&self, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>, SourceError> {
        let mut child = Command::new(self.ext.command())
            .args(args)
            .current_dir(&self.ext.dir)
            .env("LIVEOS_EXTENSION_DIR", &self.ext.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| self.err(format!("cannot start {}: {e}", self.ext.manifest.command)))?;
        // Write stdin and read both outputs on their own threads, so a full pipe never blocks the wait.
        let mut input = child.stdin.take().expect("piped");
        let data = stdin.to_vec();
        let writer = std::thread::spawn(move || {
            let _ = input.write_all(&data);
        });
        let read = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(r) = r {
                    let _ = r.take(MAX_OUTPUT).read_to_end(&mut buf);
                }
                buf
            })
        };
        let out = read(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
        let err = read(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = writer.join();
                    return Err(self.err(format!("no answer in {} s", fmt_secs(self.timeout))));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(self.err(e.to_string())),
            }
        };
        let _ = writer.join();
        let out = out.join().unwrap_or_default();
        let err = err.join().unwrap_or_default();
        if status.success() {
            return Ok(out);
        }
        let text = String::from_utf8_lossy(&err);
        match text.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
            Some(line) => Err(self.err(line.to_string())),
            None => Err(self.err(match status.code() {
                Some(c) => format!("stopped with exit code {c}"),
                None => "stopped by a signal".to_string(),
            })),
        }
    }
}

/// "0.3", "30": seconds without trailing zeros.
fn fmt_secs(d: Duration) -> String {
    let s = format!("{:.1}", d.as_secs_f64());
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

impl Source for CommandSource {
    fn name(&self) -> &str {
        &self.ext.manifest.name
    }

    fn fetch(&self, wanted: Option<&str>, current: Option<&Set>, today: &str) -> Result<Set, SourceError> {
        let mut args = vec!["fetch", "--today", today];
        if let Some(w) = wanted {
            args.extend(["--wanted", w]);
        }
        let stdin = match current {
            Some(s) => serde_json::to_vec(s).map_err(|e| self.err(e.to_string()))?,
            None => Vec::new(),
        };
        let out = self.run(&args, &stdin)?;
        serde_json::from_slice(&out).map_err(|e| self.err(format!("did not print a set: {e}")))
    }
}

impl Library for CommandSource {
    fn list(&self, shelf: Shelf, today: &str) -> Result<Vec<Item>, SourceError> {
        let out = self.run(&["list", shelf.word(), "--today", today], &[])?;
        serde_json::from_slice(&out).map_err(|e| self.err(format!("did not print a list: {e}")))
    }
}
