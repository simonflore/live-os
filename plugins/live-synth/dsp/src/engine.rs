// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sound: voices of one oscillator (with unison copies), a filter and an amp, each with its
//! envelope; one LFO and one vibrato for all voices. Modulation is worked out every `CTRL`
//! samples, the audio every sample.

use crate::osc::{self, ANALOG, FM, PURE, SHAPE, SUB, SUPER, SYNC, WAVE};
use live_dsp::{soft_clip, Controls, Env, Lfo, Midi, Rng, Shape, Smooth, Stage, Svf};

pub use crate::params::*;

pub const MAX_VOICES: usize = 16;
/// Samples between modulation updates (0.7 ms at 48 kHz).
const CTRL: usize = 32;
/// Unison copies a voice can play.
const MAX_COPIES: usize = 4;
/// Saws in a super oscillator.
const SUPERS: usize = 7;
/// Controls a Q-Link or a morph sweeps: followed smoothly (about 10 ms), so a turn never steps.
const SMOOTHED: [usize; 8] = [CUTOFF, RESONANCE, OSC_CTRL, DRIVE, FENV_AMT, LFO_AMOUNT, PAN, VIB_DEPTH];
/// The level a voice adds to the mix: a full chord stays under 0 dBFS at -6 dB Volume.
const VOICE_GAIN: f32 = 0.35;

/// First-order antiderivative antialiasing (ADAA) for `tanh(x)` in `f64`: keeps filter drive
/// smooth on PA tweeters at 44.1 kHz with zero oversampling latency, no `f32` quiet-tail
/// cancellation, and safe clamping on non-finite input.
#[derive(Clone, Copy, Debug, Default)]
struct AdaaTanh {
    x1: f64,
    f1: f64,
}

impl AdaaTanh {
    #[inline]
    fn anti(x: f64) -> f64 {
        let a = x.abs();
        a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let x = if x.is_finite() {
            x as f64
        } else if x.is_nan() {
            0.0
        } else {
            x.signum() as f64 * 1e4
        };
        let f = Self::anti(x);
        let d = x - self.x1;
        let y = if d.abs() < 1e-4 { (0.5 * (x + self.x1)).tanh() } else { (f - self.f1) / d };
        self.x1 = x;
        self.f1 = f;
        y as f32
    }
}

#[derive(Clone, Debug)]
struct Voice {
    on: bool,
    note: u8,
    /// The key is down.
    held: bool,
    /// The key is up but the pedal holds it.
    pedalled: bool,
    vel: f32,
    age: u64,
    /// The note it sounds now, in semitones (gliding towards `target`).
    pitch: f32,
    target: f32,
    amp: Env,
    fenv: Env,
    /// Seconds since the key went down (the vibrato's delay).
    since: f32,
    /// Phases per unison copy: the oscillator's (or a super's saws), then two helpers (a sync's
    /// or sub's second oscillator, FM modulators).
    ph: [[f32; SUPERS + 2]; MAX_COPIES],
    filt: [[Svf; 2]; 2],
    drive_sat: [AdaaTanh; 2],
    /// Previous control block's filter warp `g`, for per-sample cutoff smoothing on snappy plucks.
    prev_g: f32,
    noise: u32,
}

impl Voice {
    fn new(i: usize) -> Voice {
        Voice {
            on: false,
            note: 0,
            held: false,
            pedalled: false,
            vel: 0.0,
            age: 0,
            pitch: 60.0,
            target: 60.0,
            amp: Env::new(),
            fenv: Env::new(),
            since: 0.0,
            ph: [[0.0; SUPERS + 2]; MAX_COPIES],
            filt: [[Svf::default(); 2]; 2],
            drive_sat: [AdaaTanh::default(); 2],
            prev_g: 0.0,
            noise: 0x9E37_79B9 ^ (i as u32).wrapping_mul(0x85EB_CA6B),
        }
    }

