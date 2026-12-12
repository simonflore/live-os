// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The two network calls: a small file into memory, and the package to disk with its sha256
//! checked on the way. Plain GETs: the unit sends nothing about itself but the request.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::feed::Manifest;

const MAX_REDIRECTS: usize = 8;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .redirects(0)
        .user_agent(&format!("live-os/{}", env!("CARGO_PKG_VERSION")))
        .build()
}

fn resolve_redirect(base: &str, location: &str, require_https: bool) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("the update server sent an empty redirect".into());
    }
    let next = if loc.starts_with("https://") || loc.starts_with("http://") {
        loc.to_string()
    } else if loc.starts_with("//") {
        let scheme = base.split_once("://").map(|(s, _)| s).ok_or("invalid redirect base URL")?;
        format!("{scheme}:{loc}")
    } else if loc.contains("://") {
        return Err("the update server redirected to an unsupported scheme".into());
    } else if loc.starts_with('/') {
        let (scheme, rest) = base.split_once("://").ok_or("invalid redirect base URL")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        format!("{scheme}://{authority}{loc}")
    } else {
        let (scheme, rest) = base.split_once("://").ok_or("invalid redirect base URL")?;
        let rest_path = rest.split(['?', '#']).next().unwrap_or(rest);
        let prefix = match rest_path.rfind('/') {
            Some(pos) => &rest_path[..=pos],
            None => "",
        };
        if prefix.is_empty() {
            format!("{scheme}://{rest_path}/{loc}")
        } else {
            format!("{scheme}://{prefix}{loc}")
        }
    };
    if require_https && !next.starts_with("https://") {
        return Err("refused insecure redirect from https to non-https".into());
    }
    if !next.starts_with("https://") && !next.starts_with("http://") {
        return Err("the update server redirected to an unsupported scheme".into());
    }
    Ok(next)
}

fn call(url: &str) -> Result<ureq::Response, String> {
    let agent = agent();
    let require_https = url.starts_with("https://");
    let mut cur = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let resp = agent.get(&cur).call().map_err(|e| match e {
            ureq::Error::Status(404, _) => "no update feed published yet".to_string(),
            ureq::Error::Status(code, _) => format!("the update server answered {code}"),
            ureq::Error::Transport(t) => format!("no connection ({})", t.kind()),
        })?;
        if matches!(resp.status(), 301 | 302 | 303 | 307 | 308) {
            let loc = resp.header("location").ok_or_else(|| format!("the update server answered {}", resp.status()))?;
            cur = resolve_redirect(&cur, loc, require_https)?;
            continue;
        }
        return Ok(resp);
    }
    Err("too many redirects from the update server".into())
}

/// The counter's URL for one check: the version and the random unit id, nothing else.
pub fn ping_url(base: &str, version: &str, id: &str) -> String {
    let v: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || ".-+".contains(*c)).take(40).collect();
    let id: String = id.chars().filter(char::is_ascii_hexdigit).take(32).collect();
    format!("{base}{}v={v}&u={id}", if base.contains('?') { '&' } else { '?' })
}

/// Counts one check: a GET with a short timeout, whatever comes back ignored. A counter that is
/// down never holds up or stops the check.
pub fn ping(url: &str) {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .redirects(0)
        .user_agent(&format!("live-os/{}", env!("CARGO_PKG_VERSION")))
        .build();
    let _ = agent.get(url).call();
}

/// At most `max` bytes from `url`.
pub fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    call(url)?.into_reader().take(max + 1).read_to_end(&mut body).map_err(|e| format!("the download broke off ({e})"))?;
    if body.len() as u64 > max {
        return Err("the update feed is too large".into());
    }
    Ok(body)
}

/// Downloads the manifest's package to `dest`. Ok only with exactly its size and sha256; anything
/// else leaves no file behind.
pub fn download(m: &Manifest, dest: &Path, progress: &mut dyn FnMut(u8)) -> Result<(), String> {
    let reader = call(&m.url)?.into_reader();
    save(reader, m, dest, progress)
}

