// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! live-mcp: the Live OS as an MCP server on stdio (see lib.rs).
//!
//!   live-mcp                       the MPC over SSH (MPC_HOST, default root@mpc-key-37.local):
//!                                  runs `livectl --pipe` there, the login Developer Mode gives
//!   live-mcp --host root@10.0.0.5  another address
//!   live-mcp --sim [DIR]           the Mac simulator (DIR/control.sock, default
//!                                  ~/Library/Application Support/mpc-live-os-sim)
//!   live-mcp --socket PATH         a control socket by path (lived on this machine)
//!   live-mcp --read-only           reading tools only
//!
//! Claude Code: `claude mcp add live-os -- /path/to/live-mcp` (add `--sim` for the simulator).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use livemcp::{Link, Server};
use serde_json::Value;

const LIVECTL: &str = "/storage/mpc-live-os/live/bin/livectl";
const IPC_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

enum Where {
    Ssh(String),
    Socket(String),
}

enum Conn {
    Ssh { child: Child, to: ChildStdin, from: BufReader<ChildStdout> },
    Socket { to: UnixStream, from: BufReader<UnixStream> },
}

/// Rejects empty or `-`-prefixed SSH hosts so option injection cannot slip past `ssh`.
fn validate_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.starts_with('-') {
        return Err(format!("invalid ssh host {host:?}: must not be empty or start with '-'"));
    }
    Ok(())
}

/// Reads one `\n`-terminated line up to `max_bytes`, avoiding unbounded memory growth.
fn read_bounded_line<R: BufRead + ?Sized>(from: &mut R, max_bytes: usize) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    let n = (&mut *from)
        .take((max_bytes + 1) as u64)
        .read_until(b'\n', &mut buf)
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(format!("line exceeds {max_bytes} bytes"));
    }
    String::from_utf8(buf).map(Some).map_err(|e| format!("invalid utf-8: {e}"))
}

fn exchange(to: &mut dyn Write, from: &mut dyn BufRead, q: &Value) -> Result<Value, String> {
    writeln!(to, "{q}").and_then(|_| to.flush()).map_err(|e| e.to_string())?;
    let Some(line) = read_bounded_line(from, MAX_LINE_BYTES)? else {
        return Err("the connection closed (lived not running, or the MPC asleep?)".into());
    };
    let reply: Value = serde_json::from_str(&line).map_err(|e| format!("odd answer {line:?}: {e}"))?;
    if let Some(req_id) = q.get("id") {
        if reply.get("id") != Some(req_id) {
            return Err(format!("response id mismatch: expected {req_id}, got {:?}", reply.get("id")));
        }
    }
    Ok(reply)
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
                s.set_read_timeout(Some(IPC_TIMEOUT)).map_err(|e| e.to_string())?;
                s.set_write_timeout(Some(IPC_TIMEOUT)).map_err(|e| e.to_string())?;
                let from = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
                Ok(Conn::Socket { to: s, from })
            }
            Where::Ssh(host) => {
                validate_host(host)?;
                let mut child = Command::new("ssh")
                    .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15", "--", host, LIVECTL, "--pipe"])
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
        exchange(to, from, q)
    }
}

/// One argument for the remote shell ssh hands the command to: single-quoted, so a name with
/// spaces or quotes stays one argument and nothing in it runs.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Link for Line {
    fn livectl(&mut self, args: &[String]) -> Result<String, String> {
        let Where::Ssh(host) = &self.at else {
            return Err("Setups are on the MPC's SD card or USB stick: live-mcp reaches them only over SSH, not with --sim or --socket".into());
        };
        validate_host(host)?;
        let remote = std::iter::once(LIVECTL.to_string()).chain(args.iter().map(|a| shell_quote(a))).collect::<Vec<_>>().join(" ");
        let out = Command::new("ssh")
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "--", host, &remote])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("ssh: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() {
            Ok(text)
        } else {
            Err(if text.trim().is_empty() { format!("livectl failed ({})", out.status) } else { text })
        }
    }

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

