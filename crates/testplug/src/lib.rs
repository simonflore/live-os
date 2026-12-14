// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A tiny VST2 instrument for the host's tests. Not shipped.
use std::ffi::CString;
use std::os::raw::c_void;
use std::ptr;
use vst2::abi::{flags, opcodes::*, AEffect, HostCallback, VstEvents, VstIntPtr, VstMidiEvent, VstSpeakerArrangement, MAGIC, MIDI_TYPE};
use vst2::testing::RawHostAnswers;

const PROGRAMS: [&str; 2] = ["Init", "Bright"];

#[repr(C)]
struct Instance {
    effect: AEffect, // first, so *mut AEffect == *mut Instance
    host: HostCallback,
    params: [f32; 2],
    program: i32,
    /// Opcodes in call order (-1: a process call). Written from the audio thread and the host's
    /// control thread at once, so it is lock-free.
    log: Vec<std::sync::atomic::AtomicI32>,
    log_len: std::sync::atomic::AtomicUsize,
    cwd_at_main: String,
    answers: RawHostAnswers,
    sample_rate: f32,
    pending: Vec<(i32, [u8; 3])>,
    note: Option<u8>,
    phase: f32,
    calls: u64,
    /// TESTPLUG_BUSY_US: every process call takes at least this long (a busy plugin).
    busy_us: u64,
    // Test hooks, read from the environment at creation.
    sched_file: Option<String>,
    crash_on_close: bool,
    ignore_fault_ccs: bool,
    /// Setting param 1 reloads the "patch": param 0 goes back to 0.8 (like OB-Xd's patch browser).
    param1_reloads: bool,
    /// Param 1 is an action (like a sample browser parameter): reads back 0, each set is counted
    /// and read at index 1000.
    param1_action: bool,
    param1_sets: f32,
    /// Param 1 is a select button (like M-One's Slot 1-20): every set loads that slot's program,
    /// so param 0 goes to 0.19 whatever was there; it reads back what it was given. Sets are
    /// counted and read at index 1001.
    param1_select: bool,
    param1_presses: f32,
    arrangement: [i32; 4],
    chunk: [u8; 8],
    fault: Option<Fault>,
}

/// Injected by MIDI CC 118 and 119, and acted on inside processReplacing.
#[derive(Clone, Copy)]
enum Fault {
    Abort,
    Hang,
}

unsafe fn inst<'a>(e: *mut AEffect) -> &'a mut Instance {
    &mut *(e as *mut Instance)
}

