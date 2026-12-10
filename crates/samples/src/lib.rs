// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sample library behind the Samples, Chop and Clean screens (`docs/samples.md`).
//!
//! Everything here is hardware-free and runs off the audio thread: importing a file (decode,
//! resample to the engine's rate, store), the sample's description (`sample.json`: slices and clean
//! settings), the analysis Chop uses (transients, tempo, zero crossings) and rendering a slice with
//! its clean settings into the buffer the engine plays. Ours: the stored audio is never changed by
//! Chop or Clean; slices are markers and clean settings are applied when a slice is rendered.

pub mod audio;
pub mod chop;
pub mod clean;
pub mod decode;
pub mod library;
pub mod media;
pub mod meta;
pub mod tempo;
pub mod wav;

pub use audio::Audio;
pub use library::Library;
pub use meta::{Clean, Sample, Slice};

/// The engine's rate: every sample in the library is stored at it.
pub const RATE: u32 = 44100;
