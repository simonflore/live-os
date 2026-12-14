// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Signalsmith Stretch (Geraint Luff / Signalsmith Audio, MIT; vendored in `cpp/`), stereo.
//!
//! Lines up as the library does: after `seek` with input that ends at source position
//! `p + input_latency()`, `process` hands out audio whose frame `j` is source position
//! `p + (j - output_latency()) * rate`, where `rate` is input frames per output frame.

use std::os::raw::{c_double, c_float, c_int};

#[repr(C)]
struct Raw {
    _p: [u8; 0],
}

extern "C" {
    fn live_stretch_new(sample_rate: c_float, cheaper: c_int) -> *mut Raw;
    fn live_stretch_free(h: *mut Raw);
    fn live_stretch_reset(h: *mut Raw);
    fn live_stretch_input_latency(h: *mut Raw) -> c_int;
    fn live_stretch_output_latency(h: *mut Raw) -> c_int;
    fn live_stretch_seek(h: *mut Raw, l: *const c_float, r: *const c_float, n: c_int, rate: c_double);
    fn live_stretch_process(h: *mut Raw, l: *const c_float, r: *const c_float, n_in: c_int, ol: *mut c_float, or: *mut c_float, n_out: c_int);
}

/// One stereo stretcher.
pub struct Stretch {
    h: *mut Raw,
    cheaper: bool,
}

// SAFETY: the instance is only used through `&mut self`, from one thread at a time.
unsafe impl Send for Stretch {}

impl Stretch {
    /// The library's default preset, or its cheaper one (about two thirds of the work).
    pub fn new(sample_rate: f32, cheaper: bool) -> Stretch {
        // SAFETY: returns a fresh instance, freed in Drop.
        let h = unsafe { live_stretch_new(sample_rate, cheaper as c_int) };
        assert!(!h.is_null());
        Stretch { h, cheaper }
    }

    pub fn cheaper(&self) -> bool {
        self.cheaper
    }

    /// Forget all input and output (allocates nothing).
    pub fn reset(&mut self) {
        unsafe { live_stretch_reset(self.h) }
    }

    pub fn input_latency(&self) -> usize {
        unsafe { live_stretch_input_latency(self.h).max(0) as usize }
    }

    pub fn output_latency(&self) -> usize {
        unsafe { live_stretch_output_latency(self.h).max(0) as usize }
    }

    /// Input before the position to start from ("pre-roll"), ending `input_latency()` frames
    /// after it; `rate` is the playback rate to come.
    pub fn seek(&mut self, l: &[f32], r: &[f32], rate: f64) {
        let n = l.len().min(r.len());
        unsafe { live_stretch_seek(self.h, l.as_ptr(), r.as_ptr(), n as c_int, rate) }
    }

    /// `l`/`r` in, `ol`/`or` filled; the rate is their lengths' ratio.
    pub fn process(&mut self, l: &[f32], r: &[f32], ol: &mut [f32], or: &mut [f32]) {
        let n_in = l.len().min(r.len());
        let n_out = ol.len().min(or.len());
        unsafe { live_stretch_process(self.h, l.as_ptr(), r.as_ptr(), n_in as c_int, ol.as_mut_ptr(), or.as_mut_ptr(), n_out as c_int) }
    }
}

impl Drop for Stretch {
    fn drop(&mut self) {
        unsafe { live_stretch_free(self.h) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine stretched to 0.9 speed keeps its pitch: zero crossings per second stay the same.
    #[test]
    fn stretching_keeps_the_pitch() {
        let sr = 44100.0;
        let f = 440.0;
        let src: Vec<f32> = (0..sr as usize * 2).map(|i| (i as f32 * f * std::f32::consts::TAU / sr).sin() * 0.5).collect();
        let mut s = Stretch::new(sr, false);
        let (lat_in, rate) = (s.input_latency(), 0.9);
        s.seek(&src[..lat_in], &src[..lat_in], rate);
        let n_out = 44100usize;
        let n_in = (n_out as f64 * rate) as usize;
        let (mut ol, mut or) = (vec![0.0; n_out], vec![0.0; n_out]);
        s.process(&src[lat_in..lat_in + n_in], &src[lat_in..lat_in + n_in], &mut ol, &mut or);
        let tail = &ol[n_out / 2..];
        let crossings = tail.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let hz = crossings as f32 / (tail.len() as f32 / sr);
        assert!((hz - f).abs() < 5.0, "pitch kept: {hz} Hz");
    }
}
