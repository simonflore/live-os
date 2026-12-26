// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use super::*;
use std::f32::consts::TAU;

const RATE: f32 = 48_000.0;

/// A rack with unit 0 of type `t` and knobs `k` (None: the middle).
fn params(t: usize, k: [Option<f32>; 6]) -> [f32; PARAMS] {
    let mut p = defaults();
    p[0] = rig::fxunits::type_value(t);
    for (i, v) in k.iter().enumerate() {
        if let Some(v) = v {
            p[1 + i] = *v;
        }
    }
    p
}

fn by_name(n: &str) -> usize {
    TYPES.iter().position(|t| t.name == n).unwrap()
}

/// Runs `input` (mono to both sides) through a rack set by `p`, 128 at a time.
fn run(p: &[f32; PARAMS], input: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let mut rack = Rack::new(RATE);
    let (mut l, mut r) = (input.to_vec(), input.to_vec());
    for (a, b) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
        rack.process(p, 120.0, a, b);
    }
    (l, r)
}

fn impulse(n: usize) -> Vec<f32> {
    let mut x = vec![0.0; n];
    x[0] = 1.0;
    x
}

fn sine(hz: f32, n: usize, amp: f32) -> Vec<f32> {
    (0..n).map(|i| amp * (TAU * hz * i as f32 / RATE).sin()).collect()
}

