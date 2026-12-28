// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The few libasound calls the engine uses: a playback PCM and rawmidi inputs. libasound is
//! loaded with dlopen at run time (as `tools/hw/alsa-dl.h` does), so the build needs no ALSA
//! headers or libraries; the unit has `libasound.so.2`. Opening anything where it is missing
//! (macOS) returns an error.
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr, CString};
use std::sync::OnceLock;

type Pcm = c_void;
type HwParams = c_void;
type RawMidi = c_void;

const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_STREAM_CAPTURE: c_int = 1;
const SND_PCM_NONBLOCK: c_int = 1;
const EAGAIN: c_long = 11;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_FORMAT_S24_LE: c_int = 6;
const SND_PCM_FORMAT_S32_LE: c_int = 10;
const SND_PCM_FORMAT_S24_3LE: c_int = 32;
const EPIPE: c_long = 32;

struct Lib {
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
    pcm_open: unsafe extern "C" fn(*mut *mut Pcm, *const c_char, c_int, c_int) -> c_int,
    pcm_close: unsafe extern "C" fn(*mut Pcm) -> c_int,
    hw_malloc: unsafe extern "C" fn(*mut *mut HwParams) -> c_int,
    hw_free: unsafe extern "C" fn(*mut HwParams),
    hw_any: unsafe extern "C" fn(*mut Pcm, *mut HwParams) -> c_int,
    hw_set_access: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_int) -> c_int,
    hw_set_format: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_int) -> c_int,
    hw_set_channels: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_uint) -> c_int,
    hw_set_rate: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_uint, c_int) -> c_int,
    hw_set_period_size: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_ulong, c_int) -> c_int,
    hw_set_buffer_size: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_ulong) -> c_int,
    hw_params: unsafe extern "C" fn(*mut Pcm, *mut HwParams) -> c_int,
    hw_test_format: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_int) -> c_int,
    hw_test_channels: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_uint) -> c_int,
    hw_test_rate: unsafe extern "C" fn(*mut Pcm, *mut HwParams, c_uint, c_int) -> c_int,
    hw_set_channels_near: unsafe extern "C" fn(*mut Pcm, *mut HwParams, *mut c_uint) -> c_int,
    hw_set_rate_near: unsafe extern "C" fn(*mut Pcm, *mut HwParams, *mut c_uint, *mut c_int) -> c_int,
    hw_set_period_size_near: unsafe extern "C" fn(*mut Pcm, *mut HwParams, *mut c_ulong, *mut c_int) -> c_int,
    hw_set_buffer_size_near: unsafe extern "C" fn(*mut Pcm, *mut HwParams, *mut c_ulong) -> c_int,
    hw_get_period_size: unsafe extern "C" fn(*const HwParams, *mut c_ulong, *mut c_int) -> c_int,
    pcm_wait: unsafe extern "C" fn(*mut Pcm, c_int) -> c_int,
    writei: unsafe extern "C" fn(*mut Pcm, *const c_void, c_ulong) -> c_long,
    readi: unsafe extern "C" fn(*mut Pcm, *mut c_void, c_ulong) -> c_long,
    start: unsafe extern "C" fn(*mut Pcm) -> c_int,
    prepare: unsafe extern "C" fn(*mut Pcm) -> c_int,
    rawmidi_open: unsafe extern "C" fn(*mut *mut RawMidi, *mut *mut RawMidi, *const c_char, c_int) -> c_int,
    rawmidi_read: unsafe extern "C" fn(*mut RawMidi, *mut c_void, usize) -> isize,
    rawmidi_write: unsafe extern "C" fn(*mut RawMidi, *const c_void, usize) -> isize,
    rawmidi_drain: unsafe extern "C" fn(*mut RawMidi) -> c_int,
    rawmidi_close: unsafe extern "C" fn(*mut RawMidi) -> c_int,
}

fn lib() -> Result<&'static Lib, String> {
    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(load).as_ref().map_err(|e| e.clone())
}

