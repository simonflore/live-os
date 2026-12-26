// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The piano itself: voices that read a pack block by block, keys, velocity layers, the sustain
//! pedal, key-up sounds, pedal noise, and the panel's controls.
//!
//! Real-time rules: `midi` and `render` never allocate, lock or touch the disk on purpose. A
//! voice decodes one block (43 ms) at a time; the start of every sample is pinned in memory by
//! [`crate::pack::Pack::open`] and the helper thread reads ahead of playing voices through
//! [`Readahead`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::codec::{Decoder, BLOCK};
use crate::pack::Pack;
use crate::sfz::Trigger;

/// Voices at once, playing and fading. The oldest quiet one gives way beyond this.
pub const MAX_VOICES: usize = 96;

pub use crate::params::{
    release_factor, volume_gain, COMP, OCTAVE, PARAMS, PEDAL_NOISE, RELEASE, SOFT_RELEASE, STRING_RES, SUSTAIN, TIMBRE, TOUCH, VOLUME,
};
use crate::params::{step, touch_power, COMPS, TIMBRES};

/// String resonance: the strings a struck key sets ringing while the dampers are up, as keys
/// above it (an octave, an octave and a fifth) at this level, rising in over `RES_RISE` s.
const RES_PARTNERS: [(i32, f32); 2] = [(12, -26.0), (19, -30.0)];
const RES_RISE: f32 = 0.12;
/// Above this many voices, no new resonance voices: the struck notes come first.
const RES_ROOM: usize = MAX_VOICES * 2 / 3;
/// How much softer a key strikes with the soft pedal down (velocity steps).
const SOFT_PEDAL_VEL: u8 = 15;
/// How much slower the dampers fall with Soft Release.
const SOFT_RELEASE_FACTOR: f32 = 2.5;

/// What the helper thread needs to read ahead: per voice slot, `(sample + 1) << 32 | next block`,
/// 0 when the slot is free.
pub struct Readahead {
    pub slots: [AtomicU64; MAX_VOICES],
}

impl Default for Readahead {
    fn default() -> Self {
        Readahead { slots: std::array::from_fn(|_| AtomicU64::new(0)) }
    }
}

impl Readahead {
    /// Reads `ahead` blocks past every playing voice's position into memory.
    pub fn run_once(&self, pack: &Pack, ahead: usize) {
        for s in &self.slots {
            let v = s.load(Ordering::Relaxed);
            if v != 0 {
                let sample = (v >> 32) as usize - 1;
                let block = (v & 0xffff_ffff) as usize;
                pack.touch(sample, block, ahead);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Attack,
    Release,
    Cc,
    /// A string ringing along with a struck key (String Res).
    Res,
}

/// History frames kept before a block for interpolation, and zero frames after it.
const HIST: usize = 3;
const PAD: usize = 3;

struct Voice {
    on: bool,
    kind: Kind,
    region: usize,
    sample: usize,
    key: u8,
    /// Key still down (attack voices).
    held: bool,
    /// Key up while the pedal is down: ends when the pedal comes up.
    sustained: bool,
    releasing: bool,
    next_block: usize,
    valid: usize,
    /// HIST frames of history, the block, PAD zero frames.
    fr: Box<[[f32; 2]; HIST + BLOCK + PAD]>,
    pos: f64,
    step: f64,
    gain: f32,
    env: f32,
    coef: f32,
    /// Rising in (resonance): added to `rise` each frame until 1.
    rise: f32,
    rise_step: f32,
    started: u64,
    group: i32,
}

impl Voice {
    fn new() -> Voice {
        Voice {
            on: false,
            kind: Kind::Attack,
            region: 0,
            sample: 0,
            key: 0,
            held: false,
            sustained: false,
            releasing: false,
            next_block: 0,
            valid: 0,
            fr: Box::new([[0.0; 2]; HIST + BLOCK + PAD]),
            pos: 0.0,
            step: 1.0,
            gain: 0.0,
            env: 1.0,
            coef: 1.0,
            rise: 1.0,
            rise_step: 0.0,
            started: 0,
            group: 0,
        }
    }

    /// Decodes the next block after the current one, keeping the last HIST frames as history.
    fn refill(&mut self, pack: &Pack, dec: &mut Decoder) -> bool {
        let info = &pack.manifest.samples[self.sample];
        if self.next_block >= info.blocks {
            return false;
        }
        let v = self.valid;
        for k in 0..HIST {
            self.fr[k] = self.fr[v + k];
        }
        let n = pack.block_frames(self.sample, self.next_block);
        dec.decode(pack.block(self.sample, self.next_block), info.channels, n, &mut self.fr[HIST..HIST + n]);
        for k in 0..PAD {
            self.fr[HIST + n + k] = [0.0; 2];
        }
        self.valid = n;
        self.next_block += 1;
        self.pos -= v as f64;
        true
    }
}

/// Second-order filter for the Timbre control (a high shelf).
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z: [[f32; 2]; 2],
}

impl Biquad {
    fn high_shelf(sr: f32, f0: f32, gain_db: f32) -> Biquad {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * f0 / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / 2.0 * std::f32::consts::SQRT_2;
        let sq = 2.0 * a.sqrt() * alpha;
        let a0 = (a + 1.0) - (a - 1.0) * c + sq;
        Biquad {
            b0: a * ((a + 1.0) + (a - 1.0) * c + sq) / a0,
            b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * c) / a0,
            b2: a * ((a + 1.0) + (a - 1.0) * c - sq) / a0,
            a1: 2.0 * ((a - 1.0) - (a + 1.0) * c) / a0,
            a2: ((a + 1.0) - (a - 1.0) * c - sq) / a0,
            z: [[0.0; 2]; 2],
        }
    }

    #[inline]
    fn run(&mut self, ch: usize, x: f32) -> f32 {
        let y = self.b0 * x + self.z[ch][0];
        self.z[ch][0] = self.b1 * x - self.a1 * y + self.z[ch][1];
        self.z[ch][1] = self.b2 * x - self.a2 * y;
        y
    }
}

impl Biquad {
    /// A bell at `f0` (`q` wide) lifting or cutting by `gain_db`.
    fn peaking(sr: f32, f0: f32, q: f32, gain_db: f32) -> Biquad {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * f0 / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        Biquad {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * c / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha / a) / a0,
            z: [[0.0; 2]; 2],
        }
    }
}

