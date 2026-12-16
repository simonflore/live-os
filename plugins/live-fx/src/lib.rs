// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live FX: the FX rack that ships with Live OS (2026-12-15). Ours from scratch
//! (GPL-3.0-or-later with the rest), so anyone running Live OS has the rack screens, a sound's
//! own effects and the shared sends without any other plugin.
//!
//! A VST2 effect like any other in `/storage/VST2 Plugins`, with the parameters Live OS's rack
//! screens drive (`rig::fxunits`): eight units in series, each a Type and six knobs, then one
//! Clock per unit (on: its time follows the host's tempo). The Type's value picks one of the 52
//! types in `types::TYPES`; a knob a type does not use is named "Unit N Knob K". No editor; the
//! state is the parameters.

pub mod dsp;
pub mod types;
pub mod units;

use std::cell::UnsafeCell;
use std::os::raw::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use types::{type_of, Algo, TYPES};
use units::{Ctx, Unit};
use vst2::abi::{flags, opcodes::*, time_flags, AEffect, HostCallback, VstIntPtr, VstTimeInfo, MAGIC};

/// Units in the rack, and parameters per unit (Type and six knobs).
pub const UNITS: usize = 8;
pub const PER_UNIT: usize = 7;
/// The Clocks come after the units' parameters.
pub const CLOCKS: usize = UNITS * PER_UNIT;
pub const PARAMS: usize = CLOCKS + UNITS;
/// A knob's value where it starts: the middle, as Live OS sets a clean rack.
pub const MIDDLE: f32 = 64.0 / 127.0;

/// The name, display and value of parameter `i` with `params` as they are.
pub fn param_name(params: &[f32; PARAMS], i: usize) -> String {
    if i >= CLOCKS {
        return format!("Unit {} Clock", i - CLOCKS + 1);
    }
    let (u, slot) = (i / PER_UNIT, i % PER_UNIT);
    if slot == 0 {
        return format!("Unit {} Type", u + 1);
    }
    let t = &TYPES[type_of(params[u * PER_UNIT])];
    match t.knobs.get(slot - 1) {
        Some((name, _)) => format!("Unit {} {name}", u + 1),
        None => format!("Unit {} Knob {slot}", u + 1),
    }
}

/// What the screen shows for parameter `i`.
pub fn param_display(params: &[f32; PARAMS], i: usize) -> String {
    let Some(&v) = params.get(i) else { return String::new() };
    if i >= CLOCKS {
        return if v >= 0.5 { "On" } else { "Off" }.to_string();
    }
    let (u, slot) = (i / PER_UNIT, i % PER_UNIT);
    let t = &TYPES[type_of(params[u * PER_UNIT])];
    if slot == 0 {
        return t.name.to_string();
    }
    let clocked = params[CLOCKS + u] >= 0.5;
    match (t.algo, t.knobs.get(slot - 1)) {
        // A reverb's Decay reads in seconds, its type's own range.
        (Algo::Reverb(room), Some(_)) if slot == 1 => format!("{:.1} s", dsp::expo(v, room.decay.0, room.decay.1)),
        (_, Some((_, k))) => k.display(v, clocked),
        (_, None) => String::new(),
    }
}

/// The values a new rack starts with: every unit Off, its knobs in the middle, no Clocks.
pub fn defaults() -> [f32; PARAMS] {
    std::array::from_fn(|i| if i >= CLOCKS || i % PER_UNIT == 0 { 0.0 } else { MIDDLE })
}

/// The rack's sound: its units, in series.
pub struct Rack {
    pub rate: f32,
    units: Vec<Unit>,
}

impl Rack {
    pub fn new(rate: f32) -> Rack {
        Rack { rate, units: (0..UNITS).map(|_| Unit::new(rate)).collect() }
    }

