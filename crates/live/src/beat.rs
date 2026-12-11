// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Following a drummer's tempo from the line in: onsets (spectral flux), the tempo they repeat at
//! (autocorrelation, leaning towards the song's tempo so it never locks at half or double), where
//! the beat falls, and a lock that holds through fills, breaks and silence.
//!
//! Ours (2026-12-11, design "tempo volgen, akkoordherkenning en toonladder-slot"): Yamaha's Audio
//! Beat Sync is reported to be hit-and-miss on a full mix, so this one would rather stand still
//! than wobble. It runs on the brain thread from the line in, decimated by the render thread
//! (`DECIMATE`); about 1% of one core.

use engine::spectrum::fft;

/// The render thread passes one sample in this many (each the mean of them): 11 025 Hz.
pub const DECIMATE: usize = 4;
const WIN: usize = 512;
const HOP: usize = 128;
/// Onset frames kept: about 8 s at 11 025 Hz.
const HISTORY: usize = 690;
/// Onset frames between tempo estimates (about 0.37 s).
const EVERY: u64 = 32;
/// Frames heard before the first estimate (about 4 s).
const FIRST: usize = 344;
const BPM_LO: f64 = 60.0;
const BPM_HI: f64 = 200.0;
/// How peaked the tempo score must be to count (best over the mean).
const SURE: f32 = 1.35;
/// An estimate this close to the tempo held keeps it (and nudges it).
const NEAR: f64 = 0.02;

/// Where the follower stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    /// Listening, no tempo yet.
    #[default]
    Searching,
    /// The tempo is the drummer's now.
    Locked,
    /// Fill, break or silence: the last tempo goes on.
    Holding,
}

/// What the follower knows now.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Follow {
    pub state: State,
    pub bpm: Option<f64>,
    /// How far into the beat the newest sample is, 0..1 (0 on the beat), while locked.
    pub phase: Option<f64>,
}

pub struct Follower {
    fs: f64,
    buf: [f32; WIN],
    at: usize,
    filled: usize,
    window: [f32; WIN],
    re: [f32; WIN],
    im: [f32; WIN],
    prev: [f32; WIN / 2 + 1],
    odf: Vec<f32>,
    head: usize,
    frames: u64,
    /// Recent loudness of the onsets, for silence.
    level: f32,
    prior: Option<f64>,
    /// Lock once and keep it (a step on "catch and hold").
    catch: bool,
    state: State,
    bpm: Option<f64>,
    recent: Vec<f64>,
    /// Estimates that keep away from the tempo held, and since which frame.
    drift: Vec<f64>,
    drift_since: u64,
    /// The newest beat, as an onset frame (fractional), and the period in frames.
    beat_at: Option<f64>,
    period: f64,
}