/// What each Timbre does (PA-voiced): Soft tames the top (-6.5 dB shelf @ 2.5 kHz), Natural is
/// flat, Mid scoops concert-hall low-mid mud (-3 dB @ 260 Hz) and lifts band presence (+3 dB @
/// 1.3 kHz), and Bright adds crispness (+4 dB shelf @ 3.5 kHz) without piercing PA horns.
fn timbre_filters(t: usize, sr: f32) -> [Biquad; 2] {
    let flat = Biquad::high_shelf(sr, 2500.0, 0.0);
    match TIMBRES.get(t).copied().unwrap_or("Natural") {
        "Soft" => [Biquad::high_shelf(sr, 2500.0, -6.5), flat],
        "Mid" => [Biquad::peaking(sr, 1300.0, 0.85, 3.0), Biquad::peaking(sr, 260.0, 0.9, -3.0)],
        "Bright" => [Biquad::high_shelf(sr, 3500.0, 4.0), flat],
        _ => [flat, flat],
    }
}

/// The dynamics compressor (Dyn Comp): above the knee each step squeezes harder (2:1, 4:1, 8:1)
/// and makes up some of the level, so soft playing comes up and loud chords stay in place.
#[derive(Clone, Copy, Default)]
struct Comp {
    /// The level followed, linear.
    env: f32,
    /// The gain now, smoothed, linear.
    gain: f32,
}

const COMP_KNEE_DB: f32 = -24.0;
const COMP_ATTACK: f32 = 0.004;
const COMP_RELEASE: f32 = 0.150;

impl Comp {
    fn ratio(amount: usize) -> f32 {
        [1.0, 2.0, 4.0, 8.0][amount.min(3)]
    }

    /// The gain in dB for a level `db` at this amount, make-up included (kept modest so room and
    /// pedal noise do not swell between chords on a loud PA).
    pub fn curve_db(amount: usize, db: f32) -> f32 {
        let over = (db - COMP_KNEE_DB).max(0.0);
        -over * (1.0 - 1.0 / Self::ratio(amount)) + 1.4 * amount as f32
    }

    #[inline]
    fn run(&mut self, amount: usize, l: f32, r: f32, att: f32, rel: f32, smooth: f32) -> f32 {
        let x = l.abs().max(r.abs());
        let c = if x > self.env { att } else { rel };
        self.env = x + (self.env - x) * c;
        let db = 20.0 * self.env.max(1e-6).log10();
        let want = 10f32.powf(Self::curve_db(amount, db) / 20.0);
        // The gain glides (sample-rate independent ~5 ms), so it never clicks.
        self.gain = want + (self.gain - want) * smooth;
        self.gain
    }
}

pub struct Engine {
    pack: Arc<Pack>,
    voices: Vec<Voice>,
    dec: Decoder,
    sr: f32,
    pub params: [f32; PARAMS],
    tone: [Biquad; 2],
    tone_for: (usize, f32),
    comp: Comp,
    /// The octave each held key sounds in (its shift when it went down).
    key_shift: [i8; 128],
    attack_by_key: Vec<Vec<usize>>,
    release_by_key: Vec<Vec<usize>>,
    cc_regions: Vec<usize>,
    key_down: [bool; 128],
    key_vel: [u8; 128],
    key_time: [u64; 128],
    cc: [u8; 128],
    pedal: bool,
    /// Keys the sostenuto pedal (CC 66) caught when it went down: they ring until it comes up.
    sostenuto: [bool; 128],
    /// The soft pedal (CC 67): keys strike as if played softer.
    soft_pedal: bool,
    now: u64,
    rng: u32,
    readahead: Option<Arc<Readahead>>,
}

