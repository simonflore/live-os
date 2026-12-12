// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sequencer's part player on the render thread: plays a song's parts (`rig::parts`) into
//! their layers' slots, each note at its sample, on the song transport (`crate::transport`).
//!
//! Ours (2026-12-10, docs/sequencer.md): a change to a part (a step's cue, a mute, PLAY) lands
//! on the part's launch boundary, the next bar by default. Every note a part starts it also ends
//! itself, so a stop, a mute, a step change or a new song never leaves a note hanging. The
//! transport stopping (no song) ends them too. Allocation-free once its data is in: the song's
//! parts arrive boxed from the brain, and the box they replace goes back to be freed.

use rig::parts::{Launch, Parts, MAX_PARTS, PPQN};

/// A slot that is no slot: the part has no layer in this step and stays silent.
pub const NO_SLOT: u8 = 255;
/// Notes one part holds at once at most; more are not started.
const HELD: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pend {
    Start(u16),
    Stop,
}

#[derive(Debug, Clone, Copy, Default)]
struct Held {
    slot: u8,
    key: u8,
    /// The beat it ends.
    off: f64,
}

#[derive(Debug, Clone, Copy)]
struct PartState {
    clip: Option<u16>,
    /// The beat where the clip's tick 0 was.
    origin: f64,
    pending: Option<(f64, Pend)>,
    muted: bool,
    mute_at: Option<(f64, bool)>,
    held: [Held; HELD],
    n: usize,
}

impl Default for PartState {
    fn default() -> PartState {
        PartState { clip: None, origin: 0.0, pending: None, muted: false, mute_at: None, held: [Held::default(); HELD], n: 0 }
    }
}

/// Where a part is, for the screen (`Player::report`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Report {
    /// The clip it plays (None: stopped).
    pub clip: Option<u16>,
    pub muted: bool,
    /// A change waits for its boundary.
    pub queued: bool,
    /// How far into its clip, 0..=1000.
    pub permille: u16,
}

impl Report {
    /// Packed for an atomic: clip + 1 in bits 0-15, flags in 16-17, position in 20-31.
    pub fn pack(self) -> u32 {
        let c = self.clip.map_or(0, |c| (c as u32 + 1).min(0xFFFF));
        c | (self.muted as u32) << 16 | (self.queued as u32) << 17 | (self.permille.min(1000) as u32) << 20
    }

    pub fn unpack(v: u32) -> Report {
        let c = v & 0xFFFF;
        Report { clip: (c > 0).then(|| (c - 1) as u16), muted: v & 1 << 16 != 0, queued: v & 1 << 17 != 0, permille: (v >> 20) as u16 }
    }
}

pub struct Player {
    data: Option<Box<Parts>>,
    st: [PartState; MAX_PARTS],
    slots: [u8; MAX_PARTS],
    transpose: i8,
    /// The parts run (PLAY / PLAY START) until STOP.
    playing: bool,
    stop_at: Option<f64>,
    /// FILL is on (pad 13 held), and the beat it turns on or off at.
    fill: bool,
    fill_at: Option<(f64, bool)>,
    /// Per part, a bit per clip (the first 64) that has fill notes.
    fill_clips: [u64; MAX_PARTS],
    /// Vamp (NEXT SEQ held): the next bar line where every part goes back one bar, and the bar.
    vamp: Option<f64>,
    vamp_bar: f64,
}

impl Default for Player {
    fn default() -> Player {
        Player { data: None, st: [PartState::default(); MAX_PARTS], slots: [NO_SLOT; MAX_PARTS], transpose: 0, playing: false, stop_at: None, fill: false, fill_at: None, fill_clips: [0; MAX_PARTS], vamp: None, vamp_bar: 4.0 }
    }
}

/// The time `the` boundary of `every` beats at or after `beat` lands; never before bar 1 (a cue
/// in the count-in lands on the downbeat).
fn boundary(beat: f64, every: f64) -> f64 {
    let at = if every <= 0.0 { beat } else { (beat / every - 1e-9).ceil() * every };
    if beat < 0.0 { at.max(0.0) } else { at }
}