fn load() -> Result<Lib, String> {
    unsafe {
        let h = libc::dlopen(c"libasound.so.2".as_ptr(), libc::RTLD_NOW);
        if h.is_null() {
            let e = libc::dlerror();
            let msg = if e.is_null() {
                std::borrow::Cow::Borrowed("unknown error")
            } else {
                CStr::from_ptr(e).to_string_lossy()
            };
            return Err(format!("dlopen libasound.so.2: {msg}"));
        }
        macro_rules! sym {
            ($name:literal) => {{
                let p = libc::dlsym(h, concat!($name, "\0").as_ptr() as *const c_char);
                if p.is_null() {
                    return Err(format!("libasound has no {}", $name));
                }
                std::mem::transmute(p)
            }};
        }
        Ok(Lib {
            strerror: sym!("snd_strerror"),
            pcm_open: sym!("snd_pcm_open"),
            pcm_close: sym!("snd_pcm_close"),
            hw_malloc: sym!("snd_pcm_hw_params_malloc"),
            hw_free: sym!("snd_pcm_hw_params_free"),
            hw_any: sym!("snd_pcm_hw_params_any"),
            hw_set_access: sym!("snd_pcm_hw_params_set_access"),
            hw_set_format: sym!("snd_pcm_hw_params_set_format"),
            hw_set_channels: sym!("snd_pcm_hw_params_set_channels"),
            hw_set_rate: sym!("snd_pcm_hw_params_set_rate"),
            hw_set_period_size: sym!("snd_pcm_hw_params_set_period_size"),
            hw_set_buffer_size: sym!("snd_pcm_hw_params_set_buffer_size"),
            hw_params: sym!("snd_pcm_hw_params"),
            hw_test_format: sym!("snd_pcm_hw_params_test_format"),
            hw_test_channels: sym!("snd_pcm_hw_params_test_channels"),
            hw_test_rate: sym!("snd_pcm_hw_params_test_rate"),
            hw_set_channels_near: sym!("snd_pcm_hw_params_set_channels_near"),
            hw_set_rate_near: sym!("snd_pcm_hw_params_set_rate_near"),
            hw_set_period_size_near: sym!("snd_pcm_hw_params_set_period_size_near"),
            hw_set_buffer_size_near: sym!("snd_pcm_hw_params_set_buffer_size_near"),
            hw_get_period_size: sym!("snd_pcm_hw_params_get_period_size"),
            pcm_wait: sym!("snd_pcm_wait"),
            writei: sym!("snd_pcm_writei"),
            readi: sym!("snd_pcm_readi"),
            start: sym!("snd_pcm_start"),
            prepare: sym!("snd_pcm_prepare"),
            rawmidi_open: sym!("snd_rawmidi_open"),
            rawmidi_read: sym!("snd_rawmidi_read"),
            rawmidi_write: sym!("snd_rawmidi_write"),
            rawmidi_drain: sym!("snd_rawmidi_drain"),
            rawmidi_close: sym!("snd_rawmidi_close"),
        })
    }
}

fn err(l: &Lib, what: &str, rc: c_int) -> String {
    let p = unsafe { (l.strerror)(rc) };
    let msg = if p.is_null() {
        std::borrow::Cow::Borrowed("unknown ALSA error")
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy()
    };
    format!("{what}: {msg}")
}

/// Blocking interleaved S32 stereo playback at 44.1 kHz: period = the engine's block, buffer =
/// `periods` blocks. Writing a period blocks until there is room, so it paces the render loop.
pub struct Playback {
    pcm: *mut Pcm,
    block: usize,
    periods: usize,
    channels: usize,
    silence: Vec<i32>,
    /// A stereo period spread over a device with more than two channels (`spread`).
    wide: Vec<i32>,
    /// The first channel of the main mix on such a device (`set_main`).
    main: usize,
    xruns: u64,
}

// The handle is used from one thread at a time.
unsafe impl Send for Playback {}

/// A stereo period (`block` frames, L R interleaved) onto channels `main` and `main + 1` of
/// `channels`, the rest silent. Ours (2026-12-13): a Gen 2 model whose codec takes 4, 6 or 8
/// channels (not seen; the Key 37's takes 2) plays its main mix where its profile says
/// (`common::device::Audio::main_out`, outputs 1-2 unless a model says otherwise).
pub fn spread(stereo: &[i32], channels: usize, main: usize, out: &mut [i32]) {
    out.fill(0);
    let main = main.min(channels.saturating_sub(2));
    for (f, lr) in stereo.chunks_exact(2).enumerate() {
        out[f * channels + main] = lr[0];
        out[f * channels + main + 1] = lr[1];
    }
}

