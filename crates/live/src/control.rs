// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control socket's listener (`rig::control`), shared by lived and the Mac simulator: each
//! connection sends `Request` lines and gets one `Reply` line per request. The brain thread
//! answers (`brain::Remote`), so a question never races the screen's commands.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rig::control::{Ask, Reply, Request};

/// A question for the brain thread, where its answer goes, and until when its asker waits.
pub struct Asked {
    pub req: Request,
    back: mpsc::Sender<Reply>,
    until: Instant,
}

/// How long a connection waits for the brain's answer (a plugin starting can take a while).
const ANSWER_WITHIN: Duration = Duration::from_secs(20);
/// The brain starts a question only this long before its asker stops waiting, so a question
/// whose asker was told "no answer in time" is not carried out afterwards.
const START_WITHIN: Duration = Duration::from_secs(19);
/// The longest request line read: a whole plugin state fits; more is refused, not buffered.
const MAX_LINE: u64 = 8 << 20;

/// Takes one waiting question, if there is one, and answers it with `answer`; true when one
/// was taken. One per call, so the brain thread gets back to the pedals and the footswitch
/// between questions. A question whose asker has given up is dropped without being carried out.
pub fn answer_next(asks: &mpsc::Receiver<Asked>, answer: impl FnOnce(Ask) -> Result<serde_json::Value, String>) -> bool {
    let Ok(a) = asks.try_recv() else { return false };
    if Instant::now() < a.until {
        let id = a.req.id;
        let r = answer(a.req.ask);
        let _ = a.back.send(Reply::of(id, r));
    }
    true
}

/// What one client may hold of the socket.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Connections served at once; one more is told so and closed.
    pub conns: usize,
    /// A request line, once its first byte came, must end within this.
    pub line_within: Duration,
    /// A connection with no request for this long is closed.
    pub idle: Duration,
    /// How often a waiting read looks at the clock.
    pub poll: Duration,
}

impl Limits {
    pub const DEFAULT: Limits = Limits { conns: 8, line_within: Duration::from_secs(60), idle: Duration::from_secs(12 * 3600), poll: Duration::from_secs(1) };
}

/// Opens the socket at `path` (a stale one is removed first) and serves it on its own thread.
pub fn serve(path: &Path, to_brain: mpsc::Sender<Asked>) -> std::io::Result<()> {
    serve_with(path, to_brain, Limits::DEFAULT)
}

/// How long a reply may wait for its reader to take it.
const WRITE_WITHIN: Duration = Duration::from_secs(30);

/// One connection served, counted while it lives.
struct Held(Arc<AtomicUsize>);

