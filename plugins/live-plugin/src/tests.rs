// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use super::*;
use std::sync::atomic::AtomicUsize;
use vst2::abi::opcodes::*;
use vst2::abi::{VstEvents, VstMidiEvent};

static DROPPED: AtomicUsize = AtomicUsize::new(0);

/// An instrument that plays each block's steps into the output: a Render writes its length at its
/// start, a Midi its note.
struct Keys {
    params: Params<3>,
    state: Mutex<Vec<u8>>,
}

impl Drop for Keys {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}

impl Plugin for Keys {
    const INFO: Info = Info { name: "Keys", id: *b"Test", params: 3, ..Info::INSTRUMENT };
    type Audio = Vec<Step>;

    fn new(_host: Host) -> (Self, Self::Audio) {
        (Keys { params: Params::new([0.5; 3]), state: Mutex::new(b"start".to_vec()) }, Vec::new())
    }
    fn param(&self, i: usize) -> f32 {
        self.params.get(i)
    }
    fn set_param(&self, i: usize, v: f32) {
        self.params.set(i, v);
    }
    fn param_name(&self, i: usize) -> String {
        format!("Param {i} é")
    }
    fn param_display(&self, i: usize) -> String {
        format!("{:.2}", self.params.get(i))
    }
    fn state(&self) -> Vec<u8> {
        lock(&self.state).clone()
    }
    fn set_state(&self, chunk: &[u8]) {
        *lock(&self.state) = chunk.to_vec();
    }
    fn panel(&self, q: &str) -> Option<String> {
        (q != "none").then(|| format!("answer to {q}"))
    }
    fn process(&self, audio: &mut Vec<Step>, block: &Block, l: &mut [f32], _r: &mut [f32]) {
        if block.reset {
            l[0] = -1.0;
        }
        audio.extend(block.steps(l.len()));
        for s in block.steps(l.len()) {
            if let Step::Midi(m) = s {
                l[1] += m[1] as f32;
            }
        }
    }
}

/// An effect that halves its input.
struct Half;

impl Plugin for Half {
    const INFO: Info = Info { name: "Half", id: *b"Half", params: 1, ..Info::EFFECT };
    type Audio = ();
    fn new(_host: Host) -> (Self, ()) {
        (Half, ())
    }
    fn param(&self, _i: usize) -> f32 {
        0.0
    }
    fn set_param(&self, _i: usize, _v: f32) {}
    fn param_name(&self, _i: usize) -> String {
        String::new()
    }
    fn param_display(&self, _i: usize) -> String {
        String::new()
    }
    fn process(&self, _audio: &mut (), _block: &Block, l: &mut [f32], r: &mut [f32]) {
        for x in l.iter_mut().chain(r.iter_mut()) {
            *x *= 0.5;
        }
    }
}

unsafe extern "C" fn no_host(_e: *mut AEffect, _op: i32, _i: i32, _v: VstIntPtr, _p: *mut c_void, _o: f32) -> VstIntPtr {
    0
}

fn disp(e: *mut AEffect, op: i32, idx: i32, v: VstIntPtr, p: *mut c_void) -> VstIntPtr {
    unsafe { ((*e).dispatcher.unwrap())(e, op, idx, v, p, 0.0) }
}

fn text(e: *mut AEffect, op: i32, idx: i32) -> String {
    let mut b = [0u8; 80];
    disp(e, op, idx, 0, b.as_mut_ptr() as *mut c_void);
    let end = b.iter().position(|&c| c == 0).unwrap();
    String::from_utf8(b[..end].to_vec()).unwrap()
}

unsafe extern "C" fn host_at_90(_e: *mut AEffect, op: i32, _i: i32, _v: VstIntPtr, _p: *mut c_void, _o: f32) -> VstIntPtr {
    static mut T: vst2::abi::VstTimeInfo = vst2::abi::VstTimeInfo {
        samplePos: 0.0,
        sampleRate: 48_000.0,
        nanoSeconds: 0.0,
        ppqPos: 0.0,
        tempo: 90.0,
        barStartPos: 0.0,
        cycleStartPos: 0.0,
        cycleEndPos: 0.0,
        timeSigNumerator: 4,
        timeSigDenominator: 4,
        smpteOffset: 0,
        smpteFrameRate: 0,
        samplesToNextClock: 0,
        flags: vst2::abi::time_flags::TEMPO_VALID,
    };
    if op == AM_GET_TIME {
        ptr::addr_of_mut!(T) as VstIntPtr
    } else {
        0
    }
}