impl Engine {
    pub fn new(pack: Arc<Pack>, sr: f32) -> Engine {
        let mut attack_by_key = vec![Vec::new(); 128];
        let mut release_by_key = vec![Vec::new(); 128];
        let mut cc_regions = Vec::new();
        for (i, r) in pack.manifest.regions.iter().enumerate() {
            let reg = &r.region;
            match reg.trigger {
                Trigger::Cc { .. } => cc_regions.push(i),
                t => {
                    for k in reg.lokey.max(0)..=reg.hikey.min(127) {
                        if t == Trigger::Attack {
                            attack_by_key[k as usize].push(i);
                        } else {
                            release_by_key[k as usize].push(i);
                        }
                    }
                }
            }
        }
        Engine {
            pack,
            voices: (0..MAX_VOICES).map(|_| Voice::new()).collect(),
            dec: Decoder::new(),
            sr: sr.max(1.0),
            params: crate::params::defaults(),
            tone: [Biquad::default(); 2],
            tone_for: (usize::MAX, 0.0),
            comp: Comp { env: 0.0, gain: 1.0 },
            key_shift: [0; 128],
            attack_by_key,
            release_by_key,
            cc_regions,
            key_down: [false; 128],
            key_vel: [0; 128],
            key_time: [0; 128],
            cc: [0; 128],
            pedal: false,
            sostenuto: [false; 128],
            soft_pedal: false,
            now: 0,
            rng: 0x1234_5678,
            readahead: None,
        }
    }

    pub fn pack(&self) -> &Arc<Pack> {
        &self.pack
    }

    pub fn set_readahead(&mut self, r: Arc<Readahead>) {
        self.readahead = Some(r);
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        if sr.is_finite() && sr > 0.0 {
            self.sr = sr;
        }
    }

    /// Voices sounding now.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.on).count()
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    fn publish(&self, slot: usize) {
        if let Some(r) = &self.readahead {
            let v = &self.voices[slot];
            let word = if v.on { ((v.sample as u64 + 1) << 32) | v.next_block as u64 } else { 0 };
            r.slots[slot].store(word, Ordering::Relaxed);
        }
    }

    fn free_slot(&mut self) -> usize {
        if let Some(i) = self.voices.iter().position(|v| !v.on) {
            return i;
        }
        // Take the quietest releasing voice, else the oldest.
        let mut best = 0;
        let mut best_score = f32::MAX;
        for (i, v) in self.voices.iter().enumerate() {
            let score = if v.releasing || v.kind == Kind::Res { v.env * v.gain * v.rise } else { 10.0 + v.started as f32 * 1e-9 };
            if score < best_score {
                best_score = score;
                best = i;
            }
        }
        best
    }

    fn start(&mut self, region: usize, key: u8, vel: u8, kind: Kind, extra_db: f32) {
        let pack = Arc::clone(&self.pack);
        let pr = &pack.manifest.regions[region];
        let reg = &pr.region;
        let info = &pack.manifest.samples[pr.sample];
        // Exclusive groups: a new sound in group g stops sounds that say off_by=g.
        if reg.group != 0 {
            for v in self.voices.iter_mut().filter(|v| v.on) {
                let off_by = pack.manifest.regions[v.region].region.off_by;
                if off_by == reg.group && !v.releasing {
                    v.releasing = true;
                    v.coef = 0.001f32.powf(1.0 / (0.02 * self.sr));
                }
            }
        }
        let t = (reg.amp_veltrack / 100.0).clamp(0.0, 1.0);
        let curve = (vel as f32 / 127.0).powi(2);
        let vel_gain = (1.0 - t) + t * curve;
        let gain = vel_gain * 10f32.powf((reg.volume_db + extra_db) / 20.0);
        let cents = (key as f32 - reg.pitch_keycenter as f32) * reg.pitch_keytrack + reg.tune_cents;
        let step = 2f64.powf(cents as f64 / 1200.0) * info.rate as f64 / self.sr as f64;
        let slot = self.free_slot();
        let now = self.now;
        let v = &mut self.voices[slot];
        v.on = true;
        v.kind = kind;
        v.region = region;
        v.sample = pr.sample;
        v.key = key;
        v.held = kind == Kind::Attack;
        v.sustained = false;
        v.releasing = false;
        v.next_block = 0;
        v.valid = 0;
        for f in v.fr.iter_mut().take(HIST) {
            *f = [0.0; 2];
        }
        v.pos = HIST as f64;
        v.step = step;
        v.gain = gain;
        v.env = 1.0;
        v.coef = 1.0;
        v.rise = if kind == Kind::Res { 0.0 } else { 1.0 };
        v.rise_step = 1.0 / (RES_RISE * self.sr);
        v.started = now;
        v.group = reg.group;
        // First block: pinned at load, so this never waits on the disk.
        if !v.refill(&pack, &mut self.dec) {
            v.on = false;
        }
        v.pos = HIST as f64;
        self.publish(slot);
    }

    fn release_voice(v: &mut Voice, secs: f32, sr: f32) {
        v.releasing = true;
        v.held = false;
        v.sustained = false;
        v.coef = 0.001f32.powf(1.0 / (secs.max(0.005) * sr));
    }

