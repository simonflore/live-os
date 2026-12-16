// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The store on a phone or laptop: a small web page at http://<the MPC>:8790/ with the same
//! catalog, Installed and Updates, and the same Install, Update and Remove as Get plugins on the
//! screen (`store.rs`). Ours, after the Open MPC Plugin Manager's page (its port, and its rule that
//! a change needs the page's own header and no foreign Origin, so another web site open in the same
//! browser cannot drive it). There is no password: anyone on the network can open it.

use crate::store::{cpu_label, State, Store};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT: u16 = 8790;
/// The header every change must carry.
pub const HEADER: &str = "x-live";
pub const PAGE: &str = include_str!("../web/store.html");
/// The drop page: files dropped on it land in the sample inbox (docs/samples.md), and the Samples
/// screen's WEB source lists them for import.
pub const DROP_PAGE: &str = include_str!("../web/drop.html");
/// The largest file the drop page takes.
pub const DROP_MAX: u64 = 1 << 30;
/// Free space left untouched on the inbox filesystem (128 MiB).
pub const DROP_MIN_FREE: u64 = 128 << 20;
/// Maximum total size of files kept in the drop inbox (2 GiB).
pub const DROP_INBOX_MAX: u64 = 2 << 30;
/// Maximum simultaneous TCP connections accepted by `serve()`.
pub const MAX_CONNECTIONS: usize = 16;
/// Header parsing bounds.
const MAX_HEAD: usize = 64 * 1024;
const MAX_LINE: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
/// What the drop page takes, by extension (the sample decoder's list).
pub const DROP_KINDS: [&str; 9] = ["wav", "wave", "aif", "aiff", "flac", "mp3", "m4a", "aac", "mp4"];

static DROP_SEQ: AtomicU64 = AtomicU64::new(0);
static DROP_INFLIGHT: AtomicU64 = AtomicU64::new(0);
static DROP_NAME_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// A change is allowed with our header and no Origin, or the page's own.
    pub fn may_change(&self) -> bool {
        if self.header(HEADER).is_none() {
            return false;
        }
        match (self.header("origin"), self.header("host")) {
            (None, _) => true,
            (Some(o), Some(h)) => o == format!("http://{h}"),
            _ => false,
        }
    }

    /// The `id` of a change's JSON body.
    pub fn id(&self) -> Option<String> {
        serde_json::from_slice::<Value>(&self.body).ok()?.get("id")?.as_str().map(str::to_string)
    }
}

pub struct Response {
    pub status: u16,
    pub kind: &'static str,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(v: &Value) -> Response {
        Response { status: 200, kind: "application/json", body: v.to_string().into_bytes() }
    }
    pub fn page() -> Response {
        Response { status: 200, kind: "text/html; charset=utf-8", body: PAGE.as_bytes().to_vec() }
    }
    pub fn error(status: u16, what: &str) -> Response {
        Response { status, kind: "application/json", body: json!({ "error": what }).to_string().into_bytes() }
    }
}

/// Reads one request: its line, headers and body (at most 64 KB).
pub fn read_request(r: impl Read) -> Option<Request> {
    let mut r = BufReader::new(r.take((MAX_HEAD + 64 * 1024) as u64));
    let mut req = read_head(&mut r)?;
    let len = req.content_length().min(64 * 1024) as usize;
    let mut body = vec![0; len];
    r.read_exact(&mut body).ok()?;
    req.body = body;
    Some(req)
}

/// Reads a single line of at most `max` bytes without reading unbounded data from `r`
/// and without consuming past `\n`.
fn read_line_bounded(r: &mut impl BufRead, max: usize, out: &mut String) -> Option<usize> {
    out.clear();
    if max == 0 {
        return None;
    }
    let n = r.take((max + 1) as u64).read_line(out).ok()?;
    if n > max {
        return None;
    }
    Some(n)
}

/// The request line and headers (bounded to `MAX_HEAD` total bytes and `MAX_LINE` per line),
/// leaving the body untouched in `r`.
fn read_head(r: &mut impl BufRead) -> Option<Request> {
    let mut remaining = MAX_HEAD;
    let mut line = String::new();
    let n = read_line_bounded(r, MAX_LINE.min(remaining), &mut line)?;
    if n == 0 || !line.ends_with('\n') {
        return None;
    }
    remaining -= n;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut headers = Vec::new();
    let mut h = String::new();
    loop {
        let n = read_line_bounded(r, MAX_LINE.min(remaining), &mut h)?;
        if n == 0 || !h.ends_with('\n') {
            return None;
        }
        remaining -= n;
        let trimmed = h.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return None;
        }
        let (k, v) = trimmed.split_once(':')?;
        let k = k.trim().to_ascii_lowercase();
        if k.is_empty() {
            return None;
        }
        headers.push((k, v.trim().to_string()));
    }
    Some(Request { method, path, headers, body: Vec::new() })
}