impl Playback {
    /// Stereo; on a device that does not take two channels, its nearest count, with the mix on
    /// the first two (`write` takes stereo either way).
    pub fn open(device: &str, block: usize, periods: usize) -> Result<Playback, String> {
        Playback::open_with(device, None, block, periods)
    }

    /// As `open`, with exactly `channels` interleaved channels (the USB gadget has 24).
    pub fn open_channels(device: &str, channels: usize, block: usize, periods: usize) -> Result<Playback, String> {
        Playback::open_with(device, Some(channels), block, periods)
    }

    /// The channels the device plays.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// On a device with more than two channels, the stereo mix plays on `first` and the next
    /// (0: outputs 1-2, the default).
    pub fn set_main(&mut self, first: usize) {
        self.main = first;
    }

    fn open_with(device: &str, exact: Option<usize>, block: usize, periods: usize) -> Result<Playback, String> {
        let l = lib()?;
        let name = CString::new(device).map_err(|_| "device name has a NUL".to_string())?;
        unsafe {
            let mut pcm = std::ptr::null_mut();
            let rc = (l.pcm_open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_PLAYBACK, 0);
            if rc < 0 {
                return Err(err(l, &format!("open {device}"), rc));
            }
            let mut hp = std::ptr::null_mut();
            let rc = (l.hw_malloc)(&mut hp);
            if rc < 0 || hp.is_null() {
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device}: hw_params_malloc"), rc));
            }
            let mut ch: c_uint = exact.unwrap_or(2) as c_uint;
            let steps: [(&str, c_int); 7] = [
                ("hw_params_any", (l.hw_any)(pcm, hp)),
                ("access RW interleaved", (l.hw_set_access)(pcm, hp, SND_PCM_ACCESS_RW_INTERLEAVED)),
                ("format S32_LE", (l.hw_set_format)(pcm, hp, SND_PCM_FORMAT_S32_LE)),
                (
                    "channels",
                    match exact {
                        Some(_) => (l.hw_set_channels)(pcm, hp, ch),
                        None if (l.hw_test_channels)(pcm, hp, 2) == 0 => (l.hw_set_channels)(pcm, hp, 2),
                        None => (l.hw_set_channels_near)(pcm, hp, &mut ch),
                    },
                ),
                ("44100 Hz", (l.hw_set_rate)(pcm, hp, 44100, 0)),
                ("period size", (l.hw_set_period_size)(pcm, hp, block as c_ulong, 0)),
                ("buffer size", (l.hw_set_buffer_size)(pcm, hp, (block * periods) as c_ulong)),
            ];
            if let Some((what, rc)) = steps.iter().find(|(_, rc)| *rc < 0) {
                (l.hw_free)(hp);
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device}: {what}"), *rc));
            }
            let rc = (l.hw_params)(pcm, hp);
            (l.hw_free)(hp);
            if rc < 0 {
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device}: hw_params"), rc));
            }
            if ch < 2 {
                (l.pcm_close)(pcm);
                return Err(format!("{device}: plays {ch} channel(s); Live OS needs at least 2"));
            }
            let channels = ch as usize;
            if exact.is_none() && channels != 2 {
                eprintln!("{device}: takes {channels} channels, not 2: the mix plays on the first two");
            }
            let wide = if channels > 2 && exact.is_none() { vec![0; block * channels] } else { Vec::new() };
            let mut p = Playback { pcm, block, periods, channels, silence: vec![0; block * channels], wide, main: 0, xruns: 0 };
            p.prefill()?;
            Ok(p)
        }
    }

    /// All but one period of silence: the first render's write then fills the buffer.
    fn prefill(&mut self) -> Result<(), String> {
        for _ in 1..self.periods {
            let s = std::mem::take(&mut self.silence);
            let r = self.write_raw(&s);
            self.silence = s;
            if !r? {
                return Err("prefill: underrun".to_string());
            }
        }
        Ok(())
    }

    fn write_raw(&mut self, frames: &[i32]) -> Result<bool, String> {
        let l = lib()?;
        let mut off = 0;
        while off < self.block {
            let n = unsafe { (l.writei)(self.pcm, frames[off * self.channels..].as_ptr() as *const c_void, (self.block - off) as c_ulong) };
            if n == -(libc::EINTR as c_long) {
                continue;
            }
            if n == -EPIPE {
                return Ok(false);
            }
            if n < 0 {
                return Err(err(l, "write", n as c_int));
            }
            if n == 0 {
                return Err("write: short write of 0 frames".to_string());
            }
            off += n as usize;
        }
        Ok(true)
    }

    /// Writes one period (channels × block interleaved samples). An underrun is counted, the device
    /// re-prepared and refilled with silence; the period is then written again.
    /// On a device opened by `open` with more than two channels, `frames` is stereo and goes to
    /// the first two.
    pub fn write(&mut self, frames: &[i32]) -> Result<(), String> {
        if !self.wide.is_empty() && frames.len() == self.block * 2 {
            let mut wide = std::mem::take(&mut self.wide);
            spread(frames, self.channels, self.main, &mut wide);
            let r = self.write(&wide);
            self.wide = wide;
            return r;
        }
        let expected = self.block * self.channels;
        if frames.len() != expected {
            return Err(format!("playback write: got {} samples, expected {expected}", frames.len()));
        }
        if self.write_raw(frames)? {
            return Ok(());
        }
        self.xruns += 1;
        let l = lib()?;
        let rc = unsafe { (l.prepare)(self.pcm) };
        if rc < 0 {
            return Err(err(l, "prepare after underrun", rc));
        }
        self.prefill()?;
        if !self.write_raw(frames)? {
            self.xruns += 1;
            return Err("write: underrun persisted after prepare".to_string());
        }
        Ok(())
    }

    pub fn xruns(&self) -> u64 {
        self.xruns
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        if let Ok(l) = lib() {
            unsafe { (l.pcm_close)(self.pcm) };
        }
    }
}

