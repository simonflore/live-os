// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The VST2 side every Live OS plugin shares (2026-12-20): the entry point, the dispatcher,
//! parameters, state chunks, MIDI and the Live OS panel questions. A plugin says what it is
//! (`Info`) and what it does (`Plugin`); `export!` makes it a VST2 plugin.
//!
//! The unsafe C interface lives here alone. A plugin is plain Rust: its control side (`&self`,
//! any thread) and its audio side (`Plugin::Audio`, the audio thread only).

mod entry;
pub mod params;

use std::os::raw::c_void;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

pub use entry::main;
pub use params::Params;
pub use vst2;
use vst2::abi::{opcodes::AM_GET_TIME, time_flags, AEffect, HostCallback, VstIntPtr, VstTimeInfo};

/// MIDI kept per block: plenty for a keybed.
pub const EVENTS: usize = 512;

/// What a plugin is, as the host sees it.
pub struct Info {
    /// The effect and product name.
    pub name: &'static str,
    pub vendor: &'static str,
    pub id: [u8; 4],
    pub version: i32,
    pub params: usize,
    pub inputs: i32,
    pub outputs: i32,
    /// An instrument: takes MIDI, its outputs start silent. Else an effect: its outputs start as
    /// a copy of its inputs.
    pub instrument: bool,
    /// Its state is a chunk (`Plugin::state`); else the parameters are.
    pub chunks: bool,
    pub automatable: bool,
    /// The most bytes a parameter's name and display text take, with the closing NUL.
    pub name_len: usize,
    pub display_len: usize,
}

impl Info {
    /// An instrument with stereo out and a chunk; give it a name, an id and its parameters.
    pub const INSTRUMENT: Info = Info {
        name: "",
        vendor: "Live OS",
        id: [0; 4],
        version: 100,
        params: 0,
        inputs: 0,
        outputs: 2,
        instrument: true,
        chunks: true,
        automatable: true,
        // Live OS reads 64; names stay under 16.
        name_len: 32,
        display_len: 16,
    };

    /// A stereo effect whose state is its parameters.
    pub const EFFECT: Info = Info { inputs: 2, instrument: false, chunks: false, ..Info::INSTRUMENT };
}

/// The host, for a plugin's own threads and its audio side.
#[derive(Clone, Copy)]
pub struct Host {
    callback: HostCallback,
    effect: *mut AEffect,
}

// Safety: VST2 hosts take calls from any thread, and the effect outlives every call made before
// `effClose` returns (a plugin joins its threads in `Drop`, which runs first).
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

impl Host {
    /// Calls the host with `op`.
    ///
    /// # Safety
    /// Not from `Plugin::new` (the effect is not built yet), and not once the plugin is dropped.
    pub unsafe fn call(&self, op: i32, index: i32, value: VstIntPtr, p: *mut c_void, opt: f32) -> VstIntPtr {
        (self.callback)(self.effect, op, index, value, p, opt)
    }

    /// The song's tempo, if the host says. From the audio thread.
    pub fn tempo(&self) -> Option<f32> {
        unsafe {
            let p = self.call(AM_GET_TIME, 0, time_flags::TEMPO_VALID as VstIntPtr, ptr::null_mut(), 0.0) as *const VstTimeInfo;
            if p.is_null() {
                return None;
            }
            let t = &*p;
            (t.flags & time_flags::TEMPO_VALID != 0 && t.tempo.is_finite() && t.tempo > 0.0).then_some(t.tempo as f32)
        }
    }
}

/// One block for `Plugin::process`.
pub struct Block<'a> {
    /// MIDI for this block: (frame, message), in order.
    pub events: &'a [(usize, [u8; 3])],
    pub rate: f32,
    /// The host stopped or started the audio since the last block: let go of every key (key-ups
    /// it dropped meanwhile would leave notes hanging).
    pub reset: bool,
    pub host: Host,
}

/// One step of playing a block: render frames `start..start + len`, or apply a MIDI message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Render(usize, usize),
    Midi([u8; 3]),
}

impl Block<'_> {
    /// A block of `n` frames as steps: up to each event's frame, the event, then the rest.
    pub fn steps(&self, n: usize) -> impl Iterator<Item = Step> + '_ {
        let mut at = 0;
        let mut next = 0;
        let mut held: Option<[u8; 3]> = None;
        std::iter::from_fn(move || {
            if let Some(m) = held.take() {
                return Some(Step::Midi(m));
            }
            if let Some(&(when, m)) = self.events.get(next) {
                next += 1;
                let when = when.min(n);
                if when > at {
                    held = Some(m);
                    let start = std::mem::replace(&mut at, when);
                    return Some(Step::Render(start, when - start));
                }
                return Some(Step::Midi(m));
            }
            (n > at).then(|| {
                let start = std::mem::replace(&mut at, n);
                Step::Render(start, n - start)
            })
        })
    }
}

