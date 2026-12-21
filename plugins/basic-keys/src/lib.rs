// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Basic Keys: the instrument that ships with Live OS (2026-12-09, tester plan step 6). Live OS
//! needs one sound it can always play: in safe mode, and for anyone who has not installed a
//! plugin yet. Ours from scratch (GPL-3.0-or-later with the rest), so it can ship anywhere.
//!
//! A VST2 instrument like any other in `/storage/VST2 Plugins`: no editor, five parameters, its
//! state is the parameters (a chunk of little-endian f32s).

pub mod synth;

use live_plugin::{export, Block, Host, Info, Params, Plugin, Step};
use synth::{display_param, Synth, DEFAULTS, NAMES, PARAMS};

pub struct BasicKeys {
    params: Params<PARAMS>,
}

impl Plugin for BasicKeys {
    // The stock MPC app shows 8 characters of a name and of a value.
    const INFO: Info = Info { name: "Basic Keys", id: *b"LvBk", params: PARAMS, name_len: 8 + 1, display_len: 8 + 1, ..Info::INSTRUMENT };
    type Audio = Synth;

    fn new(_host: Host) -> (Self, Synth) {
        (BasicKeys { params: Params::new(DEFAULTS) }, Synth::new(44100.0))
    }

    fn param(&self, i: usize) -> f32 {
        self.params.get(i)
    }

    fn set_param(&self, i: usize, v: f32) {
        self.params.set(i, v);
    }

    fn param_name(&self, i: usize) -> String {
        NAMES[i].to_string()
    }

    fn param_display(&self, i: usize) -> String {
        display_param(&self.params.all(), i)
    }

    /// The parameters as little-endian f32s.
    fn state(&self) -> Vec<u8> {
        self.params.all().iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn set_state(&self, chunk: &[u8]) {
        for (i, c) in chunk.as_chunks::<4>().0.iter().enumerate() {
            self.params.set(i, f32::from_le_bytes(*c));
        }
    }

    fn process(&self, synth: &mut Synth, block: &Block, l: &mut [f32], r: &mut [f32]) {
        synth.set_sample_rate(block.rate);
        synth.params = self.params.all();
        for step in block.steps(l.len()) {
            match step {
                Step::Render(at, len) => synth.render(l, r, at, len),
                Step::Midi(m) => synth.midi(m),
            }
        }
    }
}

export!(BasicKeys);

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::raw::c_void;
    use std::ptr;
    use live_plugin::vst2::abi::{opcodes::*, AEffect, VstIntPtr};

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
