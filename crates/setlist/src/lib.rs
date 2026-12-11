// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Set: the setlist for a gig, read-only and cached on the device so the gig works offline
//! (docs/DIRECTION.md, "Model"). The app sees only the model and the `Source` trait; where a set comes from
//! is a source: a plain file here (`FileSource`), or an extension's command (`CommandSource`).
//!
//! - `model`: Set, Song, Step, Note and the medley rule.
//! - `source`: the `Source` trait and `sync` with the offline fallback.
//! - `file`: a set from a hand-written text file or a JSON copy of a set.
//! - `extension`: extensions on the drive and the command contract they speak.
//! - `library`: setlists, song groups and songs to choose from, for a source that has them.
//! - `cache`: atomic writes and offline loads.
//! - `local`: sets kept on the MPC itself, for a player without a setlist app; export and import on a drive.
//! - `extras`: songs added on the MPC during the gig (a Jam, a song played next), kept across syncs.

mod cache;
mod date;
mod extension;
mod extras;
mod file;
mod library;
mod local;
mod model;
mod position;
mod source;

pub use cache::{write_atomic, Cache, CacheError, DEVICE_CACHE};
pub use date::{date_of, day_before, now_utc, today_local, today_utc};
pub use extension::{discover, find_extension, CommandError, CommandSource, Extension, Manifest, API, EXTENSIONS_DIR, TIMEOUT};
pub use extras::{add_extra, apply_beside, Extra, Extras, EXTRAS_FILE, EXTRA_PREFIX, JAM_PREFIX, ON_THE_FLY_ID};
pub use file::{parse_text, write_text, FileError, FileSource};
pub use local::{Local, ALL_SONGS, DRIVE_DIR, SETS_DIR};
pub use library::{filing_letter, filing_name, Item, Library, Shelf, WANT_UPCOMING};
pub use model::{
    EndRule, Entry, GroupKind, GroupRef, Meter, Note, NoteKind, Program, Set, Song, Step, Wire, FORMAT,
};
pub use position::Position;
pub use source::{sync, Source, SourceError, SyncError, SyncOutcome};