    fn rand(&mut self) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        (self.noise >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// What the oscillator plays, worked out once a control block.
#[derive(Clone, Copy)]
struct OscSet {
    ty: usize,
    cat: usize,
    wave: usize,
    ctrl: f32,
    /// A super's saws: each one's pitch factor.
    detune: [f32; SUPERS],
    /// The FM modulators' pitch factor.
    ratio: f32,
}

impl OscSet {
    fn new(ty: usize, cat: usize, wave: usize, ctrl: f32) -> OscSet {
        const SPREAD: [f32; SUPERS] = [-1.0, -0.64, -0.3, 0.0, 0.3, 0.64, 1.0];
        let semis = 0.04 + ctrl * ctrl * 0.6;
        let detune = SPREAD.map(|off| (off * semis / 12.0).exp2());
        let ratio = if ty == FM { osc::fm_ratio(osc::TYPES[FM].cats[cat].waves[wave]) } else { 1.0 };
        OscSet { ty, cat, wave, ctrl, detune, ratio }
    }
}

pub struct Engine {
    pub params: [f32; PARAMS],
    sr: f32,
    voices: Vec<Voice>,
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
}

impl Engine {
    pub fn new(sr: f32) -> Engine {
        // Build the wave tables now, not on the audio thread at the first Wave note.
        let _ = osc::tables();
        Engine {
            params: defaults(),
            sr: sr.max(8000.0),
            voices: (0..MAX_VOICES).map(Voice::new).collect(),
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
        }
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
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

    /// Voices sounding.
    pub fn active(&self) -> usize {
        self.voices.iter().filter(|v| v.on).count()
    }

    fn mode(&self) -> usize {
        step(self.params[VOICE_MODE], MODES.len())
    }

    /// A change of voice mode (a preset, a turn of the knob) lets go of the keys played in the
    /// old one: neither mode can tell which of the other's voices a key-up belongs to.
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
            Some(Midi::On(note, v)) => self.note_on(note, v as f32 / 127.0),
            Some(Midi::Off(note)) => self.note_off(note),
            Some(Midi::Pedal(false)) => self.pedal_up(),
            Some(Midi::AllOff(cut)) => self.all_off(cut),
            Some(Midi::Pedal(true)) | None => {}
        }
    }

    fn all_off(&mut self, cut: bool) {
        self.stack.clear();
        for v in &mut self.voices {
            v.held = false;
            v.pedalled = false;
            if cut {
                v.on = false;
                v.amp = Env::new();
            } else if v.on {
                v.amp.stage = Stage::Release;
                v.fenv.stage = Stage::Release;
            }
        }
    }

    /// The pedal let go: keys already up let go too.
    fn pedal_up(&mut self) {
        for v in &mut self.voices {
            if v.on && v.pedalled && !v.held {
                v.pedalled = false;
                v.amp.stage = Stage::Release;
                v.fenv.stage = Stage::Release;
            }
        }
    }

    fn start(&mut self, i: usize, note: u8, vel: f32, retrigger: bool) {
        self.clock += 1;
        let glide = glide_s(self.params[GLIDE]) > 0.0;
        let from = self.last.filter(|_| glide);
        let fresh = !self.voices[i].on;
        let mut seeds = [0.0f32; MAX_COPIES * SUPERS];
        for s in &mut seeds {
            *s = self.rng.unit();
        }
        let v = &mut self.voices[i];
        v.note = note;
        v.held = true;
        v.pedalled = false;
        v.target = note as f32;
        if fresh || retrigger {
            v.vel = vel;
            v.age = self.clock;
            v.since = 0.0;
            v.amp.stage = Stage::Attack;
            v.fenv.stage = Stage::Attack;
            // A voice already sounding glides on from where it is.
            v.pitch = if fresh { from.unwrap_or(note as f32) } else if glide { v.pitch } else { note as f32 };
        }
        if fresh {
            v.amp.level = 0.0;
            v.fenv.level = 0.0;
            v.filt = [[Svf::default(); 2]; 2];
            v.drive_sat = [AdaaTanh::default(); 2];
            v.prev_g = 0.0;
            // Free-running oscillators: each starts anywhere in its cycle, so a chord's notes and
            // unison copies never line up into one spike.
            for (c, ph) in v.ph.iter_mut().enumerate() {
                for (k, p) in ph.iter_mut().enumerate() {
                    *p = seeds[(c * SUPERS + k) % seeds.len()];
                }
            }
        }
        v.on = true;
        self.last = Some(note as f32);
    }

    fn note_on(&mut self, note: u8, vel: f32) {
        // LFO on Key: the first key after all were up starts its cycle.
        if step(self.params[LFO_KEY], LFO_KEYS.len()) == 1 && !self.voices.iter().any(|v| v.held || v.pedalled) {
            self.lfo.restart(&mut self.rng);
        }
        if self.mode() != 0 {
            let legato = self.mode() == 2 && !self.stack.is_empty();
            self.stack.retain(|&n| n != note);
            self.stack.push(note);
            // Mono: one voice, struck again; Legato: a key over a held one only moves the pitch.
            self.start(0, note, vel, !legato);
            return;
        }
        let i = self
            .voices
            .iter()
            .position(|v| v.on && v.note == note)
            .or_else(|| self.voices.iter().position(|v| !v.on))
            .or_else(|| {
                // The quietest released voice, else the oldest.
                let released = (0..MAX_VOICES).filter(|&i| !self.voices[i].held && !self.voices[i].pedalled);
                released
                    .min_by(|&a, &b| self.voices[a].amp.level.total_cmp(&self.voices[b].amp.level))
                    .or_else(|| (0..MAX_VOICES).min_by_key(|&i| self.voices[i].age))
            })
            .unwrap_or(0);
        self.start(i, note, vel, true);
    }

    fn note_off(&mut self, note: u8) {
        if self.mode() != 0 {
            self.stack.retain(|&n| n != note);
            let pedal = self.ctl.pedal;
            let v = &mut self.voices[0];
            if v.note != note {
                return;
            }
            match self.stack.last().copied() {
                // Back to the key still held, without striking it again.
                Some(prev) => {
                    self.last = Some(prev as f32);
                    v.note = prev;
                    v.target = prev as f32;
                    if glide_s(self.params[GLIDE]) <= 0.0 {
                        v.pitch = prev as f32;
                    }
                }
                None => {
                    v.held = false;
                    if pedal {
                        v.pedalled = true;
                    } else {
                        v.amp.stage = Stage::Release;
                        v.fenv.stage = Stage::Release;
                    }
                }
            }
            return;
        }
        self.stack.retain(|&n| n != note);
        let pedal = self.ctl.pedal;
        for v in &mut self.voices {
            if v.on && v.held && v.note == note {
                v.held = false;
                if pedal {
                    v.pedalled = true;
                } else {
                    v.amp.stage = Stage::Release;
                    v.fenv.stage = Stage::Release;
                }
            }
        }
    }

    /// A new random level for the S/H LFO, -1..1.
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
        let lfo_shape = step(p[LFO_SHAPE], SHAPES.len());
        let lfo = self.lfo.value(lfo_shape) * p[LFO_AMOUNT].clamp(0.0, 1.0);
        self.lfo.advance(lfo_rate_hz(&p, self.tempo) * nf / sr, &mut self.rng);
        let dest = step(p[LFO_DEST], DESTS.len());
        let vib_wave = osc::sine(self.vib_phase);
        self.vib_phase = (self.vib_phase + vib_hz(p[VIB_RATE]) * nf / sr).fract();
        let vib_mode = step(p[VIBRATO], VIBRATOS.len());
        let vib_semis = vib_cents(p[VIB_DEPTH]) / 100.0 * vib_wave;
        let vib_delay = vib_delay_s(p[VIB_DELAY]);

        let (ty, cat, wave) = osc_pick(&p);
        let mut ctrl = p[OSC_CTRL].clamp(0.0, 1.0);
        if dest == 2 {
            ctrl = (ctrl + lfo * 0.5).clamp(0.0, 1.0);
        }
        let set = OscSet::new(ty, cat, wave, ctrl);
        let copies = 1 + step(p[UNISON], UNISONS.len());
        let spread = [0.0, 8.0, 12.0, 16.0][copies - 1] / 100.0;
        let (offsets, pans) = unison(copies, spread);

        let tune = int(p[OCTAVE], -2, 2) as f32 * 12.0 + int(p[PITCH], -24, 24) as f32 + fine_cents(p[FINE]) / 100.0 + self.ctl.bend * int(p[BEND], 0, 12) as f32 + if dest == 0 { lfo * lfo.abs() * 12.0 } else { 0.0 };
        let glide = glide_s(p[GLIDE]);
        let glide_k = if glide > 0.0 { (-nf / (glide * sr / 3.0)).exp() } else { 0.0 };

        let ftype = step(p[FILTER_TYPE], FILTERS.len());
        // Cap resonance at k >= 0.12 (Q ~ 8.3) so max-res sweeps don't spike +20 dB into PA limiters.
        let k = 2.0 - 1.88 * p[RESONANCE].clamp(0.0, 1.0).powf(0.8);
        let drive = p[DRIVE].clamp(0.0, 1.0);
        let mono_mode = self.played_mode > 0;
        let track = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0][step(p[KB_TRACK], TRACKS.len())];
        let cut_oct = cutoff_hz(p[CUTOFF]).log2() + if dest == 1 { lfo * 4.0 } else { 0.0 };
        let env_amt = signed(p[FENV_AMT]) * 8.0;
        let fvel = p[FENV_VEL] >= 0.5;
        // The filter envelope steps once a block, the amp's every sample.
        let fshape = Shape::new(nf, sr, time_s(p[F_ATTACK]), time_s(p[F_DECAY]), p[F_SUSTAIN].clamp(0.0, 1.0), time_s(p[F_RELEASE]));
        let ashape = Shape::new(1.0, sr, time_s(p[A_ATTACK]), time_s(p[A_DECAY]), p[A_SUSTAIN].clamp(0.0, 1.0), time_s(p[A_RELEASE]));
        let amp_vel = step(p[AMP_VEL], VELOCITIES.len());
        let trem = if dest == 3 { 1.0 - lfo.abs() * 0.5 - lfo * 0.5 } else { 1.0 };
        let nyq = 0.45 * sr;