    /// Key up for good (no pedal holding it): damp its voices and play its key-up sounds.
    fn key_released(&mut self, key: u8) {
        let mut any = false;
        let factor = self.damper_factor();
        let sr = self.sr;
        let pack = Arc::clone(&self.pack);
        for v in self.voices.iter_mut().filter(|v| v.on && v.kind == Kind::Attack && v.key == key && !v.releasing) {
            let secs = pack.manifest.regions[v.region].region.ampeg_release * factor;
            Self::release_voice(v, secs, sr);
            any = true;
        }
        if !any {
            return;
        }
        let held_secs = (self.now - self.key_time[key as usize]) as f32 / self.sr;
        let vel = self.key_vel[key as usize];
        let list = std::mem::take(&mut self.release_by_key[key as usize]);
        for &ri in &list {
            let reg = &pack.manifest.regions[ri].region;
            if vel >= reg.lovel && vel <= reg.hivel {
                let att = -reg.rt_decay * held_secs;
                if att > -80.0 {
                    self.start(ri, key, vel, Kind::Release, att);
                }
            }
        }
        self.release_by_key[key as usize] = list;
    }

    /// How long the dampers take, from Release and Soft Release.
    fn damper_factor(&self) -> f32 {
        release_factor(self.params[RELEASE]) * if self.params[SOFT_RELEASE] >= 0.5 { SOFT_RELEASE_FACTOR } else { 1.0 }
    }

    /// The dampers are up: by the pedal, or for good with Sustain.
    fn undamped(&self) -> bool {
        self.pedal || self.params[SUSTAIN] >= 0.5
    }

    fn note_on(&mut self, key: u8, played: u8) {
        let k = key as usize;
        // Touch: how hard a key must be struck for how loud (and which layer).
        let played = if self.soft_pedal { played.saturating_sub(SOFT_PEDAL_VEL).max(1) } else { played };
        let vel = ((played as f32 / 127.0).powf(touch_power(self.params[TOUCH])) * 127.0).round().clamp(1.0, 127.0) as u8;
        // Striking a key that still rings damps the old sound quickly, as a real hammer would.
        let sr = self.sr;
        for v in self.voices.iter_mut().filter(|v| v.on && v.kind == Kind::Attack && v.key == key && !v.releasing) {
            Self::release_voice(v, 0.3, sr);
        }
        self.key_down[k] = true;
        self.key_vel[k] = vel;
        self.key_time[k] = self.now;
        let r = self.rand();
        let pack = Arc::clone(&self.pack);
        let list = std::mem::take(&mut self.attack_by_key[k]);
        for &ri in &list {
            let reg = &pack.manifest.regions[ri].region;
            if vel >= reg.lovel && vel <= reg.hivel && r >= reg.lorand && r < reg.hirand.max(reg.lorand + 1e-6) {
                self.start(ri, key, vel, Kind::Attack, 0.0);
            }
        }
        self.attack_by_key[k] = list;
        if self.undamped() && self.params[STRING_RES] >= 0.5 {
            self.resonate(key, vel);
        }
    }

    /// The strings above a struck key ring along while the dampers are up: its partners'
    /// samples, quiet and rising in, so no hammer is heard.
    fn resonate(&mut self, key: u8, vel: u8) {
        let soft = (vel as f32 * 0.6).max(1.0) as u8;
        let pack = Arc::clone(&self.pack);
        for (off, db) in RES_PARTNERS {
            let pk = key as i32 + off;
            if !(0..128).contains(&pk) || self.active_voices() >= RES_ROOM {
                continue;
            }
            let list = std::mem::take(&mut self.attack_by_key[pk as usize]);
            // One sample per partner: the first that fits the velocity.
            if let Some(&ri) = list.iter().find(|&&ri| {
                let reg = &pack.manifest.regions[ri].region;
                soft >= reg.lovel && soft <= reg.hivel
            }) {
                self.start(ri, pk as u8, soft, Kind::Res, db);
            }
            self.attack_by_key[pk as usize] = list;
        }
    }

    fn note_off(&mut self, key: u8) {
        let k = key as usize;
        if !self.key_down[k] {
            return;
        }
        self.key_down[k] = false;
        if self.undamped() || self.sostenuto[k] {
            for v in self.voices.iter_mut().filter(|v| v.on && v.kind == Kind::Attack && v.key == key && !v.releasing) {
                v.held = false;
                v.sustained = true;
            }
        } else {
            self.key_released(key);
        }
    }