    /// Runs `l`/`r` through every unit that is on, in place, at tempo `bpm`.
    pub fn process(&mut self, params: &[f32; PARAMS], bpm: f32, l: &mut [f32], r: &mut [f32]) {
        for (u, unit) in self.units.iter_mut().enumerate() {
            let base = u * PER_UNIT;
            unit.set_type(type_of(params[base]));
            if unit.ty() == 0 {
                continue;
            }
            let k: [f32; 6] = std::array::from_fn(|i| params[base + 1 + i]);
            let ctx = Ctx { rate: self.rate, bpm, clocked: params[CLOCKS + u] >= 0.5 };
            unit.process(&k, &ctx, l, r);
        }
        for x in l.iter_mut().chain(r.iter_mut()) {
            if !x.is_finite() {
                *x = 0.0;
            }
        }
    }
}

struct AudioState {
    rack: Rack,
}

#[repr(C)]
struct Instance {
    effect: AEffect, // first, so *mut AEffect == *mut Instance
    host: HostCallback,
    /// Shared parameter values (f32 bits), lock-free so control and audio threads never alias.
    params: [AtomicU32; PARAMS],
    sample_rate: AtomicU32,
    /// Audio-thread-only state.
    audio: UnsafeCell<AudioState>,
}

impl Instance {
    fn load(&self, i: usize) -> f32 {
        f32::from_bits(self.params[i].load(Ordering::Relaxed))
    }
    fn load_all(&self) -> [f32; PARAMS] {
        std::array::from_fn(|i| self.load(i))
    }
    fn store(&self, i: usize, v: f32) {
        if i < PARAMS && v.is_finite() {
            self.params[i].store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }
    /// The host's tempo, if it says.
    unsafe fn tempo(&self) -> Option<f32> {
        let e = &self.effect as *const AEffect as *mut AEffect;
        let p = (self.host)(e, AM_GET_TIME, 0, time_flags::TEMPO_VALID as VstIntPtr, ptr::null_mut(), 0.0) as *const VstTimeInfo;
        if p.is_null() {
            return None;
        }
        let t = &*p;
        (t.flags & time_flags::TEMPO_VALID != 0 && t.tempo.is_finite() && t.tempo > 0.0).then_some(t.tempo as f32)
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
pub unsafe extern "C" fn VSTPluginMain(host: HostCallback) -> *mut AEffect {
    let start = defaults();
    let rate = 48_000.0f32;
    let inst = Box::new(Instance {
        effect: AEffect {
            magic: MAGIC,
            dispatcher: Some(dispatcher),
            process: None,
            setParameter: Some(set_parameter),
            getParameter: Some(get_parameter),
            numPrograms: 1,
            numParams: PARAMS as i32,
            numInputs: 2,
            numOutputs: 2,
            flags: flags::CAN_REPLACING,
            resvd1: 0,
            resvd2: 0,
            initialDelay: 0,
            realQualities: 0,
            offQualities: 0,
            ioRatio: 1.0,
            object: ptr::null_mut(),
            user: ptr::null_mut(),
            uniqueID: i32::from_be_bytes(*b"LvFx"),
            version: 100,
            processReplacing: Some(process_replacing),
            processDoubleReplacing: None,
            future: [0; 56],
        },
        host,
        params: std::array::from_fn(|i| AtomicU32::new(start[i].to_bits())),
        sample_rate: AtomicU32::new(rate.to_bits()),
        audio: UnsafeCell::new(AudioState { rack: Rack::new(rate) }),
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

unsafe extern "C" fn dispatcher(e: *mut AEffect, op: i32, idx: i32, _v: VstIntPtr, p: *mut c_void, opt: f32) -> VstIntPtr {
    if e.is_null() {
        return 0;
    }
    if op == EFF_CLOSE {
        drop(Box::from_raw(e as *mut Instance));
        return 1;
    }
    let Some(me) = inst(e) else { return 0 };
    let idx = usize::try_from(idx).ok().filter(|&i| i < PARAMS);
    match op {
        EFF_SET_SAMPLE_RATE => {
            // Hosts set the rate while the plugin is suspended, before any audio: the rack is
            // built again for it (its pools are sized by the rate).
            if opt.is_finite() && opt > 0.0 && f32::from_bits(me.sample_rate.load(Ordering::Relaxed)) != opt {
                me.sample_rate.store(opt.to_bits(), Ordering::Relaxed);
                (*me.audio.get()).rack = Rack::new(opt);
            }
            0
        }
        EFF_GET_PROGRAM => 0,
        EFF_GET_PROGRAM_NAME | EFF_GET_PROGRAM_NAME_INDEXED if !p.is_null() => {
            put_str(p, "Live FX", vst2::abi::MAX_PROG_NAME_LEN);
            1
        }
        EFF_GET_PARAM_NAME if !p.is_null() => {
            put_str(p, &idx.map(|i| param_name(&me.load_all(), i)).unwrap_or_default(), vst2::abi::MAX_PARAM_STR_LEN);
            1
        }
        EFF_GET_PARAM_LABEL if !p.is_null() => {
            put_str(p, "", 8);
            1
        }
        EFF_GET_PARAM_DISPLAY if !p.is_null() => {
            put_str(p, &idx.map(|i| param_display(&me.load_all(), i)).unwrap_or_default(), vst2::abi::MAX_PARAM_STR_LEN);
            1
        }
        EFF_GET_EFFECT_NAME | EFF_GET_PRODUCT_STRING if !p.is_null() => {
            put_str(p, "Live FX", vst2::abi::MAX_EFFECT_NAME_LEN);
            1
        }
        EFF_GET_VENDOR_STRING if !p.is_null() => {
            put_str(p, "Live OS", vst2::abi::MAX_VENDOR_STR_LEN);
            1
        }
        EFF_GET_VENDOR_VERSION => 100,
        EFF_GET_PLUG_CATEGORY => 1, // kPlugCategEffect
        EFF_CAN_BE_AUTOMATED => 1,
        EFF_GET_VST_VERSION => 2400,
        // A reverb's tail, at most: the longest cathedral.
        EFF_GET_TAIL_SIZE => (f32::from_bits(me.sample_rate.load(Ordering::Relaxed)) * 12.0) as VstIntPtr,
        _ => 0,
    }
}

unsafe extern "C" fn set_parameter(e: *mut AEffect, i: i32, v: f32) {
    let Some(me) = inst(e) else { return };
    if let Ok(i) = usize::try_from(i) {
        me.store(i, v);
    }
}

unsafe extern "C" fn get_parameter(e: *mut AEffect, i: i32) -> f32 {
    let Some(me) = inst(e) else { return 0.0 };
    usize::try_from(i).ok().filter(|&i| i < PARAMS).map(|i| me.load(i)).unwrap_or(0.0)
}

unsafe extern "C" fn process_replacing(e: *mut AEffect, input: *mut *mut f32, out: *mut *mut f32, frames: i32) {
    let Some(me) = inst(e) else { return };
    if out.is_null() || frames <= 0 {
        return;
    }
    let (out_l, out_r) = (*out, *out.add(1));
    if out_l.is_null() || out_r.is_null() {
        return;
    }
    let n = frames as usize;
    // The input to the output first (they may be the same buffers), then the rack in place.
    let (in_l, in_r) = if input.is_null() { (ptr::null_mut(), ptr::null_mut()) } else { (*input, *input.add(1)) };
    for (src, dst) in [(in_l, out_l), (in_r, out_r)] {
        if src.is_null() {
            ptr::write_bytes(dst, 0, n);
        } else if src != dst {
            ptr::copy(src, dst, n);
        }
    }
    let l = std::slice::from_raw_parts_mut(out_l, n);
    let r = std::slice::from_raw_parts_mut(out_r, n);
    let bpm = me.tempo().unwrap_or(120.0);
    let audio = &mut *me.audio.get();
    audio.rack.process(&me.load_all(), bpm, l, r);
}

#[cfg(test)]
mod tests;
