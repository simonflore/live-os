// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! live-mcp: the Live OS as an MCP server on stdio (see lib.rs).
//!
//!   live-mcp                       the MPC over SSH (MPC_HOST, default root@mpc.local):
//!                                  runs `livectl --pipe` there, the login Developer Mode gives
//!   live-mcp --host root@10.0.0.5  another address
//!   live-mcp --sim [DIR]           the Mac simulator (DIR/control.sock, default
//!                                  ~/Library/Application Support/mpc-live-os-sim)
//!   live-mcp --socket PATH         a control socket by path (lived on this machine)
//!   live-mcp --read-only           reading tools only
//!
//! Claude Code: `claude mcp add live-os -- /path/to/live-mcp` (add `--sim` for the simulator).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use livemcp::{Link, Server};
use serde_json::Value;

const LIVECTL: &str = "/storage/mpc-live-os/live/bin/livectl";

enum Where {
    Ssh(String),
    Socket(String),
}

enum Conn {
    Ssh { child: Child, to: ChildStdin, from: BufReader<ChildStdout> },
    Socket { to: UnixStream, from: BufReader<UnixStream> },
}

/// The line to the engine, opened on the first question and again after it breaks.
struct Line {
    at: Where,
    conn: Option<Conn>,
    /// When the line last carried a question.
    used: std::time::Instant,
}

impl Line {
    fn open(&self) -> Result<Conn, String> {
        match &self.at {
            Where::Socket(p) => {
                let s = UnixStream::connect(p).map_err(|e| format!("{p}: {e} (is the simulator or lived running?)"))?;
                let from = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
                Ok(Conn::Socket { to: s, from })
            }
            Where::Ssh(host) => {
                let mut child = Command::new("ssh")
                    .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15", host, LIVECTL, "--pipe"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()
                    .map_err(|e| format!("ssh: {e}"))?;
                let to = child.stdin.take().ok_or("ssh: no stdin")?;
                let from = BufReader::new(child.stdout.take().ok_or("ssh: no stdout")?);
                Ok(Conn::Ssh { child, to, from })
            }
        }
    }

    fn once(conn: &mut Conn, q: &Value) -> Result<Value, String> {
        let (to, from): (&mut dyn Write, &mut dyn BufRead) = match conn {
            Conn::Ssh { to, from, .. } => (to, from),
            Conn::Socket { to, from } => (to, from),
        };
        writeln!(to, "{q}").and_then(|_| to.flush()).map_err(|e| e.to_string())?;
        let mut line = String::new();
        if from.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("the connection closed (lived not running, or the MPC asleep?)".into());
        }
        serde_json::from_str(&line).map_err(|e| format!("odd answer {line:?}: {e}"))
    }
}

impl Link for Line {
    fn ask(&mut self, q: &Value) -> Result<Value, String> {
        // The engine closes a line idle for 12 hours; a write on it would break unsent and
        // could not safely be tried again, so a line nearly that old is opened afresh first.
        if livemcp::stale(self.used.elapsed()) {
            if let Some(Conn::Ssh { mut child, .. }) = self.conn.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.conn = None;
        }
        self.used = std::time::Instant::now();
        for attempt in 0..2 {
            if self.conn.is_none() {
                self.conn = Some(self.open()?);
            }
            match Line::once(self.conn.as_mut().unwrap(), q) {
                Ok(v) => return Ok(v),
                Err(e) => {
                    if let Some(Conn::Ssh { mut child, .. }) = self.conn.take() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    // A write that broke on a stale line is tried once more on a new one.
                    if attempt == 1 || !livemcp::retry_safe(q) {
                        return Err(e);
                    }
                }
            }
        }
        Err("unreachable".into())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let mut at = Where::Ssh(std::env::var("MPC_HOST").unwrap_or_else(|_| "root@mpc.local".into()));
    let mut read_only = false;
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--read-only" => read_only = true,
            "--host" => at = Where::Ssh(it.next().expect("--host USER@HOST").clone()),
            "--socket" => at = Where::Socket(it.next().expect("--socket PATH").clone()),
            "--sim" => {
                let dir = match it.peek() {
                    Some(d) if !d.starts_with("--") => it.next().unwrap().clone(),
                    _ => format!("{home}/Library/Application Support/mpc-live-os-sim"),
                };
                at = Where::Socket(format!("{dir}/control.sock"));
            }
            "-h" | "--help" => {
                eprintln!("usage: live-mcp [--host USER@HOST | --sim [DIR] | --socket PATH] [--read-only]");
                return;
            }
            other => {
                eprintln!("live-mcp: unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let mut server = Server::new(Line { at, conn: None, used: std::time::Instant::now() }, read_only);
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => server.handle(&msg),
            Err(e) => Some(serde_json::json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
        };
        if let Some(r) = reply {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}