impl Follower {
    /// For input at `sample_rate / DECIMATE`.
    pub fn new(sample_rate: u32) -> Follower {
        let window = std::array::from_fn(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / WIN as f64).cos()) as f32);
        Follower {
            fs: sample_rate as f64 / DECIMATE as f64,
            buf: [0.0; WIN],
            at: 0,
            filled: 0,
            window,
            re: [0.0; WIN],
            im: [0.0; WIN],
            prev: [0.0; WIN / 2 + 1],
            odf: vec![0.0; HISTORY],
            head: 0,
            frames: 0,
            level: 0.0,
            prior: None,
            catch: false,
            state: State::Searching,
            bpm: None,
            recent: Vec::with_capacity(8),
            drift: Vec::with_capacity(32),
            drift_since: 0,
            beat_at: None,
            period: 0.0,
        }
    }

    fn frame_rate(&self) -> f64 {
        self.fs / HOP as f64
    }

    /// The tempo to lean towards (the song's), and whether to keep the first lock.
    pub fn set_prior(&mut self, bpm: Option<f64>, catch: bool) {
        self.prior = bpm.filter(|b| b.is_finite() && (BPM_LO..=BPM_HI * 1.5).contains(b));
        self.catch = catch;
    }

    /// Starts over (a new song or step that follows anew); the prior stays.
    pub fn reset(&mut self) {
        let (prior, catch, fs) = (self.prior, self.catch, self.fs);
        *self = Follower::new((fs * DECIMATE as f64) as u32);
        self.prior = prior;
        self.catch = catch;
    }

    /// Keeps the tempo held but listens again (a step that follows after one that caught).
    pub fn release_catch(&mut self) {
        self.catch = false;
    }

    pub fn follow(&self) -> Follow {
        let phase = match (self.state, self.beat_at) {
            (State::Locked, Some(b)) if self.period > 0.0 => {
                let now = self.frames as f64 - 1.0;
                Some(((now - b) / self.period).rem_euclid(1.0))
            }
            _ => None,
        };
        Follow { state: self.state, bpm: self.bpm, phase }
    }

    /// Decimated input samples.
    pub fn push(&mut self, xs: &[f32]) {
        for &x in xs {
            self.buf[self.at] = x;
            self.at = (self.at + 1) % WIN;
            self.filled += 1;
            if self.filled >= HOP {
                self.filled = 0;
                self.onset_frame();
            }
        }
    }

    fn onset_frame(&mut self) {
        for i in 0..WIN {
            self.re[i] = self.buf[(self.at + i) % WIN] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);
        // Spectral flux on log magnitudes; the kick's band counts more.
        let low = (150.0 / (self.fs / WIN as f64)) as usize;
        let mut flux = 0.0f32;
        for k in 1..=WIN / 2 {
            let m = (1.0 + 100.0 * (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt()).ln();
            let d = m - self.prev[k];
            if d > 0.0 {
                flux += if k <= low { 3.0 * d } else { d };
            }
            self.prev[k] = m;
        }
        self.odf[self.head] = flux;
        self.head = (self.head + 1) % HISTORY;
        self.frames += 1;
        self.level = 0.995 * self.level + 0.005 * flux;
        if self.frames as usize >= FIRST && self.frames.is_multiple_of(EVERY) {
            self.estimate();
        }
    }

    /// Onset strength `back` frames before the newest (0 = newest), linear between frames.
    fn at(o: &[f32], back: f64) -> f32 {
        let n = o.len() as f64;
        let i = n - 1.0 - back;
        if i < 0.0 || i > n - 1.0 {
            return 0.0;
        }
        let (a, f) = (i.floor() as usize, (i - i.floor()) as f32);
        let b = (a + 1).min(o.len() - 1);
        o[a] * (1.0 - f) + o[b] * f
    }

    fn estimate(&mut self) {
        let n = (self.frames as usize).min(HISTORY);
        // Oldest first, less its moving mean, half-wave rectified.
        let raw: Vec<f32> = (0..n).map(|i| self.odf[(self.head + HISTORY - n + i) % HISTORY]).collect();
        let mut o = vec![0.0f32; n];
        for i in 0..n {
            let (a, b) = (i.saturating_sub(8), (i + 8).min(n - 1));
            let mean = raw[a..=b].iter().sum::<f32>() / (b - a + 1) as f32;
            o[i] = (raw[i] - mean).max(0.0);
        }
        let energy: f32 = o.iter().map(|x| x * x).sum();
        let recent_level = raw[n.saturating_sub(86)..].iter().sum::<f32>() / 86.0;
        if energy <= 1e-6 || recent_level < 0.2 * self.level.max(1e-3) {
            self.unsure();
            return;
        }
        let fr = self.frame_rate();
        let max_lag = (60.0 * fr / BPM_LO * 4.0).ceil() as usize + 2;
        let ac: Vec<f32> = (0..=max_lag.min(n - 1)).map(|l| (l..n).map(|i| o[i] * o[i - l]).sum::<f32>() / (n - l) as f32).collect();
        let ac_at = |lag: f64| -> f32 {
            let (a, f) = (lag.floor() as usize, (lag - lag.floor()) as f32);
            if a + 1 >= ac.len() {
                return 0.0;
            }
            ac[a] * (1.0 - f) + ac[a + 1] * f
        };
        // Prior: the tempo held, else the song's, else a wide one around 120.
        let (centre, width) = match (self.bpm, self.prior) {
            (Some(b), _) => (b, 0.15),
            (None, Some(p)) => (p, 0.15),
            _ => (120.0, 1.0),
        };
        let (mut best, mut best_bpm, mut sum, mut count) = (f32::MIN, 0.0, 0.0f32, 0);
        let mut bpm = BPM_LO;
        while bpm <= BPM_HI {
            let lag = 60.0 * fr / bpm;
            let raw_score: f32 = (1..=4).map(|k| ac_at(lag * k as f64)).sum();
            let w = (-0.5 * ((bpm / centre).log2() / width).powi(2)).exp() as f32;
            let s = raw_score * (0.25 + 0.75 * w);
            sum += raw_score;
            count += 1;
            if s > best {
                best = s;
                best_bpm = bpm;
            }
            bpm += 0.25;
        }
        let mean = sum / count as f32;
        let raw_best: f32 = (1..=4).map(|k| ac_at(60.0 * fr / best_bpm * k as f64)).sum();
        if mean <= 0.0 || raw_best / mean < SURE {
            self.unsure();
            return;
        }
        // Refine to 0.05 BPM around the best.
        let mut fine = (best, best_bpm);
        let mut b = best_bpm - 0.25;
        while b <= best_bpm + 0.25 {
            let s: f32 = (1..=4).map(|k| ac_at(60.0 * fr / b * k as f64)).sum();
            if s > fine.0 {
                fine = (s, b);
            }
            b += 0.05;
        }
        self.heard(fine.1, &o);
    }

    /// A fill, a break, silence: what was locked holds.
    fn unsure(&mut self) {
        if self.state == State::Locked {
            self.state = State::Holding;
        }
        self.recent.clear();
    }

    fn heard(&mut self, mut e: f64, o: &[f32]) {
        if let Some(b) = self.bpm {
            // Fold into the octave of the tempo held.
            while e > b * 1.5 {
                e /= 2.0;
            }
            while e < b / 1.5 {
                e *= 2.0;
            }
        }
        match (self.state, self.bpm) {
            (State::Searching, _) | (_, None) => {
                self.recent.push(e);
                if self.recent.len() > 4 {
                    self.recent.remove(0);
                }
                let k = self.recent.len();
                if k >= 3 {
                    let last = &self.recent[k - 3..];
                    let mean = last.iter().sum::<f64>() / 3.0;
                    if last.iter().all(|x| ((x - mean) / mean).abs() < NEAR) {
                        self.bpm = Some(mean);
                        self.state = State::Locked;
                        self.recent.clear();
                    }
                }
            }
            (_, Some(b)) => {
                if self.catch && self.state != State::Searching {
                    self.state = State::Locked;
                } else if ((e - b) / b).abs() < NEAR {
                    self.bpm = Some(b + 0.15 * (e - b));
                    self.state = State::Locked;
                    self.drift.clear();
                } else {
                    // Away from the tempo held: only a steady new tempo for two bars moves it.
                    if self.drift.is_empty() {
                        self.drift_since = self.frames;
                    }
                    self.drift.push(e);
                    let mean = self.drift.iter().sum::<f64>() / self.drift.len() as f64;
                    if self.drift.iter().any(|x| ((x - mean) / mean).abs() >= NEAR) {
                        self.drift.clear();
                        self.drift.push(e);
                        self.drift_since = self.frames;
                    } else if (self.frames - self.drift_since) as f64 >= 8.0 * 60.0 * self.frame_rate() / b {
                        self.bpm = Some(mean);
                        self.state = State::Locked;
                        self.drift.clear();
                    }
                }
            }
        }
        if let (State::Locked, Some(b)) = (self.state, self.bpm) {
            self.find_beat(b, o);
        }
    }

    /// Where the beat falls: the phase whose comb over the last eight beats hits the most onsets.
    fn find_beat(&mut self, bpm: f64, o: &[f32]) {
        let p = 60.0 * self.frame_rate() / bpm;
        let mut best = (f32::MIN, 0.0);
        let mut phi = 0.0;
        while phi < p {
            let s: f32 = (0..8).map(|k| Self::at(o, phi + k as f64 * p)).sum();
            if s > best.0 {
                best = (s, phi);
            }
            phi += 0.25;
        }
        // The flux peaks about a frame after the hit (window and hop): the beat was that much earlier.
        let newest = self.frames as f64 - 1.0;
        self.beat_at = Some(newest - best.1 - LATENCY_FRAMES);
        self.period = p;
    }
}

