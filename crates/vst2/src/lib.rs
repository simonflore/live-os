// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A minimal VST 2.4 host that behaves like the MPC's (see the SDK's `docs/host-contract.md`).
pub mod abi;
pub mod host;
pub mod idle;
mod plugin;
pub mod resolve;
pub mod testing;

pub use plugin::{Ctl, Plugin, PluginInfo};
use serde::{Deserialize, Serialize};

use std::fmt;

/// Saved sound of one plugin instance, applied at contract item 6.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PluginState {
    pub program: i32,
    pub chunk: Option<Vec<u8>>,
    pub params: Vec<(i32, f32)>,
}

#[derive(Debug)]
pub enum PluginError {
    NotFound,
    NotALibrary(String),
    NoEntryPoint,
    BadMagic,
    NullEffect,
    NoLibraryInFolder,
    AmbiguousFolder(Vec<std::path::PathBuf>),
    InvalidConfig(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::NotFound => write!(f, "plugin file not found"),
            PluginError::NotALibrary(e) => write!(f, "not a loadable library: {e}"),
            PluginError::NoEntryPoint => write!(f, "library has no VSTPluginMain"),
            PluginError::BadMagic => write!(f, "VSTPluginMain returned an effect with a bad magic or non-zero resvd2"),
            PluginError::NullEffect => write!(f, "VSTPluginMain returned a null effect or a null object"),
            PluginError::NoLibraryInFolder => write!(f, "no .so or .dylib in the plugin folder"),
            PluginError::AmbiguousFolder(v) => write!(f, "more than one library in the plugin folder: {v:?}"),
            PluginError::InvalidConfig(e) => write!(f, "invalid plugin configuration: {e}"),
        }
    }
}

impl std::error::Error for PluginError {}

/// One MIDI message for the next process call, `delta_frames` into the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct MidiEvent {
    pub delta_frames: i32,
    pub data: [u8; 3],
}

/// Events beyond this many per process call are dropped.
pub const MAX_EVENTS: usize = 256;
