// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The native sampler: pads that play rendered slices (`docs/samples.md`). It runs inside the
//! render loop, so nothing here allocates, locks or frees after construction: a new kit arrives
//! as a `Box` built off the audio thread (`swap`), and the kit it replaces goes back out through
//! `reap` to be dropped there, once no voice plays from it any more.
//!
//! Buffers are shared (`Arc`) between kits and the brain's cache; the render loop never holds the
//! last reference, since kits are only ever dropped off-thread.
//!
//! Ours: a fixed pool of 32 voices; each pad plays one voice at a time (a new hit on a playing
//! pad fades the old one out in 3 ms, as an MPC pad in mono); a choke group fades the other pads
//! in it; when the pool is full the oldest voice is taken.

/// Pads in a kit: banks A to D of 16, plus one preview pad the Samples and Chop screens use.
pub const PADS: usize = 64;
pub const PREVIEW: usize = PADS;
pub const VOICES: usize = 32;
const CUT_FRAMES: u32 = 132; // 3 ms at 44.1 kHz
const RELEASE_FRAMES: u32 = 441; // 10 ms, for Hold

/// A rendered slice: 16-bit, interleaved, one or two channels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Buf {
    pub chans: u8,
    pub data: Vec<i16>,
}

impl Buf {
    pub fn frames(&self) -> usize {
        if self.chans == 0 { 0 } else { self.data.len() / self.chans as usize }
    }

    /// From planar f32 (one or two channels used), clipping at full scale.
    pub fn from_planar(chans: &[Vec<f32>]) -> Buf {
        let ch = chans.len().clamp(1, 2);
        let n = chans.first().map_or(0, |c| c.len());
        let mut data = Vec::with_capacity(n * ch);
        for i in 0..n {
            for c in chans.iter().take(ch) {
                data.push((c[i].clamp(-1.0, 1.0) * 32767.0).round() as i16);
            }
        }
        Buf { chans: if chans.is_empty() { 0 } else { ch as u8 }, data }
    }