#[no_mangle]
pub unsafe extern "C" fn VSTPluginMain(host: HostCallback) -> *mut AEffect {
    if std::env::var_os("TESTPLUG_CRASH_ON_LOAD").is_some() {
        std::process::abort();
    }
    let mut inst = Box::new(Instance {
        effect: AEffect {
            magic: MAGIC,
            dispatcher: Some(dispatcher),
            process: None,
            setParameter: Some(set_parameter),
            getParameter: Some(get_parameter),
            numPrograms: 2,
            numParams: 2,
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
            uniqueID: i32::from_be_bytes(*b"tPlg"),
            version: 1000,
            processReplacing: Some(process_replacing),
            processDoubleReplacing: None,
            future: [0; 56],
        },
        host,
        params: [0.8, 0.0],
        program: 0,
        log: (0..4096).map(|_| std::sync::atomic::AtomicI32::new(0)).collect(),
        log_len: std::sync::atomic::AtomicUsize::new(0),
        cwd_at_main: std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        answers: std::mem::zeroed(),
        sample_rate: 44100.0,
        pending: Vec::with_capacity(256),
        note: None,
        phase: 0.0,
        calls: 0,
        busy_us: std::env::var("TESTPLUG_BUSY_US").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
        sched_file: std::env::var("TESTPLUG_SCHED_FILE").ok(),
        crash_on_close: std::env::var_os("TESTPLUG_CRASH_ON_CLOSE").is_some(),
        // Act like a real plugin: CC 118 and 119 are ordinary controllers, not fault triggers.
        ignore_fault_ccs: std::env::var_os("TESTPLUG_IGNORE_FAULT_CCS").is_some(),
        param1_reloads: std::env::var_os("TESTPLUG_PARAM1_RELOADS").is_some(),
        param1_action: std::env::var_os("TESTPLUG_PARAM1_ACTION").is_some(),
        param1_sets: 0.0,
        param1_select: std::env::var_os("TESTPLUG_PARAM1_SELECT").is_some(),
        param1_presses: 0.0,
        arrangement: [99; 4],
        chunk: [0; 8],
        fault: None,
    });
    match std::env::var("TESTPLUG_BAD_MAGIC").as_deref() {
        Ok("magic") => inst.effect.magic = 0,
        Ok("resvd2") => inst.effect.resvd2 = 1,
        _ => {}
    }
    let p = Box::into_raw(inst);
    (*p).effect.object = p as *mut c_void;
    let e = p as *mut AEffect;
    let a = &mut (*p).answers;
    a.version = host(e, AM_VERSION, 0, 0, ptr::null_mut(), 0.0);
    host(e, AM_GET_PRODUCT_STRING, 0, 0, a.product.as_mut_ptr() as *mut c_void, 0.0);
    host(e, AM_GET_VENDOR_STRING, 0, 0, a.vendor.as_mut_ptr() as *mut c_void, 0.0);
    let q = CString::new("receiveVstEvents").unwrap();
    a.can_receive_events = host(e, AM_CAN_DO, 0, 0, q.as_ptr() as *mut c_void, 0.0);
    e
}

impl Instance {
    fn log_op(&self, op: i32) {
        let i = self.log_len.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Some(slot) = self.log.get(i) {
            slot.store(op, std::sync::atomic::Ordering::Relaxed);
        } else {
            self.log_len.store(self.log.len(), std::sync::atomic::Ordering::Release);
        }
    }
}

unsafe fn put_str(p: *mut c_void, s: &str) {
    ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len());
    *(p as *mut u8).add(s.len()) = 0;
}

