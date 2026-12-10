// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Basic Keys: the instrument that ships with Live OS (2026-12-09, tester plan step 6). Live OS
//! needs one sound it can always play: in safe mode, and for anyone who has not installed a
//! plugin yet. Ours from scratch (GPL-3.0-or-later with the rest), so it can ship anywhere.
//!
//! A VST2 instrument like any other in `/storage/VST2 Plugins`: no editor, five parameters, its
//! state is the parameters (a chunk of little-endian f32s).

pub mod synth;

use std::os::raw::c_void;
use std::ptr;

use synth::{Synth, NAMES, PARAMS};
use vst2::abi::{flags, opcodes::*, AEffect, HostCallback, VstEvents, VstIntPtr, VstMidiEvent, MAGIC, MIDI_TYPE};

/// MIDI kept per block: plenty for a keybed.
const EVENTS: usize = 512;

#[repr(C)]
struct Instance {
    effect: AEffect, // first, so *mut AEffect == *mut Instance
    synth: Synth,
    pending: Vec<(usize, [u8; 3])>,
    chunk: [u8; PARAMS * 4],
}

unsafe fn inst<'a>(e: *mut AEffect) -> &'a mut Instance {
    &mut *(e as *mut Instance)
}

/// The plugin's entry point.
///
/// # Safety
/// Called by a VST2 host, which owns the returned effect until `effClose`.
#[no_mangle]
pub unsafe extern "C" fn VSTPluginMain(_host: HostCallback) -> *mut AEffect {
    let inst = Box::new(Instance {
        effect: AEffect {
            magic: MAGIC,
            dispatcher: Some(dispatcher),
            process: None,
            setParameter: Some(set_parameter),
            getParameter: Some(get_parameter),
            numPrograms: 1,
            numParams: PARAMS as i32,
            numInputs: 0,
            numOutputs: 2,
            flags: flags::IS_SYNTH | flags::CAN_REPLACING | flags::PROGRAM_CHUNKS,
            resvd1: 0,
            resvd2: 0,
            initialDelay: 0,
            realQualities: 0,
            offQualities: 0,
            ioRatio: 1.0,
            object: ptr::null_mut(),
            user: ptr::null_mut(),
            uniqueID: i32::from_be_bytes(*b"LvBk"),
            version: 100,
            processReplacing: Some(process_replacing),
            processDoubleReplacing: None,
            future: [0; 56],
        },
        synth: Synth::new(44100.0),
        pending: Vec::with_capacity(EVENTS),
        chunk: [0; PARAMS * 4],
    });
    let p = Box::into_raw(inst);
    (*p).effect.object = p as *mut c_void;
    p as *mut AEffect
}

unsafe fn put_str(p: *mut c_void, s: &str, cap: usize) {
    let n = s.len().min(cap - 1);
    ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, n);
    *(p as *mut u8).add(n) = 0;
}

unsafe extern "C" fn dispatcher(e: *mut AEffect, op: i32, idx: i32, v: VstIntPtr, p: *mut c_void, opt: f32) -> VstIntPtr {
    if op == EFF_CLOSE {
        drop(Box::from_raw(e as *mut Instance));
        return 1;
    }
    let me = inst(e);
    match op {
        EFF_SET_SAMPLE_RATE => {
            me.synth.set_sample_rate(opt);
            0
        }
        EFF_PROCESS_EVENTS if !p.is_null() => {
            let evs = p as *const VstEvents;
            let list = (*evs).events.as_ptr();
            for i in 0..(*evs).numEvents.max(0) as usize {
                let ev = *list.add(i) as *const VstMidiEvent;
                if !ev.is_null() && (*ev).type_ == MIDI_TYPE && me.pending.len() < EVENTS {
                    let d = (*ev).midiData;
                    me.pending.push(((*ev).deltaFrames.max(0) as usize, [d[0], d[1], d[2]]));
                }
            }
            1
        }
        EFF_GET_CHUNK if !p.is_null() => {
            for (i, x) in me.synth.params.iter().enumerate() {
                me.chunk[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
            }
            *(p as *mut *const u8) = me.chunk.as_ptr();
            me.chunk.len() as VstIntPtr
        }
        EFF_SET_CHUNK if !p.is_null() => {
            let b = std::slice::from_raw_parts(p as *const u8, (v as usize).min(PARAMS * 4));
            for (i, c) in b.chunks_exact(4).enumerate() {
                me.synth.params[i] = f32::from_le_bytes([c[0], c[1], c[2], c[3]]).clamp(0.0, 1.0);
            }
            0
        }
        EFF_GET_PROGRAM => 0,
        EFF_GET_PROGRAM_NAME | EFF_GET_PROGRAM_NAME_INDEXED if !p.is_null() => {
            put_str(p, "Basic Keys", vst2::abi::MAX_PROG_NAME_LEN);
            1
        }
        EFF_GET_PARAM_NAME if !p.is_null() => {
            put_str(p, NAMES.get(idx as usize).copied().unwrap_or(""), 8 + 1);
            1
        }
        EFF_GET_PARAM_LABEL if !p.is_null() => {
            put_str(p, "", 8);
            1
        }
        EFF_GET_PARAM_DISPLAY if !p.is_null() => {
            put_str(p, &me.synth.display(idx as usize), 8 + 1);
            1
        }
        EFF_GET_EFFECT_NAME | EFF_GET_PRODUCT_STRING if !p.is_null() => {
            put_str(p, "Basic Keys", vst2::abi::MAX_EFFECT_NAME_LEN);
            1
        }
        EFF_GET_VENDOR_STRING if !p.is_null() => {
            put_str(p, "Live OS", vst2::abi::MAX_VENDOR_STR_LEN);
            1
        }
        EFF_GET_VENDOR_VERSION => 100,
        EFF_CAN_DO if !p.is_null() => {
            let q = std::ffi::CStr::from_ptr(p as *const std::ffi::c_char).to_bytes();
            matches!(q, b"receiveVstEvents" | b"receiveVstMidiEvent") as VstIntPtr
        }
        EFF_GET_PLUG_CATEGORY => 2, // kPlugCategSynth
        EFF_CAN_BE_AUTOMATED => 1,
        EFF_GET_VST_VERSION => 2400,
        _ => 0,
    }
}

unsafe extern "C" fn set_parameter(e: *mut AEffect, i: i32, v: f32) {
    if let Some(p) = inst(e).synth.params.get_mut(i as usize) {
        *p = v.clamp(0.0, 1.0);
    }
}

unsafe extern "C" fn get_parameter(e: *mut AEffect, i: i32) -> f32 {
    inst(e).synth.params.get(i as usize).copied().unwrap_or(0.0)
}

unsafe extern "C" fn process_replacing(e: *mut AEffect, _in: *mut *mut f32, out: *mut *mut f32, frames: i32) {
    let me = inst(e);
    let n = frames.max(0) as usize;
    let l = std::slice::from_raw_parts_mut(*out, n);
    let r = std::slice::from_raw_parts_mut(*out.add(1), n);
    l.fill(0.0);
    r.fill(0.0);
    // Render up to each event's frame, then apply it.
    let mut at = 0;
    for i in 0..me.pending.len() {
        let (when, m) = me.pending[i];
        let when = when.min(n);
        if when > at {
            me.synth.render(l, r, at, when - at);
            at = when;
        }
        me.synth.midi(m);
    }
    if n > at {
        me.synth.render(l, r, at, n - at);
    }
    me.pending.clear();
}