    #[inline]
    fn frame(&self, i: usize) -> (f32, f32) {
        const K: f32 = 1.0 / 32768.0;
        match self.chans {
            1 => {
                let v = self.data[i] as f32 * K;
                (v, v)
            }
            _ => (self.data[2 * i] as f32 * K, self.data[2 * i + 1] as f32 * K),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Plays to the end; let go changes nothing.
    #[default]
    OneShot,
    /// Plays while held.
    Hold,
    /// One hit starts it, the next stops it.
    Toggle,
    /// Loops until hit again.
    Loop,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pad {
    pub buf: Option<std::sync::Arc<Buf>>,
    pub gain: f32,
    /// Playback speed (1.0 = as recorded; 2.0 = an octave up).
    pub speed: f32,
    /// -1 left .. 1 right.
    pub pan: f32,
    pub mode: Mode,
    /// 0 = none; pads with the same group cut each other.
    pub choke: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Kit {
    pub pads: Vec<Pad>,
    /// Sends of the whole kit to the reverb and the delay, as gains.
    pub sends: [f32; 2],
    /// The kit's level in the mix.
    pub gain: f32,
}

impl Default for Kit {
    fn default() -> Kit {
        Kit { pads: vec![Pad::default(); PADS + 1], sends: [0.0; 2], gain: 1.0 }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Voice {
    on: bool,
    /// Which kit it reads from: the current one or the one being replaced.
    old: bool,
    pad: u16,
    pos: f64,
    speed: f64,
    gl: f32,
    gr: f32,
    /// Frames left in a fade-out; 0 = not fading.
    fade: u32,
    fade_len: u32,
    looping: bool,
    /// When it started, for taking the oldest.
    age: u64,
}

pub struct Sampler {
    kit: Box<Kit>,
    old: Option<Box<Kit>>,
    voices: [Voice; VOICES],
    clock: u64,
    /// Where the preview voice is, in frames of its buffer (`preview_pos`).
    preview_at: Option<f64>,
}

impl Default for Sampler {
    fn default() -> Self {
        Sampler::new()
    }
}

impl Sampler {
    pub fn new() -> Sampler {
        Sampler { kit: Box::default(), old: None, voices: [Voice::default(); VOICES], clock: 0, preview_at: None }
    }

    pub fn kit(&self) -> &Kit {
        &self.kit
    }

    /// Put in a new kit. Voices of the kit it replaces play on from it; if an even older kit was
    /// still playing, those voices stop now and that kit comes back to be dropped off-thread.
    pub fn swap(&mut self, new: Box<Kit>) -> Option<Box<Kit>> {
        let mut out = None;
        if self.old.is_some() {
            for v in self.voices.iter_mut().filter(|v| v.on && v.old) {
                v.on = false;
            }
            out = self.old.take();
        }
        for v in self.voices.iter_mut().filter(|v| v.on) {
            let mode = self.kit.pads.get(v.pad as usize).map(|p| p.mode);
            v.old = true;
            // A loop or a held pad of the old kit would never get its release/stop hit.
            if v.looping || mode == Some(Mode::Hold) {
                v.looping = false;
                Self::fade_out(v, CUT_FRAMES);
            }
        }
        self.old = Some(std::mem::replace(&mut self.kit, new));
        out
    }

    /// The replaced kit, once nothing plays from it.
    pub fn reap(&mut self) -> Option<Box<Kit>> {
        if self.old.is_some() && !self.voices.iter().any(|v| v.on && v.old) {
            return self.old.take();
        }
        None
    }

    fn pad(&self, old: bool, i: usize) -> Option<&Pad> {
        if old { self.old.as_ref()?.pads.get(i) } else { self.kit.pads.get(i) }
    }

    fn fade_out(v: &mut Voice, frames: u32) {
        if v.fade == 0 || v.fade > frames {
            v.fade = frames;
            v.fade_len = frames;
        }
    }

    fn playing(&self, pad: usize) -> bool {
        self.voices.iter().any(|v| v.on && !v.old && v.pad as usize == pad && v.fade == 0)
    }

    /// A pad hit (`velocity` 1..=127) or release (0). `pad` 0-based, `PREVIEW` for the preview.
    pub fn hit(&mut self, pad: usize, velocity: u8) {
        let Some(p) = self.kit.pads.get(pad) else { return };
        let (mode, choke) = (p.mode, p.choke);
        if velocity == 0 {
            if mode == Mode::Hold {
                for v in self.voices.iter_mut().filter(|v| v.on && !v.old && v.pad as usize == pad) {
                    Self::fade_out(v, RELEASE_FRAMES);
                }
            }
            return;
        }
        if matches!(mode, Mode::Toggle | Mode::Loop) && self.playing(pad) {
            for v in self.voices.iter_mut().filter(|v| v.on && !v.old && v.pad as usize == pad) {
                Self::fade_out(v, CUT_FRAMES);
            }
            return;
        }
        let Some(buf) = p.buf.as_ref().filter(|b| b.frames() > 0) else { return };
        let _ = buf;
        let (gain, speed, pan) = (p.gain, p.speed, p.pan);
        for v in self.voices.iter_mut().filter(|v| v.on && !v.old) {
            let same = v.pad as usize == pad;
            let choked = choke != 0 && v.pad as usize != pad && self.kit.pads.get(v.pad as usize).is_some_and(|q| q.choke == choke);
            if same || choked {
                Self::fade_out(v, CUT_FRAMES);
            }
        }
        let slot = match self.voices.iter().position(|v| !v.on) {
            Some(i) => i,
            None => self.voices.iter().enumerate().min_by_key(|(_, v)| v.age).map(|(i, _)| i).unwrap_or(0),
        };
        let vel = (velocity.min(127) as f32 / 127.0).powf(1.5);
        let gain = if gain.is_finite() { gain } else { 0.0 };
        let g = gain * vel;
        let pan = if pan.is_finite() { pan.clamp(-1.0, 1.0) } else { 0.0 };
        self.clock += 1;
        self.voices[slot] = Voice {
            on: true,
            old: false,
            pad: pad as u16,
            pos: 0.0,
            speed: if speed.is_finite() && speed > 0.0 { speed as f64 } else { 1.0 },
            gl: g * (1.0 - pan.max(0.0)),
            gr: g * (1.0 + pan.min(0.0)),
            fade: 0,
            fade_len: 0,
            looping: mode == Mode::Loop,
            age: self.clock,
        };
    }

    /// Stop every voice quickly (panic, leaving a screen).
    pub fn stop_all(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.on) {
            Self::fade_out(v, CUT_FRAMES);
        }
    }

    /// The preview voice's position in frames, if it plays.
    pub fn preview_pos(&self) -> Option<u64> {
        self.preview_at.map(|p| p as u64)
    }

    /// Add this period's sound to `out` and the kit's sends to `send` (reverb, delay), all
    /// multiplied by `master`.
    pub fn render(&mut self, out: (&mut [f32], &mut [f32]), send: [(&mut [f32], &mut [f32]); 2], master: f32) {
        let (ol, or) = out;
        let [(r0l, r0r), (r1l, r1r)] = send;
        let n = ol.len().min(or.len()).min(r0l.len()).min(r0r.len()).min(r1l.len()).min(r1r.len());
        let kit_now = (self.kit.gain, self.kit.sends);
        let kit_old = self.old.as_ref().map_or(kit_now, |k| (k.gain, k.sends));
        self.preview_at = None;
        for vi in 0..VOICES {
            let mut v = self.voices[vi];
            if !v.on {
                continue;
            }
            let Some(buf) = self.pad(v.old, v.pad as usize).and_then(|p| p.buf.as_ref()) else {
                self.voices[vi].on = false;
                continue;
            };
            let len = buf.frames();
            if len < 2 {
                self.voices[vi].on = false;
                continue;
            }
            let span = (len - 1) as f64;
            let (kg, ks) = if v.old { kit_old } else { kit_now };
            for f in 0..n {
                if !v.pos.is_finite() || v.pos < 0.0 {
                    v.on = false;
                    break;
                }
                if v.pos >= span {
                    if v.looping {
                        v.pos = v.pos.rem_euclid(span);
                    } else {
                        v.on = false;
                        break;
                    }
                }
                let i = (v.pos as usize).min(len - 2);
                let t = (v.pos - i as f64).clamp(0.0, 1.0) as f32;
                let (a0, a1) = buf.frame(i);
                let (b0, b1) = buf.frame(i + 1);
                let (mut sl, mut sr) = (a0 + (b0 - a0) * t, a1 + (b1 - a1) * t);
                let mut g = master * kg;
                if v.fade > 0 {
                    g *= v.fade as f32 / v.fade_len.max(1) as f32;
                    v.fade -= 1;
                    if v.fade == 0 {
                        v.on = false;
                    }
                }
                sl *= v.gl * g;
                sr *= v.gr * g;
                ol[f] += sl;
                or[f] += sr;
                r0l[f] += sl * ks[0];
                r0r[f] += sr * ks[0];
                r1l[f] += sl * ks[1];
                r1r[f] += sr * ks[1];
                v.pos += v.speed;
                if !v.on {
                    break;
                }
            }
            if v.on && !v.old && v.pad as usize == PREVIEW {
                self.preview_at = Some(v.pos);
            }
            self.voices[vi] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kit_with(pads: &[(usize, Vec<f32>, Mode, u8)]) -> Box<Kit> {
        let mut k = Kit::default();
        for (i, data, mode, choke) in pads {
            k.pads[*i] = Pad { buf: Some(std::sync::Arc::new(Buf::from_planar(&[data.clone()]))), gain: 1.0, speed: 1.0, pan: 0.0, mode: *mode, choke: *choke };
        }
        Box::new(k)
    }

    fn run(s: &mut Sampler, n: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        let (mut a, mut b, mut c, mut d) = (vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
        s.render((&mut l, &mut r), [(&mut a, &mut b), (&mut c, &mut d)], 1.0);
        (l, r)
    }

    #[test]
    fn a_one_shot_plays_its_slice_once_at_full_velocity() {
        let mut s = Sampler::new();
        assert!(s.swap(kit_with(&[(0, vec![0.5; 100], Mode::OneShot, 0)])).is_none());
        s.hit(0, 127);
        let (l, r) = run(&mut s, 128);
        assert!((l[0] - 0.5).abs() < 1e-3 && (r[50] - 0.5).abs() < 1e-3);
        assert_eq!(l[120], 0.0, "ended after its frames");
        s.hit(0, 0);
        assert_eq!(run(&mut s, 64).0[0], 0.0);
    }

    #[test]
    fn velocity_softens() {
        let mut s = Sampler::new();
        s.swap(kit_with(&[(0, vec![0.5; 100], Mode::OneShot, 0)]));
        s.hit(0, 64);
        let l = run(&mut s, 8).0;
        assert!(l[0] > 0.1 && l[0] < 0.25, "{}", l[0]);
    }

    #[test]
    fn hold_stops_on_release_and_loop_until_hit_again() {
        let mut s = Sampler::new();
        s.swap(kit_with(&[(0, vec![0.5; 10_000], Mode::Hold, 0), (1, vec![0.25; 50], Mode::Loop, 0)]));
        s.hit(0, 127);
        run(&mut s, 64);
        s.hit(0, 0);
        let l = run(&mut s, 1000).0;
        assert_eq!(l[999], 0.0, "faded within 10 ms");
        s.hit(1, 127);
        let l = run(&mut s, 500).0;
        assert!(l[400].abs() > 0.2, "still looping past its 50 frames");
        s.hit(1, 127);
        let l = run(&mut s, 500).0;
        assert_eq!(l[499], 0.0);
    }

    #[test]
    fn a_choke_group_cuts_the_other_pad() {
        let mut s = Sampler::new();
        s.swap(kit_with(&[(0, vec![0.5; 10_000], Mode::OneShot, 1), (1, vec![0.25; 10_000], Mode::OneShot, 1)]));
        s.hit(0, 127);
        run(&mut s, 64);
        s.hit(1, 127);
        let l = run(&mut s, 400).0;
        assert!((l[399] - 0.25).abs() < 1e-3, "only pad 2 left: {}", l[399]);
    }

    #[test]
    fn swap_keeps_old_voices_until_they_end_then_reaps() {
        let mut s = Sampler::new();
        s.swap(kit_with(&[(0, vec![0.5; 200], Mode::OneShot, 0)]));
        s.reap();
        s.hit(0, 127);
        run(&mut s, 64);
        assert!(s.swap(kit_with(&[(0, vec![0.1; 200], Mode::OneShot, 0)])).is_none());
        assert!(s.reap().is_none(), "the old kit still plays");
        let l = run(&mut s, 64).0;
        assert!((l[0] - 0.5).abs() < 1e-3, "old voice plays on");
        run(&mut s, 200);
        assert!(s.reap().is_some());
    }

    #[test]
    fn preview_reports_where_it_is() {
        let mut s = Sampler::new();
        s.swap(kit_with(&[(PREVIEW, vec![0.1; 1000], Mode::OneShot, 0)]));
        s.hit(PREVIEW, 127);
        run(&mut s, 64);
        assert_eq!(s.preview_pos(), Some(64));
    }

    #[test]
    fn a_full_pool_takes_the_oldest() {
        let mut s = Sampler::new();
        let pads: Vec<(usize, Vec<f32>, Mode, u8)> = (0..PADS).map(|i| (i, vec![0.01; 100_000], Mode::OneShot, 0)).collect();
        s.swap(kit_with(&pads));
        for i in 0..40 {
            s.hit(i, 127);
        }
        assert_eq!(s.voices.iter().filter(|v| v.on).count(), VOICES);
        assert!(s.voices.iter().any(|v| v.pad == 39));
        assert!(!s.voices.iter().any(|v| v.pad == 0 && v.fade == 0 && v.on && v.age == 1));
    }

    #[test]
    fn high_speed_loop_and_non_finite_speed_never_panic() {
        let mut s = Sampler::new();
        let mut k = Kit::default();
        // Very short buffer (3 frames) with speed >> len - 1 in Loop mode.
        k.pads[0] = Pad {
            buf: Some(std::sync::Arc::new(Buf::from_planar(&[vec![0.25, 0.5, 0.25]]))),
            gain: 1.0,
            speed: 10.0,
            pan: 0.0,
            mode: Mode::Loop,
            choke: 0,
        };
        // Non-finite speed falls back to 1.0.
        k.pads[1] = Pad {
            buf: Some(std::sync::Arc::new(Buf::from_planar(&[vec![0.5; 100]]))),
            gain: 1.0,
            speed: f32::INFINITY,
            pan: f32::NAN,
            mode: Mode::OneShot,
            choke: 0,
        };
        s.swap(Box::new(k));
        s.hit(0, 127);
        s.hit(1, 127);
        // Mismatched output/send lengths must not panic.
        let (mut l, mut r) = (vec![0.0; 64], vec![0.0; 32]);
        let (mut a, mut b, mut c, mut d) = (vec![0.0; 16], vec![0.0; 64], vec![0.0; 64], vec![0.0; 8]);
        s.render((&mut l, &mut r), [(&mut a, &mut b), (&mut c, &mut d)], 1.0);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    }

    #[test]
    fn swap_fades_out_old_hold_and_loop_voices_promptly() {
        let mut s = Sampler::new();
        s.swap(kit_with(&[
            (0, vec![0.5; 100_000], Mode::Hold, 0),
            (1, vec![0.25; 100_000], Mode::Loop, 0),
        ]));
        s.reap();
        s.hit(0, 127);
        s.hit(1, 127);
        run(&mut s, 64);
        assert!(s.swap(kit_with(&[])).is_none());
        // Both Hold and Loop from the old kit should fade out within CUT_FRAMES (132).
        let l = run(&mut s, 256).0;
        assert_eq!(l[255], 0.0, "old Hold and Loop voices faded out");
        assert!(s.reap().is_some(), "old kit reaped after fade-out");
    }
}