unsafe extern "C" fn dispatcher(e: *mut AEffect, op: i32, idx: i32, v: VstIntPtr, p: *mut c_void, _o: f32) -> VstIntPtr {
    if op == EFF_CLOSE {
        if inst(e).crash_on_close {
            std::process::abort();
        }
        drop(Box::from_raw(e as *mut Instance));
        return 1;
    }
    let me = inst(e);
    me.log_op(op);
    if op == EFF_OPEN {
        if let Some(f) = me.sched_file.take() {
            let mut policy = 0;
            let mut param: libc::sched_param = std::mem::zeroed();
            libc::pthread_getschedparam(libc::pthread_self(), &mut policy, &mut param);
            let _ = std::fs::write(f, policy.to_string());
        }
    }
    if op == EFF_SET_SPEAKER_ARRANGEMENT {
        let (a_in, a_out) = (v as *const VstSpeakerArrangement, p as *const VstSpeakerArrangement);
        me.arrangement = [(*a_in).type_, (*a_in).numChannels, (*a_out).type_, (*a_out).numChannels];
    }
    match op {
        EFF_SET_PROGRAM => { me.program = v as i32; 0 }
        EFF_SET_SAMPLE_RATE => { me.sample_rate = _o; 0 }
        EFF_PROCESS_EVENTS => {
            me.pending.clear();
            let evs = p as *const VstEvents;
            let list = (*evs).events.as_ptr();
            for i in 0..(*evs).numEvents as usize {
                let ev = *list.add(i) as *const VstMidiEvent;
                if (*ev).type_ == MIDI_TYPE && me.pending.len() < me.pending.capacity() {
                    let d = (*ev).midiData;
                if d[0] & 0xf0 == 0xb0 && !me.ignore_fault_ccs {
                    match d[1] {
                        118 => me.fault = Some(Fault::Abort),
                        119 => me.fault = Some(Fault::Hang),
                        _ => {}
                    }
                }
                    me.pending.push(((*ev).deltaFrames, [d[0], d[1], d[2]]));
                }
            }
            1
        }
        EFF_GET_CHUNK => {
            // Both parameters as little-endian f32.
            me.chunk[..4].copy_from_slice(&me.params[0].to_le_bytes());
            me.chunk[4..].copy_from_slice(&me.params[1].to_le_bytes());
            *(p as *mut *const u8) = me.chunk.as_ptr();
            me.chunk.len() as VstIntPtr
        }
        EFF_SET_CHUNK => {
            // Test hook: a state load that takes a while (a program with samples to read).
            if let Some(ms) = std::env::var("TESTPLUG_SLOW_SET_CHUNK_MS").ok().and_then(|v| v.parse().ok()) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            if v as usize == 8 && !p.is_null() {
                let b = std::slice::from_raw_parts(p as *const u8, 8);
                me.params[0] = f32::from_le_bytes(b[..4].try_into().unwrap());
                me.params[1] = f32::from_le_bytes(b[4..].try_into().unwrap());
            }
            0
        }
        EFF_GET_PROGRAM => me.program as VstIntPtr,
        EFF_GET_PROGRAM_NAME => { put_str(p, PROGRAMS.get(me.program as usize).copied().unwrap_or("")); 1 }
        EFF_GET_PARAM_NAME => { put_str(p, ["Level", "Tone"].get(idx as usize).copied().unwrap_or("")); 1 }
        EFF_GET_PARAM_LABEL => { put_str(p, "%"); 1 }
        EFF_GET_PARAM_DISPLAY => {
            let v = get_parameter(e, idx);
            put_str(p, &format!("{:.0}", v * 100.0));
            1
        }
        EFF_GET_PROGRAM_NAME_INDEXED => match PROGRAMS.get(idx as usize) {
            Some(n) => { put_str(p, n); 1 }
            None => 0,
        },
        EFF_GET_EFFECT_NAME => { put_str(p, "TestPlug"); 1 }
        // The native panel query call ("S4Q1"): answers {"ok":true,"echo":<question>}, and a long
        // answer for {"q":"big"}, so a host's buffer growing is tested.
        50 if idx == 0x5334_5131 && !p.is_null() => {
            // Test hook: a query that takes a while (a large plugin writes its parameters as JSON).
            if let Some(ms) = std::env::var("TESTPLUG_SLOW_QUERY_MS").ok().and_then(|v| v.parse().ok()) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let q = std::ffi::CStr::from_ptr(p as *const std::ffi::c_char).to_string_lossy().into_owned();
            let a = if q.contains("\"big\"") {
                format!("{{\"ok\":true,\"pad\":\"{}\"}}", "x".repeat(100_000))
            } else {
                format!("{{\"ok\":true,\"echo\":{q}}}")
            };
            let cap = v as usize;
            if a.len() < cap {
                std::ptr::copy_nonoverlapping(a.as_ptr(), p as *mut u8, a.len());
                *(p as *mut u8).add(a.len()) = 0;
            }
            a.len() as VstIntPtr
        }
        EFF_GET_PLUG_CATEGORY => 2,
        EFF_CAN_BE_AUTOMATED => 1,
        EFF_GET_VST_VERSION => 2400,
        _ => 0,
    }
}

unsafe extern "C" fn set_parameter(e: *mut AEffect, i: i32, v: f32) {
    let me = inst(e);
    if i == 1 && me.param1_action {
        me.param1_sets += 1.0;
        return;
    }
    if let Some(p) = me.params.get_mut(i as usize) {
        *p = v;
    }
    if i == 1 && me.param1_reloads {
        me.params[0] = 0.8;
    }
    if i == 1 && me.param1_select {
        me.param1_presses += 1.0;
        me.params[0] = 0.19;
    }
}

