// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The VST2 C interface for any `Plugin`: the one place the effect's pointers are handled.

use std::cell::UnsafeCell;
use std::os::raw::{c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use vst2::abi::{flags, opcodes::*, AEffect, HostCallback, VstEvents, VstIntPtr, VstMidiEvent, MAGIC, MAX_EFFECT_NAME_LEN, MAX_PROG_NAME_LEN, MAX_VENDOR_STR_LEN, MIDI_TYPE};

use crate::{lock, Block, Host, Plugin, EVENTS};

/// The vendor code Live OS asks its panel questions with ("S4Q1").
const PANEL_QUERY: i32 = 0x5334_5131;
/// The biggest state chunk taken.
const CHUNK_MAX: usize = 1 << 16;

struct Audio<P: Plugin> {
    plugin: P::Audio,
    events: Vec<(usize, [u8; 3])>,
}

#[repr(C)]
struct Instance<P: Plugin> {
    effect: AEffect, // first, so *mut AEffect == *mut Instance
    // Before the audio state: a plugin's threads are joined (its `Drop`) before anything else goes.
    plugin: P,
    host: Host,
    rate: AtomicU32,
    reset: AtomicBool,
    /// The last state chunk handed out: it stays valid until the next `effGetChunk`.
    chunk: Mutex<Vec<u8>>,
    /// The audio thread's alone (`effProcessEvents` and `processReplacing`), and the control
    /// side's while the audio is stopped (`effSetSampleRate`).
    audio: UnsafeCell<Audio<P>>,
}

unsafe fn inst<'a, P: Plugin>(e: *mut AEffect) -> Option<&'a Instance<P>> {
    (!e.is_null()).then(|| &*(e as *const Instance<P>))
}

/// `P`'s VST2 entry point (`export!` names it `VSTPluginMain`).
///
/// # Safety
/// Called by a VST2 host, which owns the returned effect until `effClose`.
pub unsafe fn main<P: Plugin>(callback: HostCallback) -> *mut AEffect {
    let info = &P::INFO;
    // The address first, through the pointer the host keeps: the plugin gets it before it exists.
    let at = Box::into_raw(Box::<Instance<P>>::new_uninit()) as *mut Instance<P>;
    let host = Host { callback, effect: at as *mut AEffect };
    let (plugin, audio) = P::new(host);
    let mut flag = flags::CAN_REPLACING;
    if info.instrument {
        flag |= flags::IS_SYNTH;
    }
    if info.chunks {
        flag |= flags::PROGRAM_CHUNKS;
    }
    let effect = AEffect {
        magic: MAGIC,
        dispatcher: Some(dispatcher::<P>),
        process: None,
        setParameter: Some(set_parameter::<P>),
        getParameter: Some(get_parameter::<P>),
        numPrograms: plugin.programs() as i32,
        numParams: info.params as i32,
        numInputs: info.inputs,
        numOutputs: info.outputs,
        flags: flag,
        resvd1: 0,
        resvd2: 0,
        initialDelay: 0,
        realQualities: 0,
        offQualities: 0,
        ioRatio: 1.0,
        object: at as *mut c_void,
        user: ptr::null_mut(),
        uniqueID: i32::from_be_bytes(info.id),
        version: info.version,
        processReplacing: Some(process_replacing::<P>),
        processDoubleReplacing: None,
        future: [0; 56],
    };
    at.write(Instance {
        effect,
        plugin,
        host,
        rate: AtomicU32::new(44100.0f32.to_bits()),
        reset: AtomicBool::new(false),
        chunk: Mutex::new(Vec::new()),
        audio: UnsafeCell::new(Audio { plugin: audio, events: Vec::with_capacity(EVENTS) }),
    });
    at as *mut AEffect
}

/// `s` into the host's buffer `p` of `cap` bytes, cut at a character and NUL-terminated.
unsafe fn put_str(p: *mut c_void, s: &str, cap: usize) {
    if p.is_null() || cap == 0 {
        return;
    }
    let mut n = s.len().min(cap - 1);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, n);
    *(p as *mut u8).add(n) = 0;
}

