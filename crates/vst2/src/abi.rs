// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The VST 2.4 binary interface, as far as an MPC host needs it.
//!
//! Written from `framework/mpc_vst2_abi.h` in inMusic's MPC Plugin Builder SDK
//! (MIT, a clean-room description of the publicly documented layout). No code
//! from Steinberg's VST SDK. "VST" is a trademark of Steinberg Media Technologies GmbH.
#![allow(non_snake_case)]

use std::os::raw::{c_char, c_void};

pub type VstIntPtr = isize;

pub type HostCallback =
    unsafe extern "C" fn(*mut AEffect, i32, i32, VstIntPtr, *mut c_void, f32) -> VstIntPtr;
pub type DispatcherProc =
    unsafe extern "C" fn(*mut AEffect, i32, i32, VstIntPtr, *mut c_void, f32) -> VstIntPtr;
pub type ProcessProc = unsafe extern "C" fn(*mut AEffect, *mut *mut f32, *mut *mut f32, i32);
pub type ProcessDoubleProc = unsafe extern "C" fn(*mut AEffect, *mut *mut f64, *mut *mut f64, i32);
pub type SetParameterProc = unsafe extern "C" fn(*mut AEffect, i32, f32);
pub type GetParameterProc = unsafe extern "C" fn(*mut AEffect, i32) -> f32;
pub type PluginMain = unsafe extern "C" fn(HostCallback) -> *mut AEffect;

pub const MAGIC: i32 = 0x5673_7450; // 'VstP'
pub const VST_VERSION: VstIntPtr = 2400;

#[repr(C)]
pub struct AEffect {
    pub magic: i32,
    pub dispatcher: Option<DispatcherProc>,
    pub process: Option<ProcessProc>,
    pub setParameter: Option<SetParameterProc>,
    pub getParameter: Option<GetParameterProc>,
    pub numPrograms: i32,
    pub numParams: i32,
    pub numInputs: i32,
    pub numOutputs: i32,
    pub flags: i32,
    pub resvd1: VstIntPtr,
    pub resvd2: VstIntPtr,
    pub initialDelay: i32,
    pub realQualities: i32,
    pub offQualities: i32,
    pub ioRatio: f32,
    pub object: *mut c_void,
    pub user: *mut c_void,
    pub uniqueID: i32,
    pub version: i32,
    pub processReplacing: Option<ProcessProc>,
    pub processDoubleReplacing: Option<ProcessDoubleProc>,
    pub future: [c_char; 56],
}

pub mod flags {
    pub const HAS_EDITOR: i32 = 1 << 0;
    pub const CAN_REPLACING: i32 = 1 << 4;
    pub const PROGRAM_CHUNKS: i32 = 1 << 5;
    pub const IS_SYNTH: i32 = 1 << 8;
    pub const NO_SOUND_IN_STOP: i32 = 1 << 9;
}

/// Dispatcher opcodes (host -> plugin) the MPC uses, and audioMaster opcodes (plugin -> host).
pub mod opcodes {
    pub const EFF_OPEN: i32 = 0;
    pub const EFF_CLOSE: i32 = 1;
    pub const EFF_SET_PROGRAM: i32 = 2;
    pub const EFF_GET_PROGRAM: i32 = 3;
    pub const EFF_GET_PROGRAM_NAME: i32 = 5;
    pub const EFF_GET_PARAM_LABEL: i32 = 6;
    pub const EFF_GET_PARAM_DISPLAY: i32 = 7;
    pub const EFF_GET_PARAM_NAME: i32 = 8;
    pub const EFF_SET_SAMPLE_RATE: i32 = 10;
    pub const EFF_SET_BLOCK_SIZE: i32 = 11;
    pub const EFF_MAINS_CHANGED: i32 = 12;
    pub const EFF_GET_CHUNK: i32 = 23;
    pub const EFF_SET_CHUNK: i32 = 24;
    pub const EFF_PROCESS_EVENTS: i32 = 25;
    pub const EFF_CAN_BE_AUTOMATED: i32 = 26;
    pub const EFF_GET_PROGRAM_NAME_INDEXED: i32 = 29;
    pub const EFF_GET_INPUT_PROPERTIES: i32 = 33;
    pub const EFF_GET_OUTPUT_PROPERTIES: i32 = 34;
    pub const EFF_GET_PLUG_CATEGORY: i32 = 35;
    pub const EFF_SET_SPEAKER_ARRANGEMENT: i32 = 42;
    pub const EFF_SET_BYPASS: i32 = 44;
    pub const EFF_GET_EFFECT_NAME: i32 = 45;
    pub const EFF_GET_VENDOR_STRING: i32 = 47;
    pub const EFF_GET_PRODUCT_STRING: i32 = 48;
    pub const EFF_GET_VENDOR_VERSION: i32 = 49;
    pub const EFF_VENDOR_SPECIFIC: i32 = 50;
    pub const EFF_CAN_DO: i32 = 51;
    pub const EFF_GET_TAIL_SIZE: i32 = 52;
    pub const EFF_GET_VST_VERSION: i32 = 58;
    pub const EFF_GET_SPEAKER_ARRANGEMENT: i32 = 69;
    pub const EFF_START_PROCESS: i32 = 71;
    pub const EFF_STOP_PROCESS: i32 = 72;