unsafe extern "C" fn get_parameter(e: *mut AEffect, i: i32) -> f32 {
    let me = inst(e);
    if me.param1_action {
        match i {
            1 => return 0.0,
            1000 => return me.param1_sets,
            _ => {}
        }
    }
    if i == 1001 {
        return me.param1_presses;
    }
    me.params.get(i as usize).copied().unwrap_or(0.0)
}

#[no_mangle]
pub unsafe extern "C" fn testplug_opcodes(e: *mut AEffect, out: *mut i32, cap: usize) -> usize {
    let me = inst(e);
    let n = me.log_len.load(std::sync::atomic::Ordering::Acquire).min(me.log.len()).min(cap);
    for (i, op) in me.log[..n].iter().enumerate() {
        *out.add(i) = op.load(std::sync::atomic::Ordering::Relaxed);
    }
    n
}

#[no_mangle]
pub unsafe extern "C" fn testplug_cwd_at_main(e: *mut AEffect, out: *mut u8, cap: usize) -> usize {
    let s = &inst(e).cwd_at_main;
    let n = s.len().min(cap);
    ptr::copy_nonoverlapping(s.as_ptr(), out, n);
    n
}

#[no_mangle]
pub unsafe extern "C" fn testplug_host_answers(e: *mut AEffect, out: *mut RawHostAnswers) {
    ptr::copy_nonoverlapping(&inst(e).answers, out, 1);
}

/// One sine voice, last-note priority, no release; CC 120 and 123 silence it. Param 0 is the
/// gain. Param 1 > 0 busy-waits `param1 * 2000` µs inside every 100th call: an injected CPU spike.
unsafe extern "C" fn process_replacing(e: *mut AEffect, _in: *mut *mut f32, out: *mut *mut f32, frames: i32) {
    let me = inst(e);
    me.log_op(-1);
    me.calls += 1;
    match me.fault {
        Some(Fault::Abort) => std::process::abort(),
        Some(Fault::Hang) => loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
        },
        None => {}
    }
    if me.busy_us > 0 {
        let until = std::time::Instant::now() + std::time::Duration::from_micros(me.busy_us);
        while std::time::Instant::now() < until {
            std::hint::spin_loop();
        }
    }
    if me.params[1] > 0.0 && me.calls % 100 == 0 {
        let until = std::time::Instant::now() + std::time::Duration::from_micros((me.params[1] * 2000.0) as u64);
        while std::time::Instant::now() < until {
            std::hint::spin_loop();
        }
    }
    let l = std::slice::from_raw_parts_mut(*out, frames as usize);
    let r = std::slice::from_raw_parts_mut(*out.add(1), frames as usize);
    let gain = me.params[0] * 0.5;
    for f in 0..frames as usize {
        for (delta, d) in me.pending.iter() {
            if *delta as usize == f {
                match (d[0] & 0xf0, d[2]) {
                    (0x90, v) if v > 0 => { me.note = Some(d[1]); }
                    (0x80, _) | (0x90, _) => { if me.note == Some(d[1]) { me.note = None; } }
                    // All sound off and all notes off, as a real plugin honours them.
                    (0xb0, _) if d[1] == 120 || d[1] == 123 => { me.note = None; }
                    _ => {}
                }
            }
        }
        let s = match me.note {
            Some(n) => {
                let hz = 440.0 * 2f32.powf((n as f32 - 69.0) / 12.0);
                me.phase = (me.phase + hz / me.sample_rate).fract();
                (me.phase * std::f32::consts::TAU).sin() * gain
            }
            None => 0.0,
        };
        l[f] = s;
        r[f] = s;
    }
    me.pending.clear();
}

#[no_mangle]
pub unsafe extern "C" fn testplug_speaker_arrangement(e: *mut AEffect, out: *mut i32) {
    ptr::copy_nonoverlapping(inst(e).arrangement.as_ptr(), out, 4);
}
