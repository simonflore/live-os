// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Basic Keys: the instrument that ships with Live OS (2026-12-09, tester plan step 6). Live OS
//! needs one sound it can always play: in safe mode, and for anyone who has not installed a
//! plugin yet. Ours from scratch (GPL-3.0-or-later with the rest), so it can ship anywhere.
//!
//! A VST2 instrument like any other in `/storage/VST2 Plugins`: no editor, five parameters, its
//! state is the parameters (a chunk of little-endian f32s).

pub mod synth;

use std::cell::UnsafeCell;
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use synth::{display_param, Synth, DEFAULTS, NAMES, PARAMS};
use vst2::abi::{flags, opcodes::*, AEffect, HostCallback, VstEvents, VstIntPtr, VstMidiEvent, MAGIC, MIDI_TYPE};

/// MIDI kept per block: plenty for a keybed.
const EVENTS: usize = 512;

struct AudioState {
    synth: Synth,
    pending: Vec<(usize, [u8; 3])>,
}

#[repr(C)]
struct Instance {
    effect: AEffect, // first, so *mut AEffect == *mut Instance
    /// Shared parameter values (f32 bits), lock-free so control and audio threads never alias.
    params: [AtomicU32; PARAMS],
    /// Shared sample rate (f32 bits), applied by the audio thread before rendering.
    sample_rate: AtomicU32,
    /// Audio-thread-only state (`EFF_PROCESS_EVENTS` and `process_replacing`).
    audio: UnsafeCell<AudioState>,
    /// Serializes `EFF_GET_CHUNK` writes to `chunk`.
    chunk_lock: Mutex<()>,
    chunk: UnsafeCell<[u8; PARAMS * 4]>,
}

impl Instance {
    fn load_param(&self, i: usize) -> f32 {
        f32::from_bits(self.params[i].load(Ordering::Relaxed))
    }

    fn load_all_params(&self) -> [f32; PARAMS] {
        std::array::from_fn(|i| self.load_param(i))
    }

    fn store_param(&self, i: usize, v: f32) {
        if i < PARAMS && v.is_finite() {
            self.params[i].store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }
}

unsafe fn inst<'a>(e: *mut AEffect) -> Option<&'a Instance> {
    if e.is_null() {
        None
    } else {
        Some(&*(e as *const Instance))
    }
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
        params: std::array::from_fn(|i| AtomicU32::new(DEFAULTS[i].to_bits())),
        sample_rate: AtomicU32::new(44100.0f32.to_bits()),
        audio: UnsafeCell::new(AudioState {
            synth: Synth::new(44100.0),
            pending: Vec::with_capacity(EVENTS),
        }),
        chunk_lock: Mutex::new(()),
        chunk: UnsafeCell::new([0; PARAMS * 4]),
    });
    let p = Box::into_raw(inst);
    (*p).effect.object = p as *mut c_void;
    p as *mut AEffect
}

unsafe fn put_str(p: *mut c_void, s: &str, cap: usize) {
    if p.is_null() || cap == 0 {
        return;
    }
    let n = s.len().min(cap - 1);
    ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, n);
    *(p as *mut u8).add(n) = 0;
}