impl Player {
    pub fn new() -> Player {
        Player::default()
    }

    /// The song's parts; the old ones come back to be freed off this thread. What plays keeps
    /// playing when the clip it plays is still there.
    pub fn set_data(&mut self, data: Option<Box<Parts>>, transpose: i8) -> Option<Box<Parts>> {
        self.transpose = transpose;
        let old = std::mem::replace(&mut self.data, data);
        for (p, s) in self.st.iter_mut().enumerate() {
            let clips = self.data.as_ref().and_then(|d| d.list.get(p)).map_or(0, |pt| pt.clips.len());
            if s.clip.is_some_and(|c| c as usize >= clips) {
                s.clip = None;
            }
            if let Some((_, Pend::Start(c))) = s.pending {
                if c as usize >= clips {
                    s.pending = None;
                }
            }
            if self.data.is_none() {
                s.muted = false;
            }
        }
        if self.data.is_none() {
            self.playing = false;
        }
        for (p, bits) in self.fill_clips.iter_mut().enumerate() {
            *bits = self.data.as_ref().and_then(|d| d.list.get(p)).map_or(0, |pt| pt.clips.iter().take(64).enumerate().filter(|(_, c)| c.has_fill()).fold(0, |b, (i, _)| b | 1 << i));
        }
        old
    }

    /// FILL on (held) or off, from the next beat.
    pub fn set_fill(&mut self, on: bool, beat: f64) {
        if !self.playing {
            self.fill = on;
            self.fill_at = None;
        } else {
            self.fill_at = Some((boundary(beat, 1.0), on));
        }
    }

    /// Vamp on (held): from the next bar line, the bar just played plays again, bar after bar,
    /// until it is let go; then the parts go on from where they were. Off: no more repeats.
    pub fn set_vamp(&mut self, on: bool, beat: f64, bar_beats: f64) {
        self.vamp_bar = bar_beats.max(0.25);
        self.vamp = (on && self.playing).then(|| boundary(beat, self.vamp_bar));
    }

    pub fn vamping(&self) -> bool {
        self.vamp.is_some()
    }

    pub fn filling(&self) -> bool {
        self.fill || self.fill_at.is_some_and(|(_, on)| on)
    }

    /// Each part's slot in this step (`NO_SLOT`: none).
    pub fn set_slots(&mut self, slots: [u8; MAX_PARTS]) {
        self.slots = slots;
    }

    /// Mutes or unmutes part `p` at its boundary; `now`, at once (a step's or the file's state).
    pub fn set_mute(&mut self, p: usize, mute: bool, beat: f64, bar_beats: f64, now: bool) {
        let every = self.launch(p).every(bar_beats);
        let Some(s) = self.st.get_mut(p) else { return };
        if now || !self.playing {
            s.muted = mute;
            s.mute_at = None;
        } else {
            s.mute_at = Some((boundary(beat, every), mute));
        }
    }

    fn launch(&self, p: usize) -> Launch {
        self.data.as_ref().and_then(|d| d.list.get(p)).map_or(Launch::Bar, |pt| pt.launch)
    }

    /// The parts start: each with its clip (`rig::parts::Cue::code`: >= 0 a clip, else silent)
    /// from beat `at` (0: bar 1, after a count-in).
    pub fn play(&mut self, clips: [i16; MAX_PARTS], at: f64) {
        self.playing = true;
        self.stop_at = None;
        for (s, &c) in self.st.iter_mut().zip(&clips) {
            s.mute_at = None;
            s.pending = Some((at, if c >= 0 { Pend::Start(c as u16) } else { Pend::Stop }));
        }
    }