/// A blocking rawmidi input.
/// The codec's input (the line in), read without blocking: the playback write paces the
/// loop, and a period that is not there yet reads as silence instead of holding the loop up.
pub struct Capture {
    pcm: *mut Pcm,
    block: usize,
    xruns: u64,
    /// Channels the codec hands over (a Live III has 26), and the two that are the line in.
    channels: usize,
    pair: (usize, usize),
    wide: Vec<i32>,
}

unsafe impl Send for Capture {}

impl Capture {
    /// `pair`: the codec channels (from 0) heard as line in left and right.
    pub fn open(device: &str, block: usize, periods: usize, pair: (usize, usize)) -> Result<Capture, String> {
        let l = lib()?;
        let name = CString::new(device).map_err(|_| "device name has a NUL".to_string())?;
        unsafe {
            let mut pcm = std::ptr::null_mut();
            let rc = (l.pcm_open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_CAPTURE, SND_PCM_NONBLOCK);
            if rc < 0 {
                return Err(err(l, &format!("open {device} for capture"), rc));
            }
            let mut hp = std::ptr::null_mut();
            let rc = (l.hw_malloc)(&mut hp);
            if rc < 0 || hp.is_null() {
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device} capture: hw_params_malloc"), rc));
            }
            let mut ch: std::os::raw::c_uint = 2;
            let steps: [(&str, c_int); 7] = [
                ("hw_params_any", (l.hw_any)(pcm, hp)),
                ("access RW interleaved", (l.hw_set_access)(pcm, hp, SND_PCM_ACCESS_RW_INTERLEAVED)),
                ("format S32_LE", (l.hw_set_format)(pcm, hp, SND_PCM_FORMAT_S32_LE)),
                ("channels", (l.hw_set_channels_near)(pcm, hp, &mut ch)),
                ("44100 Hz", (l.hw_set_rate)(pcm, hp, 44100, 0)),
                ("period size", (l.hw_set_period_size)(pcm, hp, block as c_ulong, 0)),
                ("buffer size", (l.hw_set_buffer_size)(pcm, hp, (block * periods.max(4)) as c_ulong)),
            ];
            if let Some((what, rc)) = steps.iter().find(|(_, rc)| *rc < 0) {
                (l.hw_free)(hp);
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device} capture: {what}"), *rc));
            }
            let rc = (l.hw_params)(pcm, hp);
            (l.hw_free)(hp);
            if rc < 0 {
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device} capture: hw_params"), rc));
            }
            let channels = ch as usize;
            if pair.0 >= channels || pair.1 >= channels {
                (l.pcm_close)(pcm);
                return Err(format!("{device} capture: {channels} channel(s), line in pair out of range"));
            }
            eprintln!("{device} capture: {channels} channels, line in from {} and {}", pair.0 + 1, pair.1 + 1);
            (l.start)(pcm);
            Ok(Capture { pcm, block, xruns: 0, channels, pair, wide: vec![0; block * channels] })
        }
    }

    /// Reads one period into `frames` (interleaved, `block * 2`). Returns false and leaves
    /// silence when no whole period was there (not yet, or an overrun, which restarts capture).
    pub fn read(&mut self, frames: &mut [i32]) -> bool {
        if frames.len() < self.block * 2 {
            frames.fill(0);
            return false;
        }
        let Ok(l) = lib() else {
            frames.fill(0);
            return false;
        };
        let n = loop {
            let r = unsafe { (l.readi)(self.pcm, self.wide.as_mut_ptr() as *mut c_void, self.block as c_ulong) };
            if r != -(libc::EINTR as c_long) {
                break r;
            }
        };
        if n > 0 {
            let got = (n as usize).min(self.block);
            frames.fill(0);
            for f in 0..got {
                let at = f * self.channels;
                frames[2 * f] = self.wide[at + self.pair.0];
                frames[2 * f + 1] = self.wide[at + self.pair.1];
            }
            return true;
        }
        frames.fill(0);
        if n != -EAGAIN {
            self.xruns += 1;
            unsafe {
                (l.prepare)(self.pcm);
                (l.start)(self.pcm);
            }
        }
        false
    }

    pub fn xruns(&self) -> u64 {
        self.xruns
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Ok(l) = lib() {
            unsafe { (l.pcm_close)(self.pcm) };
        }
    }
}