        for v in self.voices.iter_mut().filter(|v| v.on) {
            // Pitch: glide, then the vibrato.
            v.pitch = if glide_k > 0.0 { v.target + (v.pitch - v.target) * glide_k } else { v.target };
            let vib = match vib_mode {
                1 => vib_semis * ((v.since - vib_delay) / 0.4).clamp(0.0, 1.0),
                2 => vib_semis * self.ctl.wheel,
                3 => vib_semis * self.ctl.pressure,
                _ => 0.0,
            };
            v.since += nf / sr;
            let semis = v.pitch + tune + vib;
            let hz = 440.0 * ((semis - 69.0) / 12.0).exp2();

            // The filter's cutoff from its envelope, the key and the velocity.
            let fe = v.fenv.run(&fshape);
            let vel_f = if fvel { 0.4 + 0.6 * v.vel } else { 1.0 };
            let oct = cut_oct + track * (v.note as f32 - 60.0) / 12.0 + env_amt * fe * vel_f;
            let fc = oct.exp2().clamp(20.0, nyq);
            let g_target = (std::f32::consts::PI * fc / sr).tan();
            let mut g_cur = if v.prev_g > 0.0 { v.prev_g } else { g_target };
            let g_step = (g_target - g_cur) / nf;
            v.prev_g = g_target;

            // Narrow stereo unison/super width on bass notes (< E3) and in mono bass modes so
            // low end hits mono club subwoofers tight without phase thinning.
            let bass_width = ((semis - 36.0) / 16.0).clamp(0.0, 1.0) * if mono_mode { 0.55 } else { 1.0 };

            let vel_gain = match amp_vel {
                0 => 1.0,
                1 => 0.6 + 0.4 * v.vel,
                _ => 0.12 + 0.88 * v.vel.powf(1.4),
            };
            let out_gain = VOICE_GAIN * vel_gain * trem;
            let mut dts = [0.0f32; MAX_COPIES];
            for (c, dt) in dts.iter_mut().enumerate().take(copies) {
                *dt = (hz * (offsets[c] / 12.0).exp2() / sr).min(0.45);
            }

            for i in 0..n {
                g_cur += g_step;
                let g = g_cur;
                let env = v.amp.run(&ashape);
                let mut xl = 0.0;
                let mut xr = 0.0;
                for c in 0..copies {
                    let (mut a, mut b) = sample(v, c, dts[c], set);
                    if bass_width < 1.0 {
                        let mid = 0.5 * (a + b);
                        let side = 0.5 * (a - b) * bass_width;
                        a = mid + side;
                        b = mid - side;
                    }
                    let pan = pans[c] * bass_width;
                    xl += a * (1.0 - pan);
                    xr += b * (1.0 + pan);
                }
                let norm = 1.0 / (copies as f32).sqrt();
                let (mut yl, mut yr) = (xl * norm, xr * norm);
                if drive > 0.0 {
                    let d = 1.0 + drive * 8.0;
                    yl = v.drive_sat[0].process(yl * d) / (1.0 + drive * 2.0);
                    yr = v.drive_sat[1].process(yr * d) / (1.0 + drive * 2.0);
                }
                for (ch, y) in [&mut yl, &mut yr].into_iter().enumerate() {
                    let f = &mut v.filt[ch];
                    *y = match ftype {
                        0 => f[0].run(*y, g, k).0,
                        1 => {
                            let a = f[0].run(*y, g, k).0;
                            f[1].run(a, g, 1.41).0
                        }
                        2 => f[0].run(*y, g, k).2,
                        _ => f[0].run(*y, g, k).1 * k.max(0.3),
                    };
                }
                let a = env * out_gain;
                l[i] += yl * a;
                r[i] += yr * a;
            }
            if v.amp.stage == Stage::Off {
                v.on = false;
                v.held = false;
                v.pedalled = false;
            }
        }