impl Held {
    fn new(open: &Arc<AtomicUsize>) -> Held {
        open.fetch_add(1, Ordering::SeqCst);
        Held(open.clone())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Reads one request line into `buf` (more than `MAX_LINE` stops there, for the caller to
/// refuse). False when the connection ends: closed, broken, idle past `limits.idle`, or a line
/// begun and not ended within `limits.line_within`. Waiting with nothing begun is no fault:
/// livectl --pipe keeps its connection open between Claude's questions.
fn read_line(reader: &mut impl BufRead, buf: &mut Vec<u8>, limits: &Limits) -> bool {
    let waiting = Instant::now();
    let mut begun: Option<Instant> = None;
    loop {
        let room = MAX_LINE + 1 - buf.len() as u64;
        let r = reader.take(room).read_until(b'\n', buf);
        if !buf.is_empty() && begun.is_none() {
            begun = Some(Instant::now());
        }
        match r {
            Ok(0) => return false,
            Ok(_) if buf.ends_with(b"\n") || buf.len() as u64 > MAX_LINE => return true,
            Ok(_) => {} // the end of a line not yet come: read on (a closed socket ends it as Ok(0))
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
            Err(_) => return false,
        }
        let late = match begun {
            Some(t) => t.elapsed() > limits.line_within,
            None => waiting.elapsed() > limits.idle,
        };
        if late {
            return false;
        }
    }
}

/// `serve` with other limits (tests).
pub fn serve_with(path: &Path, to_brain: mpsc::Sender<Asked>, limits: Limits) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    let open = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            if open.load(Ordering::SeqCst) >= limits.conns {
                let _ = conn.set_write_timeout(Some(Duration::from_secs(1)));
                let _ = writeln!(conn, "{}", serde_json::to_string(&Reply::of(0, Err(format!("too many connections to the control socket (at most {}): close one", limits.conns)))).unwrap_or_default());
                continue;
            }
            let Ok(reader) = conn.try_clone() else { continue };
            // A slow sender times out between polls; a reader that stops reading, on writing.
            if reader.set_read_timeout(Some(limits.poll)).is_err() || conn.set_write_timeout(Some(WRITE_WITHIN)).is_err() {
                continue;
            }
            let to_brain = to_brain.clone();
            let held = Held::new(&open);
            std::thread::spawn(move || {
                let _held = held;
                let mut reader = BufReader::new(reader);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    if !read_line(&mut reader, &mut buf, &limits) {
                        return;
                    }
                    if buf.len() as u64 > MAX_LINE {
                        let _ = writeln!(conn, "{}", serde_json::to_string(&Reply::of(0, Err("request too long".into()))).unwrap_or_default());
                        return;
                    }
                    let Ok(line) = std::str::from_utf8(&buf) else { continue };
                    let line = line.trim_end_matches(['\n', '\r']);
                    if line.trim().is_empty() {
                        continue;
                    }
                    let reply = match serde_json::from_str::<Request>(&line) {
                        Err(e) => {
                            let id = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|v| v.get("id").and_then(|i| i.as_u64())).unwrap_or(0);
                            Reply::of(id, Err(format!("not understood: {e}")))
                        }
                        Ok(req) => {
                            let (tx, rx) = mpsc::channel();
                            let id = req.id;
                            if to_brain.send(Asked { req, back: tx, until: Instant::now() + START_WITHIN }).is_err() {
                                return;
                            }
                            rx.recv_timeout(ANSWER_WITHIN)
                                .unwrap_or_else(|_| Reply::of(id, Err("the engine did not answer in time (if it had started, the change may still have been made: check before trying again)".into())))
                        }
                    };
                    let Ok(mut text) = serde_json::to_string(&reply) else { continue };
                    text.push('\n');
                    if conn.write_all(text.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    Ok(())
}

/// Relays lines both ways, one at a time and flushed: `input` lines go to `sock`, the socket's
/// lines go to `out` as they come (livectl --pipe, which live-mcp keeps open over ssh). Plain
/// line reads, so nothing waits for a buffer to fill or for the input to end.
pub fn relay(input: impl BufRead, sock: std::os::unix::net::UnixStream, out: impl Write + Send + 'static) {
    let Ok(from) = sock.try_clone() else { return };
    let back = std::thread::spawn(move || {
        let mut out = out;
        for line in BufReader::new(from).lines() {
            let Ok(line) = line else { return };
            if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                return;
            }
        }
    });
    let mut to = &sock;
    for line in input.lines() {
        let Ok(line) = line else { break };
        if writeln!(to, "{line}").and_then(|_| to.flush()).is_err() {
            break;
        }
    }
    let _ = sock.shutdown(std::net::Shutdown::Write);
    let _ = back.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_question_whose_asker_gave_up_is_not_carried_out() {
        let (tx, rx) = mpsc::channel();
        let (back, answers) = mpsc::channel();
        let req = Request { id: 1, ask: Ask::Undo };
        tx.send(Asked { req, back: back.clone(), until: Instant::now() - Duration::from_millis(1) }).unwrap();
        tx.send(Asked { req: Request { id: 2, ask: Ask::Undo }, back, until: Instant::now() + Duration::from_secs(5) }).unwrap();
        let mut ran = Vec::new();
        assert!(answer_next(&rx, |_| {
            ran.push(1);
            Ok(serde_json::Value::Null)
        }));
        assert!(ran.is_empty(), "the late one is dropped");
        assert!(answer_next(&rx, |_| Ok(serde_json::Value::Null)), "one per call");
        assert_eq!(answers.try_recv().unwrap().id, 2);
        assert!(!answer_next(&rx, |_| Ok(serde_json::Value::Null)));
    }

    #[test]
    fn a_line_past_the_limit_is_refused_not_buffered() {
        let path = std::env::temp_dir().join(format!("live-control-long-{}.sock", std::process::id()));
        let (tx, _rx) = mpsc::channel();
        serve(&path, tx).unwrap();
        let mut c = UnixStream::connect(&path).unwrap();
        let chunk = vec![b'x'; 1 << 20];
        for _ in 0..9 {
            if c.write_all(&chunk).is_err() {
                break;
            }
        }
        let mut answer = String::new();
        let _ = BufReader::new(c).read_line(&mut answer);
        assert!(answer.contains("too long"), "{answer}");
        let _ = std::fs::remove_file(&path);
    }

    fn quick(name: &str, limits: Limits) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("live-control-{name}-{}.sock", std::process::id()));
        let (tx, rx) = mpsc::channel::<Asked>();
        std::mem::forget(rx); // the brain never answers: these tests ask nothing it would
        serve_with(&path, tx, limits).unwrap();
        path
    }

    /// The next line from `c`, "" when the socket closed, None when nothing came in 3 s.
    fn line_of(c: &UnixStream) -> Option<String> {
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut l = String::new();
        match BufReader::new(c).read_line(&mut l) {
            Ok(_) => Some(l),
            Err(_) => None,
        }
    }

    #[test]
    fn connections_past_the_cap_are_told_so_and_closed() {
        let path = quick("cap", Limits { conns: 2, ..Limits::DEFAULT });
        let a = UnixStream::connect(&path).unwrap();
        let mut b = UnixStream::connect(&path).unwrap();
        let c = UnixStream::connect(&path).unwrap();
        let told = line_of(&c).expect("an answer, not a hang");
        assert!(told.contains("too many"), "{told:?}");
        // The two served still are.
        writeln!(b, "not json").unwrap();
        assert!(line_of(&b).unwrap().contains("not understood"));
        // One closed makes room.
        drop(a);
        std::thread::sleep(Duration::from_millis(200));
        let mut d = UnixStream::connect(&path).unwrap();
        writeln!(d, "not json").unwrap();
        assert!(line_of(&d).unwrap().contains("not understood"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_line_left_unfinished_is_dropped_but_an_idle_connection_stays() {
        let limits = Limits { line_within: Duration::from_millis(300), idle: Duration::from_secs(30), poll: Duration::from_millis(50), ..Limits::DEFAULT };
        let path = quick("slow", limits);
        // Idle past line_within (as livectl --pipe sits between Claude's questions): still served.
        let mut idle = UnixStream::connect(&path).unwrap();
        std::thread::sleep(Duration::from_millis(700));
        writeln!(idle, "not json").unwrap();
        assert!(line_of(&idle).unwrap().contains("not understood"));
        // A line started and never ended: the connection is closed.
        let mut slow = UnixStream::connect(&path).unwrap();
        write!(slow, "{{\"id\":1,").unwrap();
        assert_eq!(line_of(&slow).as_deref(), Some(""), "closed, not held");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_connection_idle_past_the_limit_is_closed() {
        let path = quick("idle", Limits { idle: Duration::from_millis(300), poll: Duration::from_millis(50), ..Limits::DEFAULT });
        let c = UnixStream::connect(&path).unwrap();
        assert_eq!(line_of(&c).as_deref(), Some(""), "closed, not held");
        let _ = std::fs::remove_file(&path);
    }

    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_relayed_question_is_answered_while_the_input_stays_open() {
        // The engine end: answers each line at once.
        let (ours, engine) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let mut w = engine.try_clone().unwrap();
            for line in BufReader::new(engine).lines() {
                let Ok(l) = line else { return };
                writeln!(w, "answer to {l}").unwrap();
            }
        });
        // The input: one question, then held open.
        let (mut asker, input) = UnixStream::pair().unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let out = Shared(got.clone());
        std::thread::spawn(move || relay(BufReader::new(input), ours, out));
        writeln!(asker, "q1").unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < end && got.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(String::from_utf8(got.lock().unwrap().clone()).unwrap(), "answer to q1\n");
        drop(asker);
    }
}