/// A USB audio input (`crate::usbin`), opened by its own thread, never by the render loop: it
/// takes the device as it comes (44.1 or 48 kHz or near, 16, 24 or 32 bits, mono or more) and
/// reads it a period at a time, waiting at most `wait` for each.
pub struct UsbCapture {
    pcm: *mut Pcm,
    pub rate: u32,
    pub channels: u32,
    pub format: crate::usbin::Format,
    /// Frames per period.
    pub period: usize,
    raw: Vec<u8>,
    pub xruns: u64,
}

unsafe impl Send for UsbCapture {}

/// Why a USB capture read gave nothing.
#[derive(Debug, PartialEq)]
pub enum UsbReadError {
    /// Nothing within the wait (a stalled device): try again, or give up after a while.
    Timeout,
    /// The device is gone (unplugged) or broken: close it.
    Gone(String),
}

impl UsbCapture {
    pub fn open(device: &str) -> Result<UsbCapture, String> {
        use crate::usbin::Format;
        let l = lib()?;
        let name = CString::new(device).map_err(|_| "device name has a NUL".to_string())?;
        unsafe {
            let mut pcm = std::ptr::null_mut();
            let rc = (l.pcm_open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_CAPTURE, SND_PCM_NONBLOCK);
            if rc < 0 {
                return Err(err(l, &format!("open {device} for capture"), rc));
            }
            let mut hp = std::ptr::null_mut();
            let rc = (l.hw_malloc)(&mut hp);
            if rc < 0 || hp.is_null() {
                (l.pcm_close)(pcm);
                return Err(err(l, &format!("{device} capture: hw_params_malloc"), rc));
            }
            let fail = |what: &str, rc: c_int| {
                (l.hw_free)(hp);
                (l.pcm_close)(pcm);
                Err(err(l, &format!("{device} capture: {what}"), rc))
            };
            let rc = (l.hw_any)(pcm, hp);
            if rc < 0 {
                return fail("hw_params_any", rc);
            }
            let rc = (l.hw_set_access)(pcm, hp, SND_PCM_ACCESS_RW_INTERLEAVED);
            if rc < 0 {
                return fail("access RW interleaved", rc);
            }
            let formats = [(SND_PCM_FORMAT_S32_LE, Format::S32), (SND_PCM_FORMAT_S24_3LE, Format::S24_3), (SND_PCM_FORMAT_S24_LE, Format::S24), (SND_PCM_FORMAT_S16_LE, Format::S16)];
            let Some(&(fcode, format)) = formats.iter().find(|(c, _)| (l.hw_test_format)(pcm, hp, *c) == 0) else {
                return fail("no 16, 24 or 32-bit format", -22);
            };
            let rc = (l.hw_set_format)(pcm, hp, fcode);
            if rc < 0 {
                return fail("format", rc);
            }
            let mut channels: c_uint = if (l.hw_test_channels)(pcm, hp, 2) == 0 {
                2
            } else if (l.hw_test_channels)(pcm, hp, 1) == 0 {
                1
            } else {
                2
            };
            let rc = (l.hw_set_channels_near)(pcm, hp, &mut channels);
            if rc < 0 {
                return fail("channels", rc);
            }
            let mut rate: c_uint = [44100, 48000].into_iter().find(|&r| (l.hw_test_rate)(pcm, hp, r, 0) == 0).unwrap_or(48000);
            let mut dir: c_int = 0;
            let rc = (l.hw_set_rate_near)(pcm, hp, &mut rate, &mut dir);
            if rc < 0 {
                return fail("rate", rc);
            }
            // About 2.7 ms periods, eight of them: room for the thread to be late.
            let mut period: c_ulong = (rate as c_ulong * 128 / 48000).max(32);
            let rc = (l.hw_set_period_size_near)(pcm, hp, &mut period, &mut dir);
            if rc < 0 {
                return fail("period size", rc);
            }
            let mut buffer: c_ulong = period * 8;
            let rc = (l.hw_set_buffer_size_near)(pcm, hp, &mut buffer);
            if rc < 0 {
                return fail("buffer size", rc);
            }
            let rc = (l.hw_params)(pcm, hp);
            if rc < 0 {
                return fail("hw_params", rc);
            }
            let mut got: c_ulong = period;
            (l.hw_get_period_size)(hp, &mut got, &mut dir);
            (l.hw_free)(hp);
            (l.start)(pcm);
            let period = got.max(1) as usize;
            Ok(UsbCapture { pcm, rate, channels, format, period, raw: vec![0; period * channels as usize * format.bytes()], xruns: 0 })
        }
    }