impl Request {
    pub fn content_length(&self) -> u64 {
        self.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0)
    }
}

/// The file name a drop asks for (`PUT /drop/<name>`), made safe: its last part, decoded, only
/// plain characters, and an audio file's extension. None: not a drop or not audio.
pub fn drop_name(path: &str) -> Option<String> {
    let raw = path.strip_prefix("/drop/")?;
    let decoded = percent_decode(raw.rsplit('/').next()?);
    let last = decoded.rsplit(['/', '\\']).next()?;
    let clean: String = last.chars().filter(|c| c.is_alphanumeric() || " ._-()+,&'".contains(*c)).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    let ext = clean.rsplit_once('.')?.1.to_ascii_lowercase();
    (DROP_KINDS.contains(&ext.as_str()) && clean.len() <= 200).then_some(clean)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A free name in `dir`: `name`, else "stem 2.ext", "stem 3.ext"…
fn free_name(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let mut p = dir.join(name);
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} {n}.{ext}"));
        n += 1;
    }
    p
}

#[cfg(target_os = "linux")]
fn free_bytes(dir: &std::path::Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let cpath = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(cpath.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let unit = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
    Some((st.f_bavail as u64).saturating_mul(unit))
}

#[cfg(not(target_os = "linux"))]
fn free_bytes(_dir: &std::path::Path) -> Option<u64> {
    None
}

fn inbox_bytes(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter(|e| !e.file_name().to_string_lossy().ends_with(".part"))
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0)
}

struct InflightGuard(u64);
impl Drop for InflightGuard {
    fn drop(&mut self) {
        DROP_INFLIGHT.fetch_sub(self.0, Ordering::AcqRel);
    }
}

/// Streams a drop's body into `inbox` (as a unique .part file, renamed when whole).
pub fn take_drop(req: &Request, body: &mut impl Read, inbox: &std::path::Path) -> Response {
    take_drop_with_limits(req, body, inbox, DROP_MIN_FREE, DROP_INBOX_MAX)
}

fn take_drop_with_limits(req: &Request, body: &mut impl Read, inbox: &std::path::Path, min_free: u64, inbox_max: u64) -> Response {
    if !req.may_change() {
        return Response::error(403, "not from the drop page");
    }
    let Some(name) = drop_name(&req.path) else { return Response::error(400, "not an audio file") };
    let len = req.content_length();
    if len == 0 || len > DROP_MAX {
        return Response::error(400, "empty or too big");
    }
    if std::fs::create_dir_all(inbox).is_err() {
        return Response::error(500, "no inbox");
    }
    let prev = DROP_INFLIGHT.fetch_add(len, Ordering::AcqRel);
    let _inflight = InflightGuard(len);
    let inflight_total = prev.saturating_add(len);
    if inbox_bytes(inbox).saturating_add(inflight_total) > inbox_max {
        return Response::error(507, "inbox is full");
    }
    if let Some(avail) = free_bytes(inbox) {
        if avail < inflight_total.saturating_add(min_free) {
            return Response::error(507, "not enough free space");
        }
    }
    let seq = DROP_SEQ.fetch_add(1, Ordering::Relaxed);
    let part = inbox.join(format!(".drop-{}-{seq}.part", std::process::id()));
    let res = (|| -> std::io::Result<u64> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
        let n = std::io::copy(&mut body.take(len), &mut f)?;
        f.sync_all()?;
        Ok(n)
    })();
    match res {
        Ok(n) if n == len => {
            let _lock = DROP_NAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let path = free_name(inbox, &name);
            match std::fs::rename(&part, &path) {
                Ok(()) => Response::json(&json!({ "ok": true, "name": path.file_name().map(|f| f.to_string_lossy().into_owned()) })),
                Err(_) => {
                    let _ = std::fs::remove_file(&part);
                    Response::error(500, "could not keep it")
                }
            }
        }
        _ => {
            let _ = std::fs::remove_file(&part);
            Response::error(500, "the upload broke off")
        }
    }
}

/// The files waiting in the inbox, for the drop page.
pub fn inbox_json(inbox: &std::path::Path) -> Value {
    let mut names: Vec<String> = std::fs::read_dir(inbox)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.ends_with(".part") && !n.starts_with('.')).collect())
        .unwrap_or_default();
    names.sort();
    json!({ "waiting": names })
}

