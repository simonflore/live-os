// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the manager tells a host process to load; written as JSON by the manager, read by `vsthost`.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use vst2::PluginState;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSpec {
    /// A plugin library or a plugin folder (resolved with `vst2::resolve::library_path`).
    pub plugin: PathBuf,
    /// Saved sound applied at load.
    pub state: PluginState,
    /// Frames per job.
    pub block: u32,
    /// Real-time setup for the host's audio thread, applied after the plugin has loaded.
    /// `None` (and any older spec without the field) leaves the host at normal priority.
    #[serde(default)]
    pub rt: Option<RtSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RtSpec {
    /// CPU to pin the audio thread to; `None` leaves it unpinned.
    pub cpu: Option<usize>,
    /// SCHED_FIFO priority.
    pub prio: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip() {
        let s = HostSpec {
            plugin: "/p/x.so".into(),
            state: PluginState { program: 2, chunk: Some(vec![1, 2]), params: vec![(0, 0.5)] },
            block: 128,
            rt: None,
        };
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<HostSpec>(&j).unwrap(), s);
    }

    #[test]
    fn rt_round_trips_and_defaults_to_none() {
        let s = HostSpec {
            plugin: "/p/x.so".into(),
            state: PluginState { program: 0, chunk: None, params: vec![] },
            block: 64,
            rt: Some(RtSpec { cpu: Some(5), prio: 75 }),
        };
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<HostSpec>(&j).unwrap(), s);
        let old = r#"{"plugin":"/p/x.so","state":{"program":0,"chunk":null,"params":[]},"block":64}"#;
        assert_eq!(serde_json::from_str::<HostSpec>(old).unwrap().rt, None);
    }
}