    fn control(&mut self, cc: u8, val: u8) {
        let prev = self.cc[cc as usize];
        self.cc[cc as usize] = val;
        if self.params[PEDAL_NOISE] >= 0.5 {
            let list = std::mem::take(&mut self.cc_regions);
            let r = self.rand();
            let pack = Arc::clone(&self.pack);
            for &ri in &list {
                let reg = &pack.manifest.regions[ri].region;
                if let Trigger::Cc { cc: c, lo, hi } = reg.trigger {
                    let inside = |x: u8| x >= lo && x <= hi;
                    if c == cc && inside(val) && !inside(prev) && r >= reg.lorand && r < reg.hirand.max(reg.lorand + 1e-6) {
                        self.start(ri, 60, 127, Kind::Cc, 0.0);
                    }
                }
            }
            self.cc_regions = list;
        }
        match cc {
            64 => {
                let down = val >= 64;
                if self.pedal && !down && self.params[SUSTAIN] < 0.5 {
                    self.pedal = false;
                    // The dampers fall on the strings that rang along.
                    let (secs, sr) = (0.25 * self.damper_factor(), self.sr);
                    for v in self.voices.iter_mut().filter(|v| v.on && v.kind == Kind::Res && !v.releasing) {
                        Self::release_voice(v, secs, sr);
                    }
                    for key in 0..128u8 {
                        let sustained = self.voices.iter().any(|v| v.on && v.sustained && v.key == key);
                        if sustained && !self.key_down[key as usize] && !self.sostenuto[key as usize] {
                            self.key_released(key);
                        }
                    }
                }
                self.pedal = down;
            }
            66 => {
                let down = val >= 64;
                let was = self.sostenuto.iter().any(|&s| s);
                if down && !was {
                    self.sostenuto = self.key_down;
                } else if !down && was {
                    let caught = std::mem::replace(&mut self.sostenuto, [false; 128]);
                    for key in 0..128u8 {
                        if caught[key as usize] && !self.key_down[key as usize] && !self.undamped() {
                            self.key_released(key);
                        }
                    }
                }
            }
            67 => self.soft_pedal = val >= 64,
            120 | 123 => {
                let sound_off = cc == 120;
                for key in 0..128u8 {
                    if self.key_down[key as usize] {
                        self.key_down[key as usize] = false;
                    }
                }
                self.pedal = false;
                self.sostenuto = [false; 128];
                self.soft_pedal = false;
                let sr = self.sr;
                for v in self.voices.iter_mut().filter(|v| v.on) {
                    if sound_off {
                        v.on = false;
                    } else if !v.releasing {
                        Self::release_voice(v, 0.2, sr);
                    }
                }
                for i in 0..MAX_VOICES {
                    self.publish(i);
                }
            }
            _ => {}
        }
    }

    /// One MIDI message (any channel).
    pub fn midi(&mut self, m: [u8; 3]) {
        let played = (m[1] & 0x7f) as usize;
        match m[0] & 0xf0 {
            0x90 if m[2] > 0 => {
                // Octave: the key sounds where the control says when it goes down, and comes up
                // there too, even if the control moved meanwhile.
                let shift = crate::params::octave(self.params[OCTAVE]) as i8;
                let key = played as i32 + 12 * shift as i32;
                if (0..128).contains(&key) {
                    self.key_shift[played] = shift;
                    self.note_on(key as u8, m[2] & 0x7f);
                }
            }
            0x80 | 0x90 => {
                let key = played as i32 + 12 * self.key_shift[played] as i32;
                if (0..128).contains(&key) {
                    self.note_off(key as u8);
                }
            }
            0xb0 => self.control(m[1] & 0x7f, m[2] & 0x7f),
            _ => {}
        }
    }

    /// Renders `len` frames from `start`, adding into `l` and `r`.
    pub fn render(&mut self, l: &mut [f32], r: &mut [f32], start: usize, len: usize) {
        let pack = Arc::clone(&self.pack);
        let vol = volume_gain(self.params[VOLUME]);
        let tone = (step(self.params[TIMBRE], TIMBRES.len()), self.sr);
        if tone != self.tone_for {
            let z = [self.tone[0].z, self.tone[1].z];
            self.tone = timbre_filters(tone.0, self.sr);
            self.tone[0].z = z[0];
            self.tone[1].z = z[1];
            self.tone_for = tone;
        }
        let end = (start + len).min(l.len()).min(r.len());
        for slot in 0..self.voices.len() {
            if !self.voices[slot].on {
                continue;
            }
            let before = self.voices[slot].next_block;
            let v = &mut self.voices[slot];
            let mut alive = true;
            for i in start..end {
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
                let frac = (v.pos - idx as f64) as f32;
                let (a, b, c, d) = (v.fr[idx - 1], v.fr[idx], v.fr[idx + 1], v.fr[idx + 2]);
                let g = v.gain * v.env * v.rise;
                for (ch, out) in [(0usize, &mut l[i]), (1, &mut r[i])] {
                    // Cubic (Catmull-Rom) between b and c.
                    let (p0, p1, p2, p3) = (a[ch], b[ch], c[ch], d[ch]);
                    let s = p1 + 0.5 * frac * (p2 - p0 + frac * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + frac * (3.0 * (p1 - p2) + p3 - p0)));
                    *out += s * g;
                }
                v.pos += v.step;
                if v.rise < 1.0 {
                    v.rise = (v.rise + v.rise_step).min(1.0);
                }
                if v.releasing {
                    v.env *= v.coef;
                    if v.env < 1e-4 {
                        alive = false;
                        break;
                    }
                }
            }
            if !alive {
                v.on = false;
            }
            if !alive || v.next_block != before {
                self.publish(slot);
            }
        }
        let amount = step(self.params[COMP], COMPS.len());
        let (att, rel, smooth) = (
            (-1.0 / (COMP_ATTACK * self.sr)).exp(),
            (-1.0 / (COMP_RELEASE * self.sr)).exp(),
            (-1.0 / (0.005 * self.sr)).exp(),
        );
        for i in start..end {
            let a = self.tone[0].run(0, l[i]);
            let a = self.tone[1].run(0, a);
            let b = self.tone[0].run(1, r[i]);
            let b = self.tone[1].run(1, b);
            let g = if amount == 0 { 1.0 } else { self.comp.run(amount, a, b, att, rel, smooth) } * vol;
            l[i] = a * g;
            r[i] = b * g;
        }
        self.now += (end - start) as u64;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pack::{encode_sample, write_pack, Packed, PackRegion};
    use crate::sfz::Region;

