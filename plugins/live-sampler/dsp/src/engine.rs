// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sound: voices playing a kit's samples (streamed from its `.lpk`, looped where the kit says),
//! each through an amp envelope and a filter with its own envelope; one LFO, one vibrato and the
//! tape (wow and flutter, saturation, hiss, an 8 s limit) for all voices. Modulation is worked out
//! every `CTRL` samples, the audio every sample.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use live_kit::codec::{Decoder, BLOCK};
use live_kit::pack::{Pack, PRELOAD_BLOCKS};
use live_kit::sfz::{LoopMode, Trigger};

use live_dsp::{soft_clip, Controls, Env, Lfo, Midi, Rng, Shape, Smooth, Stage, Svf};

pub use crate::params::*;

pub const MAX_VOICES: usize = 32;
/// Voice slots: the notes that play plus room for voices fading out after a steal or a restrike,
/// so neither cuts the old sound off. Ours (2026-12-20).
pub const POOL: usize = MAX_VOICES + 8;
/// How long a stolen or restruck voice takes to fade out.
const FADE_S: f32 = 0.006;
/// Samples between modulation updates (0.7 ms at 48 kHz).
const CTRL: usize = 32;
/// History frames kept before a block for interpolation, and zero frames after it.
const HIST: usize = 3;
const PAD: usize = 3;
/// Controls a Q-Link or a morph sweeps: followed smoothly (about 10 ms), so a turn never steps.
const SMOOTHED: [usize; 9] = [CUTOFF, RESONANCE, FENV_AMT, LFO_AMOUNT, PAN, VIB_DEPTH, WIDTH, TAPE, HISS];
/// How long a tape plays when Tape Limit is on, and the fade at its end.
const TAPE_SECONDS: f32 = 8.0;
const TAPE_FADE: f32 = 0.35;

/// What the helper thread needs to read ahead: per voice slot, `(sample + 1) << 32 | block`, 0
/// when the slot is free.
pub struct Readahead {
    pub slots: [AtomicU64; POOL],
    /// The same for where a looping voice jumps back to, kept in memory too.
    pub loops: [AtomicU64; POOL],
}

impl Default for Readahead {
    fn default() -> Self {
        Readahead { slots: std::array::from_fn(|_| AtomicU64::new(0)), loops: std::array::from_fn(|_| AtomicU64::new(0)) }
    }
}

impl Readahead {
    /// Reads `ahead` blocks past every playing voice's position into memory.
    pub fn run_once(&self, pack: &Pack, ahead: usize) {
        for (s, n) in self.slots.iter().map(|s| (s, ahead)).chain(self.loops.iter().map(|s| (s, 2))) {
            let v = s.load(Ordering::Relaxed);
            if v != 0 {
                let sample = (v >> 32) as usize - 1;
                let block = (v & 0xffff_ffff) as usize;
                if sample < pack.manifest.samples.len() {
                    pack.touch(sample, block, n);
                }
            }
        }
    }
}

struct Voice {
    on: bool,
    note: u8,
    /// The key is down.
    held: bool,
    /// The key is up but the pedal holds it.
    pedalled: bool,
    vel: f32,
    age: u64,
    region: usize,
    sample: usize,
    /// The sample's frames.
    frames: usize,
    /// The loop `(start, end exclusive)`, if the region loops.
    looped: Option<(usize, usize)>,
    mode: LoopMode,
    /// The next source frame to copy into `fr`.
    src: usize,
    /// The block decoded in `scratch` (usize::MAX: none).
    cached: usize,
    scratch: Box<[[f32; 2]; BLOCK]>,
    /// HIST frames of history, up to a block of the sound as it plays (loops unrolled), PAD
    /// zero frames.
    fr: Box<[[f32; 2]; HIST + BLOCK + PAD]>,
    valid: usize,
    pos: f64,
    /// Semitones the region's sample is off from the note: `(note - centre) * keytrack + tune`
    /// is worked out from `pitch` each control block with these.
    centre: f32,
    keytrack: f32,
    tune: f32,
    /// The sample's rate over the output's.
    rate: f64,
    step: f64,
    /// The note it sounds now, in semitones (gliding towards `target`).
    pitch: f32,
    target: f32,
    gain: f32,
    amp: Env,
    fenv: Env,
    filt: [[Svf; 2]; 2],
    /// Seconds since the key went down (vibrato's fade-in, the tape's limit).
    since: f32,
    /// Fading out after a steal or a restrike: falls from 1 to 0 in `FADE_S`, then the voice ends.
    fading: bool,
    fade: f32,
}

impl Voice {
    fn new() -> Voice {
        Voice {
            on: false,
            note: 0,
            held: false,
            pedalled: false,
            vel: 0.0,
            age: 0,
            region: 0,
            sample: 0,
            frames: 0,
            looped: None,
            mode: LoopMode::NoLoop,
            src: 0,
            cached: usize::MAX,
            scratch: Box::new([[0.0; 2]; BLOCK]),
            fr: Box::new([[0.0; 2]; HIST + BLOCK + PAD]),
            valid: 0,
            pos: HIST as f64,
            fading: false,
            fade: 1.0,
            centre: 60.0,
            keytrack: 1.0,
            tune: 0.0,
            rate: 1.0,
            step: 1.0,
            pitch: 60.0,
            target: 60.0,
            gain: 0.0,
            amp: Env::new(),
            fenv: Env::new(),
            filt: [[Svf::default(); 2]; 2],
            since: 0.0,
        }
    }