    /// Waits up to `wait_ms` for a period and reads what is there, as stereo floats in `out`
    /// (`usbin::to_stereo`). An overrun is counted and capture restarted.
    pub fn read(&mut self, wait_ms: i32, out: &mut Vec<f32>) -> Result<usize, UsbReadError> {
        let l = lib().map_err(UsbReadError::Gone)?;
        out.clear();
        let rc = loop {
            let r = unsafe { (l.pcm_wait)(self.pcm, wait_ms) };
            if r != -libc::EINTR {
                break r;
            }
        };
        if rc == 0 {
            return Err(UsbReadError::Timeout);
        }
        if rc == -(EPIPE as c_int) {
            self.xruns += 1;
            unsafe {
                (l.prepare)(self.pcm);
                (l.start)(self.pcm);
            }
            return Ok(0);
        }
        if rc < 0 {
            return Err(UsbReadError::Gone(err(l, "wait", rc)));
        }
        let bytes = self.channels as usize * self.format.bytes();
        let n = loop {
            let r = unsafe { (l.readi)(self.pcm, self.raw.as_mut_ptr() as *mut c_void, self.period as c_ulong) };
            if r != -(libc::EINTR as c_long) {
                break r;
            }
        };
        if n > 0 {
            crate::usbin::to_stereo(&self.raw[..n as usize * bytes], self.format, self.channels as usize, out);
            return Ok(n as usize);
        }
        if n == -EAGAIN || n == 0 {
            return Ok(0);
        }
        if n == -EPIPE {
            self.xruns += 1;
            unsafe {
                (l.prepare)(self.pcm);
                (l.start)(self.pcm);
            }
            return Ok(0);
        }
        Err(UsbReadError::Gone(err(l, "read", n as c_int)))
    }
}

