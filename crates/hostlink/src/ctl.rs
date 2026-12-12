// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The control line to one plugin host: what the sound editor asks a running instance (names,
//! values, programs, its whole state) and the edits it makes. JSON, one request and one answer
//! per line, over a Unix socket next to the slot's region (`slot-3.shm` -> `slot-3.ctl`).
//!
//! The host runs every request on a control thread beside its audio thread, as a DAW calls a
//! plugin from its editor while it plays (`vst2::Ctl`), so a slow request (a program with
//! samples to load, a panel query) never makes the host miss a block. Only the tempo is handed
//! to the audio thread. A state or program load fades the instance out and back in around it.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vst2::PluginState;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Req {
    Info,
    /// Parameters `first..first + count` (clamped to what the plugin has).
    Params { first: i32, count: i32 },
    Programs,
    SetProgram { index: i32 },
    SetParam { index: i32, value: f32 },
    /// Moves a parameter by `delta`, clamped to 0..=1, and answers with its new value.
    Nudge { index: i32, delta: f32 },
    GetState,
    SetState { state: PluginState },
    /// The tempo the plugin is told (its delays, LFOs and arpeggiators sync to it), BPM.
    Tempo { bpm: f64 },
    /// A vendor query (the native device panel interface, docs/EXTENSIONS.md): a JSON question, answered by `Answer`.
    Query { q: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub index: i32,
    pub name: String,
    pub value: f32,
    pub display: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "re", rename_all = "snake_case")]
pub enum Resp {
    Info { name: String, num_params: i32, num_programs: i32, program: i32, program_name: String },
    Params { params: Vec<Param> },
    Programs { names: Vec<String> },
    Param { param: Param },
    State { state: PluginState },
    Ok,
    /// A vendor query's JSON answer.
    Answer { json: String },
    Error { message: String },
}

/// The control socket of a slot region.
pub fn path_for(region: &Path) -> PathBuf {
    region.with_extension("ctl")
}

/// One request, one answer. Errors are I/O or a malformed answer; the host's own refusals come
/// back as `Resp::Error`.
pub fn call(socket: &Path, req: &Req, timeout: Duration) -> std::io::Result<Resp> {
    let mut s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    let mut line = serde_json::to_string(req).map_err(std::io::Error::other)?;
    line.push('\n');
    s.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer)?;
    serde_json::from_str(answer.trim()).map_err(std::io::Error::other)
}

/// Runs one request against a plugin, on the calling thread (tests and tools).
pub fn serve(p: &mut vst2::Plugin, req: Req) -> Resp {
    match req {
        Req::Tempo { bpm } => {
            p.set_tempo(bpm);
            Resp::Ok
        }
        req => serve_ctl(&p.ctl(), req),
    }
}

/// Whether a request changes the whole sound at once (a state or program load): the host fades
/// the instance out before it and back in after it.
pub fn loads_a_sound(req: &Req) -> bool {
    matches!(req, Req::SetState { .. } | Req::SetProgram { .. })
}

/// Runs one request through a control handle, from a thread other than the audio thread. The
/// tempo is the audio thread's (it lives in the host's time info): it is refused here.
pub fn serve_ctl(p: &vst2::Ctl, req: Req) -> Resp {
    let param = |p: &vst2::Ctl, i: i32| Param {
        index: i,
        name: p.param_name(i),
        value: p.get_parameter(i),
        display: p.param_display(i),
        label: p.param_label(i),
    };
    let n = p.info().num_params.max(0);
    match req {
        Req::Info => Resp::Info {
            name: p.name(),
            num_params: n,
            num_programs: p.info().num_programs.max(0),
            program: p.program(),
            program_name: p.program_name(),
        },
        Req::Params { first, count } => {
            let (a, b) = (first.clamp(0, n), first.saturating_add(count.max(0)).clamp(0, n));
            Resp::Params { params: (a..b).map(|i| param(p, i)).collect() }
        }
        Req::Programs => Resp::Programs { names: p.program_names() },
        Req::SetProgram { index } if (0..p.info().num_programs).contains(&index) => {
            p.set_program(index);
            Resp::Ok
        }
        Req::SetParam { index, value } if (0..n).contains(&index) => {
            if value.is_finite() {
                p.set_parameter(index, value.clamp(0.0, 1.0));
            }
            Resp::Param { param: param(p, index) }
        }
        Req::Nudge { index, delta } if (0..n).contains(&index) => {
            if delta.is_finite() {
                let v = (p.get_parameter(index) + delta).clamp(0.0, 1.0);
                p.set_parameter(index, v);
            }
            Resp::Param { param: param(p, index) }
        }
        Req::GetState => Resp::State { state: p.state() },
        Req::SetState { state } => {
            p.apply(&state);
            Resp::Ok
        }
        Req::Tempo { .. } => Resp::Error { message: "the tempo goes to the audio thread".into() },
        Req::Query { q } => match p.query(&q) {
            Some(json) => Resp::Answer { json },
            None => Resp::Error { message: "the plugin answers no queries".into() },
        },
        Req::SetProgram { .. } => Resp::Error { message: "no such program".into() },
        Req::SetParam { .. } | Req::Nudge { .. } => Resp::Error { message: "no such parameter".into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_answers_are_json_lines() {
        let r = Req::Nudge { index: 3, delta: -0.01 };
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(j, r#"{"op":"nudge","index":3,"delta":-0.01}"#);
        assert_eq!(serde_json::from_str::<Req>(&j).unwrap(), r);
        let a = Resp::Programs { names: vec!["Init".into()] };
        assert_eq!(serde_json::from_str::<Resp>(&serde_json::to_string(&a).unwrap()).unwrap(), a);
    }

    #[test]
    fn serve_reads_and_edits_a_plugin() {
        let mut p = vst2::Plugin::load(&vst2::testing::testplug_path()).unwrap();
        p.open_like_mpc(44100.0, 128, None).unwrap();
        match serve(&mut p, Req::Info) {
            Resp::Info { name, num_params, num_programs, .. } => assert_eq!((name.as_str(), num_params, num_programs), ("TestPlug", 2, 2)),
            r => panic!("{r:?}"),
        }
        assert_eq!(serve(&mut p, Req::SetParam { index: 1, value: 0.5 }), Resp::Param {
            param: Param { index: 1, name: "Tone".into(), value: 0.5, display: "50".into(), label: "%".into() }
        });
        match serve(&mut p, Req::Nudge { index: 1, delta: 0.75 }) {
            Resp::Param { param } => assert_eq!(param.value, 1.0, "clamped"),
            r => panic!("{r:?}"),
        }
        match serve(&mut p, Req::Params { first: 1, count: 10 }) {
            Resp::Params { params } => assert_eq!(params.len(), 1),
            r => panic!("{r:?}"),
        }
        assert!(matches!(serve(&mut p, Req::SetProgram { index: 9 }), Resp::Error { .. }));
        assert_eq!(serve(&mut p, Req::SetProgram { index: 1 }), Resp::Ok);
        match serve(&mut p, Req::GetState) {
            Resp::State { state } => assert_eq!(state.program, 1),
            r => panic!("{r:?}"),
        }
        assert_eq!(serve(&mut p, Req::Query { q: r#"{"q":"hello"}"#.into() }), Resp::Answer { json: r#"{"ok":true,"echo":{"q":"hello"}}"#.into() });
        match serve(&mut p, Req::Query { q: r#"{"q":"big"}"#.into() }) {
            Resp::Answer { json } => assert!(json.len() > 100_000 && json.ends_with("\"}"), "a long answer comes whole"),
            r => panic!("{r:?}"),
        }
    }
}
