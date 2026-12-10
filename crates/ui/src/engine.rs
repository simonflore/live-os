// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The link to the live engine (`lived`) on its socket: views come in, commands go out, as JSON
//! lines (`rig::proto`). The link reconnects on its own, so the engine and the screen can restart
//! apart. While it is down the screen moves through the set by itself.

use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rig::proto::{Cmd, View};

/// The engine sends a view at least every 80 ms while a screen is connected. Nothing for this
/// long means the link is stuck (the engine dropped us without closing the socket, or hangs):
/// drop it and connect again, which also asks for a fresh view.
pub const VIEW_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
pub struct Link {
    out: Arc<Mutex<Option<UnixStream>>>,
}

impl Link {
    /// Connects in the background; `on_view` gets every view, `on_down` is called when the link drops.
    pub fn spawn(path: PathBuf, on_view: impl Fn(View) + Send + 'static, on_down: impl Fn() + Send + 'static) -> Link {
        let link = Link::default();
        let out = link.out.clone();
        std::thread::spawn(move || loop {
            match UnixStream::connect(&path) {
                Ok(s) => {
                    let _ = s.set_write_timeout(Some(Duration::from_millis(200)));
                    let _ = s.set_read_timeout(Some(VIEW_TIMEOUT));
                    if let Ok(w) = s.try_clone() {
                        *out.lock().unwrap() = Some(w);
                    }
                    for line in BufReader::new(s).lines() {
                        let Ok(line) = line else { break };
                        match serde_json::from_str::<View>(&line) {
                            Ok(v) => on_view(v),
                            Err(e) => eprintln!("mpc-ui: engine view not understood: {e}"),
                        }
                    }
                    if let Some(w) = out.lock().unwrap().take() {
                        let _ = w.shutdown(Shutdown::Both);
                    }
                    on_down();
                }
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        });
        link
    }

    pub fn is_up(&self) -> bool {
        self.out.lock().unwrap().is_some()
    }

    /// Sends one command line (already JSON). False when the engine is not connected.
    pub fn send_line(&self, line: &str) -> bool {
        let mut g = self.out.lock().unwrap();
        let Some(s) = g.as_mut() else { return false };
        if s.write_all(line.as_bytes()).and_then(|_| s.write_all(b"\n")).is_err() {
            // Half a line may be out: close both ways, so the reader reconnects (a fresh start
            // for the engine too) instead of the screen going on without engine control.
            let _ = s.shutdown(Shutdown::Both);
            *g = None;
            return false;
        }
        true
    }

    pub fn send(&self, c: &Cmd) -> bool {
        serde_json::to_string(c).is_ok_and(|l| self.send_line(&l))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_link_that_goes_quiet_is_dropped_and_connects_again() {
        let path = std::env::temp_dir().join(format!("mpc-ui-link-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let downs = Arc::new(AtomicUsize::new(0));
        let d = downs.clone();
        let _link = Link::spawn(path.clone(), |_| {}, move || {
            d.fetch_add(1, Ordering::SeqCst);
        });
        // The engine takes the connection and then never writes (nor closes it).
        let (_first, _) = listener.accept().unwrap();
        listener.set_nonblocking(false).unwrap();
        let t = std::time::Instant::now();
        let (_second, _) = listener.accept().unwrap();
        assert!(t.elapsed() < VIEW_TIMEOUT + Duration::from_secs(2), "reconnected after {:?}", t.elapsed());
        assert_eq!(downs.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_file(&path);
    }
}
