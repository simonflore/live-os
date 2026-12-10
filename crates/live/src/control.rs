// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control socket's listener (`rig::control`), shared by lived and the Mac simulator: each
//! connection sends `Request` lines and gets one `Reply` line per request. The brain thread
//! answers (`brain::Remote`), so a question never races the screen's commands.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::mpsc;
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

/// Opens the socket at `path` (a stale one is removed first) and serves it on its own thread.
pub fn serve(path: &Path, to_brain: mpsc::Sender<Asked>) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let Ok(reader) = conn.try_clone() else { continue };
            let to_brain = to_brain.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(reader);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match (&mut reader).take(MAX_LINE + 1).read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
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
