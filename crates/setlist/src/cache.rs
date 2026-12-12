// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The set cached on the device, so a gig works offline. Writes are atomic: power loss leaves the old
//! file or the new one, never half of one.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{Set, FORMAT};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Where the set is cached on the MPC.
pub const DEVICE_CACHE: &str = "/storage/mpc-live-os/setlist.json";

/// Writes `bytes` to `path` whole: a temp file in the same directory, fsync, rename over the old file,
/// fsync the directory. Creates missing parent directories.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let mut tmp_name = name.to_os_string();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    tmp_name.push(format!(".tmp{}-{seq}", std::process::id()));
    let tmp = dir.join(tmp_name);
    let result = (|| {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        // make the rename itself durable (not every filesystem lets a directory be synced: best effort)
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[derive(Debug)]
pub enum CacheError {
    /// No cached set yet.
    Missing,
    Io(io::Error),
    /// The file is not a set (cut short or corrupt).
    Corrupt(String),
    /// Written by a newer build (format number).
    Format(u32),
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CacheError::Missing => write!(f, "no cached setlist"),
            CacheError::Io(e) => write!(f, "cached setlist: {e}"),
            CacheError::Corrupt(e) => write!(f, "cached setlist is damaged: {e}"),
            CacheError::Format(n) => write!(f, "cached setlist has format {n}; this build reads up to {FORMAT}"),
        }
    }
}

impl std::error::Error for CacheError {}

/// The cached set at `path`, with the previous good copy at `path.bak` (as rigd keeps setlist.json.bak).
#[derive(Debug, Clone)]
pub struct Cache {
    path: PathBuf,
}

impl Cache {
    pub fn new(path: impl Into<PathBuf>) -> Cache {
        Cache { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn bak(&self) -> PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(".bak");
        PathBuf::from(p)
    }

    /// Writes the set. The copy it replaces, when readable as a set, becomes the .bak.
    pub fn save(&self, set: &Set) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(set).map_err(io::Error::other)?;
        if let Ok(old) = fs::read(&self.path) {
            if read_set(&old).is_ok() {
                write_atomic(&self.bak(), &old)?;
            }
        }
        write_atomic(&self.path, &text)
    }

    /// The cached set; when the file is damaged, the .bak.
    pub fn load(&self) -> Result<Set, CacheError> {
        let main = match fs::read(&self.path) {
            Ok(b) => read_set(&b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(CacheError::Missing),
            Err(e) => Err(CacheError::Io(e)),
        };
        match main {
            Ok(s) => Ok(s),
            Err(e @ CacheError::Format(_)) => Err(e),
            Err(e) => match fs::read(self.bak()) {
                Ok(b) => read_set(&b).map_err(|_| e),
                Err(_) => Err(e),
            },
        }
    }
}

fn read_set(bytes: &[u8]) -> Result<Set, CacheError> {
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| CacheError::Corrupt(e.to_string()))?;
    let format = v.get("format").and_then(serde_json::Value::as_u64).unwrap_or(0) as u32;
    if format > FORMAT {
        return Err(CacheError::Format(format));
    }
    serde_json::from_value(v).map_err(|e| CacheError::Corrupt(e.to_string()))
}