/// A Live OS plugin. The control side is `&self`, from any thread; `Audio` belongs to the audio
/// thread. A plugin with threads of its own stops and joins them in `Drop`.
pub trait Plugin: Send + Sync + Sized + 'static {
    const INFO: Info;
    type Audio: Send;

    fn new(host: Host) -> (Self, Self::Audio);

    /// Parameter `i` (below `INFO.params`).
    fn param(&self, i: usize) -> f32;
    /// Parameter `i` (below `INFO.params`) to `v` (0..1).
    fn set_param(&self, i: usize, v: f32);
    fn param_name(&self, i: usize) -> String;
    fn param_display(&self, i: usize) -> String;

    fn programs(&self) -> usize {
        1
    }
    fn program(&self) -> usize {
        0
    }
    fn set_program(&self, _i: usize) {}
    /// Program `i`'s name; None for no such program.
    fn program_name(&self, _i: usize) -> Option<String> {
        Some(Self::INFO.name.to_string())
    }

    /// The state chunk (`INFO.chunks`).
    fn state(&self) -> Vec<u8> {
        Vec::new()
    }
    fn set_state(&self, _chunk: &[u8]) {}

    /// The answer to a Live OS panel question (docs/EXTENSIONS.md, "Device panels"); None from a
    /// plugin without a panel.
    fn panel(&self, _question: &str) -> Option<String> {
        None
    }

    /// The host opened the plugin (`effOpen`).
    fn open(&self) {}
    /// The host set the sample rate. VST2 hosts do so with the audio stopped, so `audio` is the
    /// control side's to change here.
    fn set_rate(&self, _audio: &mut Self::Audio, _rate: f32) {}
    /// Frames of sound after the input stops.
    fn tail(&self, _rate: f32) -> usize {
        0
    }

    /// One block: `l` and `r` hold silence (an instrument) or the input (an effect).
    fn process(&self, audio: &mut Self::Audio, block: &Block, l: &mut [f32], r: &mut [f32]);
}

/// Makes `$p` the library's VST2 plugin: its `VSTPluginMain`.
#[macro_export]
macro_rules! export {
    ($p:ty) => {
        /// The plugin's entry point.
        ///
        /// # Safety
        /// Called by a VST2 host, which owns the returned effect until `effClose`.
        #[no_mangle]
        pub unsafe extern "C" fn VSTPluginMain(host: $crate::vst2::abi::HostCallback) -> *mut $crate::vst2::abi::AEffect {
            $crate::main::<$p>(host)
        }
    };
}

/// The folder this plugin was loaded from (`.../Live OS - VST - <name>`, holding `VST/`).
pub fn plugin_folder() -> Option<PathBuf> {
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(plugin_folder as *const c_void, &mut info) == 0 || info.dli_fname.is_null() {
            return None;
        }
        let so = PathBuf::from(std::ffi::CStr::from_ptr(info.dli_fname).to_string_lossy().into_owned());
        so.parent()?.parent().map(PathBuf::from)
    }
}

/// A new engine handed from the control side to the audio thread, which gives the old one back
/// for a helper thread to drop: unmapping and freeing are not for the audio thread.
pub struct Handover<T> {
    slot: Mutex<Option<Box<T>>>,
    ready: AtomicBool,
}

impl<T> Default for Handover<T> {
    fn default() -> Self {
        Handover { slot: Mutex::new(None), ready: AtomicBool::new(false) }
    }
}

impl<T> Handover<T> {
    /// Offers `new`. Whatever sat in the slot (one given back, or one not taken yet) is dropped
    /// here, off the audio thread.
    pub fn offer(&self, new: Box<T>) {
        let old = {
            let mut s = lock(&self.slot);
            let old = s.replace(new);
            self.ready.store(true, Ordering::Release);
            old
        };
        drop(old);
    }

    /// The audio thread: takes a new engine into `current` if one waits, never blocking; true
    /// when it took one.
    pub fn take(&self, current: &mut Option<Box<T>>) -> bool {
        if !self.ready.load(Ordering::Acquire) {
            return false;
        }
        let Ok(mut s) = self.slot.try_lock() else { return false };
        let took = match s.take() {
            Some(new) => {
                *s = current.replace(new);
                true
            }
            None => false,
        };
        self.ready.store(false, Ordering::Release);
        took
    }

    /// A helper thread: drops the engine the audio thread gave back.
    pub fn reap(&self) {
        if let Ok(mut s) = self.slot.try_lock() {
            if !self.ready.load(Ordering::Acquire) {
                s.take();
            }
        }
    }
}

/// `m` locked; a panic elsewhere does not poison it for good.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests;