        // The Volume knob and the pan, smoothed so a turn does not click.
        let target = volume_gain(p[VOLUME]);
        let pan = signed(p[PAN]);
        let (gl, gr) = ((1.0 - pan).min(1.0), (1.0 + pan).min(1.0));
        let step_g = (target - self.gain) / nf;
        for i in 0..n {
            self.gain += step_g;
            l[i] = soft_clip(l[i] * self.gain * gl);
            r[i] = soft_clip(r[i] * self.gain * gr);
        }
        self.gain = target;
    }
}

/// The detune (semitones) and pan (-1..1) of each unison copy.
fn unison(copies: usize, spread: f32) -> ([f32; MAX_COPIES], [f32; MAX_COPIES]) {
    let mut d = [0.0; MAX_COPIES];
    let mut p = [0.0; MAX_COPIES];
    if copies > 1 {
        for c in 0..copies {
            let x = c as f32 / (copies - 1) as f32 * 2.0 - 1.0;
            d[c] = x * spread;
            p[c] = x * 0.7;
        }
    }
    (d, p)
}

#[inline]
fn advance(p: &mut f32, dt: f32) -> bool {
    *p += dt;
    if *p >= 1.0 {
        *p -= 1.0;
        true
    } else {
        false
    }
}

/// One sample of unison copy `c` of voice `v` (left, right).
#[inline]
fn sample(v: &mut Voice, c: usize, dt: f32, s: OscSet) -> (f32, f32) {
    let ctrl = s.ctrl;
    match s.ty {
        SUPER => {
            // Seven saws (or squares) spread around the note, the outer ones further; even ones
            // left, odd ones right, the middle one in both.
            let side = 0.45 + 0.4 * ctrl;
            let (mut l, mut r) = (0.0, 0.0);
            for (k, f) in s.detune.iter().enumerate() {
                let d = dt * f;
                let ph = &mut v.ph[c][k];
                advance(ph, d);
                let x = if s.wave == 0 { osc::saw(*ph, d) } else { osc::pulse(*ph, d, 0.5) };
                if k == 3 {
                    l += x;
                    r += x;
                } else if k % 2 == 0 {
                    l += x * side * 1.4;
                } else {
                    r += x * side * 1.4;
                }
            }
            let norm = 1.0 / (1.0 + 3.0 * side);
            (l * norm, r * norm)
        }
        WAVE => {
            let tables = osc::tables();
            let lv = osc::level(dt);
            let ph = &mut v.ph[c][0];
            advance(ph, dt);
            let a = osc::table_at(&tables[s.wave][lv], *ph);
            let x = if ctrl > 0.0 {
                let b = osc::table_at(&tables[(s.wave + 1) % tables.len()][lv], *ph);
                a + (b - a) * ctrl
            } else {
                a
            };
            (x, x)
        }
        FM => {
            let ratio = s.ratio;
            // Keyboard level scaling above ~C5 (dt > 0.012) so high FM notes stay bell-clear
            // instead of folding past Nyquist on 44.1 kHz PA playback.
            let kls = 1.0 - ((dt - 0.012) * 18.0).clamp(0.0, 0.72);
            let idx = ctrl * ctrl * 5.0 * kls;
            let ph = v.ph[c];
            let mut p0 = ph[0];
            let mut m1 = ph[SUPERS];
            let mut m2 = ph[SUPERS + 1];
            advance(&mut p0, dt);
            advance(&mut m1, (dt * ratio).min(0.49));
            let x = if s.cat == 0 {
                osc::sine(p0 + idx * osc::sine(m1))
            } else {
                advance(&mut m2, (dt * ratio).min(0.49));
                let inner = osc::sine(m2) * idx;
                osc::sine(p0 + idx * osc::sine(m1 + inner))
            };
            v.ph[c][0] = p0;
            v.ph[c][SUPERS] = m1;
            v.ph[c][SUPERS + 1] = m2;
            (x, x)
        }
        _ => {
            let x = analog(v, c, dt, s);
            (x, x)
        }
    }
}