/// The part of `download` after the connection: hashes while writing, then checks.
pub fn save(mut reader: impl Read, m: &Manifest, dest: &Path, progress: &mut dyn FnMut(u8)) -> Result<(), String> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("no room for the download ({e})"))?;
    }
    let part = dest.with_extension("part");
    let result = (|| {
        let mut out = std::fs::File::create(&part).map_err(|e| format!("cannot write the download ({e})"))?;
        let mut hash = Sha256::new();
        let (mut got, mut shown) = (0u64, 0u8);
        let mut buf = vec![0u8; 64 * 1024];
        progress(0);
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("the download broke off ({e})"))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > m.size {
                return Err("the package is larger than the feed says".to_string());
            }
            hash.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| format!("cannot write the download ({e})"))?;
            if m.size > 0 {
                let pct = (got.saturating_mul(100) / m.size) as u8;
                if pct != shown {
                    shown = pct;
                    progress(pct);
                }
            }
        }
        if got != m.size {
            return Err(format!("the download stopped at {got} of {} bytes", m.size));
        }
        if crate::sig::hex(&hash.finalize()) != m.sha256 {
            return Err("the package does not match the signed feed: not installing it".into());
        }
        out.sync_all().map_err(|e| format!("cannot write the download ({e})"))?;
        std::fs::rename(&part, dest).map_err(|e| format!("cannot keep the download ({e})"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(data: &[u8]) -> Manifest {
        Manifest { format: 1, version: "0.2.0".into(), file: "p.tar.gz".into(), url: "https://x/p.tar.gz".into(), sha256: crate::sig::hex(&Sha256::digest(data)), size: data.len() as u64, notes: String::new() }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("update-net-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_ping_carries_only_the_version_and_the_id() {
        assert_eq!(ping_url("https://c.example/ping", "0.2.0", "ab12"), "https://c.example/ping?v=0.2.0&u=ab12");
        assert_eq!(ping_url("https://c.example/p?k=1", "0.2.0&x=y", "zz;ab"), "https://c.example/p?k=1&v=0.2.0xy&u=ab");
    }

    #[test]
    fn a_whole_matching_download_is_kept_with_its_progress() {
        let data = vec![5u8; 300_000];
        let dest = dir("ok").join("p.tar.gz");
        let mut seen = Vec::new();
        save(&data[..], &manifest(&data), &dest, &mut |p| seen.push(p)).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert_eq!((seen.first(), seen.last()), (Some(&0), Some(&100)));
        assert!(seen.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_short_long_or_changed_download_leaves_nothing() {
        let data = vec![5u8; 1000];
        let m = manifest(&data);
        let dest = dir("bad").join("p.tar.gz");
        let mut changed = data.clone();
        changed[10] = 6;
        let long = [&data[..], b"x"].concat();
        for (bytes, why) in [(&data[..500], "stopped at 500"), (&long[..], "larger"), (&changed[..], "does not match")] {
            let e = save(bytes, &m, &dest, &mut |_| {}).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
            assert!(!dest.exists() && !dest.with_extension("part").exists());
        }
    }

    #[test]
    fn zero_size_manifest_does_not_divide_by_zero() {
        let m = manifest(&[]);
        let dest = dir("zero").join("p.tar.gz");
        save(&[][..], &m, &dest, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"");
        let err = save(&b"x"[..], &m, &dest, &mut |_| {}).unwrap_err();
        assert!(err.contains("larger"), "{err}");
    }

    #[test]
    fn redirects_refuse_https_to_http_downgrade_and_allow_safe_targets() {
        assert!(resolve_redirect("https://a.example/feed", "http://a.example/feed", true).unwrap_err().contains("insecure"));
        assert!(resolve_redirect("https://a.example/feed", "ftp://a.example/feed", true).is_err());
        assert_eq!(resolve_redirect("https://a.example/feed", "https://cdn.example/pkg", true).unwrap(), "https://cdn.example/pkg");
        assert_eq!(resolve_redirect("https://a.example/dir/feed", "/v2/pkg", true).unwrap(), "https://a.example/v2/pkg");
        assert_eq!(resolve_redirect("https://a.example/dir/feed", "//cdn.example/pkg", true).unwrap(), "https://cdn.example/pkg");
        assert_eq!(resolve_redirect("https://a.example/dir/feed", "pkg.tar.gz", true).unwrap(), "https://a.example/dir/pkg.tar.gz");
        // Local HTTP test servers stay supported when the initial URL is http://.
        assert_eq!(resolve_redirect("http://127.0.0.1:8080/a", "/b", false).unwrap(), "http://127.0.0.1:8080/b");
    }

    #[test]
    fn local_http_redirect_works_end_to_end() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                if i == 0 {
                    let _ = write!(stream, "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\n\r\n");
                } else {
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
                }
            }
        });
        let body = get(&format!("http://{addr}/start"), 64).unwrap();
        assert_eq!(body, b"hello");
        server.join().unwrap();
    }
}
