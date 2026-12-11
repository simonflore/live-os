// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The feed: `update.json`, made and signed by the release workflow next to the package.
//!
//! ```json
//! {"format": 1, "version": "0.2.0", "file": "live-os-0.2.0-aarch64.tar.gz",
//!  "url": "https://github.com/.../releases/download/v0.2.0/live-os-0.2.0-aarch64.tar.gz",
//!  "sha256": "…", "size": 41234567, "notes": "What changed, a few lines."}
//! ```
//!
//! The signature covers all of it, so the version, the package's checksum and its size are as
//! trustworthy as the key: a mirror or a network in between can only withhold an update, not
//! change one or offer an old one as new.

use serde::{Deserialize, Serialize};

/// The feed formats this build reads.
pub const FORMAT: u32 = 1;
/// Largest feed read.
pub const MAX_FEED: u64 = 64 * 1024;
/// Largest package downloaded (0.1.0 was about 20 MB).
pub const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
/// Release notes shown at most.
pub const MAX_NOTES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub version: String,
    pub file: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes: String,
}

impl Manifest {
    /// A manifest this build can act on: a release version, an https package whose file name
    /// is a plain name, a sha256, a sane size.
    pub fn check(mut self) -> Result<Manifest, String> {
        if self.format != FORMAT {
            return Err(format!("the feed is format {}; this version reads {FORMAT}. Update by hand once (docs/INSTALL.md).", self.format));
        }
        if crate::version::parse(&self.version).is_none() {
            return Err(format!("the feed's version {:?} is not a release", self.version));
        }
        let plain = !self.file.is_empty() && !self.file.starts_with('.') && self.file.ends_with(".tar.gz") && self.file.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b));
        if !plain {
            return Err(format!("the feed's file name {:?} is not a package name", self.file));
        }
        if !self.url.starts_with("https://") {
            return Err("the feed's package is not on https".into());
        }
        self.sha256 = self.sha256.to_ascii_lowercase();
        if crate::sig::unhex::<32>(&self.sha256).is_none() {
            return Err("the feed's sha256 is not one".into());
        }
        if self.size == 0 || self.size > MAX_PACKAGE {
            return Err(format!("the feed's package size {} is out of range", self.size));
        }
        if self.notes.len() > MAX_NOTES {
            let mut cut = MAX_NOTES;
            while !self.notes.is_char_boundary(cut) {
                cut -= 1;
            }
            self.notes.truncate(cut);
        }
        Ok(self)
    }
}

/// The manifest in `body`, once `signature` proves `public_key` signed exactly these bytes.
pub fn verified(body: &[u8], signature: &[u8], public_key: &[u8; 32]) -> Result<Manifest, String> {
    let signature = std::str::from_utf8(signature).map_err(|_| "the feed's signature is not text".to_string())?;
    crate::sig::verify(public_key, body, signature)?;
    let m: Manifest = serde_json::from_slice(body).map_err(|e| format!("the feed does not read: {e}"))?;
    m.check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sig;

    const SEED: [u8; 32] = [3; 32];

    pub fn body(version: &str) -> String {
        format!(r#"{{"format":1,"version":"{version}","file":"live-os-{version}-aarch64.tar.gz","url":"https://example.org/live-os-{version}-aarch64.tar.gz","sha256":"{}","size":100,"notes":"Faster song changes."}}"#, "AB".repeat(32))
    }

    fn key() -> [u8; 32] {
        sig::unhex(&sig::public_key(&SEED)).unwrap()
    }

    #[test]
    fn a_signed_feed_reads() {
        let b = body("0.2.0");
        let m = verified(b.as_bytes(), sig::sign(&SEED, b.as_bytes()).as_bytes(), &key()).unwrap();
        assert_eq!((m.version.as_str(), m.file.as_str(), m.size, m.notes.as_str()), ("0.2.0", "live-os-0.2.0-aarch64.tar.gz", 100, "Faster song changes."));
        assert_eq!(m.sha256, "ab".repeat(32), "kept lower case");
    }

    #[test]
    fn an_unsigned_or_changed_feed_is_refused_before_it_is_read() {
        let b = body("0.2.0");
        let s = sig::sign(&SEED, b.as_bytes());
        let changed = b.replace("0.2.0", "9.9.9");
        assert!(verified(changed.as_bytes(), s.as_bytes(), &key()).unwrap_err().contains("does not match"));
        assert!(verified(b"not json", sig::sign(&SEED, b"not json").as_bytes(), &key()).unwrap_err().contains("does not read"));
        assert!(verified(b.as_bytes(), b"", &key()).is_err());
    }

    #[test]
    fn a_signed_feed_must_still_make_sense() {
        let cases = [
            (body("0.2.0").replace("\"format\":1", "\"format\":2"), "format 2"),
            (body("0.2.0-rc1"), "not a release"),
            (body("0.2.0").replace("live-os-0.2.0-aarch64.tar.gz\",\"url", "../x.tar.gz\",\"url"), "not a package name"),
            (body("0.2.0").replace("https://", "http://"), "https"),
            (body("0.2.0").replace(&"AB".repeat(32), "abc"), "sha256"),
            (body("0.2.0").replace("\"size\":100", "\"size\":0"), "size"),
        ];
        for (b, why) in cases {
            let e = verified(b.as_bytes(), sig::sign(&SEED, b.as_bytes()).as_bytes(), &key()).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
    }

    #[test]
    fn long_notes_are_cut_on_a_character() {
        let b = body("0.2.0").replace("Faster song changes.", &"é".repeat(MAX_NOTES));
        let m = verified(b.as_bytes(), sig::sign(&SEED, b.as_bytes()).as_bytes(), &key()).unwrap();
        assert!(m.notes.len() <= MAX_NOTES && m.notes.chars().all(|c| c == 'é'));
    }
}
