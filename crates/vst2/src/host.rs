// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The audioMaster callback: what the host tells the plugin about itself
//! (SDK host contract, "What the host tells the plugin about itself").
use crate::abi::{opcodes::*, time_flags::*, AEffect, VstIntPtr, VstTimeInfo, VST_VERSION};
use std::ffi::CStr;
use std::os::raw::{c_char, c_void};

pub const VENDOR: &str = "Akai";
pub const PRODUCT: &str = "MPC 3";

/// Host-side state for one plugin, reached from the callback through `AEffect.resvd1`.
pub struct HostState {
    pub sample_rate: f32,
    pub block_size: i32,
    pub time: VstTimeInfo,
}

impl HostState {
    pub fn new(sample_rate: f32, block_size: i32) -> HostState {
        let mut h = HostState { sample_rate, block_size, time: VstTimeInfo::default() };
        h.time.sampleRate = sample_rate as f64;
        h.time.tempo = 120.0;
        h.time.timeSigNumerator = 4;
        h.time.timeSigDenominator = 4;
        h.time.flags = TRANSPORT_PLAYING | PPQ_POS_VALID | TEMPO_VALID | BARS_VALID | TIME_SIG_VALID;
        h
    }

    /// Sets the tempo, BPM, within 20..=300. The beat position carries on from where it is.
    pub fn set_tempo(&mut self, bpm: f64) {
        if bpm.is_finite() {
            self.time.tempo = bpm.clamp(20.0, 300.0);
        }
    }

    /// Move the transport on by `frames` after a process call.
    pub fn advance(&mut self, frames: u32) {
        let t = &mut self.time;
        t.samplePos += frames as f64;
        t.ppqPos += frames as f64 / t.sampleRate * t.tempo / 60.0;
        let beats_per_bar = t.timeSigNumerator as f64 * 4.0 / t.timeSigDenominator as f64;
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
    if ptr.is_null() {
        return;
    }
    let n = s.len().min(cap - 1);
    std::ptr::copy_nonoverlapping(s.as_ptr(), ptr as *mut u8, n);
    *(ptr as *mut u8).add(n) = 0;
}

unsafe fn state<'a>(effect: *mut AEffect) -> Option<&'a mut HostState> {
    if effect.is_null() || (*effect).resvd1 == 0 {
        return None; // during VSTPluginMain: no state attached yet
    }
    Some(&mut *((*effect).resvd1 as *mut HostState))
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
            Some(h) => &mut h.time as *mut VstTimeInfo as VstIntPtr,
            None => 0,
        },
        AM_GET_SAMPLE_RATE => state(effect).map(|h| h.sample_rate as VstIntPtr).unwrap_or(0),
        AM_GET_BLOCK_SIZE => state(effect).map(|h| h.block_size as VstIntPtr).unwrap_or(0),
        _ => 0,
    }
}