unsafe extern "C" fn dispatcher(e: *mut AEffect, op: i32, idx: i32, v: VstIntPtr, p: *mut c_void, opt: f32) -> VstIntPtr {
    if e.is_null() {
        return 0;
    }
    if op == EFF_CLOSE {
        drop(Box::from_raw(e as *mut Instance));
        return 1;
    }
    let Some(me) = inst(e) else { return 0 };
    match op {
        EFF_SET_SAMPLE_RATE => {
            if opt.is_finite() && opt > 0.0 {
                me.sample_rate.store(opt.to_bits(), Ordering::Relaxed);
            }
            0
        }
        EFF_PROCESS_EVENTS if !p.is_null() => {
            let audio = &mut *me.audio.get();
            let evs = p as *const VstEvents;
            let list = (*evs).events.as_ptr();
            for i in 0..(*evs).numEvents.max(0) as usize {
                let ev = *list.add(i) as *const VstMidiEvent;
                if !ev.is_null() && (*ev).type_ == MIDI_TYPE && audio.pending.len() < EVENTS {
                    let d = (*ev).midiData;
                    audio.pending.push(((*ev).deltaFrames.max(0) as usize, [d[0], d[1], d[2]]));
                }
            }
            1
        }
        EFF_GET_CHUNK if !p.is_null() => {
            let _g = me.chunk_lock.lock().unwrap_or_else(|e| e.into_inner());
            let buf = &mut *me.chunk.get();
            for i in 0..PARAMS {
                let x = me.load_param(i);
                buf[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
            }
            *(p as *mut *const u8) = buf.as_ptr();
            buf.len() as VstIntPtr
        }
        EFF_SET_CHUNK if !p.is_null() => {
            if v < 0 {
                return 0;
            }
            let len = (v as usize).min(PARAMS * 4);
            let b = std::slice::from_raw_parts(p as *const u8, len);
            for (i, c) in b.chunks_exact(4).enumerate() {
                let x = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                if x.is_finite() {
                    me.store_param(i, x);
                }
            }
            1
        }
        EFF_GET_PROGRAM => 0,
        EFF_GET_PROGRAM_NAME | EFF_GET_PROGRAM_NAME_INDEXED if !p.is_null() => {
            put_str(p, "Basic Keys", vst2::abi::MAX_PROG_NAME_LEN);
            1
        }
        EFF_GET_PARAM_NAME if !p.is_null() => {
            let name = usize::try_from(idx).ok().and_then(|i| NAMES.get(i).copied()).unwrap_or("");
            put_str(p, name, 8 + 1);
            1
        }
        EFF_GET_PARAM_LABEL if !p.is_null() => {
            put_str(p, "", 8);
            1
        }
        EFF_GET_PARAM_DISPLAY if !p.is_null() => {
            let params = me.load_all_params();
            let text = usize::try_from(idx).ok().map(|i| display_param(&params, i)).unwrap_or_default();
            put_str(p, &text, 8 + 1);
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
    let Some(me) = inst(e) else { return };
    if let Ok(idx) = usize::try_from(i) {
        me.store_param(idx, v);
    }
}

unsafe extern "C" fn get_parameter(e: *mut AEffect, i: i32) -> f32 {
    let Some(me) = inst(e) else { return 0.0 };
    usize::try_from(i).ok().filter(|&idx| idx < PARAMS).map(|idx| me.load_param(idx)).unwrap_or(0.0)
}

unsafe extern "C" fn process_replacing(e: *mut AEffect, _in: *mut *mut f32, out: *mut *mut f32, frames: i32) {
    let Some(me) = inst(e) else { return };
    let audio = &mut *me.audio.get();
    if out.is_null() || frames <= 0 {
        audio.pending.clear();
        return;
    }
    let out_l = *out;
    let out_r = *out.add(1);
    if out_l.is_null() || out_r.is_null() {
        audio.pending.clear();
        return;
    }
    audio.synth.set_sample_rate(f32::from_bits(me.sample_rate.load(Ordering::Relaxed)));
    audio.synth.params = me.load_all_params();
    let n = frames as usize;
    let l = std::slice::from_raw_parts_mut(out_l, n);
    let r = std::slice::from_raw_parts_mut(out_r, n);
    l.fill(0.0);
    r.fill(0.0);
    // Render up to each event's frame, then apply it.
    let mut at = 0;
    for i in 0..audio.pending.len() {
        let (when, m) = audio.pending[i];
        let when = when.min(n);
        if when > at {
            audio.synth.render(l, r, at, when - at);
            at = when;
        }
        audio.synth.midi(m);
    }
    if n > at {
        audio.synth.render(l, r, at, n - at);
    }
    audio.pending.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn dummy_host(
        _e: *mut AEffect,
        _op: i32,
        _idx: i32,
        _v: VstIntPtr,
        _p: *mut c_void,
        _opt: f32,
    ) -> VstIntPtr {
        0
    }

    #[test]
    fn ffi_rejects_negative_chunk_non_finite_params_and_null_outputs() {
        unsafe {
            let e = VSTPluginMain(dummy_host);
            assert!(!e.is_null());
            let disp = (*e).dispatcher.unwrap();
            let setp = (*e).setParameter.unwrap();
            let getp = (*e).getParameter.unwrap();
            let proc = (*e).processReplacing.unwrap();

            // Non-finite parameters are rejected, preserving previous valid value.
            setp(e, 0, 0.5);
            setp(e, 0, f32::NAN);
            setp(e, 0, f32::INFINITY);
            setp(e, 0, f32::NEG_INFINITY);
            assert_eq!(getp(e, 0), 0.5);

            // Negative chunk length is rejected without UB.
            let mut chunk = [0u8; PARAMS * 4];
            chunk[0..4].copy_from_slice(&0.25f32.to_le_bytes());
            assert_eq!(disp(e, EFF_SET_CHUNK, 0, -4, chunk.as_mut_ptr() as *mut c_void, 0.0), 0);
            assert_eq!(getp(e, 0), 0.5);

            // Non-finite values in a chunk are skipped; finite ones are clamped and applied.
            chunk[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
            chunk[4..8].copy_from_slice(&f32::INFINITY.to_le_bytes());
            chunk[8..12].copy_from_slice(&1.5f32.to_le_bytes());
            assert_eq!(disp(e, EFF_SET_CHUNK, 0, chunk.len() as VstIntPtr, chunk.as_mut_ptr() as *mut c_void, 0.0), 1);
            assert_eq!(getp(e, 0), 0.5);
            assert_eq!(getp(e, 2), 1.0);

            // Null outputs or zero/negative frame counts do not crash.
            proc(e, ptr::null_mut(), ptr::null_mut(), 64);
            let mut null_ptrs = [ptr::null_mut::<f32>(), ptr::null_mut::<f32>()];
            proc(e, ptr::null_mut(), null_ptrs.as_mut_ptr(), 64);
            let mut l = [0.0f32; 16];
            let mut r = [0.0f32; 16];
            let mut ptrs = [l.as_mut_ptr(), r.as_mut_ptr()];
            proc(e, ptr::null_mut(), ptrs.as_mut_ptr(), -1);
            proc(e, ptr::null_mut(), ptrs.as_mut_ptr(), 0);
            proc(e, ptr::null_mut(), ptrs.as_mut_ptr(), 16);

            disp(e, EFF_CLOSE, 0, 0, ptr::null_mut(), 0.0);
        }
    }

    #[test]
    fn concurrent_control_and_audio_calls_do_not_race() {
        unsafe {
            let e = VSTPluginMain(dummy_host);
            let addr = e as usize;
            let t = std::thread::spawn(move || {
                let e = addr as *mut AEffect;
                let disp = (*e).dispatcher.unwrap();
                let setp = (*e).setParameter.unwrap();
                let getp = (*e).getParameter.unwrap();
                for i in 0..500 {
                    let v = (i % 100) as f32 / 100.0;
                    setp(e, 1, v);
                    let _ = getp(e, 1);
                    let mut ptr: *mut c_void = ptr::null_mut();
                    let n = disp(e, EFF_GET_CHUNK, 0, 0, &mut ptr as *mut _ as *mut c_void, 0.0);
                    assert_eq!(n as usize, PARAMS * 4);
                    let mut buf = [0u8; 16];
                    disp(e, EFF_GET_PARAM_DISPLAY, 0, 0, buf.as_mut_ptr() as *mut c_void, 0.0);
                }
            });
            let proc = (*e).processReplacing.unwrap();
            let mut l = [0.0f32; 64];
            let mut r = [0.0f32; 64];
            let mut ptrs = [l.as_mut_ptr(), r.as_mut_ptr()];
            for _ in 0..500 {
                proc(e, ptr::null_mut(), ptrs.as_mut_ptr(), 64);
            }
            t.join().unwrap();
            ((*e).dispatcher.unwrap())(e, EFF_CLOSE, 0, 0, ptr::null_mut(), 0.0);
        }
    }
}
