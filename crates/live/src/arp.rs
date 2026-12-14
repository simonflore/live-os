// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A layer's arpeggiator on the render thread: the keys held in, arp notes out, each at its
//! sample in the block. Allocation-free.
//!
//! Ours (design "Live OS arpeggiator", 2026-12-09). It sits after the layer's zone and before its
//! slot, so splits work as they do. Timing: with a grid (the song transport running in a Grid
//! song) the steps lie on the bar grid wherever you press, and a press up to `CATCH_S` late
//! still plays the step it missed; without one (a Free song, or before PLAY START) the pattern
//! starts at the press and runs at the song's tempo. A settings change (a step change, a Q-Link)
//! applies from the next note and keeps the phase. Every note-on gets its note-off: on a change,
//! ARP off, a latch release or `panic`.

use rig::arp::{ArpSettings, Kind, Mode, OctaveDir, Pick, Restart, Velocity};

/// Keys an arp holds at most.
pub const MAX_HELD: usize = 16;
/// A press this late after a step still plays that step.
pub const CATCH_S: f64 = 0.030;
const QUEUE: usize = 256;
const SEQ: usize = 192;

/// What the render loop knows about time for one block.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub sr: f64,
    pub bpm: f64,
    /// Beats from bar 1 at the block's start when the grid holds (`Transport::grid`), else None.
    pub grid: Option<f64>,
    /// Quarter notes in a bar.
    pub bar_beats: f64,
    /// The song's swing, percent (50 straight).
    pub song_swing: f32,
}