impl Drop for UsbCapture {
    fn drop(&mut self) {
        if let Ok(l) = lib() {
            unsafe { (l.pcm_close)(self.pcm) };
        }
    }
}

pub struct MidiIn {
    h: *mut RawMidi,
}

unsafe impl Send for MidiIn {}

impl MidiIn {
    pub fn open(device: &str) -> Result<MidiIn, String> {
        let l = lib()?;
        let name = CString::new(device).map_err(|_| "device name has a NUL".to_string())?;
        let mut h = std::ptr::null_mut();
        let rc = unsafe { (l.rawmidi_open)(&mut h, std::ptr::null_mut(), name.as_ptr(), 0) };
        if rc < 0 {
            return Err(err(l, &format!("open {device}"), rc));
        }
        Ok(MidiIn { h })
    }

    /// Blocks until at least one byte arrives; returns how many were read.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let l = lib()?;
        loop {
            let n = unsafe { (l.rawmidi_read)(self.h, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n == -(libc::EINTR as isize) {
                continue;
            }
            if n < 0 {
                return Err(err(l, "rawmidi read", n as c_int));
            }
            return Ok(n as usize);
        }
    }
}

impl Drop for MidiIn {
    fn drop(&mut self) {
        if let Ok(l) = lib() {
            unsafe { (l.rawmidi_close)(self.h) };
        }
    }
}

/// A blocking rawmidi output.
pub struct MidiOut {
    h: *mut RawMidi,
}

unsafe impl Send for MidiOut {}

impl MidiOut {
    pub fn open(device: &str) -> Result<MidiOut, String> {
        let l = lib()?;
        let name = CString::new(device).map_err(|_| "device name has a NUL".to_string())?;
        let mut h = std::ptr::null_mut();
        let rc = unsafe { (l.rawmidi_open)(std::ptr::null_mut(), &mut h, name.as_ptr(), 0) };
        if rc < 0 {
            return Err(err(l, &format!("open {device} for output"), rc));
        }
        Ok(MidiOut { h })
    }

    /// Writes all of `bytes` and waits until they have left.
    pub fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let l = lib()?;
        let mut off = 0;
        while off < bytes.len() {
            let n = unsafe { (l.rawmidi_write)(self.h, bytes[off..].as_ptr() as *const c_void, bytes.len() - off) };
            if n == -(libc::EINTR as isize) {
                continue;
            }
            if n < 0 {
                return Err(err(l, "rawmidi write", n as c_int));
            }
            if n == 0 {
                return Err("rawmidi write: wrote 0 bytes".to_string());
            }
            off += n as usize;
        }
        loop {
            let rc = unsafe { (l.rawmidi_drain)(self.h) };
            if rc == -libc::EINTR {
                continue;
            }
            if rc < 0 {
                return Err(err(l, "rawmidi drain", rc));
            }
            break;
        }
        Ok(())
    }
}

impl Drop for MidiOut {
    fn drop(&mut self) {
        if let Ok(l) = lib() {
            unsafe { (l.rawmidi_close)(self.h) };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stereo_spreads_onto_the_first_two_of_more_channels() {
        let mut out = vec![9; 8];
        super::spread(&[1, 2, 3, 4], 4, 0, &mut out);
        assert_eq!(out, vec![1, 2, 0, 0, 3, 4, 0, 0]);
    }

    #[test]
    fn the_main_mix_goes_where_the_model_says() {
        let mut out = vec![9; 12];
        super::spread(&[1, 2, 3, 4], 6, 2, &mut out);
        assert_eq!(out, vec![0, 0, 1, 2, 0, 0, 0, 0, 3, 4, 0, 0]);
        super::spread(&[1, 2, 3, 4], 6, 9, &mut out);
        assert_eq!(out, vec![0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 3, 4], "past the end: the last pair");
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn opening_without_libasound_is_an_error_not_a_crash() {
        let e = super::Playback::open("hw:0,0", 64, 3).err().expect("no libasound here");
        assert!(e.contains("libasound"), "{e}");
        let e = super::MidiIn::open("hw:1,0,1").err().expect("no libasound here");
        assert!(e.contains("libasound"), "{e}");
    }
}