/// Frames the onset function lags the hit by; measured on synthesised drums (`tests`).
const LATENCY_FRAMES: f64 = 1.0;

/// MIDI clock coming in (24 ticks a beat): its tempo over the last beat. A gap of half a
/// second starts it over.
#[derive(Debug, Clone, Default)]
pub struct ClockMeter {
    ticks: [f64; 25],
    n: usize,
    at: usize,
}

impl ClockMeter {
    /// A tick at `t` seconds; the tempo once a whole beat of ticks came in.
    pub fn tick(&mut self, t: f64) -> Option<f64> {
        let last = self.ticks[(self.at + 24) % 25];
        if self.n > 0 && !(0.0..0.5).contains(&(t - last)) {
            self.n = 0;
        }
        self.ticks[self.at] = t;
        self.at = (self.at + 1) % 25;
        self.n = (self.n + 1).min(25);
        if self.n < 25 {
            return None;
        }
        let span = t - self.ticks[self.at]; // the oldest of the 25: 24 ticks ago
        let bpm = 60.0 / span;
        (span > 0.0 && (BPM_LO / 2.0..=BPM_HI * 1.5).contains(&bpm)).then_some(bpm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 44_100;
    const FS: f64 = SR as f64 / DECIMATE as f64;

    /// A simple drum kit at `fs`: kick on 1 and 3, snare on 2 and 4, hats on eighths.
    struct Kit {
        seed: u32,
    }

    impl Kit {
        fn noise(&mut self) -> f32 {
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        }
    }

    /// Hits as (time s, kind 0 kick 1 snare 2 hat), rendered into a buffer `len_s` long.
    fn render(hits: &[(f64, u8)], len_s: f64) -> Vec<f32> {
        let n = (len_s * FS) as usize;
        let mut out = vec![0.0f32; n];
        let mut kit = Kit { seed: 7 };
        for &(t, kind) in hits {
            let start = (t * FS) as usize;
            let (dur, decay) = match kind {
                0 => (0.25, 0.06),
                1 => (0.2, 0.05),
                _ => (0.05, 0.012),
            };
            let mut last = 0.0f32;
            for i in 0..(dur * FS) as usize {
                let Some(o) = out.get_mut(start + i) else { break };
                let tt = i as f64 / FS;
                let env = (-tt / decay).exp() as f32;
                let s = match kind {
                    0 => (2.0 * std::f64::consts::PI * (55.0 + 60.0 * (-tt / 0.02).exp()) * tt).sin() as f32 * 0.9,
                    1 => kit.noise() * 0.5 + (2.0 * std::f64::consts::PI * 190.0 * tt).sin() as f32 * 0.2,
                    _ => {
                        let x = kit.noise();
                        let hp = x - last;
                        last = x;
                        hp * 0.12
                    }
                };
                *o += s * env;
            }
        }
        out
    }

    /// A groove at `bpm` from `from` for `bars` bars; returns the hits and where it ended.
    fn groove(hits: &mut Vec<(f64, u8)>, bpm: f64, from: f64, bars: usize) -> f64 {
        let beat = 60.0 / bpm;
        for b in 0..bars * 4 {
            let t = from + b as f64 * beat;
            hits.push((t, if b % 2 == 0 { 0 } else { 1 }));
            hits.push((t, 2));
            hits.push((t + beat / 2.0, 2));
        }
        from + (bars * 4) as f64 * beat
    }

    fn run(f: &mut Follower, audio: &[f32]) -> Vec<(f64, Follow)> {
        let mut seen = Vec::new();
        for (i, chunk) in audio.chunks(88).enumerate() {
            f.push(chunk);
            seen.push(((i * 88) as f64 / FS, f.follow()));
        }
        seen
    }

    fn locked_at(seen: &[(f64, Follow)]) -> Option<(f64, f64)> {
        seen.iter().find(|(_, s)| s.state == State::Locked).map(|(t, s)| (*t, s.bpm.unwrap()))
    }

    #[test]
    fn locks_on_a_steady_groove_within_a_few_bars() {
        let mut hits = Vec::new();
        groove(&mut hits, 120.0, 0.5, 12);
        let audio = render(&hits, 25.0);
        let mut f = Follower::new(SR);
        f.set_prior(Some(120.0), false);
        let seen = run(&mut f, &audio);
        let (t, bpm) = locked_at(&seen).expect("locks");
        assert!(t < 8.0, "locked after {t:.1} s");
        assert!((bpm - 120.0).abs() < 0.6, "at {bpm:.2}");
        let end = seen.iter().rev().find(|(t, _)| *t < 24.0).unwrap().1;
        assert!((end.bpm.unwrap() - 120.0).abs() < 0.5, "{end:?}");
    }

    #[test]
    fn finds_a_tempo_off_the_songs_and_never_its_double_or_half() {
        for (bpm, prior) in [(126.0, Some(120.0)), (92.0, Some(92.0)), (172.0, Some(86.0 * 2.0)), (100.0, None), (140.0, None)] {
            let mut hits = Vec::new();
            groove(&mut hits, bpm, 0.3, 16);
            let audio = render(&hits, 16.0 * 4.0 * 60.0 / bpm + 1.0);
            let mut f = Follower::new(SR);
            f.set_prior(prior, false);
            let seen = run(&mut f, &audio);
            let (_, got) = locked_at(&seen).unwrap_or_else(|| panic!("{bpm} locks"));
            let last = seen.last().unwrap().1.bpm.unwrap();
            assert!((got - bpm).abs() / bpm < 0.02 && (last - bpm).abs() < 0.6, "{bpm} (prior {prior:?}): locked {got:.2}, ends {last:.2}");
        }
    }

    #[test]
    fn a_fill_and_a_break_keep_the_tempo() {
        let mut hits = Vec::new();
        let mut t = groove(&mut hits, 120.0, 0.5, 6);
        // A bar of snare sixteenths with a crash of noise, then two bars of nothing, then the groove.
        for i in 0..16 {
            hits.push((t + i as f64 * 0.125, 1));
        }
        t += 2.0 + 4.0;
        groove(&mut hits, 120.0, t, 4);
        let audio = render(&hits, t + 8.5);
        let mut f = Follower::new(SR);
        f.set_prior(Some(120.0), false);
        let seen = run(&mut f, &audio);
        let after_lock: Vec<_> = seen.iter().skip_while(|(_, s)| s.state != State::Locked).collect();
        assert!(after_lock.iter().all(|(_, s)| (s.bpm.unwrap() - 120.0).abs() < 1.0), "never moves more than a BPM");
        assert!(after_lock.iter().any(|(_, s)| s.state == State::Holding), "holds in the break");
        assert_eq!(after_lock.last().unwrap().1.state, State::Locked, "locked again after");
    }

    #[test]
    fn follows_a_drummer_who_speeds_up_but_not_at_once() {
        let mut hits = Vec::new();
        let t = groove(&mut hits, 120.0, 0.5, 8);
        let end = groove(&mut hits, 126.0, t, 12);
        let audio = render(&hits, end + 0.5);
        let mut f = Follower::new(SR);
        f.set_prior(Some(120.0), false);
        let seen = run(&mut f, &audio);
        let just_after = seen.iter().find(|(s, _)| *s > t + 1.0).unwrap().1.bpm.unwrap();
        assert!(just_after < 122.0, "a moment after the change it still holds: {just_after:.2}");
        let last = seen.last().unwrap().1.bpm.unwrap();
        assert!((last - 126.0).abs() < 0.8, "then it follows: {last:.2}");
    }

    #[test]
    fn catch_and_hold_keeps_the_first_lock() {
        let mut hits = Vec::new();
        let t = groove(&mut hits, 120.0, 0.5, 8);
        let end = groove(&mut hits, 130.0, t, 12);
        let audio = render(&hits, end + 0.5);
        let mut f = Follower::new(SR);
        f.set_prior(Some(120.0), true);
        let seen = run(&mut f, &audio);
        let last = seen.last().unwrap().1.bpm.unwrap();
        assert!((last - 120.0).abs() < 0.6, "held: {last:.2}");
    }

    #[test]
    fn knows_where_the_beat_is() {
        let mut hits = Vec::new();
        let start = 0.5;
        groove(&mut hits, 120.0, start, 12);
        let audio = render(&hits, 24.0);
        let mut f = Follower::new(SR);
        f.set_prior(Some(120.0), false);
        f.push(&audio[..(20.0 * FS) as usize]);
        let now = 20.0 * 1.0 - (HOP as f64 / FS); // the newest onset frame
        let s = f.follow();
        let want = ((now - start) / 0.5).rem_euclid(1.0);
        let got = s.phase.expect("a phase");
        let err = ((got - want + 0.5).rem_euclid(1.0) - 0.5) * 500.0;
        assert!(err.abs() < 20.0, "beat off by {err:.1} ms (phase {got:.3}, want {want:.3})");
    }

    #[test]
    fn locks_with_a_band_over_the_drums() {
        // Drums under a pad that changes chord each bar and a bass that pushes the offbeats.
        let bpm = 118.0;
        let mut hits = Vec::new();
        let end = groove(&mut hits, bpm, 0.4, 14);
        let mut audio = render(&hits, end + 0.5);
        let beat = 60.0 / bpm;
        for (i, x) in audio.iter_mut().enumerate() {
            let t = i as f64 / FS;
            let bar = (t / (4.0 * beat)) as usize;
            let root = [110.0, 146.8, 130.8, 98.0][bar % 4];
            let pad: f64 = [1.0, 1.26, 1.5].iter().map(|r| (2.0 * std::f64::consts::PI * root * 2.0 * r * t).sin()).sum::<f64>() * 0.08;
            let in_beat = (t / beat).fract();
            let bass_env = if in_beat > 0.5 { (-(in_beat - 0.5) * beat / 0.15).exp() } else { 0.0 };
            let bass = (2.0 * std::f64::consts::PI * root / 2.0 * t).sin() * 0.25 * bass_env;
            *x += (pad + bass) as f32;
        }
        let mut f = Follower::new(SR);
        f.set_prior(Some(120.0), false);
        let seen = run(&mut f, &audio);
        let (t, _) = locked_at(&seen).expect("locks");
        assert!(t < 10.0, "locked after {t:.1} s");
        let last = seen.last().unwrap().1.bpm.unwrap();
        assert!((last - bpm).abs() < 0.6, "ends at {last:.2}");
    }

    #[test]
    fn silence_finds_nothing() {
        let mut f = Follower::new(SR);
        f.push(&vec![0.0; (10.0 * FS) as usize]);
        assert_eq!(f.follow().state, State::Searching);
        assert_eq!(f.follow().bpm, None);
    }

    #[test]
    fn midi_clock_in_gives_its_tempo_after_a_beat() {
        let mut m = ClockMeter::default();
        let tick = 60.0 / 128.0 / 24.0;
        let mut got = None;
        for i in 0..24 {
            got = m.tick(i as f64 * tick);
        }
        assert_eq!(got, None, "not a whole beat yet");
        got = m.tick(24.0 * tick);
        assert!((got.unwrap() - 128.0).abs() < 1e-6);
        // Stopped for a second: it starts over.
        assert_eq!(m.tick(24.0 * tick + 1.0), None);
    }
}