    /// A tone of `freq` Hz, stereo, `secs` long, decaying, at 48 kHz.
    fn tone(freq: f32, secs: f32, amp: f32) -> Vec<Vec<i16>> {
        let n = (secs * 48000.0) as usize;
        let ch: Vec<i16> = (0..n)
            .map(|i| {
                let t = i as f32 / 48000.0;
                (amp * 32767.0 * (-t * 1.5).exp() * (t * freq * std::f32::consts::TAU).sin()) as i16
            })
            .collect();
        vec![ch.clone(), ch]
    }

    fn region(sample: &str, lokey: i32, hikey: i32, lovel: u8, hivel: u8, center: i32, trigger: Trigger) -> Region {
        Region {
            sample: sample.into(),
            lokey,
            hikey,
            lovel,
            hivel,
            pitch_keycenter: center,
            pitch_keytrack: 100.0,
            tune_cents: 0.0,
            volume_db: 0.0,
            amp_veltrack: 0.0,
            ampeg_release: 0.2,
            trigger,
            rt_decay: 0.0,
            lorand: 0.0,
            hirand: 1.0,
            group: 0,
            off_by: 0,
            loop_mode: Default::default(),
            loop_start: 0,
            loop_end: 0,
        }
    }

    /// A small kit: key 60 sampled at 261.6 Hz in two layers (soft quiet, loud louder), a key-up
    /// click and a pedal-down thump.
    pub(crate) fn test_pack() -> Arc<Pack> {
        let soft = tone(261.63, 3.0, 0.2);
        let loud = tone(261.63, 3.0, 0.8);
        let click = tone(2000.0, 0.2, 0.5);
        let thump = tone(80.0, 0.5, 0.5);
        let samples: Vec<Packed> = [("soft", soft), ("loud", loud), ("click", click), ("thump", thump)]
            .into_iter()
            .map(|(name, pcm)| {
                let (data, offs) = encode_sample(&pcm);
                Packed { name: name.into(), frames: pcm[0].len(), channels: 2, rate: 48000, data, offs }
            })
            .collect();
        let mut rel = region("click", 48, 72, 0, 127, 60, Trigger::Release);
        rel.pitch_keytrack = 0.0;
        rel.rt_decay = 6.0;
        let pedal = region("thump", -1, -1, 0, 127, 60, Trigger::Cc { cc: 64, lo: 64, hi: 127 });
        let regions = vec![
            PackRegion { sample: 0, region: region("soft", 48, 72, 0, 63, 60, Trigger::Attack) },
            PackRegion { sample: 1, region: region("loud", 48, 72, 64, 127, 60, Trigger::Attack) },
            PackRegion { sample: 2, region: rel },
            PackRegion { sample: 3, region: pedal },
        ];
        Arc::new(Pack::from_bytes(write_pack("Test", "", "", &samples, regions)).unwrap())
    }