#[test]
fn the_tempo_is_the_hosts_when_it_says() {
    assert_eq!(Host { callback: host_at_90, effect: ptr::null_mut() }.tempo(), Some(90.0));
    assert_eq!(Host { callback: no_host, effect: ptr::null_mut() }.tempo(), None);
}

#[test]
fn a_block_plays_up_to_each_event_then_the_event() {
    let events = [(0, [0x90, 1, 1]), (10, [0x90, 2, 1]), (10, [0x90, 3, 1]), (300, [0x90, 4, 1])];
    let b = Block { events: &events, rate: 48000.0, reset: false, host: Host { callback: no_host, effect: ptr::null_mut() } };
    let steps: Vec<Step> = b.steps(256).collect();
    assert_eq!(
        steps,
        [Step::Midi([0x90, 1, 1]), Step::Render(0, 10), Step::Midi([0x90, 2, 1]), Step::Midi([0x90, 3, 1]), Step::Render(10, 246), Step::Midi([0x90, 4, 1])]
    );
    assert_eq!(Block { events: &[], ..b }.steps(64).collect::<Vec<_>>(), [Step::Render(0, 64)]);
}

#[test]
fn an_instrument_through_the_c_interface() {
    unsafe {
        let e = main::<Keys>(no_host);
        assert_eq!((*e).numParams, 3);
        assert_eq!((*e).uniqueID, i32::from_be_bytes(*b"Test"));
        assert_ne!((*e).flags & vst2::abi::flags::IS_SYNTH, 0);
        let (setp, getp) = ((*e).setParameter.unwrap(), (*e).getParameter.unwrap());
        // Bad values and indexes change nothing; good ones are kept to 0..1.
        setp(e, 0, f32::NAN);
        setp(e, 1, 1.7);
        setp(e, 3, 0.1);
        setp(e, -1, 0.1);
        assert_eq!([getp(e, 0), getp(e, 1), getp(e, 3)], [0.5, 1.0, 0.0]);
        // Names are cut at a character, inside the buffer.
        assert_eq!(text(e, EFF_GET_PARAM_NAME, 2), "Param 2 é");
        assert_eq!(text(e, EFF_GET_PARAM_NAME, 9), "");
        assert_eq!(text(e, EFF_GET_PARAM_DISPLAY, 1), "1.00");
        assert_eq!(text(e, EFF_GET_PROGRAM_NAME, 0), "Keys");
        assert_eq!(text(e, EFF_GET_VENDOR_STRING, 0), "Live OS");
        // The chunk: out, and back in.
        let mut at: *const u8 = ptr::null();
        let n = disp(e, EFF_GET_CHUNK, 0, 0, &mut at as *mut _ as *mut c_void);
        assert_eq!(std::slice::from_raw_parts(at, n as usize), b"start");
        let mut new = b"saved".to_vec();
        assert_eq!(disp(e, EFF_SET_CHUNK, 0, -1, new.as_mut_ptr() as *mut c_void), 0);
        assert_eq!(disp(e, EFF_SET_CHUNK, 0, 5, new.as_mut_ptr() as *mut c_void), 1);
        let n = disp(e, EFF_GET_CHUNK, 0, 0, &mut at as *mut _ as *mut c_void);
        assert_eq!(std::slice::from_raw_parts(at, n as usize), b"saved");
        // A panel question, with a buffer big enough and one too small.
        let mut q = b"hello\0............................".to_vec();
        let len = disp(e, EFF_VENDOR_SPECIFIC, 0x5334_5131, q.len() as isize, q.as_mut_ptr() as *mut c_void);
        assert_eq!(&q[..len as usize], b"answer to hello");
        let mut small = b"hello\0".to_vec();
        assert_eq!(disp(e, EFF_VENDOR_SPECIFIC, 0x5334_5131, 6, small.as_mut_ptr() as *mut c_void), 15);
        assert_eq!(&small, b"hello\0");
        let mut none = b"none\0".to_vec();
        assert_eq!(disp(e, EFF_VENDOR_SPECIFIC, 0x5334_5131, 5, none.as_mut_ptr() as *mut c_void), 0);
        // No NUL in the buffer: not read past it.
        let mut open = b"hello".to_vec();
        assert_eq!(disp(e, EFF_VENDOR_SPECIFIC, 0x5334_5131, 5, open.as_mut_ptr() as *mut c_void), 0);

        // MIDI then a block: events in order, the output starting silent, a reset once.
        let mut ev = VstMidiEvent { type_: vst2::abi::MIDI_TYPE, byteSize: 32, deltaFrames: 4, flags: 0, noteLength: 0, noteOffset: 0, midiData: [0x90, 60, 100, 0], detune: 0, noteOffVelocity: 0, reserved1: 0, reserved2: 0 };
        let mut list = VstEvents { numEvents: 1, reserved: 0, events: [&mut ev as *mut VstMidiEvent as *mut _, ptr::null_mut()] };
        assert_eq!(disp(e, EFF_PROCESS_EVENTS, 0, 0, &mut list as *mut _ as *mut c_void), 1);
        disp(e, EFF_MAINS_CHANGED, 0, 1, ptr::null_mut());
        let mut l = [9.0f32; 8];
        let mut r = [9.0f32; 8];
        let mut outs = [l.as_mut_ptr(), r.as_mut_ptr()];
        let process = (*e).processReplacing.unwrap();
        process(e, ptr::null_mut(), outs.as_mut_ptr(), 8);
        assert_eq!(l[..3], [-1.0, 60.0, 0.0]);
        assert_eq!(r, [0.0; 8]);
        process(e, ptr::null_mut(), outs.as_mut_ptr(), 8);
        assert_eq!(l[..2], [0.0, 0.0], "no reset, no event the second time");
        // Bad outputs do not crash; a channel given beside a missing one is silenced.
        process(e, ptr::null_mut(), ptr::null_mut(), 8);
        let mut one = [r.as_mut_ptr(), ptr::null_mut()];
        r = [9.0; 8];
        process(e, ptr::null_mut(), one.as_mut_ptr(), 8);
        assert_eq!(r, [0.0; 8]);
        let mut nulls = [ptr::null_mut::<f32>(); 2];
        process(e, ptr::null_mut(), nulls.as_mut_ptr(), 8);
        process(e, ptr::null_mut(), outs.as_mut_ptr(), -1);
        let before = DROPPED.load(Ordering::SeqCst);
        assert_eq!(disp(e, EFF_CLOSE, 0, 0, ptr::null_mut()), 1);
        assert_eq!(DROPPED.load(Ordering::SeqCst), before + 1);
    }
}