impl Clock {
    fn samples_per_beat(&self) -> f64 {
        let bpm = if self.bpm.is_finite() { self.bpm.clamp(20.0, 300.0) } else { 120.0 };
        self.sr * 60.0 / bpm
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Held {
    note: u8,
    vel: u8,
    ch: u8,
}

#[derive(Debug, Clone, Copy, Default)]
struct Ev {
    at: i64,
    on: bool,
    ch: u8,
    note: u8,
    vel: u8,
    serial: u32,
}

#[derive(Debug, Clone)]
pub struct Arp {
    s: ArpSettings,
    /// The keys down, in the order pressed.
    keys: [Held; MAX_HELD],
    nkeys: usize,
    /// What the arp plays: the keys down, or the latched chord.
    held: [Held; MAX_HELD],
    nheld: usize,
    pedal: bool,
    /// The note order of the mode (index into `held`, octave), rebuilt when it goes stale.
    seq: [(u8, u8); SEQ],
    seq_len: usize,
    seq_stale: bool,
    cursor: usize,
    last_pick: u8,
    rng: u32,
    /// Absolute sample of the next block's start.
    now: i64,
    /// The last step fired, in the time base of `grid_mode`.
    last_step: Option<i64>,
    grid_mode: bool,
    /// Free time: beats since the press that started the pattern, at the next block's start.
    free_beat: f64,
    free_on: bool,
    /// A new chord waits for its first step.
    fresh: bool,
    /// The step the lane started from (Restart::NewChord).
    origin: i64,
    queue: [Ev; QUEUE],
    nq: usize,
    /// Per channel and note: the serial of the note-on that sounds now (0: none), so an earlier
    /// note's queued off never ends a newer one on the same key, and channels never collide.
    sounding: [[u32; 128]; 16],
    serial: u32,
    /// Keys passed straight through while the arp is off: a bit per channel per note.
    through: [u16; 128],
    /// Its sound left the step (`leave`): the latch is let go until it plays again.
    away: bool,
}

impl Default for Arp {
    fn default() -> Self {
        Arp::new(ArpSettings::default())
    }
}

impl Arp {
    pub fn new(s: ArpSettings) -> Arp {
        Arp {
            s,
            keys: [Held::default(); MAX_HELD],
            nkeys: 0,
            held: [Held::default(); MAX_HELD],
            nheld: 0,
            pedal: false,
            seq: [(0, 0); SEQ],
            seq_len: 0,
            seq_stale: true,
            cursor: 0,
            last_pick: u8::MAX,
            rng: 0x9E37_79B9,
            now: 0,
            last_step: None,
            grid_mode: false,
            free_beat: 0.0,
            free_on: false,
            fresh: false,
            origin: 0,
            queue: [Ev::default(); QUEUE],
            nq: 0,
            sounding: [[0; 128]; 16],
            serial: 0,
            through: [0; 128],
            away: false,
        }
    }

    pub fn settings(&self) -> &ArpSettings {
        &self.s
    }

    fn latched(&self) -> bool {
        !self.away && (self.s.latch || (self.s.pedal_latches && self.pedal))
    }

    /// Its sound left the step: a latched chord ends, keys still down play on until they are let
    /// go (a gapless change), and nothing latches until `enter`. Seen 13 Dec 2026: a latched arp
    /// played on into the next songs.
    pub fn leave(&mut self) {
        self.away = true;
        self.held = self.keys;
        self.nheld = self.nkeys;
        self.seq_stale = true;
    }

    /// Its sound plays on the step again: it latches as set.
    pub fn enter(&mut self) {
        self.away = false;
    }

    /// The notes the arp is playing from, lowest first (for the screen).
    pub fn held_notes(&self, out: &mut [u8; MAX_HELD]) -> usize {
        let mut n = 0;
        for h in &self.held[..self.nheld] {
            out[n] = h.note;
            n += 1;
        }
        out[..n].sort_unstable();
        n
    }

    /// New settings (a step change, an edit, a Q-Link): they apply from the next note, and the
    /// pattern keeps its place.
    pub fn set(&mut self, s: ArpSettings, emit: &mut impl FnMut(usize, [u8; 3])) {
        let was = self.s;
        self.s = s;
        if was.on && !s.on {
            self.release_all(emit);
            for k in 0..self.nkeys {
                let h = self.keys[k];
                self.through[h.note as usize] |= 1 << h.ch;
                emit(0, [0x90 | h.ch, h.note, h.vel.max(1)]);
            }
        } else if !was.on && s.on {
            self.end_through(emit);
            self.held = self.keys;
            self.nheld = self.nkeys;
            self.fresh = self.nheld > 0;
        }
        if s.on && !self.latched() && (was.latch || was.pedal_latches) {
            self.held = self.keys;
            self.nheld = self.nkeys;
            // The note order was built for the latched chord: build it again for these keys.
            self.seq_stale = true;
        }
        if was.mode != s.mode || was.octaves != s.octaves || was.octave_dir != s.octave_dir {
            self.seq_stale = true;
        }
    }

    /// LATCH (or the setting): off, the arp goes back to the keys actually down.
    pub fn set_latch(&mut self, on: bool) {
        self.s.latch = on;
        if !self.latched() {
            self.held = self.keys;
            self.nheld = self.nkeys;
            self.seq_stale = true;
        }
    }

    /// The sustain pedal. True when the arp took it (it latches), so it must not reach the sound.
    pub fn pedal(&mut self, down: bool) -> bool {
        // The release belongs to whoever got the press: the arp when it took it (even when ARP
        // went off since), else the sound (even when ARP came on since).
        let taken = if down { self.s.on && self.s.pedal_latches } else { self.pedal };
        if !taken {
            return false;
        }
        self.pedal = down;
        if !self.latched() {
            self.held = self.keys;
            self.nheld = self.nkeys;
            self.seq_stale = true;
        }
        true
    }

    /// A key down (already through the layer's zone: its channel, note and velocity).
    pub fn note_on(&mut self, ch: u8, note: u8, vel: u8, emit: &mut impl FnMut(usize, [u8; 3])) {
        if vel == 0 {
            return self.note_off(ch, note, emit);
        }
        let ch = ch & 0x0F;
        let note = note.min(127);
        if !self.s.on {
            self.through[note as usize] |= 1 << ch;
            emit(0, [0x90 | ch, note, vel]);
        }
        let first_key = self.nkeys == 0;
        let h = Held { note, vel, ch };
        if !self.keys[..self.nkeys].iter().any(|k| k.note == note && k.ch == ch) && self.nkeys < MAX_HELD {
            self.keys[self.nkeys] = h;
            self.nkeys += 1;
        }
        if !self.s.on {
            return;
        }
        if self.latched() && first_key {
            // A new chord after all keys were up replaces the latched one.
            self.fresh = true;
            self.nheld = 0;
        } else if self.nheld == 0 {
            self.fresh = true;
        }
        if !self.held[..self.nheld].iter().any(|k| k.note == note && k.ch == ch) && self.nheld < MAX_HELD {
            self.held[self.nheld] = h;
            self.nheld += 1;
        }
        self.seq_stale = true;
    }

    pub fn note_off(&mut self, ch: u8, note: u8, emit: &mut impl FnMut(usize, [u8; 3])) {
        let ch = ch & 0x0F;
        let note = note.min(127);
        if self.through[note as usize] & (1 << ch) != 0 {
            self.through[note as usize] &= !(1 << ch);
            emit(0, [0x80 | ch, note, 0]);
        } else if !self.keys[..self.nkeys].iter().any(|k| k.note == note && k.ch == ch) {
            // A key this arp never saw go down (it was pressed before the slot had an arp, so it
            // sounds straight): its off goes straight to the sound too, or the note would hang.
            emit(0, [0x80 | ch, note, 0]);
        }
        remove(&mut self.keys, &mut self.nkeys, ch, note);
        if self.s.on && !self.latched() {
            remove(&mut self.held, &mut self.nheld, ch, note);
            self.seq_stale = true;
        }
    }

    /// Every note off and nothing held (Panic, the layer goes away).
    pub fn panic(&mut self, emit: &mut impl FnMut(usize, [u8; 3])) {
        self.release_all(emit);
        self.end_through(emit);
        self.nkeys = 0;
        self.nheld = 0;
        self.pedal = false;
        self.fresh = false;
        self.free_on = false;
    }

    fn release_all(&mut self, emit: &mut impl FnMut(usize, [u8; 3])) {
        self.nq = 0;
        for ch in 0..16u8 {
            for n in 0..128 {
                if self.sounding[ch as usize][n] != 0 {
                    emit(0, [0x80 | ch, n as u8, 0]);
                    self.sounding[ch as usize][n] = 0;
                }
            }
        }
    }

    fn end_through(&mut self, emit: &mut impl FnMut(usize, [u8; 3])) {
        for n in 0..128 {
            let m = std::mem::take(&mut self.through[n]);
            for ch in 0..16u8 {
                if m & (1 << ch) != 0 {
                    emit(0, [0x80 | ch, n as u8, 0]);
                }
            }
        }
    }

    /// One block of `frames`: the arp notes due in it, each with its sample offset.
    pub fn render(&mut self, frames: usize, clock: &Clock, emit: &mut impl FnMut(usize, [u8; 3])) {
        let start = self.now;
        let end = start + frames as i64;
        if self.s.on {
            self.steps(frames, clock);
        }
        self.flush(end, start, emit);
        self.now = end;
    }

    fn step_beats(&self) -> f64 {
        self.s.rate.beats()
    }

    /// Where step `n` starts, in beats from the base of its time line, swing included.
    fn step_beat(&self, n: i64, clock: &Clock) -> f64 {
        let len = self.step_beats();
        let sw = ((clock.song_swing + self.s.swing).clamp(50.0, 75.0) - 50.0) as f64 / 50.0;
        n as f64 * len + if n.rem_euclid(2) == 1 { sw * len } else { 0.0 }
    }

    fn steps(&mut self, frames: usize, clock: &Clock) {
        let spb = clock.samples_per_beat();
        let len = self.step_beats();
        let block_beats = frames as f64 / spb;
        let playing = self.nheld > 0;
        let grid = clock.grid;
        if grid.is_some() != self.grid_mode {
            self.grid_mode = grid.is_some();
            self.last_step = None;
        }
        let base = match grid {
            Some(g) => g,
            None => {
                if self.fresh && playing {
                    self.free_beat = 0.0;
                    self.free_on = true;
                    self.last_step = None;
                } else if !playing && self.nq == 0 {
                    self.free_on = false;
                }
                if !self.free_on {
                    return;
                }
                self.free_beat
            }
        };
        let n0 = (base / len).floor() as i64;
        if let Some(l) = self.last_step {
            if l < n0 - 2 || l > n0 + 1 {
                self.last_step = None; // the transport jumped
            }
        }
        // A fresh chord just after a step it missed plays that step now.
        if self.fresh && playing && grid.is_some() {
            let mut n = n0 + 1;
            while self.step_beat(n, clock) > base {
                n -= 1;
            }
            let late = (base - self.step_beat(n, clock)) * spb / clock.sr;
            if late <= CATCH_S && self.last_step.is_none_or(|l| l < n) {
                self.begin_chord(n);
                self.fire(n, 0, spb, clock);
                self.last_step = Some(n);
            } else {
                self.begin_chord(n + 1);
                if self.last_step.is_none_or(|l| l < n) {
                    self.last_step = Some(n);
                }
            }
        } else if self.fresh && playing {
            self.begin_chord(0);
        }
        let mut n = self.last_step.map_or(n0, |l| l + 1);
        loop {
            let b = self.step_beat(n, clock);
            if b >= base + block_beats {
                break;
            }
            if b >= base - 1e-9 || self.last_step.is_some_and(|l| n > l) {
                let off = (((b - base) * spb).round().max(0.0) as usize).min(frames.saturating_sub(1));
                if self.nheld > 0 {
                    self.fire(n, off, spb, clock);
                    self.last_step = Some(n);
                }
            }
            n += 1;
        }
        if grid.is_none() && self.free_on {
            self.free_beat += block_beats;
        }
    }

    fn begin_chord(&mut self, n: i64) {
        self.fresh = false;
        self.cursor = 0;
        self.origin = n;
        self.seq_stale = true;
    }

    /// The lane index step `n` plays.
    fn lane_index(&self, n: i64, clock: &Clock) -> usize {
        let len = self.s.lane_len.max(1) as i64;
        let rel = match self.s.restart {
            Restart::Never if self.grid_mode => n,
            Restart::Bar => {
                let per_bar = (clock.bar_beats / self.step_beats()).round().max(1.0) as i64;
                n.rem_euclid(per_bar)
            }
            _ => n - self.origin,
        };
        rel.rem_euclid(len) as usize
    }

    /// Lane step `i` as the fill knob plays it: (kind, ghost, octave bump).
    fn effective(&self, i: usize) -> (Kind, bool, i8) {
        let st = self.s.lane[i];
        let w = if i == 0 { 5 } else { i.trailing_zeros().min(4) as i32 };
        let f = self.s.fill as f64;
        if f < 0.5 - 1e-6 {
            let level = ((0.5 - f) / 0.5 * 4.0).ceil() as i32;
            if st.kind == Kind::Play && w < level {
                return (Kind::Rest, false, 0);
            }
            return (st.kind, false, 0);
        }
        if f > 0.5 + 1e-6 {
            let level = ((f - 0.5) / 0.5 * 3.0).ceil() as i32;
            let bump = if level >= 3 && w == 0 { 1 } else { 0 };
            return match st.kind {
                Kind::Tie if level >= 1 => (Kind::Play, false, bump),
                Kind::Rest if level >= 2 => (Kind::Play, true, bump),
                k => (k, false, bump),
            };
        }
        (st.kind, false, 0)
    }

    fn fire(&mut self, n: i64, off: usize, spb: f64, clock: &Clock) {
        let i = self.lane_index(n, clock);
        let (kind, ghost, bump) = self.effective(i);
        if kind != Kind::Play {
            return;
        }
        let st = self.s.lane[i];
        // Ties after this step make its last note longer.
        let lane_len = self.s.lane_len.max(1) as usize;
        let mut ties = 0;
        while ties < lane_len - 1 && self.effective((i + 1 + ties) % lane_len).0 == Kind::Tie {
            ties += 1;
        }
        let step = self.step_beats() * spb;
        let r = st.ratchets() as usize;
        let sub = step / r as f64;
        let gate = if st.long { 0.98 } else { self.s.gate as f64 };
        let at0 = self.now + off as i64;
        let mut notes = [(0u8, 0u8, 0u8); MAX_HELD];
        let count = self.pick(st.pick, &mut notes);
        let shift = (st.octave as i32 + bump as i32) * 12;
        for k in 0..r {
            let on_at = at0 + (k as f64 * sub).round() as i64;
            let mut dur = sub * gate;
            if k == r - 1 {
                dur += ties as f64 * step;
            }
            let off_at = on_at + dur.round().max(1.0) as i64;
            for &(note, vel, ch) in &notes[..count] {
                let nn = note as i32 + shift;
                if !(0..=127).contains(&nn) || self.nq + 2 > QUEUE {
                    continue;
                }
                let v = self.velocity(vel, st.accent, ghost);
                self.push(Ev { at: on_at, on: true, ch, note: nn as u8, vel: v, serial: 0 });
                self.push(Ev { at: off_at, on: false, ch, note: nn as u8, vel: 0, serial: 0 });
            }
        }
    }

    fn velocity(&self, played: u8, accent: i8, ghost: bool) -> u8 {
        let base = match self.s.velocity {
            Velocity::AsPlayed => played as i32,
            Velocity::Fixed(v) => v as i32,
        };
        let v = base + accent as i32 * self.s.accent_amount as i32;
        let v = if ghost { v * 2 / 5 } else { v };
        v.clamp(1, 127) as u8
    }

    /// The notes a step plays: (note, velocity, channel), octaves of the mode included.
    fn pick(&mut self, pick: Pick, out: &mut [(u8, u8, u8); MAX_HELD]) -> usize {
        if self.nheld == 0 {
            return 0;
        }
        let mut sorted = [Held::default(); MAX_HELD];
        sorted[..self.nheld].copy_from_slice(&self.held[..self.nheld]);
        sorted[..self.nheld].sort_unstable_by_key(|h| h.note);
        let nheld = self.nheld;
        // Ours (2026-12-10): a note the octave range pushes over 127 is left out (a rest), as
        // `fire` leaves out a note the lane's own octave shift pushes out of 0..=127.
        let up = |note: u8, oct: u8| note.checked_add(12u8.saturating_mul(oct)).filter(|n| *n <= 127);
        let all = |oct: u8, out: &mut [(u8, u8, u8); MAX_HELD]| {
            let mut n = 0;
            for h in &sorted[..nheld] {
                if let Some(note) = up(h.note, oct) {
                    out[n] = (note, h.vel, h.ch);
                    n += 1;
                }
            }
            n
        };
        match pick {
            Pick::Chord => all(0, out),
            Pick::Held(k) => {
                let h = sorted[(k.max(1) as usize - 1) % self.nheld];
                out[0] = (h.note, h.vel, h.ch);
                1
            }
            Pick::Auto => {
                if self.seq_stale {
                    self.build_seq(&sorted);
                }
                match self.s.mode {
                    Mode::Chord => {
                        let oct = self.seq[self.cursor % self.seq_len].1;
                        self.cursor = (self.cursor + 1) % self.seq_len;
                        all(oct, out)
                    }
                    Mode::Random => {
                        let octs = self.octave_order();
                        let mut idx = (self.next_rand() as usize) % self.nheld;
                        if self.nheld > 1 && idx as u8 == self.last_pick {
                            idx = (idx + 1 + (self.next_rand() as usize) % (self.nheld - 1)) % self.nheld;
                        }
                        self.last_pick = idx as u8;
                        let oct = octs.0[(self.next_rand() as usize) % octs.1];
                        let h = sorted[idx];
                        let Some(note) = up(h.note, oct) else { return 0 };
                        out[0] = (note, h.vel, h.ch);
                        1
                    }
                    _ => {
                        let (idx, oct) = self.seq[self.cursor % self.seq_len];
                        self.cursor = (self.cursor + 1) % self.seq_len;
                        let h = if self.s.mode == Mode::AsPlayed { self.held[idx as usize] } else { sorted[idx as usize] };
                        let Some(note) = up(h.note, oct) else { return 0 };
                        out[0] = (note, h.vel, h.ch);
                        1
                    }
                }
            }
        }
    }

    fn octave_order(&self) -> ([u8; 8], usize) {
        let k = self.s.octaves.clamp(1, 4);
        let mut o = [0u8; 8];
        let mut n = 0;
        match self.s.octave_dir {
            OctaveDir::Up => (0..k).for_each(|x| {
                o[n] = x;
                n += 1
            }),
            OctaveDir::Down => (0..k).rev().for_each(|x| {
                o[n] = x;
                n += 1
            }),
            OctaveDir::UpDown => {
                (0..k).for_each(|x| {
                    o[n] = x;
                    n += 1
                });
                (1..k.saturating_sub(1)).rev().for_each(|x| {
                    o[n] = x;
                    n += 1
                });
            }
        }
        (o, n)
    }

    fn build_seq(&mut self, _sorted: &[Held; MAX_HELD]) {
        let h = self.nheld;
        let mut base = [0u8; 2 * MAX_HELD];
        let mut nb = 0;
        let mut put = |i: usize| {
            base[nb] = i as u8;
            nb += 1;
        };
        match self.s.mode {
            Mode::Up | Mode::AsPlayed | Mode::Random | Mode::Chord => (0..h).for_each(&mut put),
            Mode::Down => (0..h).rev().for_each(&mut put),
            Mode::UpDown => {
                (0..h).for_each(&mut put);
                (1..h.saturating_sub(1)).rev().for_each(&mut put);
            }
            Mode::Thumb => {
                if h == 1 {
                    put(0);
                }
                for i in 1..h {
                    put(0);
                    put(i);
                }
            }
        }
        let (octs, no) = self.octave_order();
        self.seq_len = 0;
        if self.s.mode == Mode::Chord {
            for &o in &octs[..no] {
                self.seq[self.seq_len] = (0, o);
                self.seq_len += 1;
            }
        } else if self.s.mode == Mode::Down {
            // Down walks the octaves from the top too.
            for &o in octs[..no].iter().rev() {
                for &i in &base[..nb] {
                    self.seq[self.seq_len] = (i, o);
                    self.seq_len += 1;
                }
            }
        } else {
            for &o in &octs[..no] {
                for &i in &base[..nb] {
                    self.seq[self.seq_len] = (i, o);
                    self.seq_len += 1;
                }
            }
        }
        self.seq_len = self.seq_len.max(1);
        self.seq_stale = false;
    }

    fn next_rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn push(&mut self, e: Ev) {
        if self.nq < QUEUE {
            self.queue[self.nq] = e;
            self.nq += 1;
        }
    }

    /// Sends every queued event before `end`, in time order, offs before ons at one sample.
    fn flush(&mut self, end: i64, start: i64, emit: &mut impl FnMut(usize, [u8; 3])) {
        loop {
            let mut best: Option<usize> = None;
            for i in 0..self.nq {
                let e = self.queue[i];
                if e.at >= end {
                    continue;
                }
                best = match best {
                    Some(b) if (self.queue[b].at, self.queue[b].on) <= (e.at, e.on) => Some(b),
                    _ => Some(i),
                };
            }
            let Some(b) = best else { break };
            let mut e = self.queue[b];
            self.nq -= 1;
            self.queue[b] = self.queue[self.nq];
            let off = (e.at - start).clamp(0, (end - start - 1).max(0)) as usize;
            let ch = (e.ch & 0x0F) as usize;
            let n = e.note as usize;
            if e.on {
                if self.sounding[ch][n] != 0 {
                    emit(off, [0x80 | e.ch, e.note, 0]);
                }
                self.serial = self.serial.wrapping_add(1).max(1);
                self.sounding[ch][n] = self.serial;
                emit(off, [0x90 | e.ch, e.note, e.vel]);
                // Its off is the next queued off for this channel and note without a serial.
                if let Some(j) = (0..self.nq)
                    .filter(|&j| !self.queue[j].on && self.queue[j].ch == e.ch && self.queue[j].note == e.note && self.queue[j].serial == 0)
                    .min_by_key(|&j| self.queue[j].at)
                {
                    self.queue[j].serial = self.serial;
                }
            } else {
                if e.serial == 0 {
                    // An off whose on is still queued later: leave it for that on.
                    e.serial = u32::MAX;
                }
                if self.sounding[ch][n] == e.serial {
                    emit(off, [0x80 | e.ch, e.note, 0]);
                    self.sounding[ch][n] = 0;
                }
            }
        }
    }
}

fn remove(list: &mut [Held; MAX_HELD], n: &mut usize, ch: u8, note: u8) {
    if let Some(i) = list[..*n].iter().position(|k| k.note == note && k.ch == ch) {
        list.copy_within(i + 1..*n, i);
        *n -= 1;
    }
}

/// Every slot's arp (None: the slot plays straight), made once: setting one never allocates.
pub struct Arps {
    arps: Vec<Option<Arp>>,
}

impl Arps {
    pub fn new(slots: usize) -> Arps {
        Arps { arps: (0..slots).map(|_| None).collect() }
    }

    /// Slot `i`'s arp settings (None: none). Going away, its notes end.
    pub fn set(&mut self, i: usize, s: Option<ArpSettings>, emit: &mut impl FnMut(usize, [u8; 3])) {
        let Some(slot) = self.arps.get_mut(i) else { return };
        match (slot.as_mut(), s) {
            (Some(a), Some(s)) => a.set(s, emit),
            (None, Some(s)) => *slot = Some(Arp::new(s)),
            (Some(a), None) => {
                a.panic(emit);
                *slot = None;
            }
            (None, None) => {}
        }
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut Arp> {
        self.arps.get_mut(i)?.as_mut()
    }

    pub fn len(&self) -> usize {
        self.arps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.arps.is_empty()
    }
}