    pub const AM_AUTOMATE: i32 = 0;
    pub const AM_VERSION: i32 = 1;
    pub const AM_CURRENT_ID: i32 = 2;
    pub const AM_IDLE: i32 = 3;
    pub const AM_GET_TIME: i32 = 7;
    pub const AM_PROCESS_EVENTS: i32 = 8;
    pub const AM_IO_CHANGED: i32 = 13;
    pub const AM_SIZE_WINDOW: i32 = 15;
    pub const AM_GET_SAMPLE_RATE: i32 = 16;
    pub const AM_GET_BLOCK_SIZE: i32 = 17;
    pub const AM_GET_INPUT_LATENCY: i32 = 18;
    pub const AM_GET_OUTPUT_LATENCY: i32 = 19;
    pub const AM_GET_CURRENT_PROCESS_LEVEL: i32 = 23;
    pub const AM_GET_VENDOR_STRING: i32 = 32;
    pub const AM_GET_PRODUCT_STRING: i32 = 33;
    pub const AM_GET_VENDOR_VERSION: i32 = 34;
    pub const AM_CAN_DO: i32 = 37;
    pub const AM_UPDATE_DISPLAY: i32 = 42;
    pub const AM_BEGIN_EDIT: i32 = 43;
    pub const AM_END_EDIT: i32 = 44;
}

pub const MAX_PROG_NAME_LEN: usize = 24;
/// Parameter names, labels and display text: 8 in the SDK, longer in practice.
pub const MAX_PARAM_STR_LEN: usize = 64;
pub const MAX_VENDOR_STR_LEN: usize = 64;
pub const MAX_PRODUCT_STR_LEN: usize = 64;
pub const MAX_EFFECT_NAME_LEN: usize = 32;

pub const MIDI_TYPE: i32 = 1;

#[repr(C)]
pub struct VstEvent {
    pub type_: i32,
    pub byteSize: i32,
    pub deltaFrames: i32,
    pub flags: i32,
    pub data: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VstMidiEvent {
    pub type_: i32,
    pub byteSize: i32,
    pub deltaFrames: i32,
    pub flags: i32,
    pub noteLength: i32,
    pub noteOffset: i32,
    pub midiData: [u8; 4],
    pub detune: i8,
    pub noteOffVelocity: u8,
    pub reserved1: u8,
    pub reserved2: u8,
}

/// Header of the variable-length event list: `events` has `numEvents` entries in practice.
#[repr(C)]
pub struct VstEvents {
    pub numEvents: i32,
    pub reserved: VstIntPtr,
    pub events: [*mut VstEvent; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VstTimeInfo {
    pub samplePos: f64,
    pub sampleRate: f64,
    pub nanoSeconds: f64,
    pub ppqPos: f64,
    pub tempo: f64,
    pub barStartPos: f64,
    pub cycleStartPos: f64,
    pub cycleEndPos: f64,
    pub timeSigNumerator: i32,
    pub timeSigDenominator: i32,
    pub smpteOffset: i32,
    pub smpteFrameRate: i32,
    pub samplesToNextClock: i32,
    pub flags: i32,
}

pub mod time_flags {
    pub const TRANSPORT_CHANGED: i32 = 1;
    pub const TRANSPORT_PLAYING: i32 = 1 << 1;
    pub const PPQ_POS_VALID: i32 = 1 << 9;
    pub const TEMPO_VALID: i32 = 1 << 10;
    pub const BARS_VALID: i32 = 1 << 11;
    pub const TIME_SIG_VALID: i32 = 1 << 13;
}

#[repr(C)]
pub struct VstPinProperties {
    pub label: [c_char; 64],
    pub flags: i32,
    pub arrangementType: i32,
    pub shortLabel: [c_char; 8],
    pub future: [c_char; 48],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VstSpeakerProperties {
    pub azimuth: f32,
    pub elevation: f32,
    pub radius: f32,
    pub reserved: f32,
    pub name: [c_char; 64],
    pub type_: i32,
    pub future: [c_char; 28],
}

#[repr(C)]
pub struct VstSpeakerArrangement {
    pub type_: i32,
    pub numChannels: i32,
    pub speakers: [VstSpeakerProperties; 8],
}

pub const SPEAKER_ARR_STEREO: i32 = 1;
pub const SPEAKER_ARR_MONO: i32 = 0;
pub const SPEAKER_ARR_EMPTY: i32 = -2;
