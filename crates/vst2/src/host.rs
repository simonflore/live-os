// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The audioMaster callback: what the host tells the plugin about itself
//! (SDK host contract, "What the host tells the plugin about itself").
use crate::abi::{opcodes::*, time_flags::*, AEffect, VstIntPtr, VstTimeInfo, VST_VERSION};
use std::cell::UnsafeCell;
use std::ffi::CStr;
use std::os::raw::{c_char, c_void};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};

pub const VENDOR: &str = "Akai";
pub const PRODUCT: &str = "MPC 3";

const TIME_SLOTS: usize = 4;

/// Builds a fresh `VstTimeInfo` initialized for `sample_rate`.
pub fn initial_time(sample_rate: f32) -> VstTimeInfo {
    let mut t = VstTimeInfo::default();
    t.sampleRate = sample_rate as f64;
    t.tempo = 120.0;
    t.timeSigNumerator = 4;
    t.timeSigDenominator = 4;
    t.flags = TRANSPORT_PLAYING | PPQ_POS_VALID | TEMPO_VALID | BARS_VALID | TIME_SIG_VALID;
    t
}

/// Host-side state for one plugin, reached from the callback through `AEffect.resvd1`.
///
/// All fields use interior mutability (atomics and a ring of `VstTimeInfo` snapshots) so
/// `host_callback` only ever takes `&HostState` and never aliases `&mut HostState`.
pub struct HostState {
    sample_rate: AtomicU32,
    block_size: AtomicI32,
    time_slots: [UnsafeCell<VstTimeInfo>; TIME_SLOTS],
    time_idx: AtomicUsize,
}

// Safety: `sample_rate`, `block_size`, and `time_idx` are atomics; `time_slots` is written by
// a single writer (`&mut Plugin` via `publish_time`) into the next slot before `time_idx`
// publishes it with Release ordering, and readers acquire `time_idx` before reading the slot.
unsafe impl Send for HostState {}
unsafe impl Sync for HostState {}

impl HostState {
    pub fn new(sample_rate: f32, block_size: i32) -> HostState {
        let t = initial_time(sample_rate);
        HostState {
            sample_rate: AtomicU32::new(sample_rate.to_bits()),
            block_size: AtomicI32::new(block_size),
            time_slots: std::array::from_fn(|_| UnsafeCell::new(t)),
            time_idx: AtomicUsize::new(0),
        }
    }

    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.sample_rate.load(Ordering::Acquire))
    }

    pub fn block_size(&self) -> i32 {
        self.block_size.load(Ordering::Acquire)
    }

    pub(crate) fn set_rate_and_block(&self, sample_rate: f32, block_size: i32) {
        self.sample_rate.store(sample_rate.to_bits(), Ordering::Release);
        self.block_size.store(block_size, Ordering::Release);
    }

    /// Publishes a new `VstTimeInfo` snapshot into the next slot.
    ///
    /// # Safety
    /// Must only be called from a single writer at a time (guaranteed by `&mut Plugin`).
    pub(crate) unsafe fn publish_time(&self, t: VstTimeInfo) {
        let next = (self.time_idx.load(Ordering::Relaxed) + 1) % TIME_SLOTS;
        *self.time_slots[next].get() = t;
        self.time_idx.store(next, Ordering::Release);
    }

    fn time_ptr(&self) -> *mut VstTimeInfo {
        let idx = self.time_idx.load(Ordering::Acquire) % TIME_SLOTS;
        self.time_slots[idx].get()
    }

    /// Sets the tempo, BPM, within 20..=300. The beat position carries on from where it is.
    pub fn set_tempo(&mut self, bpm: f64) {
        if bpm.is_finite() {
            let idx = self.time_idx.load(Ordering::Relaxed) % TIME_SLOTS;
            let mut t = unsafe { *self.time_slots[idx].get() };
            t.tempo = bpm.clamp(20.0, 300.0);
            unsafe { self.publish_time(t) };
        }
    }

    /// Move the transport on by `frames` after a process call.
    pub fn advance(&mut self, frames: u32) {
        let idx = self.time_idx.load(Ordering::Relaxed) % TIME_SLOTS;
        let mut t = unsafe { *self.time_slots[idx].get() };
        advance_time(&mut t, frames);
        unsafe { self.publish_time(t) };
    }
}

pub(crate) fn advance_time(t: &mut VstTimeInfo, frames: u32) {
    t.samplePos += frames as f64;
    if t.sampleRate > 0.0 {
        t.ppqPos += frames as f64 / t.sampleRate * t.tempo / 60.0;
    }
    let beats_per_bar = t.timeSigNumerator as f64 * 4.0 / t.timeSigDenominator as f64;
    if beats_per_bar > 0.0 {
        t.barStartPos = (t.ppqPos / beats_per_bar).floor() * beats_per_bar;
    }
}

const CAN_DO_YES: &[&[u8]] = &[
    b"sendVstEvents",
    b"sendVstMidiEvent",
    b"receiveVstEvents",
    b"receiveVstMidiEvent",
    b"sendVstTimeInfo",
    b"supplyIdle",
    b"sizeWindow",
    b"shellCategory",
];

unsafe fn write_str(ptr: *mut c_void, s: &str, cap: usize) {
    if ptr.is_null() || cap == 0 {
        return;
    }
    let n = s.len().min(cap - 1);
    std::ptr::copy_nonoverlapping(s.as_ptr(), ptr as *mut u8, n);
    *(ptr as *mut u8).add(n) = 0;
}

unsafe fn state<'a>(effect: *mut AEffect) -> Option<&'a HostState> {
    if effect.is_null() || (*effect).resvd1 == 0 {
        return None; // during VSTPluginMain: no state attached yet
    }
    Some(&*((*effect).resvd1 as *const HostState))
}

pub unsafe extern "C" fn host_callback(
    effect: *mut AEffect,
    opcode: i32,
    _index: i32,
    _value: VstIntPtr,
    ptr: *mut c_void,
    _opt: f32,
) -> VstIntPtr {
    match opcode {
        AM_VERSION => VST_VERSION,
        AM_GET_VENDOR_STRING => { write_str(ptr, VENDOR, 64); 1 }
        AM_GET_PRODUCT_STRING => { write_str(ptr, PRODUCT, 64); 1 }
        AM_GET_VENDOR_VERSION => 1,
        AM_CAN_DO => {
            if ptr.is_null() {
                return 0;
            }
            let q = CStr::from_ptr(ptr as *const c_char).to_bytes();
            if CAN_DO_YES.contains(&q) { 1 } else { 0 }
        }
        AM_GET_TIME => match state(effect) {
            Some(h) => h.time_ptr() as VstIntPtr,
            None => 0,
        },
        AM_GET_SAMPLE_RATE => state(effect).map(|h| h.sample_rate() as VstIntPtr).unwrap_or(0),
        AM_GET_BLOCK_SIZE => state(effect).map(|h| h.block_size() as VstIntPtr).unwrap_or(0),
        _ => 0,
    }
}