    /// A step's cues (`Cue::code`), each at its part's boundary.
    pub fn cue(&mut self, cues: [i16; MAX_PARTS], beat: f64, bar_beats: f64) {
        if !self.playing {
            return;
        }
        for (p, &c) in cues.iter().enumerate() {
            let every = self.launch(p).every(bar_beats);
            let s = &mut self.st[p];
            match c {
                -1 => {}
                c if c >= 0 => s.pending = Some((boundary(beat, every), Pend::Start(c as u16))),
                _ => s.pending = Some((boundary(beat, every), Pend::Stop)),
            }
        }
    }

    /// STOP: at the next bar, or `now`.
    pub fn stop(&mut self, now: bool, beat: f64, bar_beats: f64) {
        if now {
            self.playing = false;
            self.stop_at = None;
            self.vamp = None;
            self.fill = false;
            self.fill_at = None;
            for s in &mut self.st {
                s.clip = None;
                s.pending = None;
                s.mute_at = None;
            }
        } else if self.playing {
            self.stop_at = Some(boundary(beat, bar_beats));
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Ends every held note at once (`out(slot, offset, msg)`); the parts carry on.
    pub fn release_all(&mut self, out: &mut dyn FnMut(u8, usize, [u8; 3])) {
        for s in &mut self.st {
            for h in &s.held[..s.n] {
                out(h.slot, 0, [0x80, h.key, 0]);
            }
            s.n = 0;
        }
    }

    /// Panic: everything stops, held notes are forgotten (the render loop silences the slots).
    pub fn panic(&mut self) {
        self.stop(true, 0.0, 4.0);
        for s in &mut self.st {
            s.n = 0;
        }
    }

    /// One block of `frames` from beat `beat` (the transport's), `spb` samples a beat:
    /// `out(slot, sample offset, message)` for each note on and off.
    pub fn render(&mut self, frames: usize, beat: f64, spb: f64, running: bool, out: &mut dyn FnMut(u8, usize, [u8; 3])) {
        let at_off = |b: f64| (((b - beat) * spb).round().max(0.0) as usize).min(frames.saturating_sub(1));
        if !running {
            self.release_all(out);
            return;
        }
        let end = beat + frames as f64 / spb;
        // Notes that end in this block.
        for s in &mut self.st {
            let mut i = 0;
            while i < s.n {
                if s.held[i].off < end {
                    let h = s.held[i];
                    out(h.slot, at_off(h.off), [0x80, h.key, 0]);
                    s.n -= 1;
                    s.held[i] = s.held[s.n];
                } else {
                    i += 1;
                }
            }
        }
        if !self.playing {
            return;
        }
        let stop_at = self.stop_at.filter(|&t| t < end);
        let fill_at = self.fill_at.filter(|&(t, _)| t < end);
        let (vamp, vbar) = (self.vamp, self.vamp_bar);
        let Some(data) = self.data.as_deref() else { return };
        for p in 0..MAX_PARTS.min(data.list.len()) {
            let slot = self.slots[p];
            let fill_clips = self.fill_clips[p];
            let s = &mut self.st[p];
            let mut from = beat;
            let mut fill = self.fill;
            let mut fill_next = fill_at;
            let mut vamp_next = vamp;
            // The changes in this block, in time order: a cue, a mute, the fill, a vamp's bar
            // line, the global stop.
            loop {
                let next = [s.pending.map(|(t, _)| t), s.mute_at.map(|(t, _)| t), stop_at, fill_next.map(|(t, _)| t), vamp_next].into_iter().flatten().filter(|&t| t < end).fold(f64::INFINITY, f64::min);
                let until = next.min(end);
                let fill_here = fill && s.clip.is_some_and(|c| c < 64 && fill_clips & 1 << c != 0);
                play_window(data, p, s, slot, self.transpose, fill_here, from, until, beat, spb, frames, out);
                if !next.is_finite() {
                    break;
                }
                from = next.max(beat);
                let landed = s.pending.is_some_and(|(t, _)| t <= next);
                if landed {
                    // A new clip (or the same one again) starts clean: what the old one held ends here.
                    for h in &s.held[..s.n] {
                        out(h.slot, at_off(next), [0x80, h.key, 0]);
                    }
                    s.n = 0;
                    match s.pending.take().map(|(_, k)| k) {
                        Some(Pend::Start(c)) => {
                            s.clip = Some(c);
                            s.origin = next;
                        }
                        Some(Pend::Stop) => s.clip = None,
                        None => {}
                    }
                }
                if s.mute_at.is_some_and(|(t, _)| t <= next) {
                    s.muted = s.mute_at.take().is_some_and(|(_, m)| m);
                }
                if let Some((_, on)) = fill_next.filter(|&(t, _)| t <= next) {
                    fill = on;
                    fill_next = None;
                }
                if vamp_next.is_some_and(|t| t <= next) {
                    // Back one bar: the bar just played comes again.
                    if s.clip.is_some() && !landed {
                        s.origin += vbar;
                    }
                    vamp_next = Some(next + vbar);
                }
                if stop_at.is_some_and(|t| t <= next) {
                    s.clip = None;
                    s.pending = None;
                }
                if s.clip.is_none() || s.muted {
                    // What it held ends where it stopped.
                    for h in &s.held[..s.n] {
                        out(h.slot, at_off(next), [0x80, h.key, 0]);
                    }
                    s.n = 0;
                }
                if stop_at.is_some_and(|t| t <= next) {
                    break;
                }
            }
        }
        if let Some((_, on)) = fill_at {
            self.fill = on;
            self.fill_at = None;
        }
        if let Some(mut t) = self.vamp {
            while t < end {
                t += vbar;
            }
            self.vamp = Some(t);
        }
        if stop_at.is_some() {
            self.playing = false;
            self.stop_at = None;
            self.vamp = None;
        }
    }

    /// Part `p` for the screen, at beat `beat`.
    pub fn report(&self, p: usize, beat: f64) -> Report {
        let s = &self.st[p];
        let len = s.clip.and_then(|c| self.data.as_ref()?.list.get(p)?.clips.get(c as usize)).map_or(0.0, |c| c.len as f64 / PPQN as f64);
        let permille = if len > 0.0 && beat >= s.origin { (((beat - s.origin) % len) / len * 1000.0) as u16 } else { 0 };
        Report { clip: s.clip.filter(|_| self.playing), muted: s.muted, queued: s.pending.is_some() || s.mute_at.is_some() || (self.stop_at.is_some() && s.clip.is_some()), permille }
    }
}

/// Starts the notes of part `p` whose start falls in beats [a, b) of the block that began at
/// `beat`.
#[allow(clippy::too_many_arguments)]
fn play_window(data: &Parts, p: usize, s: &mut PartState, slot: u8, transpose: i8, fill: bool, a: f64, b: f64, beat: f64, spb: f64, frames: usize, out: &mut dyn FnMut(u8, usize, [u8; 3])) {
    let (Some(c), false) = (s.clip, s.muted) else { return };
    if slot == NO_SLOT || b <= a {
        return;
    }
    let Some(clip) = data.list.get(p).and_then(|pt| pt.clips.get(c as usize)) else { return };
    if clip.len == 0 || clip.notes.is_empty() {
        return;
    }
    let per = PPQN as f64;
    let len = clip.len as f64 / per;
    let (ra, rb) = ((a - s.origin).max(0.0), b - s.origin);
    if rb <= ra {
        return;
    }
    let mut k = (ra / len).floor();
    while k * len < rb {
        let base = s.origin + k * len;
        // The first note at or after the window inside this pass.
        let lo_t = ((ra - k * len).max(0.0) * per).floor() as u32;
        let first = clip.notes.partition_point(|n| n.t < lo_t);
        for n in &clip.notes[first..] {
            let nb = base + n.t as f64 / per;
            if n.t as f64 / per >= len || nb >= b {
                break;
            }
            if nb < a || s.n >= HELD || n.fill != fill {
                continue;
            }
            let key = (n.key as i16 + transpose as i16).clamp(0, 127) as u8;
            let off = (((nb - beat) * spb).round().max(0.0) as usize).min(frames.saturating_sub(1));
            // The same key again while it still sounds: end it first, so one off never ends both.
            if let Some(i) = s.held[..s.n].iter().position(|h| h.key == key && h.slot == slot) {
                out(slot, off, [0x80, key, 0]);
                s.n -= 1;
                s.held[i] = s.held[s.n];
            }
            out(slot, off, [0x90, key, n.vel.max(1)]);
            s.held[s.n] = Held { slot, key, off: nb + (n.len.max(1) as f64 / per) };
            s.n += 1;
        }
        k += 1.0;
    }
}

/// Song parts on their way to the render loop: the `Box` as an address, so it can ride in
/// `ToRender`.
pub fn to_addr(p: Box<Parts>) -> usize {
    Box::into_raw(p) as usize
}

/// Take back parts sent with `to_addr`.
///
/// # Safety
/// `addr` must come from `to_addr` and be taken back exactly once.
pub unsafe fn from_addr(addr: usize) -> Box<Parts> {
    Box::from_raw(addr as *mut Parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::parts::{Clip, Note, Part};

    const SPB: f64 = 24000.0; // 120 BPM at 48 kHz
    const BLOCK: usize = 256;

    fn one_part(notes: Vec<Note>, len_beats: u32) -> Box<Parts> {
        Box::new(Parts { list: vec![Part { name: "Bass".into(), target: "Bass".into(), clips: vec![Clip { name: "A".into(), len: len_beats * PPQN, notes }], ..Default::default() }], ..Default::default() })
    }

    /// Runs `beats` of blocks from `start`, collecting (absolute sample, slot, message).
    fn run(pl: &mut Player, start: f64, beats: f64) -> Vec<(u64, u8, [u8; 3])> {
        let mut got = Vec::new();
        let blocks = (beats * SPB / BLOCK as f64).ceil() as u64;
        for i in 0..blocks {
            let beat = start + (i * BLOCK as u64) as f64 / SPB;
            pl.render(BLOCK, beat, SPB, true, &mut |slot, off, m| got.push((i * BLOCK as u64 + off as u64, slot, m)));
        }
        got
    }

    fn q(beat: f64) -> u32 {
        (beat * PPQN as f64) as u32
    }

    #[test]
    fn notes_play_at_their_sample_and_end_themselves() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(0.5), key: 40, vel: 100, fill: false }, Note { t: q(1.0), len: q(0.5), key: 43, vel: 90, fill: false }], 4)), 0);
        pl.set_slots([3, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT]);
        pl.play([0, -1, -1, -1, -1, -1, -1, -1], 0.0);
        let got = run(&mut pl, 0.0, 2.0);
        assert_eq!(got, vec![(0, 3, [0x90, 40, 100]), (12000, 3, [0x80, 40, 0]), (24000, 3, [0x90, 43, 90]), (36000, 3, [0x80, 43, 0])]);
    }

    #[test]
    fn a_clip_loops() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(0.25), key: 36, vel: 100, fill: false }], 1)), 0);
        pl.set_slots([0; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        let ons: Vec<u64> = run(&mut pl, 0.0, 3.0).into_iter().filter(|e| e.2[0] == 0x90 && e.0 < 72000).map(|e| e.0).collect();
        assert_eq!(ons, vec![0, 24000, 48000]);
    }

    #[test]
    fn nothing_plays_in_the_count_in_and_it_starts_on_the_downbeat() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(0.25), key: 36, vel: 100, fill: false }], 4)), 0);
        pl.set_slots([0; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        let got = run(&mut pl, -4.0, 5.0);
        assert_eq!(got[0], (4 * 24000, 0, [0x90, 36, 100]));
    }

    #[test]
    fn a_step_change_lands_on_the_next_bar_and_ends_held_notes_there() {
        let mut pl = Player::new();
        let mut parts = one_part(vec![Note { t: 0, len: q(8.0), key: 40, vel: 100, fill: false }], 4);
        parts.list[0].clips.push(Clip { name: "B".into(), len: 4 * PPQN, notes: vec![Note { t: 0, len: q(1.0), key: 45, vel: 100, fill: false }] });
        pl.set_data(Some(parts), 0);
        pl.set_slots([1; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        run(&mut pl, 0.0, 1.5);
        pl.cue([1, -1, -1, -1, -1, -1, -1, -1], 1.5, 4.0);
        assert!(pl.report(0, 1.5).queued);
        let got = run(&mut pl, 1.5, 3.0);
        // At bar 2 (beat 4 = 96000 samples, 60000 after beat 1.5): the long note ends, B starts.
        let bar2 = 60000;
        assert!(got.contains(&(bar2, 1, [0x80, 40, 0])), "{got:?}");
        assert!(got.contains(&(bar2, 1, [0x90, 45, 100])), "{got:?}");
    }

    #[test]
    fn stop_waits_for_the_bar_and_leaves_nothing_hanging() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(16.0), key: 40, vel: 100, fill: false }], 4)), 0);
        pl.set_slots([2; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        run(&mut pl, 0.0, 1.0);
        pl.stop(false, 1.0, 4.0);
        assert!(pl.playing());
        let got = run(&mut pl, 1.0, 4.0);
        assert_eq!(got, vec![(72000, 2, [0x80, 40, 0])], "off at beat 4");
        assert!(!pl.playing());
    }

    #[test]
    fn a_mute_ends_held_notes_and_starts_none_until_unmuted() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(16.0), key: 40, vel: 100, fill: false }], 4)), 0);
        pl.set_slots([0; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        run(&mut pl, 0.0, 0.5);
        pl.set_mute(0, true, 0.5, 4.0, false);
        let got = run(&mut pl, 0.5, 6.0);
        assert_eq!(got, vec![(84000, 0, [0x80, 40, 0])], "ended at the bar, nothing new: {got:?}");
        assert!(pl.report(0, 6.5).muted);
    }

    #[test]
    fn a_part_without_a_layer_is_silent_and_the_transport_stopping_ends_notes() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(4.0), key: 40, vel: 100, fill: false }], 4)), 2);
        pl.play([0; MAX_PARTS], 0.0);
        assert!(run(&mut pl, 0.0, 1.0).is_empty(), "no slot, no notes");
        pl.set_slots([5; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 4.0);
        let got = run(&mut pl, 3.9, 0.2);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].2, [0x90, 42, 100], "the song's transpose");
        let mut offs = Vec::new();
        pl.render(BLOCK, 4.2, SPB, false, &mut |s, _, m| offs.push((s, m)));
        assert_eq!(offs, vec![(5, [0x80, 42, 0])]);
    }

    #[test]
    fn a_key_struck_again_ends_its_last_note_first() {
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![Note { t: 0, len: q(3.0), key: 40, vel: 100, fill: false }], 1)), 0);
        pl.set_slots([0; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        let got: Vec<_> = run(&mut pl, 0.0, 1.5).into_iter().map(|e| (e.0, e.2[0])).collect();
        assert_eq!(got, vec![(0, 0x90), (24000, 0x80), (24000, 0x90)]);
    }

    #[test]
    fn reports_pack_and_unpack() {
        let r = Report { clip: Some(3), muted: true, queued: false, permille: 999 };
        assert_eq!(Report::unpack(r.pack()), r);
        assert_eq!(Report::unpack(0), Report::default());
    }

    #[test]
    fn parts_survive_the_trip() {
        let back = unsafe { from_addr(to_addr(one_part(Vec::new(), 4))) };
        assert_eq!(back.list[0].name, "Bass");
    }

    #[test]
    fn a_vamp_plays_the_bar_again_until_let_go_then_goes_on() {
        // Two bars: bar 1 key 40 on each beat, bar 2 key 50.
        let mut notes = Vec::new();
        for b in 0..4 {
            notes.push(Note { t: q(b as f64), len: q(0.5), key: 40, vel: 100, fill: false });
            notes.push(Note { t: q(4.0 + b as f64), len: q(0.5), key: 50, vel: 100, fill: false });
        }
        notes.sort_by_key(|n| n.t);
        let mut pl = Player::new();
        pl.set_data(Some(one_part(notes, 8)), 0);
        pl.set_slots([0; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        run(&mut pl, 0.0, 2.0);
        pl.set_vamp(true, 2.0, 4.0);
        assert!(pl.vamping());
        // From beat 4 on, bar 1 again and again.
        let keys: Vec<u8> = run(&mut pl, 2.0, 8.0).into_iter().filter(|e| e.2[0] == 0x90).map(|e| e.2[1]).collect();
        assert!(keys.len() >= 8 && keys.iter().all(|&k| k == 40), "{keys:?}");
        pl.set_vamp(false, 10.0, 4.0);
        // Let go mid-bar: that bar ends, then bar 2 of the clip comes.
        let keys: Vec<u8> = run(&mut pl, 10.0, 6.0).into_iter().filter(|e| e.2[0] == 0x90 && e.0 < 144000).map(|e| e.2[1]).collect();
        assert_eq!(keys, vec![40, 40, 50, 50, 50, 50]);
    }

    #[test]
    fn fill_plays_a_clips_fill_notes_from_the_next_beat_and_other_parts_carry_on() {
        let notes = vec![Note { t: 0, len: q(0.25), key: 36, vel: 100, fill: false }, Note { t: 0, len: q(0.25), key: 38, vel: 100, fill: true }];
        let mut parts = one_part(notes, 1);
        parts.list.push(Part { name: "Bass".into(), clips: vec![Clip { name: "A".into(), len: PPQN, notes: vec![Note { t: 0, len: q(0.25), key: 28, vel: 100, fill: false }] }], ..Default::default() });
        let mut pl = Player::new();
        pl.set_data(Some(parts), 0);
        pl.set_slots([0, 1, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT, NO_SLOT]);
        pl.play([0; MAX_PARTS], 0.0);
        run(&mut pl, 0.0, 1.5);
        pl.set_fill(true, 1.5);
        let on = |v: Vec<(u64, u8, [u8; 3])>| v.into_iter().filter(|e| e.2[0] == 0x90).map(|e| (e.1, e.2[1])).collect::<Vec<_>>();
        assert_eq!(on(run(&mut pl, 1.5, 1.0)), vec![(0, 38), (1, 28)], "the drums' fill on beat 3, the bass as it was");
        pl.set_fill(false, 2.5);
        assert_eq!(on(run(&mut pl, 2.5, 1.0)), vec![(0, 36), (1, 28)]);
    }

    #[test]
    fn float_ulp_rounding_on_integer_tick_boundary_does_not_skip_note() {
        // With PPQN = 960, `(31.0 / 960.0) * 960.0 == 31.000000000000004` in IEEE-754 f64:
        // `.ceil()` turned `lo_t` into 32 and skipped the note at tick 31 even though `nb == a`.
        let t = 31u32;
        let a = t as f64 / PPQN as f64;
        assert!((a * PPQN as f64).ceil() as u32 > t, "precondition: ceil would skip tick {t}");
        let note = Note { t, len: 48, key: 60, vel: 100, fill: false };
        let mut pl = Player::new();
        pl.set_data(Some(one_part(vec![note], 4)), 0);
        pl.set_slots([0; MAX_PARTS]);
        pl.play([0; MAX_PARTS], 0.0);
        let mut got = Vec::new();
        pl.render(BLOCK, a, SPB, true, &mut |slot, off, m| got.push((slot, off, m)));
        let ons: Vec<u8> = got.into_iter().filter(|e| e.2[0] == 0x90).map(|e| e.2[1]).collect();
        assert_eq!(ons, vec![60], "note on tick {t} must not be skipped by float ULP rounding");
    }
}