    /// Whether the loop plays now: always for a continuous loop, while the key (or pedal) holds a
    /// sustain loop.
    fn looping(&self) -> Option<(usize, usize)> {
        match self.mode {
            LoopMode::Continuous => self.looped,
            LoopMode::Sustain if self.held || self.pedalled => self.looped,
            _ => None,
        }
    }

    /// Copies the next stretch of the sound (up to a block, through the loop as often as it
    /// comes round) after what is in `fr`, keeping the last HIST frames as history. False when
    /// the sample has ended.
    fn refill(&mut self, pack: &Pack, dec: &mut Decoder) -> bool {
        let info = &pack.manifest.samples[self.sample];
        let old = self.valid;
        for k in 0..HIST {
            self.fr[k] = self.fr[old + k];
        }
        let mut k = 0;
        while k < BLOCK {
            let lp = self.looping();
            let limit = lp.map_or(self.frames, |(_, e)| e.min(self.frames));
            if self.src >= limit {
                match lp {
                    Some((s, _)) => {
                        self.src = s;
                        continue;
                    }
                    None => break,
                }
            }
            let b = self.src / BLOCK;
            if self.cached != b {
                let n = pack.block_frames(self.sample, b);
                dec.decode(pack.block(self.sample, b), info.channels, n, &mut self.scratch[..]);
                self.cached = b;
            }
            let off = self.src - b * BLOCK;
            let n = pack.block_frames(self.sample, b);
            let run = (n.saturating_sub(off)).min(limit - self.src).min(BLOCK - k);
            if run == 0 {
                break;
            }
            self.fr[HIST + k..HIST + k + run].copy_from_slice(&self.scratch[off..off + run]);
            k += run;
            self.src += run;
        }
        for f in &mut self.fr[HIST + k..HIST + k + PAD] {
            *f = [0.0; 2];
        }
        self.valid = k;
        self.pos -= old as f64;
        k > 0
    }
}

/// The tape's wow and flutter, saturation and hiss, shared by all voices.
struct Tape {
    wow: f32,
    flutter: f32,
    /// The tone a worn tape takes off the top (one-pole low pass, per side).
    lp: [f32; 2],
    hiss_lp: f32,
    hiss_hp: f32,
    /// Follows how many tapes are running: hiss only plays under notes.
    running: f32,
    noise: u32,
}

