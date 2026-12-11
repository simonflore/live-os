// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Where a set comes from. The app knows only this trait: a plain file on the device (`FileSource`), or a
//! service run as an extension (docs/EXTENSIONS.md). `sync` adds the offline rule every source shares.

use std::error::Error;
use std::fmt;

use crate::cache::Cache;
use crate::date::now_utc;
use crate::model::Set;

/// The error a source gives back. Its text is shown on screen, so it must not carry keys or tokens.
pub type SourceError = Box<dyn Error + Send + Sync>;

/// A place sets are read from, read-only.
pub trait Source {
    /// A short name for messages ("file", "my service").
    fn name(&self) -> &str;

    /// Picks a set and reads it whole. `wanted` is an id or part of a name, as the source understands it.
    /// `current` is the cached set, so a source can keep it while it is still current (a gig past midnight
    /// keeps its setlist). `today` is "YYYY-MM-DD".
    fn fetch(&self, wanted: Option<&str>, current: Option<&Set>, today: &str) -> Result<Set, SourceError>;
}

impl<S: Source + ?Sized> Source for &S {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn fetch(&self, wanted: Option<&str>, current: Option<&Set>, today: &str) -> Result<Set, SourceError> {
        (**self).fetch(wanted, current, today)
    }
}

impl<S: Source + ?Sized> Source for Box<S> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn fetch(&self, wanted: Option<&str>, current: Option<&Set>, today: &str) -> Result<Set, SourceError> {
        (**self).fetch(wanted, current, today)
    }
}

#[derive(Debug)]
pub enum SyncError {
    Fetch(SourceError),
    /// Fetched, but the cache could not be written.
    Write(std::io::Error),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Fetch(e) => write!(f, "{e}"),
            SyncError::Write(e) => write!(f, "cannot write the cached setlist: {e}"),
        }
    }
}

impl std::error::Error for SyncError {}

/// What a sync left the device with.
#[derive(Debug)]
pub struct SyncOutcome {
    /// The set to play: the fresh one, else the cached last good copy, else none.
    pub set: Option<Set>,
    /// The set came from the source just now.
    pub fresh: bool,
    pub error: Option<SyncError>,
}

/// Reads a set from the source and caches it. When anything fails the cache is left as it was and its copy
/// is returned, so a gig works offline (rigd's gm_sync rule). `today` is "YYYY-MM-DD".
pub fn sync<S: Source + ?Sized>(source: &S, cache: &Cache, wanted: Option<&str>, today: &str) -> SyncOutcome {
    let cached = cache.load().ok();
    match source.fetch(wanted, cached.as_ref(), today) {
        Ok(mut set) => {
            set.synced_at = Some(now_utc());
            // The songs added on the MPC during the gig stay (`extras`).
            crate::extras::apply_beside(cache, &mut set);
            let error = cache.save(&set).err().map(SyncError::Write);
            SyncOutcome { set: Some(set), fresh: true, error }
        }
        Err(e) => SyncOutcome { set: cached, fresh: false, error: Some(SyncError::Fetch(e)) },
    }
}