unsafe extern "C" fn dispatcher<P: Plugin>(e: *mut AEffect, op: i32, idx: i32, v: VstIntPtr, p: *mut c_void, opt: f32) -> VstIntPtr {
    let Some(me) = inst::<P>(e) else { return 0 };
    if op == EFF_CLOSE {
        drop(Box::from_raw(e as *mut Instance<P>));
        return 1;
    }
    let info = &P::INFO;
    let param = usize::try_from(idx).ok().filter(|&i| i < info.params);
    match op {
        EFF_OPEN => {
            me.plugin.open();
            0
        }
        EFF_SET_SAMPLE_RATE => {
            if opt.is_finite() && opt > 0.0 {
                me.rate.store(opt.to_bits(), Ordering::Relaxed);
                me.plugin.set_rate(&mut (*me.audio.get()).plugin, opt);
            }
            0
        }
        EFF_MAINS_CHANGED => {
            me.reset.store(true, Ordering::Release);
            0
        }
        // VST2 hosts send events on the audio thread, just before the block they belong to.
        EFF_PROCESS_EVENTS if info.instrument && !p.is_null() => {
            let audio = &mut *me.audio.get();
            let evs = p as *const VstEvents;
            let list = (*evs).events.as_ptr();
            for i in 0..(*evs).numEvents.max(0) as usize {
                let ev = *list.add(i) as *const VstMidiEvent;
                if !ev.is_null() && (*ev).type_ == MIDI_TYPE && audio.events.len() < EVENTS {
                    let d = (*ev).midiData;
                    audio.events.push(((*ev).deltaFrames.max(0) as usize, [d[0], d[1], d[2]]));
                }
            }
            1
        }
        EFF_GET_CHUNK if info.chunks && !p.is_null() => {
            let state = me.plugin.state();
            let mut buf = lock(&me.chunk);
            *buf = state;
            *(p as *mut *const u8) = buf.as_ptr();
            buf.len() as VstIntPtr
        }
        EFF_SET_CHUNK if info.chunks && !p.is_null() => {
            if v < 0 {
                return 0;
            }
            me.plugin.set_state(std::slice::from_raw_parts(p as *const u8, (v as usize).min(CHUNK_MAX)));
            1
        }
        EFF_VENDOR_SPECIFIC if idx == PANEL_QUERY && !p.is_null() && v > 0 => {
            // The question in the buffer, NUL-terminated within it; the answer written over it,
            // with its length returned (at or over the buffer's size: ask again with a bigger one).
            let cap = v as usize;
            let buf = std::slice::from_raw_parts(p as *const u8, cap);
            let Some(end) = buf.iter().position(|&b| b == 0) else { return 0 };
            let Some(a) = me.plugin.panel(&String::from_utf8_lossy(&buf[..end])) else { return 0 };
            if a.len() < cap {
                ptr::copy_nonoverlapping(a.as_ptr(), p as *mut u8, a.len());
                *(p as *mut u8).add(a.len()) = 0;
            }
            a.len() as VstIntPtr
        }
        EFF_SET_PROGRAM => {
            if let Ok(i) = usize::try_from(v) {
                me.plugin.set_program(i);
            }
            0
        }
        EFF_GET_PROGRAM => me.plugin.program() as VstIntPtr,
        EFF_GET_PROGRAM_NAME if !p.is_null() => {
            let name = me.plugin.program_name(me.plugin.program()).unwrap_or_else(|| info.name.to_string());
            put_str(p, &name, MAX_PROG_NAME_LEN);
            1
        }
        EFF_GET_PROGRAM_NAME_INDEXED if !p.is_null() => match usize::try_from(idx).ok().and_then(|i| me.plugin.program_name(i)) {
            Some(name) => {
                put_str(p, &name, MAX_PROG_NAME_LEN);
                1
            }
            None => 0,
        },
        EFF_GET_PARAM_NAME if !p.is_null() => {
            put_str(p, &param.map(|i| me.plugin.param_name(i)).unwrap_or_default(), info.name_len);
            1
        }
        EFF_GET_PARAM_LABEL if !p.is_null() => {
            put_str(p, "", 8);
            1
        }
        EFF_GET_PARAM_DISPLAY if !p.is_null() => {
            put_str(p, &param.map(|i| me.plugin.param_display(i)).unwrap_or_default(), info.display_len);
            1
        }
        EFF_GET_EFFECT_NAME | EFF_GET_PRODUCT_STRING if !p.is_null() => {
            put_str(p, info.name, MAX_EFFECT_NAME_LEN);
            1
        }
        EFF_GET_VENDOR_STRING if !p.is_null() => {
            put_str(p, info.vendor, MAX_VENDOR_STR_LEN);
            1
        }
        EFF_GET_VENDOR_VERSION => info.version as VstIntPtr,
        EFF_CAN_DO if info.instrument && !p.is_null() => {
            let q = std::ffi::CStr::from_ptr(p as *const c_char).to_bytes();
            matches!(q, b"receiveVstEvents" | b"receiveVstMidiEvent") as VstIntPtr
        }
        EFF_GET_PLUG_CATEGORY => {
            if info.instrument {
                2 // kPlugCategSynth
            } else {
                1 // kPlugCategEffect
            }
        }
        EFF_CAN_BE_AUTOMATED => info.automatable as VstIntPtr,
        EFF_GET_VST_VERSION => 2400,
        EFF_GET_TAIL_SIZE => me.plugin.tail(f32::from_bits(me.rate.load(Ordering::Relaxed))) as VstIntPtr,
        _ => 0,
    }
}