fn write_response(mut w: impl Write, res: &Response) {
    let reason = match res.status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        507 => "Insufficient Storage",
        _ => "Error",
    };
    let _ = write!(w, "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", res.status, res.kind, res.body.len());
    let _ = w.write_all(&res.body);
}

/// The store as the page reads it.
pub fn store_json(st: &Store) -> Value {
    let plugins: Vec<Value> = st
        .entries
        .iter()
        .map(|e| {
            let state = match st.state(e) {
                State::Get => "get",
                State::Installed => "installed",
                State::Installing => "installing",
                State::Failed => "failed",
                State::Update => "update",
                State::Removing => "removing",
                State::Queued => "queued",
            };
            json!({
                "id": e.id, "name": e.name, "author": e.author, "kind": e.kind, "summary": e.summary,
                "version": e.version, "installed": st.installed.get(&e.id), "state": state,
                "error": st.failed.get(&e.id), "screenshot": e.screenshot, "tested": e.tested,
                "cpu": cpu_label(&e.cpu), "beta": e.beta, "downloads": e.downloads, "size": e.size,
                "updated": e.updated, "license": e.license,
            })
        })
        .collect();
    json!({ "loading": st.loading, "busy": st.busy.is_some(), "status": st.status, "updates": st.updates(), "plugins": plugins })
}

struct ConnGuard(Arc<AtomicUsize>);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_conn(active: &Arc<AtomicUsize>, max: usize) -> Option<ConnGuard> {
    let mut cur = active.load(Ordering::Acquire);
    while cur < max {
        match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(ConnGuard(active.clone())),
            Err(next) => cur = next,
        }
    }
    None
}

/// Serves on `port` until the process ends; `handle` answers each request (on its own thread,
/// bounded to `MAX_CONNECTIONS` concurrent clients).
/// With an `inbox`, `/drop` is the drop page and `PUT /drop/<name>` streams a file into it.
pub fn serve(port: u16, inbox: Option<std::path::PathBuf>, handle: impl Fn(Request) -> Response + Send + Sync + 'static) -> std::io::Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    let handle = Arc::new(handle);
    let inbox = Arc::new(inbox);
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let Some(guard) = try_acquire_conn(&active, MAX_CONNECTIONS) else {
                drop(conn);
                continue;
            };
            let (handle, inbox) = (handle.clone(), inbox.clone());
            let _ = std::thread::Builder::new().spawn(move || {
                let _guard = guard;
                answer(conn, &*handle, inbox.as_deref());
            });
        }
    });
    Ok(())
}