fn energy(x: &[f32]) -> f32 {
    x.iter().map(|v| v * v).sum()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

#[test]
fn a_clean_rack_passes_the_sound_untouched() {
    let x = sine(440.0, 4800, 0.5);
    let (l, r) = run(&defaults(), &x);
    assert_eq!(l, x);
    assert_eq!(r, x);
}

#[test]
fn every_type_stays_finite_and_in_bounds_and_goes_quiet_after_silence() {
    let n = (RATE * 1.0) as usize;
    let mut x = sine(220.0, n, 0.5);
    x.extend(vec![0.0; (RATE * 14.0) as usize]);
    for t in 1..TYPES.len() {
        let (l, r) = run(&params(t, [None; 6]), &x);
        assert!(l.iter().chain(&r).all(|v| v.is_finite()), "{}", TYPES[t].name);
        let pk = peak(&l).max(peak(&r));
        assert!(pk < 4.0, "{} peaks at {pk}", TYPES[t].name);
        assert!(pk > 0.01, "{} is silent", TYPES[t].name);
        let tail = &l[l.len() - 4800..];
        assert!(peak(tail) < 1e-3, "{} still sounds 14 s after the input stopped: {}", TYPES[t].name, peak(tail));
    }
}

#[test]
fn every_type_at_every_knob_end_stays_finite() {
    let x = sine(330.0, 9600, 0.9);
    for t in 1..TYPES.len() {
        for v in [0.0, 1.0] {
            let mut p = params(t, [Some(v); 6]);
            p[CLOCKS] = v;
            let (l, r) = run(&p, &x);
            assert!(l.iter().chain(&r).all(|v| v.is_finite() && v.abs() < 16.0), "{} at {v}", TYPES[t].name);
        }
    }
}

#[test]
fn a_reverb_rings_longer_with_more_decay_and_mix_at_zero_is_dry() {
    let hall = by_name("Reverb Hall");
    let x = impulse((RATE * 4.0) as usize);
    let tail = |d: f32| {
        let (l, _) = run(&params(hall, [Some(d), None, None, Some(1.0), None, None]), &x);
        energy(&l[(RATE * 2.0) as usize..])
    };
    assert!(tail(1.0) > tail(0.0) * 10.0, "long {} short {}", tail(1.0), tail(0.0));
    let (l, _) = run(&params(hall, [None, None, None, Some(0.0), None, None]), &x);
    assert!((l[0] - 1.0).abs() < 1e-6 && energy(&l[1..]) < 1e-9, "dry only");
}

#[test]
fn every_reverb_has_a_tail_and_the_spring_chirps() {
    let x = impulse((RATE * 1.0) as usize);
    for t in TYPES.iter().enumerate().filter(|(_, t)| matches!(t.algo, Algo::Reverb(_))).map(|(i, _)| i) {
        let (l, r) = run(&params(t, [None, None, None, Some(1.0), None, None]), &x);
        let e = energy(&l[2400..]) + energy(&r[2400..]);
        assert!(e > 1e-3, "{}: {e}", TYPES[t].name);
        assert!(energy(&l) > 0.0 && l != r, "{} is stereo", TYPES[t].name);
    }
}

#[test]
fn a_delay_echoes_after_its_time_and_follows_the_tempo_when_clocked() {
    let d = by_name("Delay Normal");
    let x = impulse(RATE as usize);
    // Clocked at 120: the knob's 1/4 is half a second.
    let mut p = params(d, [Some(0.6), Some(0.0), Some(1.0), Some(1.0), Some(0.0), None]);
    p[CLOCKS] = 1.0;
    let (l, _) = run(&p, &x);
    let at = 100 + l[100..].iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
    assert!((at as i64 - 24_000).abs() <= 2, "echo at {at}");
    // Ping-pong: the first echo on the left only, the next on the right.
    let mut p = params(d, [Some(0.0), Some(0.8), Some(1.0), Some(1.0), Some(1.0), None]);
    p[CLOCKS] = 0.0;
    let (l, r) = run(&p, &x);
    let first = (0.02 * RATE) as usize;
    assert!(l[first - 3..first + 3].iter().any(|v| v.abs() > 0.1), "left first");
    assert!(r[first - 3..first + 3].iter().all(|v| v.abs() < 1e-3), "not right first");
    assert!(r[2 * first - 3..2 * first + 3].iter().any(|v| v.abs() > 0.05), "then right");
}

#[test]
fn the_compressor_holds_loud_playing_down() {
    let c = by_name("Comp Normal");
    let loud = sine(200.0, RATE as usize, 0.9);
    let quiet = sine(200.0, RATE as usize, 0.05);
    let p = params(c, [Some(1.0), None, None, Some(MIDDLE), None, None]);
    let (lo, _) = run(&p, &loud);
    let (qo, _) = run(&p, &quiet);
    let ratio_in = 0.9 / 0.05;
    let ratio_out = peak(&lo[24_000..]) / peak(&qo[24_000..]);
    assert!(ratio_out < ratio_in / 3.0, "in {ratio_in} out {ratio_out}");
}

#[test]
fn the_eq_in_the_middle_changes_nothing_and_its_bass_lifts_the_bass() {
    let eq = by_name("3-Band EQ");
    let x = sine(80.0, RATE as usize, 0.3);
    let (flat, _) = run(&params(eq, [None; 6]), &x);
    assert!(flat.iter().zip(&x).all(|(a, b)| (a - b).abs() < 1e-4));
    let (up, _) = run(&params(eq, [Some(1.0), None, None, None, None, None]), &x);
    assert!(peak(&up[24_000..]) > 0.3 * 3.0, "+15 dB at 80 Hz: {}", peak(&up[24_000..]));
}

#[test]
fn the_low_pass_takes_the_highs_away() {
    let f = by_name("Filter LP24");
    let x = sine(5000.0, RATE as usize, 0.5);
    let (y, _) = run(&params(f, [Some(0.2), Some(0.0), None, Some(0.0), None, None]), &x);
    assert!(peak(&y[24_000..]) < 0.01, "{}", peak(&y[24_000..]));
}

#[test]
fn the_tremolo_moves_the_level_and_the_pan_moves_the_sides_apart() {
    let x = vec![0.5; RATE as usize];
    let (l, _) = run(&params(by_name("Mod1 Tremolo Soft"), [Some(0.6), Some(1.0), None, None, None, None]), &x);
    assert!(l.iter().fold(1.0f32, |m, v| m.min(*v)) < 0.05);
    let (l, r) = run(&params(by_name("Mod1 Auto-Pan Soft"), [Some(0.6), Some(1.0), None, None, None, None]), &x);
    assert!(l.iter().zip(&r).any(|(a, b)| (a - b).abs() > 0.4));
}

#[test]
fn the_rotary_spins_up_and_stop_lets_it_rest() {
    let rot = by_name("Rotary");
    let x = sine(1500.0, (RATE * 3.0) as usize, 0.5);
    let wobble = |speed: f32| {
        let (l, _) = run(&params(rot, [Some(speed), Some(0.0), None, None, None, None]), &x);
        // How much the level swings in the last second (the horn's turning).
        let s = &l[(RATE * 2.0) as usize..];
        let env: Vec<f32> = s.chunks(240).map(peak).collect();
        env.iter().cloned().fold(0.0, f32::max) - env.iter().cloned().fold(1.0, f32::min)
    };
    assert!(wobble(1.0) > 0.05, "fast: {}", wobble(1.0));
    assert!(wobble(0.0) < 0.02, "stopped: {}", wobble(0.0));
}

#[test]
fn a_type_change_mid_note_neither_clicks_out_of_bounds_nor_keeps_old_sound() {
    let mut rack = Rack::new(RATE);
    let x = sine(440.0, 128, 0.5);
    let mut p = params(by_name("Delay Normal"), [Some(0.3), Some(0.9), None, Some(1.0), None, None]);
    for _ in 0..200 {
        let (mut l, mut r) = (x.clone(), x.clone());
        rack.process(&p, 120.0, &mut l, &mut r);
    }
    p[0] = rig::fxunits::type_value(by_name("3-Band EQ"));
    let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
    rack.process(&p, 120.0, &mut l, &mut r);
    assert_eq!(peak(&l), 0.0, "the delay's echoes went with it");
}

#[test]
fn live_os_takes_it_for_a_rack_and_reads_its_types_and_knobs() {
    let mut p = defaults();
    p[0] = rig::fxunits::type_value(by_name("Amp Twin Type I"));
    p[PER_UNIT] = rig::fxunits::type_value(by_name("Comp Normal"));
    let names: Vec<String> = (0..PARAMS).map(|i| param_name(&p, i)).collect();
    assert!(rig::fxunits::is_rack(&names));
    assert_eq!(names[1], "Unit 1 Drive");
    assert_eq!(names[6], "Unit 1 Knob 6", "the amp has five knobs");
    let s = rig::fxunits::sections(&names);
    assert_eq!((s[0].start, s[0].end), (1, 6));
    assert_eq!((s[1].start, s[1].end), (8, 12));
    assert!(s[2].is_empty());
    assert_eq!(param_display(&p, 0), "Amp Twin Type I");
    assert_eq!(rig::fxunits::by_name(&param_display(&p, 0)), Some(by_name("Amp Twin Type I")));
    assert_eq!(param_display(&p, 2), "+0.0 dB");
    assert_eq!(param_display(&p, CLOCKS), "Off");
    assert_eq!(names[CLOCKS], "Unit 1 Clock");
    // A clean rack as Live OS builds it is this plugin's own start.
    let clean = rig::fxunits::clean_state();
    for (i, v) in clean.params {
        assert_eq!(defaults()[i as usize], v, "param {i}");
    }
}

#[test]
fn a_hall_decay_reads_in_seconds() {
    let p = params(by_name("Reverb Hall"), [Some(0.0), None, None, None, None, None]);
    assert_eq!(param_display(&p, 1), "1.0 s");
}

#[test]
fn hall_reverb_cuts_sub_bass_mud_from_its_wet_tail() {
    // 100% wet Hall reverb: 45 Hz sub-bass should feed far less tail energy than 1 kHz.
    let p = params(by_name("Reverb Hall"), [Some(0.6), Some(0.8), Some(0.0), Some(1.0), None, None]);
    let (low_l, _) = run(&p, &sine(45.0, 24_000, 0.5));
    let (mid_l, _) = run(&p, &sine(1000.0, 24_000, 0.5));
    assert!(energy(&low_l[8000..]) < energy(&mid_l[8000..]) * 0.25, "sub-bass mud should be high-passed");
}

#[test]
fn rotary_keeps_am_throb_when_summed_to_mono() {
    // Fast rotary, zero drive, full width: summing (L+R)*0.5 must still show clear AM modulation.
    let p = params(by_name("Rotary"), [Some(1.0), Some(0.0), Some(0.5), Some(1.0), Some(1.0), None]);
    let (l, r) = run(&p, &sine(1200.0, 48_000, 0.5));
    let mono: Vec<f32> = l[24_000..].iter().zip(&r[24_000..]).map(|(a, b)| 0.5 * (a + b)).collect();
    // Measure RMS in 20 ms chunks (about 1/7 of a fast horn cycle): peak chunk must clearly exceed trough chunk.
    let chunks: Vec<f32> = mono.chunks(960).map(|c| (energy(c) / c.len() as f32).sqrt()).collect();
    let hi = chunks.iter().copied().fold(0.0f32, f32::max);
    let lo = chunks.iter().copied().fold(f32::MAX, f32::min);
    assert!(hi > lo * 1.15, "mono rotary should keep AM modulation, got hi={hi} lo={lo}");
}

#[test]
fn every_amp_model_starts_silent_without_cold_start_pop_and_survives_inf() {
    let silence = vec![0.0f32; 512];
    for name in ["Amp Clean", "Amp Twin Type I", "Amp Twin Type II", "Amp JC Type I", "Amp JC Type II", "Amp Small Speaker", "Amp Very Small Speaker"] {
        let p = params(by_name(name), [Some(0.8), None, None, None, None, None]);
        let (l, r) = run(&p, &silence);
        assert!(peak(&l).max(peak(&r)) < 1e-6, "{name} popped on silence: peak={}", peak(&l).max(peak(&r)));
        let mut spike = vec![0.0f32; 512];
        spike[0] = f32::INFINITY;
        spike[1] = f32::NEG_INFINITY;
        let (sl, sr) = run(&p, &spike);
        assert!(sl.iter().chain(&sr).all(|v| v.is_finite()), "{name} leaked NaN/Inf");
    }
}

mod ffi {
    use super::*;
    use live_plugin::vst2::abi::{opcodes::*, time_flags, AEffect, VstIntPtr, VstTimeInfo};
    use std::os::raw::c_void;
    use std::ptr;

    unsafe extern "C" fn host(_e: *mut AEffect, op: i32, _i: i32, _v: VstIntPtr, _p: *mut c_void, _o: f32) -> VstIntPtr {
        static mut T: VstTimeInfo = VstTimeInfo { samplePos: 0.0, sampleRate: 48_000.0, nanoSeconds: 0.0, ppqPos: 0.0, tempo: 90.0, barStartPos: 0.0, cycleStartPos: 0.0, cycleEndPos: 0.0, timeSigNumerator: 4, timeSigDenominator: 4, smpteOffset: 0, smpteFrameRate: 0, samplesToNextClock: 0, flags: time_flags::TEMPO_VALID };
        if op == AM_GET_TIME {
            ptr::addr_of_mut!(T) as VstIntPtr
        } else {
            0
        }
    }

    #[test]
    fn it_survives_bad_calls() {
        unsafe {
            let e = VSTPluginMain(host);
            let disp = (*e).dispatcher.unwrap();
            let (setp, getp, proc) = ((*e).setParameter.unwrap(), (*e).getParameter.unwrap(), (*e).processReplacing.unwrap());
            disp(e, EFF_SET_SAMPLE_RATE, 0, 0, ptr::null_mut(), 44_100.0);
            setp(e, 0, f32::NAN);
            assert_eq!(getp(e, 0), 0.0);
            setp(e, 0, rig::fxunits::type_value(9) as f32);
            let mut buf = [0u8; 64];
            disp(e, EFF_GET_PARAM_DISPLAY, 0, 0, buf.as_mut_ptr() as *mut c_void, 0.0);
            assert!(std::ffi::CStr::from_ptr(buf.as_ptr() as *const _).to_str().unwrap().starts_with("Reverb Hall"));
            disp(e, EFF_GET_PARAM_NAME, 9999, 0, buf.as_mut_ptr() as *mut c_void, 0.0);
            // In and out the same buffers, as some hosts give them.
            let (mut l, mut r) = ([0.5f32; 64], [0.5f32; 64]);
            let mut io = [l.as_mut_ptr(), r.as_mut_ptr()];
            proc(e, io.as_mut_ptr(), io.as_mut_ptr(), 64);
            assert!(l.iter().all(|v| v.is_finite()));
            proc(e, ptr::null_mut(), io.as_mut_ptr(), 64);
            proc(e, ptr::null_mut(), ptr::null_mut(), 64);
            proc(e, io.as_mut_ptr(), io.as_mut_ptr(), -3);
            disp(e, EFF_CLOSE, 0, 0, ptr::null_mut(), 0.0);
        }
    }
}