unsafe extern "C" fn set_parameter<P: Plugin>(e: *mut AEffect, i: i32, v: f32) {
    let Some(me) = inst::<P>(e) else { return };
    if let Some(i) = usize::try_from(i).ok().filter(|&i| i < P::INFO.params) {
        if v.is_finite() {
            me.plugin.set_param(i, v.clamp(0.0, 1.0));
        }
    }
}

unsafe extern "C" fn get_parameter<P: Plugin>(e: *mut AEffect, i: i32) -> f32 {
    let Some(me) = inst::<P>(e) else { return 0.0 };
    usize::try_from(i).ok().filter(|&i| i < P::INFO.params).map_or(0.0, |i| me.plugin.param(i))
}

unsafe extern "C" fn process_replacing<P: Plugin>(e: *mut AEffect, input: *mut *mut f32, out: *mut *mut f32, frames: i32) {
    let Some(me) = inst::<P>(e) else { return };
    let audio = &mut *me.audio.get();
    let (out_l, out_r) = if out.is_null() { (ptr::null_mut(), ptr::null_mut()) } else { (*out, *out.add(1)) };
    if frames <= 0 || out_l.is_null() || out_r.is_null() {
        // Nothing to play into: the channel the host did give stays silent, not last block's.
        if frames > 0 {
            for o in [out_l, out_r].into_iter().filter(|o| !o.is_null()) {
                ptr::write_bytes(o, 0, frames as usize);
            }
        }
        audio.events.clear();
        return;
    }
    let n = frames as usize;
    if P::INFO.instrument {
        ptr::write_bytes(out_l, 0, n);
        ptr::write_bytes(out_r, 0, n);
    } else {
        // The input to the output (they may be the same buffers); the effect works in place.
        let (in_l, in_r) = if input.is_null() { (ptr::null_mut(), ptr::null_mut()) } else { (*input, *input.add(1)) };
        for (src, dst) in [(in_l, out_l), (in_r, out_r)] {
            if src.is_null() {
                ptr::write_bytes(dst, 0, n);
            } else if src != dst {
                ptr::copy(src, dst, n);
            }
        }
    }
    let l = std::slice::from_raw_parts_mut(out_l, n);
    let r = std::slice::from_raw_parts_mut(out_r, n);
    let block = Block {
        events: &audio.events,
        rate: f32::from_bits(me.rate.load(Ordering::Relaxed)),
        // Read first: most blocks have no reset, and a swap is a write.
        reset: me.reset.load(Ordering::Relaxed) && me.reset.swap(false, Ordering::Acquire),
        host: me.host,
    };
    me.plugin.process(&mut audio.plugin, &block, l, r);
    audio.events.clear();
}