fn answer(conn: TcpStream, handle: &dyn Fn(Request) -> Response, inbox: Option<&std::path::Path>) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = conn.set_write_timeout(Some(Duration::from_secs(30)));
    let mut r = BufReader::new(&conn);
    let Some(mut req) = read_head(&mut r) else { return };
    let res = match (inbox, req.method.as_str(), req.path.as_str()) {
        (Some(dir), "PUT", p) if p.starts_with("/drop/") => take_drop(&req, &mut r, dir),
        (Some(_), "GET", "/drop" | "/drop/") => Response { status: 200, kind: "text/html; charset=utf-8", body: DROP_PAGE.as_bytes().to_vec() },
        (Some(dir), "GET", "/api/inbox") => Response::json(&inbox_json(dir)),
        _ => {
            let len = req.content_length().min(64 * 1024) as usize;
            let mut body = vec![0; len];
            if r.read_exact(&mut body).is_err() {
                return;
            }
            req.body = body;
            handle(req)
        }
    };
    write_response(&conn, &res);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::catalog::Entry;

    #[test]
    fn a_request_is_read_with_its_headers_and_body() {
        let raw = b"POST /api/install HTTP/1.1\r\nHost: 10.0.0.9:8790\r\nX-Live: 1\r\nContent-Length: 13\r\n\r\n{\"id\":\"6w6\"}\n";
        let r = read_request(&raw[..]).unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/api/install"));
        assert_eq!(r.id().as_deref(), Some("6w6"));
        assert!(r.may_change());
    }

    #[test]
    fn rejects_oversized_headers_and_malformed_requests_without_overreading() {
        // Request line longer than MAX_LINE is rejected without draining an infinite stream.
        let mut huge_line = BufReader::new(std::io::repeat(b'A'));
        assert!(read_head(&mut huge_line).is_none());

        // Header line longer than MAX_LINE is rejected.
        let mut long_hdr = b"GET / HTTP/1.1\r\nX-Big: ".to_vec();
        long_hdr.extend(vec![b'a'; MAX_LINE + 10]);
        long_hdr.extend_from_slice(b"\r\n\r\n");
        assert!(read_head(&mut BufReader::new(&long_hdr[..])).is_none());

        // Total headers exceeding MAX_HEAD (even with short lines) are rejected.
        let mut huge_head = b"GET / HTTP/1.1\r\n".to_vec();
        let line = format!("X-Pad: {}\r\n", "b".repeat(4000));
        for _ in 0..20 {
            huge_head.extend_from_slice(line.as_bytes());
        }
        huge_head.extend_from_slice(b"\r\n");
        assert!(read_head(&mut BufReader::new(&huge_head[..])).is_none());

        // Too many headers (> MAX_HEADERS) rejected.
        let mut many_hdrs = b"GET / HTTP/1.1\r\n".to_vec();
        for i in 0..=MAX_HEADERS {
            many_hdrs.extend_from_slice(format!("X-H{i}: 1\r\n").as_bytes());
        }
        many_hdrs.extend_from_slice(b"\r\n");
        assert!(read_head(&mut BufReader::new(&many_hdrs[..])).is_none());

        // Malformed requests: missing blank line, missing colon, empty header name, missing path.
        assert!(read_head(&mut BufReader::new(&b"GET / HTTP/1.1\r\nHost: x\r\n"[..])).is_none());
        assert!(read_head(&mut BufReader::new(&b"GET / HTTP/1.1\r\nBadHeader\r\n\r\n"[..])).is_none());
        assert!(read_head(&mut BufReader::new(&b"GET / HTTP/1.1\r\n: val\r\n\r\n"[..])).is_none());
        assert!(read_head(&mut BufReader::new(&b"GET\r\n\r\n"[..])).is_none());

        // Valid head leaves body bytes completely untouched in BufReader.
        let raw = b"PUT /drop/a.wav HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nHELLO";
        let mut br = BufReader::new(&raw[..]);
        let req = read_head(&mut br).unwrap();
        assert_eq!(req.content_length(), 5);
        let mut rest = Vec::new();
        br.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"HELLO");
    }

    #[test]
    fn connection_cap_rejects_excess_and_releases_on_drop() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            guards.push(try_acquire_conn(&active, MAX_CONNECTIONS).unwrap());
        }
        assert!(try_acquire_conn(&active, MAX_CONNECTIONS).is_none());
        guards.pop();
        assert!(try_acquire_conn(&active, MAX_CONNECTIONS).is_some());
        drop(guards);
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn only_the_page_itself_may_change_things() {
        let mut r = Request { method: "POST".into(), path: "/api/remove".into(), headers: vec![("host".into(), "mpc:8790".into())], body: vec![] };
        assert!(!r.may_change(), "no header: a plain form or link from elsewhere");
        r.headers.push((HEADER.into(), "1".into()));
        assert!(r.may_change());
        r.headers.push(("origin".into(), "https://evil.example".into()));
        assert!(!r.may_change(), "another site's script");
        r.headers.pop();
        r.headers.push(("origin".into(), "http://mpc:8790".into()));
        assert!(r.may_change());
    }

    #[test]
    fn store_page_has_no_inline_event_handlers_or_css_url_interpolation() {
        assert!(!PAGE.contains("onclick="), "store.html must not use inline onclick handlers");
        assert!(!PAGE.contains("background-image:url"), "store.html must not interpolate URLs into CSS");
    }

    #[test]
    fn the_page_reads_the_store_with_states() {
        let mut st = Store { entries: vec![Entry { id: "a".into(), name: "A".into(), version: "2".into(), cpu: "FAIL".into(), ..Default::default() }], ..Default::default() };
        st.installed.insert("a".into(), "1".into());
        let j = store_json(&st);
        assert_eq!(j["updates"], 1);
        assert_eq!(j["plugins"][0]["state"], "update");
        assert_eq!(j["plugins"][0]["installed"], "1");
        assert_eq!(j["plugins"][0]["cpu"], "High CPU");
    }

    #[test]
    fn a_drop_keeps_only_a_plain_audio_name() {
        assert_eq!(drop_name("/drop/amen%20break.wav").as_deref(), Some("amen break.wav"));
        assert_eq!(drop_name("/drop/..%2F..%2Fetc%2Fpasswd.wav").as_deref(), Some("passwd.wav"));
        assert_eq!(drop_name("/drop/song.MP3").as_deref(), Some("song.MP3"));
        assert_eq!(drop_name("/drop/notes.txt"), None);
        assert_eq!(drop_name("/drop/.wav"), None);
        assert_eq!(drop_name("/api/x.wav"), None);
    }

    #[test]
    fn a_drop_streams_into_the_inbox_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let req = |len: usize| Request {
            method: "PUT".into(),
            path: "/drop/hit.wav".into(),
            headers: vec![("x-live".into(), "1".into()), ("content-length".into(), len.to_string())],
            body: vec![],
        };
        let data = vec![7u8; 100_000];
        assert_eq!(take_drop(&req(data.len()), &mut &data[..], &dir).status, 200);
        assert_eq!(take_drop(&req(data.len()), &mut &data[..], &dir).status, 200);
        assert_eq!(std::fs::read(dir.join("hit.wav")).unwrap().len(), 100_000);
        assert!(dir.join("hit 2.wav").exists());
        // Cut short: nothing is kept.
        assert_eq!(take_drop(&req(200_000), &mut &data[..], &dir).status, 500);
        assert_eq!(inbox_json(&dir)["waiting"].as_array().unwrap().len(), 2);
        // Inbox cap enforced (507).
        assert_eq!(take_drop_with_limits(&req(data.len()), &mut &data[..], &dir, 0, 250_000).status, 507);
        // Free-space headroom enforced on Linux (507).
        #[cfg(target_os = "linux")]
        assert_eq!(take_drop_with_limits(&req(10), &mut &data[..10], &dir, u64::MAX / 2, DROP_INBOX_MAX).status, 507);
        // Not from the page: refused.
        let mut r = req(10);
        r.headers.remove(0);
        assert_eq!(take_drop(&r, &mut &data[..10], &dir).status, 403);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_same_stem_and_duplicate_drops_never_clobber_each_other() {
        let dir = std::env::temp_dir().join(format!("drop-conc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(6));
        let jobs: Vec<(&str, u8)> = vec![
            ("/drop/hit.wav", 1),
            ("/drop/hit.mp3", 2),
            ("/drop/hit.flac", 3),
            ("/drop/hit.wav", 4),
            ("/drop/hit.wav", 5),
            ("/drop/hit.mp3", 6),
        ];
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|(path, fill)| {
                let dir = dir.clone();
                let barrier = barrier.clone();
                let path = path.to_string();
                std::thread::spawn(move || {
                    let data = vec![fill; 64 * 1024];
                    let req = Request {
                        method: "PUT".into(),
                        path,
                        headers: vec![("x-live".into(), "1".into()), ("content-length".into(), data.len().to_string())],
                        body: vec![],
                    };
                    barrier.wait();
                    let res = take_drop(&req, &mut &data[..], &dir);
                    assert_eq!(res.status, 200);
                    let v: Value = serde_json::from_slice(&res.body).unwrap();
                    (v["name"].as_str().unwrap().to_string(), fill)
                })
            })
            .collect();
        let mut seen_names = std::collections::HashSet::new();
        for h in handles {
            let (name, fill) = h.join().unwrap();
            assert!(seen_names.insert(name.clone()), "duplicate filename assigned: {name}");
            let bytes = std::fs::read(dir.join(&name)).unwrap();
            assert_eq!(bytes.len(), 64 * 1024);
            assert!(bytes.iter().all(|&b| b == fill), "file {name} was clobbered");
        }
        // No leftover .part files.
        let entries: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(entries.len(), 6);
        assert!(entries.iter().all(|n| !n.ends_with(".part")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_drop_page_and_a_put_over_a_real_socket() {
        let dir = std::env::temp_dir().join(format!("drop-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let port = 38_000 + (std::process::id() % 1000) as u16;
        serve(port, Some(dir.clone()), |_| Response::error(404, "store")).unwrap();
        let ask = |raw: &[u8]| {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            c.write_all(raw).unwrap();
            let mut out = String::new();
            let _ = c.read_to_string(&mut out);
            out
        };
        assert!(ask(b"GET /drop HTTP/1.1\r\nHost: x\r\n\r\n").contains("Drop samples"));
        let body = vec![1u8; 300_000];
        let mut put = format!("PUT /drop/big%20loop.wav HTTP/1.1\r\nHost: x\r\nX-Live: 1\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        put.extend_from_slice(&body);
        assert!(ask(&put).starts_with("HTTP/1.1 200"));
        assert_eq!(std::fs::metadata(dir.join("big loop.wav")).unwrap().len(), 300_000);
        assert!(ask(b"GET /api/inbox HTTP/1.1\r\nHost: x\r\n\r\n").contains("big loop.wav"));
        assert!(ask(b"GET /api/state HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 404"), "the rest goes to the store");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