/// The SSH login used when no --host is given: MPC_HOST, else the Key 37's own name (as
/// tools/boot/deploy.sh). Seen 2026-12-12: root@mpc.local, the old default, does not resolve.
fn default_host(env: Option<String>) -> String {
    env.filter(|h| !h.trim().is_empty()).unwrap_or_else(|| "root@mpc-key-37.local".into())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let mut at = Where::Ssh(default_host(std::env::var("MPC_HOST").ok()));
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
    if let Where::Ssh(ref host) = at {
        if let Err(e) = validate_host(host) {
            eprintln!("live-mcp: {e}");
            std::process::exit(2);
        }
    }
    let mut server = Server::new(Line { at, conn: None, used: std::time::Instant::now() }, read_only);
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    loop {
        let line = match read_bounded_line(&mut input, MAX_LINE_BYTES) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(e) => {
                let r = serde_json::json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e } });
                let _ = writeln!(out, "{r}");
                let _ = out.flush();
                break;
            }
        };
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn the_default_host_is_the_key_37() {
        // Seen 2026-12-12: root@mpc.local does not resolve on a test network; the unit answers
        // as mpc-key-37.local (deploy.sh and docs/live-mcp.md use that name too).
        assert_eq!(default_host(None), "root@mpc-key-37.local");
        assert_eq!(default_host(Some("root@10.0.0.5".into())), "root@10.0.0.5");
        assert_eq!(default_host(Some("".into())), "root@mpc-key-37.local");
    }

    #[test]
    fn rejects_dash_prefixed_ssh_host() {
        assert!(validate_host("root@mpc.local").is_ok());
        assert!(validate_host("10.0.0.5").is_ok());
        assert!(validate_host("-oProxyCommand=id").is_err());
        assert!(validate_host("-").is_err());
        assert!(validate_host("").is_err());

        let line = Line { at: Where::Ssh("-oProxyCommand=id".into()), conn: None, used: std::time::Instant::now() };
        let err = line.open().err().expect("dash-prefixed host must be rejected before spawning ssh");
        assert!(err.contains("invalid ssh host"), "{err}");
    }

    #[test]
    fn a_setup_name_stays_one_argument_on_the_mpc() {
        assert_eq!(shell_quote("Band B"), "'Band B'");
        assert_eq!(shell_quote("it's; rm -rf /"), "'it'\\''s; rm -rf /'");
        let mut sim = Line { at: Where::Socket("/nowhere".into()), conn: None, used: std::time::Instant::now() };
        assert!(sim.livectl(&["--setup-list".into()]).unwrap_err().contains("only over SSH"));
    }

    #[test]
    fn exchange_verifies_response_id() {
        let q = serde_json::json!({ "id": 42, "ask": "status" });

        let mut sent = Vec::new();
        let mut ok_in = Cursor::new(b"{\"id\":42,\"ok\":true,\"result\":{}}\n".to_vec());
        let reply = exchange(&mut sent, &mut ok_in, &q).unwrap();
        assert_eq!(reply["id"], 42);
        assert_eq!(reply["ok"], true);

        let mut sent = Vec::new();
        let mut wrong_id = Cursor::new(b"{\"id\":41,\"ok\":true,\"result\":{}}\n".to_vec());
        let err = exchange(&mut sent, &mut wrong_id, &q).unwrap_err();
        assert!(err.contains("id mismatch"), "{err}");

        let mut sent = Vec::new();
        let mut missing_id = Cursor::new(b"{\"ok\":true,\"result\":{}}\n".to_vec());
        let err = exchange(&mut sent, &mut missing_id, &q).unwrap_err();
        assert!(err.contains("id mismatch"), "{err}");
    }

    #[test]
    fn read_bounded_line_enforces_cap() {
        let mut ok = Cursor::new(b"hello\n".to_vec());
        assert_eq!(read_bounded_line(&mut ok, 16).unwrap().as_deref(), Some("hello\n"));
        assert_eq!(read_bounded_line(&mut ok, 16).unwrap(), None);

        let mut big = Cursor::new(vec![b'a'; 32]);
        let err = read_bounded_line(&mut big, 16).unwrap_err();
        assert!(err.contains("exceeds 16 bytes"), "{err}");
    }
}