impl Tape {
    fn noise(&mut self) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        (self.noise >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

pub struct Engine {
    pub params: [f32; PARAMS],
    pack: Option<Arc<Pack>>,
    dec: Decoder,
    sr: f32,
    voices: Vec<Voice>,
    readahead: Option<Arc<Readahead>>,
    clock: u64,
    ctl: Controls,
    lfo: Lfo,
    vib_phase: f32,
    /// Keys down in mono modes, latest last.
    stack: Vec<u8>,
    /// The last key struck: where a glide starts.
    last: Option<f32>,
    gain: f32,
    rng: Rng,
    /// The voice mode the keys were played in: a change lets go of them all.
    played_mode: usize,
    /// The song's tempo (BPM), for a synced LFO.
    tempo: f32,
    /// The controls a Q-Link or a morph sweeps, as they play now.
    smooth: Smooth<PARAMS>,
    tape: Tape,
    /// Regions to start for one key (several when a kit layers them).
    picks: Vec<usize>,
    /// Mono and Legato: the slots playing the key (one per layer).
    mono: Vec<usize>,
}

impl Engine {
    pub fn new(pack: Option<Arc<Pack>>, sr: f32) -> Engine {
        Engine {
            params: defaults(),
            pack,
            dec: Decoder::new(),
            sr: sr.max(8000.0),
            voices: (0..POOL).map(|_| Voice::new()).collect(),
            readahead: None,
            clock: 0,
            ctl: Controls::default(),
            lfo: Lfo::default(),
            vib_phase: 0.0,
            stack: Vec::with_capacity(128),
            last: None,
            gain: 0.0,
            rng: Rng::default(),
            played_mode: 0,
            tempo: 120.0,
            smooth: Smooth::default(),
            tape: Tape { wow: 0.0, flutter: 0.3, lp: [0.0; 2], hiss_lp: 0.0, hiss_hp: 0.0, running: 0.0, noise: 0x2545_F491 },
            picks: Vec::with_capacity(16),
            mono: Vec::with_capacity(16),
        }
    }

    pub fn set_readahead(&mut self, r: Arc<Readahead>) {
        self.readahead = Some(r);
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        // Each voice's step follows from it at the next control block.
        if sr.is_finite() && sr >= 8000.0 {
            self.sr = sr;
        }
    }

    /// The song's tempo, which a synced LFO follows.
    pub fn set_tempo(&mut self, bpm: f32) {
        if bpm.is_finite() && bpm > 0.0 {
            self.tempo = bpm;
        }
    }

    /// Voices sounding (not counting those fading out after a steal).
    pub fn active(&self) -> usize {
        self.voices.iter().filter(|v| v.on && !v.fading).count()
    }

    fn mode(&self) -> usize {
        step(self.params[VOICE_MODE], MODES.len())
    }

    /// A change of voice mode (a turn of the knob, a kit's settings) lets go of the keys played in
    /// the old one: neither mode can tell which of the other's voices a key-up belongs to.
    fn check_mode(&mut self) {
        let mode = self.mode();
        if mode != self.played_mode {
            self.played_mode = mode;
            self.all_off(false);
            self.last = None;
        }
    }

    /// Lets go of every key and controller: the host stopped, or asked for a reset.
    pub fn reset(&mut self) {
        self.all_off(true);
        self.ctl.reset();
        self.last = None;
    }

    pub fn midi(&mut self, m: [u8; 3]) {
        self.check_mode();
        match self.ctl.midi(m) {
            Some(Midi::On(note, v)) => self.note_on(note, v),
            Some(Midi::Off(note)) => self.note_off(note),
            Some(Midi::Pedal(false)) => self.pedal_up(),
            Some(Midi::AllOff(cut)) => self.all_off(cut),
            Some(Midi::Pedal(true)) | None => {}
        }
    }

    fn release(v: &mut Voice) {
        // A one-shot plays on to its end whatever the key does.
        if v.mode != LoopMode::OneShot {
            v.amp.stage = Stage::Release;
            v.fenv.stage = Stage::Release;
        }
    }

    fn all_off(&mut self, cut: bool) {
        self.stack.clear();
        self.mono.clear();
        for v in &mut self.voices {
            v.held = false;
            v.pedalled = false;
            if cut {
                v.on = false;
                v.fading = false;
                v.amp = Env::new();
            } else if v.on {
                v.amp.stage = Stage::Release;
                v.fenv.stage = Stage::Release;
            }
        }
        self.publish_all();
    }

    /// The pedal let go: keys already up let go too.
    fn pedal_up(&mut self) {
        for v in &mut self.voices {
            if v.on && v.pedalled && !v.held {
                v.pedalled = false;
                Self::release(v);
            }
        }
    }

    /// The regions a key at `vel` starts, into `self.picks`.
    fn pick_regions(&mut self, note: u8, vel: u8) {
        self.picks.clear();
        let r = self.rng.unit();
        let Some(pack) = &self.pack else { return };
        for (i, pr) in pack.manifest.regions.iter().enumerate() {
            let g = &pr.region;
            if g.trigger == Trigger::Attack
                && (g.lokey..=g.hikey).contains(&(note as i32))
                && (g.lovel..=g.hivel).contains(&vel)
                && r >= g.lorand
                && (r < g.hirand || g.hirand >= 1.0)
                && self.picks.len() < self.picks.capacity()
            {
                self.picks.push(i);
            }
        }
    }

    /// Starts fading voice `i` out (a steal, a restrike): no click, and the slot frees itself.
    fn fade_out(&mut self, i: usize) {
        let v = &mut self.voices[i];
        if v.on && !v.fading {
            v.fading = true;
            v.fade = 1.0;
            v.held = false;
            v.pedalled = false;
        }
    }

    /// A slot for a new voice. With `MAX_VOICES` already playing, one is stolen (the quietest
    /// released, else the oldest) and fades out in a spare slot's time; only when every spare is
    /// still fading is the quietest of those cut.
    fn free_slot(&mut self) -> usize {
        let live = |v: &Voice| v.on && !v.fading;
        if self.voices.iter().filter(|v| live(v)).count() >= MAX_VOICES {
            let released = (0..POOL).filter(|&i| live(&self.voices[i]) && !self.voices[i].held && !self.voices[i].pedalled);
            let victim = released
                .min_by(|&a, &b| self.voices[a].amp.level.total_cmp(&self.voices[b].amp.level))
                .or_else(|| (0..POOL).filter(|&i| live(&self.voices[i])).min_by_key(|&i| self.voices[i].age));
            if let Some(v) = victim {
                self.fade_out(v);
            }
        }
        if let Some(i) = self.voices.iter().position(|v| !v.on) {
            return i;
        }
        let i = (0..POOL).filter(|&i| self.voices[i].fading).min_by(|&a, &b| self.voices[a].fade.total_cmp(&self.voices[b].fade)).unwrap_or(0);
        self.voices[i].on = false;
        self.voices[i].fading = false;
        i
    }

    /// Starts region `region` on voice `i` for `note`; `fresh`: from the sample's start, else the
    /// voice (mono, legato) keeps playing and only its pitch moves.
    fn start(&mut self, i: usize, region: usize, note: u8, vel: f32, fresh: bool) {
        let Some(pack) = self.pack.clone() else { return };
        self.clock += 1;
        let glide = glide_s(self.params[GLIDE]) > 0.0;
        let from = self.last.filter(|_| glide);
        let start_at = self.params[START].clamp(0.0, 1.0);
        let pr = &pack.manifest.regions[region];
        let info = &pack.manifest.samples[pr.sample];
        let g = &pr.region;
        let was_on = self.voices[i].on;
        let v = &mut self.voices[i];
        if !was_on {
            v.fading = false;
            v.fade = 1.0;
        }
        v.note = note;
        v.held = true;
        v.pedalled = false;
        v.target = note as f32;
        if fresh || !was_on {
            v.vel = vel;
            v.age = self.clock;
            v.since = 0.0;
            v.region = region;
            v.sample = pr.sample;
            v.frames = info.frames;
            v.looped = g.looped(info.frames);
            v.mode = g.loop_mode;
            v.centre = g.pitch_keycenter as f32;
            v.keytrack = g.pitch_keytrack / 100.0;
            v.tune = g.tune_cents / 100.0;
            v.rate = info.rate as f64;
            let vt = (g.amp_veltrack / 100.0).clamp(0.0, 1.0);
            v.gain = 10f32.powf(g.volume_db / 20.0) * (1.0 - vt + vt * vel.max(0.05));
            // Start: up to the end of what is kept in memory (about 0.13 s; reading further would
            // wait on the disk here), or half the sample, or the loop's start.
            let room = ((PRELOAD_BLOCKS - 1) * BLOCK).min(info.frames / 2).min(v.looped.map_or(usize::MAX, |(s, _)| s.max(1)));
            v.src = (start_at * room as f32) as usize;
            v.cached = usize::MAX;
            v.valid = 0;
            for f in v.fr.iter_mut().take(HIST) {
                *f = [0.0; 2];
            }
            v.pos = HIST as f64;
            v.amp.stage = Stage::Attack;
            v.fenv.stage = Stage::Attack;
            if !was_on {
                v.amp.level = 0.0;
                v.fenv.level = 0.0;
                v.filt = [[Svf::default(); 2]; 2];
            }
            v.pitch = if !was_on { from.unwrap_or(note as f32) } else if glide { v.pitch } else { note as f32 };
            v.on = v.refill(&pack, &mut self.dec);
        }
        self.last = Some(note as f32);
        self.publish(i);
    }

    fn note_on(&mut self, note: u8, vel7: u8) {
        if self.pack.is_none() {
            return;
        }
        let vel = vel7 as f32 / 127.0;
        // LFO on Key: the first key after all were up starts its cycle.
        if step(self.params[LFO_KEY], LFO_KEYS.len()) == 1 && !self.voices.iter().any(|v| v.held || v.pedalled) {
            self.lfo.restart(&mut self.rng);
        }
        self.pick_regions(note, vel7);
        if self.picks.is_empty() {
            return;
        }
        if self.mode() != 0 {
            self.mono.retain(|&i| self.voices[i].on && !self.voices[i].fading);
            let legato = self.mode() == 2 && !self.stack.is_empty() && !self.mono.is_empty();
            self.stack.retain(|&n| n != note);
            self.stack.push(note);
            if legato {
                // A key over a held one only moves the pitch of every layer playing.
                for k in 0..self.mono.len() {
                    let i = self.mono[k];
                    let r = self.voices[i].region;
                    self.start(i, r, note, vel, false);
                }
                return;
            }
            // Mono: the key's layers struck afresh; the ones playing fade out under them.
            for k in 0..self.mono.len() {
                let i = self.mono[k];
                self.fade_out(i);
            }
            self.mono.clear();
            for k in 0..self.picks.len() {
                let r = self.picks[k];
                let i = self.free_slot();
                self.start(i, r, note, vel, true);
                if self.voices[i].on && !self.mono.contains(&i) {
                    self.mono.push(i);
                }
            }
            return;
        }
        for k in 0..self.picks.len() {
            let r = self.picks[k];
            // The same key struck again: its old voice for this region fades out (no pile-up).
            if let Some(i) = self.voices.iter().position(|v| v.on && !v.fading && v.note == note && v.region == r && !v.held) {
                self.fade_out(i);
            }
            let i = self.free_slot();
            self.start(i, r, note, vel, true);
        }
    }

    fn note_off(&mut self, note: u8) {
        self.stack.retain(|&n| n != note);
        if self.mode() != 0 {
            let pedal = self.ctl.pedal;
            let glide = glide_s(self.params[GLIDE]) > 0.0;
            let prev = self.stack.last().copied();
            if prev.is_some() && !self.mono.iter().any(|&i| self.voices[i].on && self.voices[i].note == note) {
                return;
            }
            if let Some(prev) = prev {
                self.last = Some(prev as f32);
            }
            for k in 0..self.mono.len() {
                let v = &mut self.voices[self.mono[k]];
                if v.note != note || !v.on || v.fading {
                    continue;
                }
                match prev {
                    // Back to the key still held, without striking it again.
                    Some(prev) => {
                        v.note = prev;
                        v.target = prev as f32;
                        if !glide {
                            v.pitch = prev as f32;
                        }
                    }
                    None => {
                        v.held = false;
                        if pedal {
                            v.pedalled = true;
                        } else {
                            Self::release(v);
                        }
                    }
                }
            }
            return;
        }
        let pedal = self.ctl.pedal;
        for v in &mut self.voices {
            if v.on && v.held && v.note == note {
                v.held = false;
                if pedal {
                    v.pedalled = true;
                } else {
                    Self::release(v);
                }
            }
        }
    }

    fn publish(&self, i: usize) {
        if let Some(r) = &self.readahead {
            let v = &self.voices[i];
            let word = if v.on { ((v.sample as u64 + 1) << 32) | (v.src / BLOCK) as u64 } else { 0 };
            r.slots[i].store(word, Ordering::Relaxed);
            let back = match v.looped {
                Some((start, _)) if v.on => ((v.sample as u64 + 1) << 32) | (start / BLOCK) as u64,
                _ => 0,
            };
            r.loops[i].store(back, Ordering::Relaxed);
        }
    }

    fn publish_all(&self) {
        for i in 0..POOL {
            self.publish(i);
        }
    }

    /// Adds `len` samples from `start` to `l` and `r`.
    pub fn render(&mut self, l: &mut [f32], r: &mut [f32], start: usize, len: usize) {
        let end = (start + len).min(l.len()).min(r.len());
        let mut at = start;
        while at < end {
            let n = CTRL.min(end - at);
            self.block(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
        }
    }

    fn block(&mut self, l: &mut [f32], r: &mut [f32]) {
        self.check_mode();
        let sr = self.sr;
        let n = l.len();
        let nf = n as f32;
        let mut p = self.params;
        self.smooth.apply(&mut p, &SMOOTHED, nf, sr);

        // The LFO and the vibrato, shared by all voices.
        let lfo = self.lfo.value(step(p[LFO_SHAPE], SHAPES.len())) * p[LFO_AMOUNT].clamp(0.0, 1.0);
        self.lfo.advance(lfo_rate_hz(&p, self.tempo) * nf / sr, &mut self.rng);
        let dest = step(p[LFO_DEST], DESTS.len());
        let vib_wave = (self.vib_phase * std::f32::consts::TAU).sin();
        self.vib_phase = (self.vib_phase + vib_hz(p[VIB_RATE]) * nf / sr).fract();
        let vib_mode = step(p[VIBRATO], VIBRATOS.len());
        let vib_semis = vib_cents(p[VIB_DEPTH]) / 100.0 * vib_wave;

        // The tape: a slow wow, a faster flutter, both deeper as Tape goes up.
        let tape = p[TAPE].clamp(0.0, 1.0);
        self.tape.wow = (self.tape.wow + 0.55 * nf / sr).fract();
        self.tape.flutter = (self.tape.flutter + 6.3 * nf / sr).fract();
        let wobble = tape * ((self.tape.wow * std::f32::consts::TAU).sin() * 0.14 + (self.tape.flutter * std::f32::consts::TAU).sin() * 0.04);
        let limit = step(p[TAPE_LIMIT], LIMITS.len()) == 1;

        let tune = int(p[OCTAVE], -2, 2) as f32 * 12.0
            + int(p[TRANSPOSE], -12, 12) as f32
            + fine_cents(p[FINE]) / 100.0
            + self.ctl.bend * int(p[BEND], 0, 12) as f32
            + wobble
            + if dest == 0 { lfo * lfo.abs() * 12.0 } else { 0.0 };
        let glide = glide_s(p[GLIDE]);
        let glide_k = if glide > 0.0 { (-nf / (glide * sr / 3.0)).exp() } else { 0.0 };

        let ftype = step(p[FILTER_TYPE], FILTERS.len());
        let k = 2.0 - 1.96 * p[RESONANCE].clamp(0.0, 1.0).powf(0.8);
        let track = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0][step(p[KB_TRACK], TRACKS.len())];
        let cut_oct = cutoff_hz(p[CUTOFF]).log2() + if dest == 1 { lfo * 4.0 } else { 0.0 };
        let env_amt = signed(p[FENV_AMT]) * 8.0;
        let fvel = p[FENV_VEL] >= 0.5;
        let fshape = Shape::new(nf, sr, time_s(p[F_ATTACK]), time_s(p[F_DECAY]), p[F_SUSTAIN].clamp(0.0, 1.0), time_s(p[F_RELEASE]));
        let ashape = Shape::new(1.0, sr, time_s(p[A_ATTACK]), time_s(p[A_DECAY]), p[A_SUSTAIN].clamp(0.0, 1.0), time_s(p[A_RELEASE]));
        let amp_vel = step(p[AMP_VEL], VELOCITIES.len());
        let trem = if dest == 2 { 1.0 - lfo.abs() * 0.5 - lfo * 0.5 } else { 1.0 };
        let nyq = 0.45 * sr;

        let Some(pack) = self.pack.clone() else {
            self.finish(l, r, &p, 0.0);
            return;
        };
        let mut running = 0.0f32;
        let fade_step = 1.0 / (FADE_S * sr);
        for slot in 0..POOL {
            if !self.voices[slot].on {
                continue;
            }
            let src_block = self.voices[slot].src / BLOCK;
            let v = &mut self.voices[slot];
            v.pitch = if glide_k > 0.0 { v.target + (v.pitch - v.target) * glide_k } else { v.target };
            let vib = match vib_mode {
                1 => vib_semis * (v.since / 0.4).clamp(0.0, 1.0),
                2 => vib_semis * self.ctl.wheel,
                3 => vib_semis * self.ctl.pressure,
                _ => 0.0,
            };
            v.since += nf / sr;
            let semis = (v.pitch - v.centre) * v.keytrack + v.tune + tune + vib;
            v.step = (semis as f64 / 12.0).exp2() * v.rate / sr as f64;

            let filter = if ftype > 0 {
                let fe = v.fenv.run(&fshape);
                let vel_f = if fvel { 0.4 + 0.6 * v.vel } else { 1.0 };
                let oct = cut_oct + track * (v.note as f32 - 60.0) / 12.0 + env_amt * fe * vel_f;
                let fc = oct.exp2().clamp(20.0, nyq);
                Some((std::f32::consts::PI * fc / sr).tan())
            } else {
                None
            };
            let vel_gain = match amp_vel {
                0 => 1.0,
                1 => 0.6 + 0.4 * v.vel,
                _ => 0.12 + 0.88 * v.vel.powf(1.4),
            };
            // The tape running out: a fade at its end, then silence.
            let reel = if limit { ((TAPE_SECONDS - v.since) / TAPE_FADE).clamp(0.0, 1.0) } else { 1.0 };
            let out_gain = v.gain * vel_gain * trem * reel;
            let mut alive = reel > 0.0;
            let mut env = v.amp.level;
            for i in 0..n {
                if !alive {
                    break;
                }
                let mut idx = v.pos as usize;
                while idx + 2 >= HIST + v.valid {
                    if !v.refill(&pack, &mut self.dec) {
                        break;
                    }
                    idx = v.pos as usize;
                }
                if idx >= HIST + v.valid {
                    alive = false;
                    break;
                }
                env = v.amp.run(&ashape);
                let frac = (v.pos - idx as f64) as f32;
                let (a, b, c, d) = (v.fr[idx - 1], v.fr[idx], v.fr[idx + 1], v.fr[idx + 2]);
                let mut out = [0.0f32; 2];
                for ch in 0..2 {
                    // Cubic (Catmull-Rom) between b and c.
                    let (p0, p1, p2, p3) = (a[ch], b[ch], c[ch], d[ch]);
                    let mut s = p1 + 0.5 * frac * (p2 - p0 + frac * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + frac * (3.0 * (p1 - p2) + p3 - p0)));
                    if let Some(g) = filter {
                        let f = &mut v.filt[ch];
                        s = match ftype {
                            1 => f[0].run(s, g, k).0,
                            2 => {
                                let a = f[0].run(s, g, k).0;
                                f[1].run(a, g, 1.41).0
                            }
                            3 => f[0].run(s, g, k).2,
                            _ => f[0].run(s, g, k).1 * k.max(0.3),
                        };
                    }
                    out[ch] = s;
                }
                let mut gch = env * out_gain;
                if v.fading {
                    v.fade -= fade_step;
                    if v.fade <= 0.0 {
                        alive = false;
                        break;
                    }
                    gch *= v.fade;
                }
                l[i] += out[0] * gch;
                r[i] += out[1] * gch;
                v.pos += v.step;
                if v.amp.stage == Stage::Off {
                    alive = false;
                }
            }
            running += env * reel;
            if !alive {
                v.on = false;
                v.held = false;
                v.pedalled = false;
                v.fading = false;
            }
            if !alive || v.src / BLOCK != src_block {
                self.publish(slot);
            }
        }
        self.finish(l, r, &p, running.min(1.0));
    }

    /// The tape's colour and hiss, the width, the Volume knob and the pan, then the soft clip.
    fn finish(&mut self, l: &mut [f32], r: &mut [f32], p: &[f32; PARAMS], running: f32) {
        let n = l.len();
        let nf = n as f32;
        let sr = self.sr;
        let tape = p[TAPE].clamp(0.0, 1.0);
        let hiss = p[HISS].clamp(0.0, 1.0);
        let dest = step(p[LFO_DEST], DESTS.len());
        let lfo = if dest == 3 { self.lfo.value(step(p[LFO_SHAPE], SHAPES.len())) * p[LFO_AMOUNT].clamp(0.0, 1.0) } else { 0.0 };
        let target = volume_gain(p[VOLUME]);
        let pan = (signed(p[PAN]) + lfo).clamp(-1.0, 1.0);
        let (gl, gr) = ((1.0 - pan).min(1.0), (1.0 + pan).min(1.0));
        let width = p[WIDTH].clamp(0.0, 1.0);
        // The worn tape's top: from 18 kHz (none) down to 6 kHz.
        let lp_k = 1.0 - (-std::f32::consts::TAU * (18000.0 - 12000.0 * tape) / sr).exp();
        let drive = 1.0 + 3.0 * tape;
        // Hiss: -60 dB to -34 dB under the notes, while tapes run.
        let hiss_gain = if hiss > 0.0 { 10f32.powf((-60.0 + 26.0 * hiss) / 20.0) } else { 0.0 };
        let run_k = 1.0 - (-nf / (0.05 * sr)).exp();
        self.tape.running += (running - self.tape.running) * run_k;
        let step_g = (target - self.gain) / nf;
        for i in 0..n {
            self.gain += step_g;
            let (mut a, mut b) = (l[i], r[i]);
            if width < 1.0 {
                let (m, s) = ((a + b) * 0.5, (a - b) * 0.5 * width);
                (a, b) = (m + s, m - s);
            }
            if tape > 0.0 {
                for (ch, x) in [&mut a, &mut b].into_iter().enumerate() {
                    let y = (*x * drive).tanh() / drive.tanh().max(1e-3) * (1.0 / (1.0 + 0.5 * tape));
                    self.tape.lp[ch] += (y - self.tape.lp[ch]) * lp_k;
                    *x = self.tape.lp[ch];
                }
            }
            if hiss_gain > 0.0 && self.tape.running > 1e-3 {
                let w = self.tape.noise();
                self.tape.hiss_lp += (w - self.tape.hiss_lp) * 0.35;
                self.tape.hiss_hp += (self.tape.hiss_lp - self.tape.hiss_hp) * 0.02;
                let h = (self.tape.hiss_lp - self.tape.hiss_hp) * hiss_gain * self.tape.running;
                a += h;
                b += h * 0.9;
            }
            l[i] = soft_clip(a * self.gain * gl);
            r[i] = soft_clip(b * self.gain * gr);
        }
        self.gain = target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use live_kit::pack::{encode_sample, write_pack, PackRegion, Packed};
    use live_kit::sfz::Region;

    const SR: f32 = 48000.0;

    fn region(key: i32, mode: LoopMode, loop_start: u32, loop_end: u32) -> Region {
        Region {
            sample: "s.wav".into(),
            lokey: 0,
            hikey: 127,
            lovel: 0,
            hivel: 127,
            pitch_keycenter: key,
            pitch_keytrack: 100.0,
            tune_cents: 0.0,
            volume_db: 0.0,
            amp_veltrack: 0.0,
            ampeg_release: 0.2,
            trigger: Trigger::Attack,
            rt_decay: 0.0,
            lorand: 0.0,
            hirand: 1.0,
            group: 0,
            off_by: 0,
            loop_mode: mode,
            loop_start,
            loop_end,
        }
    }

    /// A kit of one sine at `hz`, `secs` long, recorded at 48 kHz for key 69, looped as asked.
    fn kit(hz: f32, secs: f32, mode: LoopMode) -> Arc<Pack> {
        let n = (secs * SR) as usize;
        let s: Vec<i16> = (0..n).map(|i| ((std::f32::consts::TAU * hz * i as f32 / SR).sin() * 16000.0) as i16).collect();
        let (data, offs) = encode_sample(&[s]);
        let p = Packed { name: "s.wav".into(), frames: n, channels: 1, rate: SR as u32, data, offs };
        // A whole number of cycles from 1000 frames on, so the loop is seamless.
        let cycle = SR / hz;
        let ls = 1000u32;
        let le = ls + (cycle * (((n as f32 * 0.5) / cycle).floor())) as u32 - 1;
        let bytes = write_pack("sine", "", "Test", &[p], vec![PackRegion { sample: 0, region: region(69, mode, ls, le) }]);
        Arc::new(Pack::from_bytes(bytes).unwrap())
    }

    fn play(e: &mut Engine, secs: f32) -> (Vec<f32>, Vec<f32>) {
        let n = (secs * SR) as usize;
        let mut l = vec![0.0; n];
        let mut r = vec![0.0; n];
        let mut at = 0;
        while at < n {
            let k = 128.min(n - at);
            e.render(&mut l, &mut r, at, k);
            at += k;
        }
        (l, r)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn tone(x: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, v) in x.iter().enumerate() {
            let ph = std::f32::consts::TAU * hz * i as f32 / SR;
            re += v * ph.cos();
            im += v * ph.sin();
        }
        (re * re + im * im).sqrt() / x.len() as f32
    }

    fn set(e: &mut Engine, i: usize, plain: f32) {
        e.params[i] = from_plain(i, plain);
    }

    #[test]
    fn a_key_plays_the_sample_at_its_pitch() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::NoLoop)), SR);
        e.midi([0x90, 81, 100]); // an octave over the recorded key
        let (l, _) = play(&mut e, 0.2);
        let s = &l[2000..8000];
        assert!(tone(s, 880.0) > 5.0 * tone(s, 440.0), "{} {}", tone(s, 880.0), tone(s, 440.0));
    }

    #[test]
    fn an_unlooped_sample_ends_and_a_looped_one_holds() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::NoLoop)), SR);
        e.midi([0x90, 69, 100]);
        play(&mut e, 1.0);
        assert_eq!(e.active(), 0, "plays to its end");

        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::Continuous)), SR);
        e.midi([0x90, 69, 100]);
        let (l, _) = play(&mut e, 3.0);
        assert_eq!(e.active(), 1);
        let (early, late) = (rms(&l[4800..14400]), rms(&l[(2.5 * SR) as usize..]));
        assert!(late > 0.8 * early, "still sounding through the loop: {late} vs {early}");
        // Seamless: no jump bigger than the sine's own step.
        let max_step = l.windows(2).skip(4800).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(max_step < 0.05, "{max_step}");
        e.midi([0x80, 69, 0]);
        play(&mut e, 3.0);
        assert_eq!(e.active(), 0, "the release ends it");
    }

    #[test]
    fn a_sustain_loop_plays_on_to_the_end_after_the_key() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::Sustain)), SR);
        set(&mut e, A_RELEASE, 10000.0);
        e.midi([0x90, 69, 100]);
        play(&mut e, 2.0);
        assert_eq!(e.active(), 1, "loops while held");
        e.midi([0x80, 69, 0]);
        play(&mut e, 1.0);
        assert_eq!(e.active(), 0, "out of the loop to the sample's end, long release or not");
    }

    #[test]
    fn the_tape_runs_out_after_eight_seconds() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::Continuous)), SR);
        set(&mut e, TAPE_LIMIT, 1.0);
        e.midi([0x90, 69, 100]);
        play(&mut e, 7.0);
        assert_eq!(e.active(), 1);
        play(&mut e, 1.5);
        assert_eq!(e.active(), 0);
    }

    #[test]
    fn tape_and_hiss_stay_in_range_and_hiss_stops_with_the_notes() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::Continuous)), SR);
        set(&mut e, TAPE, 100.0);
        set(&mut e, HISS, 100.0);
        for n in [57, 60, 64, 67, 69, 72] {
            e.midi([0x90, n, 127]);
        }
        let (l, r) = play(&mut e, 1.0);
        assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() <= 1.0));
        e.midi([0xB0, 123, 0]);
        play(&mut e, 2.0);
        let (l, _) = play(&mut e, 0.5);
        assert!(rms(&l) < 1e-4, "no hiss without notes: {}", rms(&l));
    }

    #[test]
    fn many_keys_stay_under_full_scale_and_steal_voices() {
        let mut e = Engine::new(Some(kit(220.0, 0.5, LoopMode::Continuous)), SR);
        for n in 30..80 {
            e.midi([0x90, n, 127]);
        }
        let (l, r) = play(&mut e, 0.3);
        assert_eq!(e.active(), MAX_VOICES);
        assert!(l.iter().chain(&r).all(|x| x.abs() <= 1.0));
    }

    #[test]
    fn mode_changes_and_no_kit_leave_nothing_hanging() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::Continuous)), SR);
        set(&mut e, A_RELEASE, 50.0);
        for n in [60, 64, 67] {
            e.midi([0x90, n, 100]);
        }
        play(&mut e, 0.1);
        set(&mut e, VOICE_MODE, 1.0);
        for n in [60, 64, 67] {
            e.midi([0x80, n, 0]);
        }
        play(&mut e, 1.0);
        assert_eq!(e.active(), 0);

        let mut e = Engine::new(None, SR);
        e.midi([0x90, 60, 100]);
        let (l, _) = play(&mut e, 0.1);
        assert!(l.iter().all(|x| *x == 0.0));
    }

    #[test]
    fn the_filter_takes_the_top_off() {
        let level = |cut: f32| {
            let mut e = Engine::new(Some(kit(2000.0, 0.5, LoopMode::Continuous)), SR);
            set(&mut e, FILTER_TYPE, 2.0);
            set(&mut e, CUTOFF, cut);
            set(&mut e, RESONANCE, 0.0);
            set(&mut e, FENV_AMT, 0.0);
            e.midi([0x90, 69, 100]);
            let (l, _) = play(&mut e, 0.3);
            rms(&l[4800..])
        };
        assert!(level(300.0) < level(20000.0) * 0.1);
    }

    #[test]
    fn mono_glides_between_keys() {
        let mut e = Engine::new(Some(kit(440.0, 0.5, LoopMode::Continuous)), SR);
        set(&mut e, VOICE_MODE, 2.0);
        set(&mut e, GLIDE, 300.0);
        e.midi([0x90, 57, 100]);
        play(&mut e, 0.3);
        e.midi([0x90, 69, 100]);
        play(&mut e, 0.05);
        assert_eq!(e.active(), 1);
        let p = e.voices.iter().find(|v| v.on).unwrap().pitch;
        assert!(p > 57.5 && p < 68.5, "{p}");
    }

    /// The biggest jump between two samples in a row.
    fn jump(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn a_restrike_or_a_steal_fades_the_old_voice_instead_of_cutting_it() {
        let mut e = Engine::new(Some(kit(220.0, 0.5, LoopMode::Continuous)), SR);
        set(&mut e, A_RELEASE, 2000.0);
        e.midi([0x90, 69, 127]);
        play(&mut e, 0.2);
        e.midi([0x80, 69, 0]);
        let (steady, _) = play(&mut e, 0.01);
        // The block ends mid-cycle: a cut voice would drop from where the wave is to nothing.
        let peak = steady.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let mut before = 0.0f32;
        while before.abs() < 0.7 * peak {
            before = play(&mut e, 1.5 / SR).0[0];
        }
        e.midi([0x90, 69, 127]);
        let (after, _) = play(&mut e, 0.02);
        let worst = jump(&[&[before][..], &after[..]].concat());
        assert!(worst < 3.0 * jump(&steady), "restrike jumps {worst} vs {}", jump(&steady));
        assert_eq!(e.active(), 1, "the old voice is gone after its fade");

        // All voices busy: the stolen one fades the same way.
        let mut e = Engine::new(Some(kit(220.0, 0.5, LoopMode::Continuous)), SR);
        for n in 30..(30 + MAX_VOICES as u8) {
            e.midi([0x90, n, 127]);
        }
        play(&mut e, 0.1013);
        e.midi([0x90, 100, 127]);
        assert_eq!(e.active(), MAX_VOICES);
        assert_eq!(e.voices.iter().filter(|v| v.on && v.fading).count(), 1);
        play(&mut e, 0.02);
        assert_eq!(e.voices.iter().filter(|v| v.on).count(), MAX_VOICES);
    }

    #[test]
    fn mono_and_legato_play_every_layer() {
        let n = 24000;
        let s: Vec<i16> = (0..n).map(|i| ((std::f32::consts::TAU * 220.0 * i as f32 / SR).sin() * 16000.0) as i16).collect();
        let (data, offs) = encode_sample(&[s]);
        let p = Packed { name: "s.wav".into(), frames: n, channels: 1, rate: SR as u32, data, offs };
        let r = |_| PackRegion { sample: 0, region: region(69, LoopMode::Continuous, 1000, 11999) };
        let bytes = write_pack("two", "", "Test", &[p], vec![r(0), r(1)]);
        let pack = Arc::new(Pack::from_bytes(bytes).unwrap());
        for mode in [1.0, 2.0] {
            let mut e = Engine::new(Some(pack.clone()), SR);
            set(&mut e, VOICE_MODE, mode);
            e.midi([0x90, 60, 100]);
            play(&mut e, 0.05);
            assert_eq!(e.active(), 2, "mode {mode}: both layers");
            e.midi([0x90, 64, 100]);
            play(&mut e, 0.05);
            assert_eq!(e.active(), 2, "mode {mode}: still both, not four");
            e.midi([0x80, 64, 0]);
            play(&mut e, 0.02);
            assert!(e.voices.iter().filter(|v| v.on && !v.fading).all(|v| v.note == 60), "back to the held key");
            e.midi([0x80, 60, 0]);
            play(&mut e, 2.0);
            assert_eq!(e.active(), 0);
        }
    }
}