    fn run(e: &mut Engine, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mut l = vec![0.0; frames];
        let mut r = vec![0.0; frames];
        for at in (0..frames).step_by(128) {
            let n = 128.min(frames - at);
            e.render(&mut l, &mut r, at, n);
        }
        (l, r)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// Frequency from zero crossings.
    fn freq(x: &[f32], sr: f32) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).collect();
        (ups.len() - 1) as f32 * sr / (ups[ups.len() - 1] - ups[0]) as f32
    }

    #[test]
    fn keys_play_at_their_pitch() {
        let mut e = Engine::new(test_pack(), 44100.0);
        e.params[TIMBRE] = 0.5;
        e.midi([0x90, 60, 100]);
        let (l, _) = run(&mut e, 22050);
        assert!((freq(&l[2000..], 44100.0) - 261.63).abs() < 1.0, "{}", freq(&l[2000..], 44100.0));
        e.midi([0x80, 60, 0]);
        run(&mut e, 44100);
        e.midi([0x90, 67, 100]);
        let (l, _) = run(&mut e, 22050);
        let want = 261.63 * 2f32.powf(7.0 / 12.0);
        assert!((freq(&l[2000..], 44100.0) - want).abs() < 1.5, "{} vs {want}", freq(&l[2000..], 44100.0));
    }

    #[test]
    fn velocity_picks_the_layer() {
        let mut soft = Engine::new(test_pack(), 48000.0);
        soft.midi([0x90, 60, 40]);
        let s = rms(&run(&mut soft, 4800).0);
        let mut loud = Engine::new(test_pack(), 48000.0);
        loud.midi([0x90, 60, 120]);
        let l = rms(&run(&mut loud, 4800).0);
        assert!(l > s * 3.0, "loud layer {l} vs soft {s}");
    }

    #[test]
    fn the_pedal_holds_notes_and_key_up_plays_the_release_sound() {
        let mut e = Engine::new(test_pack(), 48000.0);
        e.params[PEDAL_NOISE] = 0.0;
        e.params[STRING_RES] = 0.0;
        e.midi([0xb0, 64, 127]);
        e.midi([0x90, 60, 100]);
        run(&mut e, 4800);
        e.midi([0x80, 60, 0]);
        let (held, _) = run(&mut e, 24000);
        assert!(rms(&held[19200..]) > 0.01, "the pedal holds the note");
        assert_eq!(e.active_voices(), 1, "no key-up sound while the pedal holds it");
        e.midi([0xb0, 64, 0]);
        assert_eq!(e.active_voices(), 2, "pedal up: note fades and the key-up sound starts");
        let (after, _) = run(&mut e, 48000);
        assert!(rms(&after[43200..]) < 1e-3, "and then it is quiet");
        assert_eq!(e.active_voices(), 0);
    }

    #[test]
    fn key_up_without_pedal_damps_quickly() {
        let mut e = Engine::new(test_pack(), 48000.0);
        e.midi([0x90, 60, 100]);
        run(&mut e, 4800);
        e.midi([0x80, 60, 0]);
        let (l, _) = run(&mut e, 24000);
        assert!(rms(&l[14400..]) < 1e-3, "damped after release (0.2 s): {}", rms(&l[14400..]));
    }

    #[test]
    fn pedal_noise_follows_its_switch() {
        let mut on = Engine::new(test_pack(), 48000.0);
        on.midi([0xb0, 64, 127]);
        assert_eq!(on.active_voices(), 1);
        let mut off = Engine::new(test_pack(), 48000.0);
        off.params[PEDAL_NOISE] = 0.0;
        off.midi([0xb0, 64, 127]);
        assert_eq!(off.active_voices(), 0);
    }

    #[test]
    fn a_sample_ends_cleanly_and_frees_its_voice() {
        let mut e = Engine::new(test_pack(), 48000.0);
        e.midi([0x90, 60, 100]);
        let (l, _) = run(&mut e, 48000 * 4);
        assert_eq!(e.active_voices(), 0, "the 3 s sample ended");
        assert!(l.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn many_voices_never_overflow() {
        let mut e = Engine::new(test_pack(), 48000.0);
        e.midi([0xb0, 64, 127]);
        for round in 0..4 {
            for k in 48..=72 {
                e.midi([0x90, k, 30 + round * 20]);
                e.midi([0x80, k, 0]);
            }
            run(&mut e, 256);
        }
        assert!(e.active_voices() <= MAX_VOICES);
        e.midi([0xb0, 120, 0]);
        assert_eq!(e.active_voices(), 0);
    }

    #[test]
    fn timbre_shapes_the_top_and_release_scales_the_dampers() {
        assert!((release_factor(0.5) - 1.0).abs() < 1e-6);
        // At 8 kHz: Soft cuts, Natural leaves it, Bright lifts (PA-safe +4 dB); Mid leaves top
        // alone while cutting 260 Hz mud and lifting 1.3 kHz presence.
        let at = |t: usize, hz: f32| {
            let mut f = timbre_filters(t, 48000.0);
            let x: Vec<f32> = (0..48000).map(|i| (i as f32 * hz / 48000.0 * std::f32::consts::TAU).sin()).collect();
            let y: Vec<f32> = x
                .iter()
                .map(|&v| {
                    let s = f[0].run(0, v);
                    f[1].run(0, s)
                })
                .collect();
            20.0 * (rms(&y[4800..]) / rms(&x[4800..])).log10()
        };
        let (soft, natural, mid, bright) = (at(0, 8000.0), at(1, 8000.0), at(2, 8000.0), at(3, 8000.0));
        assert!(soft < -4.5 && natural.abs() < 0.2 && bright > 2.8 && bright < 5.0 && mid.abs() < 1.5, "{soft} {natural} {mid} {bright}");
        assert!(at(2, 1300.0) > 2.0, "Mid lifts presence");
        assert!(at(2, 260.0) < -2.0, "Mid scoops concert-hall mud");
    }

    fn engine_with(set: &[(usize, f32)]) -> Engine {
        let mut e = Engine::new(test_pack(), 48000.0);
        e.params[PEDAL_NOISE] = 0.0;
        e.params[STRING_RES] = 0.0;
        for &(i, v) in set {
            e.params[i] = v;
        }
        e
    }

    #[test]
    fn octave_moves_the_keys_and_lets_go_where_it_struck() {
        let mut e = engine_with(&[(OCTAVE, 0.25)]); // -1
        e.midi([0x90, 72, 100]);
        let (l, _) = run(&mut e, 22050);
        assert!((freq(&l[2000..], 48000.0) - 261.63).abs() < 1.0, "key 72 sounds as 60");
        e.params[OCTAVE] = 0.5;
        e.midi([0x80, 72, 0]);
        let (l, _) = run(&mut e, 24000);
        assert!(rms(&l[14400..]) < 1e-3, "and comes up there after the control moved");
    }

    #[test]
    fn touch_changes_how_loud_a_strike_is() {
        let level = |touch: f32| {
            let mut e = engine_with(&[(TOUCH, touch)]);
            e.midi([0x90, 60, 50]);
            rms(&run(&mut e, 4800).0)
        };
        let (light, medium, heavy) = (level(0.0), level(0.5), level(1.0));
        // Light reaches the loud layer at 50, Heavy stays soft.
        assert!(light > medium * 2.0 && medium >= heavy, "{light} {medium} {heavy}");
    }

    #[test]
    fn dyn_comp_brings_soft_up_and_keeps_loud_in_place() {
        let level = |comp: f32, vel: u8| {
            let mut e = engine_with(&[(COMP, comp)]);
            e.midi([0x90, 60, vel]);
            let (l, _) = run(&mut e, 24000);
            rms(&l[4800..])
        };
        let spread_off = level(0.0, 120) / level(0.0, 20);
        let spread_on = level(1.0, 120) / level(1.0, 20);
        assert!(spread_on < spread_off * 0.6, "{spread_on} vs {spread_off}");
        assert!(Comp::curve_db(0, 0.0) == 0.0 && Comp::curve_db(3, -40.0) > 0.0);
    }

    #[test]
    fn sustain_keeps_notes_ringing_after_key_up() {
        let mut e = engine_with(&[(SUSTAIN, 1.0)]);
        e.midi([0x90, 60, 100]);
        run(&mut e, 4800);
        e.midi([0x80, 60, 0]);
        let (l, _) = run(&mut e, 24000);
        assert!(rms(&l[19200..]) > 0.01, "rings on");
        e.midi([0x90, 60, 100]);
        run(&mut e, 48000);
        assert_eq!(e.active_voices(), 1, "a restrike still damps the old sound");
    }

    #[test]
    fn soft_release_slows_the_dampers() {
        // The wide kit has no key-up sound to cover the tail.
        let tail = |soft: f32| {
            let mut e = Engine::new(wide_pack(), 48000.0);
            e.params[SOFT_RELEASE] = soft;
            e.midi([0x90, 60, 100]);
            run(&mut e, 4800);
            e.midi([0x80, 60, 0]);
            let (l, _) = run(&mut e, 9600);
            rms(&l[4800..])
        };
        assert!(tail(1.0) > tail(0.0) * 3.0, "{} vs {}", tail(1.0), tail(0.0));
    }

    /// A kit with keys 48..84, so key 60 has partners above it.
    fn wide_pack() -> Arc<Pack> {
        let pcm = tone(261.63, 3.0, 0.5);
        let (data, offs) = encode_sample(&pcm);
        let samples = vec![Packed { name: "c".into(), frames: pcm[0].len(), channels: 2, rate: 48000, data, offs }];
        let regions = vec![PackRegion { sample: 0, region: region("c", 48, 84, 0, 127, 60, Trigger::Attack) }];
        Arc::new(Pack::from_bytes(write_pack("Wide", "", "", &samples, regions)).unwrap())
    }

    #[test]
    fn strings_ring_along_while_the_dampers_are_up() {
        let mut e = Engine::new(wide_pack(), 48000.0);
        e.params[PEDAL_NOISE] = 0.0;
        e.midi([0x90, 60, 100]);
        assert_eq!(e.active_voices(), 1, "dampers down: the key alone");
        e.midi([0x80, 60, 0]);
        run(&mut e, 48000);
        e.midi([0xb0, 64, 127]);
        e.midi([0x90, 60, 100]);
        assert_eq!(e.active_voices(), 3, "pedal down: an octave and a twelfth ring along");
        // They rise in: no hammer at the start.
        let res: Vec<&Voice> = e.voices.iter().filter(|v| v.on && v.kind == Kind::Res).collect();
        assert!(res.iter().all(|v| v.rise == 0.0));
        run(&mut e, 9600);
        e.midi([0xb0, 64, 0]);
        assert!(e.voices.iter().filter(|v| v.on && v.kind == Kind::Res).all(|v| v.releasing), "pedal up damps them");
        let mut off = Engine::new(wide_pack(), 48000.0);
        off.params[STRING_RES] = 0.0;
        off.params[PEDAL_NOISE] = 0.0;
        off.midi([0xb0, 64, 127]);
        off.midi([0x90, 60, 100]);
        assert_eq!(off.active_voices(), 1, "String Res off");
    }

    #[test]
    fn sostenuto_holds_only_the_keys_down_when_it_went_down() {
        let mut e = engine_with(&[]);
        e.midi([0x90, 60, 100]);
        e.midi([0xb0, 66, 127]);
        e.midi([0x90, 64, 100]);
        e.midi([0x80, 60, 0]);
        e.midi([0x80, 64, 0]);
        run(&mut e, 2400);
        let ringing = |e: &Engine, k: u8| e.voices.iter().any(|v| v.on && v.kind == Kind::Attack && v.key == k && !v.releasing);
        assert!(ringing(&e, 60) && !ringing(&e, 64));
        e.midi([0xb0, 66, 0]);
        assert!(!ringing(&e, 60), "released when it comes up");
    }

    #[test]
    fn the_soft_pedal_strikes_softer() {
        let level = |soft: bool| {
            let mut e = engine_with(&[]);
            e.midi([0xb0, 67, if soft { 127 } else { 0 }]);
            e.midi([0x90, 60, 70]);
            rms(&run(&mut e, 4800).0)
        };
        assert!(level(true) < level(false) * 0.5, "70 falls into the soft layer");
    }
}
