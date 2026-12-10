// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The shared-memory slot between the engine's audio thread and one plugin host process.
//!
//! The engine posts job `k` (the MIDI for one block) and collects its audio one period later,
//! so the host has a whole period to render. Two job slots alternate (`k % 2`); a FIFO wakes
//! the host. The engine side never blocks and never allocates.

pub mod ctl;
pub mod proto;
pub mod region;
pub mod spec;
pub mod wake;

pub use proto::{Collected, EngineSide, HostSide};
pub use region::{HostState, Region, SlotShared};
pub use wake::Wake;

/// Identifies one plugin instance slot in the engine.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SlotId(pub u32);