#[test]
fn an_effect_works_on_its_input() {
    unsafe {
        let e = main::<Half>(no_host);
        assert_eq!((*e).flags & vst2::abi::flags::IS_SYNTH, 0);
        assert_eq!(disp(e, EFF_GET_PLUG_CATEGORY, 0, 0, ptr::null_mut()), 1);
        let process = (*e).processReplacing.unwrap();
        let mut il = [1.0f32; 4];
        let mut ir = [2.0f32; 4];
        let mut ins = [il.as_mut_ptr(), ir.as_mut_ptr()];
        let mut l = [0.0f32; 4];
        let mut r = [0.0f32; 4];
        let mut outs = [l.as_mut_ptr(), r.as_mut_ptr()];
        process(e, ins.as_mut_ptr(), outs.as_mut_ptr(), 4);
        assert_eq!((l, r), ([0.5; 4], [1.0; 4]));
        // In place, and with no input at all.
        process(e, ins.as_mut_ptr(), ins.as_mut_ptr(), 4);
        assert_eq!((il, ir), ([0.5; 4], [1.0; 4]));
        process(e, ptr::null_mut(), outs.as_mut_ptr(), 4);
        assert_eq!((l, r), ([0.0; 4], [0.0; 4]));
        // No chunk, no MIDI.
        let mut at: *const u8 = ptr::null();
        assert_eq!(disp(e, EFF_GET_CHUNK, 0, 0, &mut at as *mut _ as *mut c_void), 0);
        let mut b = *b"receiveVstEvents\0";
        assert_eq!(disp(e, EFF_CAN_DO, 0, 0, b.as_mut_ptr() as *mut c_void), 0);
        disp(e, EFF_CLOSE, 0, 0, ptr::null_mut());
    }
}

#[test]
fn a_handover_gives_the_old_engine_back() {
    let h: Handover<u32> = Handover::default();
    let mut cur: Option<Box<u32>> = Some(Box::new(1));
    assert!(!h.take(&mut cur));
    h.offer(Box::new(2));
    assert!(h.take(&mut cur));
    assert_eq!(cur.as_deref(), Some(&2));
    assert!(!h.take(&mut cur), "taken once");
    h.reap();
    assert!(lock(&h.slot).is_none(), "the old one dropped off the audio thread");
}