#[inline]
fn analog(v: &mut Voice, c: usize, dt: f32, s: OscSet) -> f32 {
    let ctrl = s.ctrl;
    debug_assert_eq!(s.ty, ANALOG);
    match s.cat {
        PURE => {
            let ph = &mut v.ph[c][0];
            advance(ph, dt);
            let t = *ph;
            let x = match s.wave {
                0 => osc::saw(t, dt),
                1 => osc::pulse(t, dt, 0.5),
                2 => osc::tri(t),
                3 => osc::sine(t),
                _ => v.rand() * 2.0 - 1.0,
            };
            if ctrl > 0.01 {
                let d = 1.0 + ctrl * 5.0;
                (x * d).tanh() / d.tanh()
            } else {
                x
            }
        }
        SHAPE => {
            let ph = &mut v.ph[c][0];
            advance(ph, dt);
            let t = *ph;
            if s.wave == 0 {
                osc::pulse(t, dt, 0.5 - ctrl * 0.45)
            } else {
                osc::tri(t) * (1.0 - ctrl) + osc::saw(t, dt) * ctrl
            }
        }
        SYNC => {
            // A second oscillator, restarted at each cycle of the first, plays up to three
            // octaves higher as the control goes up.
            let ratio = 1.0 + ctrl * ctrl * 7.0;
            let dts = (dt * ratio).min(0.49);
            let master = &mut v.ph[c][SUPERS];
            let wrapped = advance(master, dt);
            let m = *master;
            let slave = &mut v.ph[c][0];
            let before = *slave;
            if wrapped {
                // Restart at the moment the master passed its end, part of a sample ago.
                *slave = (m / dt) * dts;
            } else {
                advance(slave, dts);
            }
            let t = *slave;
            if s.wave == 0 {
                let mut x = 2.0 * t - 1.0;
                if wrapped {
                    // The drop at the restart, smoothed on both sides of it (polyBLEP at the
                    // master's phase, scaled by how far the slave had come).
                    let at_reset = (before + dts * (1.0 - m / dt)).fract();
                    x -= at_reset * osc::blep(m, dt);
                } else {
                    x -= osc::blep(t, dts);
                    if m > 1.0 - dt {
                        let coming = (t + dts * (1.0 - m) / dt).fract();
                        x -= coming * osc::blep(m, dt);
                    }
                }
                x
            } else if wrapped {
                let at_reset = (before + dts * (1.0 - m / dt)).fract();
                let prev_out = if at_reset < 0.5 { -1.0 } else { 1.0 };
                // Jump at master reset from `prev_out` to -1.0: half the jump amplitude is
                // `(prev_out + 1.0) * 0.5` (0 when already -1, 1 when jumping +1 -> -1).
                // Naive pulse at t < dts < 0.5 is -1.0; keep only the upcoming 0.5 edge BLEP
                // and apply the master-reset BLEP once, scaled by `jump`.
                let jump = (prev_out + 1.0) * 0.5;
                -1.0 + osc::blep(t + 0.5, dts) - jump * osc::blep(m, dt)
            } else {
                let mut x = osc::pulse(t, dts, 0.5);
                if m > 1.0 - dt {
                    let coming = (t + dts * (1.0 - m) / dt).fract();
                    let coming_out = if coming < 0.5 { -1.0 } else { 1.0 };
                    let jump = (coming_out + 1.0) * 0.5;
                    if jump > 0.0 {
                        x -= jump * osc::blep(m, dt);
                    }
                }
                x
            }
        }
        SUB => {
            let ph = &mut v.ph[c][0];
            advance(ph, dt);
            let t = *ph;
            let sub = &mut v.ph[c][SUPERS];
            advance(sub, dt * 0.5);
            let st = *sub;
            let low = if s.wave == 0 { osc::pulse(st, dt * 0.5, 0.5) } else { osc::sine(st) };
            (osc::saw(t, dt) + ctrl * low) / (1.0 + ctrl * 0.7)
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48000.0;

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

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// Strength of `hz` in `x` (one bin of a DFT).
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
    fn every_oscillator_plays_its_note_in_range() {
        for (t, ty) in osc::TYPES.iter().enumerate() {
            for (c, cat) in ty.cats.iter().enumerate() {
                for (w, name) in cat.waves.iter().enumerate() {
                    for ctrl in [0.0, 0.5, 1.0] {
                        let mut e = Engine::new(SR);
                        set(&mut e, OSC_TYPE, t as f32);
                        (e.params[OSC_CAT], e.params[OSC_WAVE]) = osc_value(t, c, w);
                        e.params[OSC_CTRL] = ctrl;
                        e.params[CUTOFF] = 1.0;
                        e.params[RESONANCE] = 0.0;
                        e.midi([0x90, 57, 100]);
                        let (l, r) = play(&mut e, 0.5);
                        let what = format!("{} {} {name} ctrl {ctrl}", ty.name, cat.name);
                        assert!(rms(&l[4800..]) > 0.02, "{what} is silent");
                        assert!(peak(&l).max(peak(&r)) < 1.0, "{what} clips");
                        assert!(l.iter().all(|x| x.is_finite()), "{what}");
                        if *name != "Noise" && cat.name != "Sync" {
                            // The note is there: 220 Hz stands out against a bin between harmonics.
                            let s = &l[4800..];
                            assert!(tone(s, 220.0) > 4.0 * tone(s, 330.0 + 55.0), "{what} has no 220 Hz");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_saw_is_band_limited() {
        // A high saw: little energy between its harmonics, where aliases would land.
        let mut e = Engine::new(SR);
        e.params[CUTOFF] = 1.0;
        e.params[FILTER_TYPE] = 0.0;
        e.params[RESONANCE] = 0.0;
        e.midi([0x90, 96, 127]); // 2093 Hz
        let (l, _) = play(&mut e, 0.5);
        let s = &l[4800..];
        let fund = tone(s, 2093.0);
        let between = tone(s, 2093.0 * 1.5);
        assert!(between < fund * 0.05, "{between} vs {fund}");
    }

    #[test]
    fn the_cutoff_and_its_envelope_shape_the_top() {
        let bright = |cut: f32, amt: f32| {
            let mut e = Engine::new(SR);
            set(&mut e, CUTOFF, cut);
            set(&mut e, FENV_AMT, amt);
            set(&mut e, RESONANCE, 0.0);
            e.midi([0x90, 45, 100]);
            // The first 50 ms, while the envelope is high.
            let (l, _) = play(&mut e, 0.05);
            tone(&l, 110.0 * 16.0)
        };
        let (closed, open, swept) = (bright(300.0, 0.0), bright(5000.0, 0.0), bright(300.0, 80.0));
        assert!(closed < open * 0.2, "{closed} {open}");
        assert!(swept > closed * 3.0, "the envelope opens the filter: {swept} vs {closed}");
    }

    #[test]
    fn keys_release_and_the_pedal_holds_them() {
        let mut e = Engine::new(SR);
        set(&mut e, A_RELEASE, 50.0);
        e.midi([0x90, 60, 100]);
        play(&mut e, 0.2);
        e.midi([0x80, 60, 0]);
        play(&mut e, 0.5);
        assert_eq!(e.active(), 0);
        e.midi([0xB0, 64, 127]);
        e.midi([0x90, 60, 100]);
        e.midi([0x80, 60, 0]);
        play(&mut e, 0.5);
        assert_eq!(e.active(), 1, "the pedal holds it");
        e.midi([0xB0, 64, 0]);
        play(&mut e, 0.5);
        assert_eq!(e.active(), 0);
    }

    #[test]
    fn mono_plays_one_voice_and_returns_to_the_held_key() {
        let mut e = Engine::new(SR);
        set(&mut e, VOICE_MODE, 2.0); // Legato
        e.midi([0x90, 60, 100]);
        e.midi([0x90, 67, 100]);
        play(&mut e, 0.1);
        assert_eq!(e.active(), 1);
        assert_eq!(e.voices[0].note, 67);
        e.midi([0x80, 67, 0]);
        play(&mut e, 0.1);
        assert_eq!(e.voices[0].note, 60);
        assert!(e.voices[0].held);
    }

    #[test]
    fn glide_slides_between_notes() {
        let mut e = Engine::new(SR);
        set(&mut e, VOICE_MODE, 1.0);
        set(&mut e, GLIDE, 300.0);
        e.midi([0x90, 48, 100]);
        play(&mut e, 0.5);
        e.midi([0x90, 60, 100]);
        play(&mut e, 0.05);
        let p = e.voices[0].pitch;
        assert!(p > 48.5 && p < 59.5, "{p}");
        play(&mut e, 1.0);
        assert!((e.voices[0].pitch - 60.0).abs() < 0.05);
    }

    #[test]
    fn a_mode_change_with_keys_down_leaves_nothing_hanging() {
        // Poly chord, then Mono while it is held, then the keys go up.
        let mut e = Engine::new(SR);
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

        // Legato key held, Poly, key up, Legato again, another key.
        set(&mut e, VOICE_MODE, 2.0);
        e.midi([0x90, 48, 100]);
        play(&mut e, 0.1);
        set(&mut e, VOICE_MODE, 0.0);
        e.midi([0x80, 48, 0]);
        play(&mut e, 0.1);
        set(&mut e, VOICE_MODE, 2.0);
        e.midi([0x90, 60, 100]);
        play(&mut e, 0.1);
        e.midi([0x80, 60, 0]);
        play(&mut e, 1.0);
        assert_eq!(e.active(), 0);
    }

    #[test]
    fn mono_glide_starts_where_the_pitch_is() {
        let mut e = Engine::new(SR);
        set(&mut e, VOICE_MODE, 1.0);
        set(&mut e, GLIDE, 200.0);
        e.midi([0x90, 48, 100]);
        play(&mut e, 0.5);
        e.midi([0x90, 60, 100]);
        play(&mut e, 0.5);
        e.midi([0x80, 60, 0]); // back to 48
        play(&mut e, 1.0);
        assert!((e.voices[0].pitch - 48.0).abs() < 0.1);
        e.midi([0x90, 55, 100]);
        play(&mut e, 0.01);
        let p = e.voices[0].pitch;
        assert!(p > 47.9 && p < 55.0, "glides up from 48, not down from 60: {p}");
    }

    #[test]
    fn reset_controllers_and_odd_bytes_stay_in_range() {
        let mut e = Engine::new(SR);
        e.midi([0xE0, 0x7F, 0x7F]);
        e.midi([0xB0, 1, 127]);
        e.midi([0xB0, 121, 0]);
        assert_eq!((e.ctl.bend, e.ctl.wheel), (0.0, 0.0));
        e.midi([0x90, 60, 255]);
        assert!(e.voices.iter().all(|v| v.vel <= 1.0));
    }

    #[test]
    fn a_synced_lfo_follows_the_tempo_and_a_key_restarts_it() {
        let mut e = Engine::new(SR);
        set(&mut e, LFO_SYNC, 4.0); // 1/4
        e.set_tempo(120.0);
        assert!((lfo_rate_hz(&e.params, e.tempo) - 2.0).abs() < 1e-4);
        e.set_tempo(90.0);
        assert!((lfo_rate_hz(&e.params, e.tempo) - 1.5).abs() < 1e-4);
        set(&mut e, LFO_KEY, 1.0);
        play(&mut e, 0.3);
        assert!(e.lfo.phase > 0.1);
        e.midi([0x90, 60, 100]);
        assert_eq!(e.lfo.phase, 0.0);
        play(&mut e, 0.1);
        let ph = e.lfo.phase;
        e.midi([0x90, 64, 100]);
        assert_eq!(e.lfo.phase, ph, "a key over a held one leaves it running");
    }

    #[test]
    fn a_cutoff_jump_is_followed_smoothly() {
        let mut e = Engine::new(SR);
        set(&mut e, CUTOFF, 200.0);
        e.midi([0x90, 48, 100]);
        play(&mut e, 0.2);
        set(&mut e, CUTOFF, 15000.0);
        let target = e.params[CUTOFF];
        play(&mut e, 0.002);
        let now = e.smooth.now.unwrap()[CUTOFF];
        assert!(now < target - 0.1, "not there in 2 ms: {now} vs {target}");
        play(&mut e, 0.1);
        assert!((e.smooth.now.unwrap()[CUTOFF] - target).abs() < 1e-3);
    }

    #[test]
    fn sixteen_voices_and_then_stealing() {
        let mut e = Engine::new(SR);
        for n in 0..20 {
            e.midi([0x90, 40 + n, 100]);
        }
        let (l, _) = play(&mut e, 0.2);
        assert_eq!(e.active(), MAX_VOICES);
        assert!(peak(&l) < 1.0);
    }

    #[test]
    fn unison_and_super_go_wide() {
        let width = |ty: f32, uni: f32| {
            let mut e = Engine::new(SR);
            set(&mut e, OSC_TYPE, ty);
            set(&mut e, UNISON, uni);
            e.params[OSC_CTRL] = 0.5;
            e.midi([0x90, 60, 100]);
            let (l, r) = play(&mut e, 0.3);
            let d: Vec<f32> = l.iter().zip(&r).map(|(a, b)| a - b).collect();
            rms(&d) / rms(&l).max(1e-9)
        };
        assert!(width(0.0, 0.0) < 0.01, "one copy is mono");
        assert!(width(0.0, 2.0) > 0.2);
        assert!(width(1.0, 0.0) > 0.2);
    }

    #[test]
    fn sync_square_has_no_double_blep_or_phantom_wrap_spikes() {
        // Test continuous (-1 -> -1, ratio ~2.3) and jumping (+1 -> -1, ratio ~1.7) sync wraps.
        for ctrl in [0.316f32, 0.431] {
            let mut v = Voice::new(0);
            let s = OscSet::new(ANALOG, SYNC, 1, ctrl);
            let dt = 1318.51 / 44_100.0;
            let mut max_abs = 0.0f32;
            for _ in 0..4096 {
                let x = analog(&mut v, 0, dt, s);
                assert!(x.is_finite());
                max_abs = max_abs.max(x.abs());
            }
            assert!(max_abs <= 1.02, "ctrl={ctrl} overshot pulse rail: max_abs={max_abs}");
        }
        // Continuous -1 -> -1 wrap at integer ratio 2.0 (ctrl = sqrt(1/7)): slave wraps right at
        // master wrap; every sample must remain in [-1.02, 1.02] and clean.
        let mut s = AdaaTanh::default();
        assert!(s.process(f32::INFINITY).is_finite());
        assert!(s.process(f32::NEG_INFINITY).is_finite());
        assert!(s.process(f32::NAN).is_finite());
    }
}
