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
//!
//! Pads keep the song's time (`docs/samples.md`, "Pad board"): the render loop tells the sampler
//! where the song transport is each period (`set_clock`). A pad can wait for the next beat, bar
//! or two bars before it starts or stops; a loop can be locked to a number of beats, played
//! faster or slower to fit them (Repitch) or stretched to fit them by a worker thread (Warp,
//! `crate::warp`); after it played, a pad can start another pad or ask for the next step (MPC
//! OS's follow actions, on the pad); and a pad can send MIDI instead of playing a sample. What
//! the render loop must act on comes out of `events`.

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
    pub(crate) fn frame(&self, i: usize) -> (f32, f32) {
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

/// How a loop keeps the song's tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Sync {
    /// Its own speed.
    #[default]
    Off,
    /// Faster or slower to fit its beats: the pitch moves.
    Repitch,
    /// Stretched to fit its beats (`crate::warp`): the pitch stays. Repitch until the stretched
    /// audio is there.
    Warp,
}

/// What follows a pad that has played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Follow {
    #[default]
    Nothing,
    /// This pad starts.
    Pad(u16),
    /// The song's next step (`Event::NextStep`).
    NextStep,
}

/// A MIDI pad's messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct PadMidi {
    /// The render loop's port.
    pub port: u8,
    /// Sent on a press, in order: up to three messages, each with its length.
    pub on: [[u8; 3]; 3],
    pub lens: [u8; 3],
    pub n: u8,
    /// A toggle pad's second press sends this instead (len 3); `[0; 3]`: none.
    pub alt: [u8; 3],
    /// Sent when the pad is let go (a note off); `[0; 3]`: nothing.
    pub release: [u8; 3],
}

/// How a pad keeps time: everything the brain sets beyond the sound itself. Beats are quarter
/// notes, as the transport counts them.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Timing {
    /// A press lands on the next multiple of this many beats (0: at once).
    pub every: f64,
    /// A loop pressed while it plays starts again (true) or stops (false).
    pub retrigger: bool,
    /// A loop locked to this many beats (0: not locked; it plays at its own speed).
    pub lock: f64,
    pub sync: Sync,
    pub follow: Follow,
    /// The follow action (or the stop) comes this many beats after the start (0: when the
    /// sample ends, or, for a locked loop, after one pass).
    pub after: f64,
    pub midi: Option<PadMidi>,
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
    pub timing: Timing,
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

/// Where the song transport is at the start of this period.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    /// Beats from bar 1.
    pub beat: f64,
    /// Samples a beat lasts.
    pub spb: f64,
    pub bar_beats: f64,
    /// Without it nothing waits: a press plays at once.
    pub running: bool,
    /// A press that waits for a boundary may make bar 1 now instead, when nothing else keeps
    /// the time (a Free song with no parts playing and no timed pad playing).
    pub free: bool,
}

impl Default for Clock {
    fn default() -> Clock {
        Clock { beat: 0.0, spb: 22050.0, bar_beats: 4.0, running: false, free: false }
    }
}

/// What the render loop must do for the sampler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Send this MIDI message (`len` bytes) to `port`, `frame` frames into the period (a pad
    /// that waited for its beat lands inside the period; its MIDI goes out at that frame).
    Midi { port: u8, msg: [u8; 3], len: u8, frame: u32 },
    /// A follow action asks for the song's next step.
    NextStep,
    /// A press made bar 1 `lead` frames from now: restart the transport so that its bar 1 is
    /// there, and tell the sampler (`set_clock`).
    Bar1 { lead: u32 },
}

const EVENTS: usize = 64;
/// Frames ahead a waiting Warp start claims its lane (about 0.5 s).
const PREPARE: u32 = 22050;
/// Tempo following moves the transport at most this far at once (`live::transport::nudge`):
/// that is the song moving onto the drummer, and timed pads simply follow it. A bigger move is
/// a jump (bar 1 again), which they are moved along with.
const NUDGE: f64 = 0.26;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    /// The beat it lands on; NaN: nothing pending.
    at: f64,
    act: Act,
    vel: u8,
}

const NONE: Pending = Pending { at: f64::NAN, act: Act::Start, vel: 0 };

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
    /// Frames of silence before it sounds (a start inside the period).
    delay: u32,
    /// The beat it started on (a locked loop's phase counts from here).
    origin: f64,
    /// Locked to this many beats (0: free).
    lock: f64,
    /// Fades out at this beat (NaN: no).
    stop_at: f64,
    /// Its follow action comes when it ends (an unlocked one-shot or loop end).
    follow_end: bool,
    vel: u8,
    /// Reads stretched audio from this warp lane (`crate::warp`) when it has some.
    warp: Option<u8>,
}

pub struct Sampler {
    kit: Box<Kit>,
    old: Option<Box<Kit>>,
    voices: [Voice; VOICES],
    clock_n: u64,
    /// Where the preview voice is, in frames of its buffer (`preview_pos`).
    preview_at: Option<f64>,
    clock: Clock,
    pending: [Pending; PADS + 1],
    /// Per pad: the beat its follow action (or timed stop) comes, and with what velocity.
    follow_at: [(f64, u8); PADS + 1],
    /// Per MIDI pad: a toggle's second press is next / a note is held.
    midi_on: [bool; PADS + 1],
    /// Per note pad: its note was started by a follow action, so no hand lets it go; it ends
    /// with that pad's own follow action or timed stop, else a beat later (`follow`).
    followed: [bool; PADS + 1],
    events: [Event; EVENTS],
    n_events: usize,
    /// Follow actions that came due inside the last render (an unlocked sample's end): pad and
    /// velocity, started at the next period.
    ended: [(u16, u8); 8],
    n_ended: usize,
    warp: Option<std::sync::Arc<crate::warp::Lanes>>,
    /// Per pad: a warp lane claimed ahead for a start on this beat.
    lane_for: [Option<(u8, f64)>; PADS + 1],
    /// The beat the next period should start on (NaN: none known), to see the transport jump.
    expect: f64,
    /// Follow actions taken at once in a row (MIDI pads following MIDI pads), so a ring of
    /// them cannot send every period forever.
    chain: usize,
}

impl Default for Sampler {
    fn default() -> Self {
        Sampler::new()
    }
}

/// The next multiple of `every` at or after `beat` (a beat exactly on it counts).
fn boundary(beat: f64, every: f64) -> f64 {
    let k = (beat / every - 1e-9).ceil();
    k * every
}

impl Sampler {
    pub fn new() -> Sampler {
        Sampler {
            kit: Box::default(),
            old: None,
            voices: [Voice::default(); VOICES],
            clock_n: 0,
            preview_at: None,
            clock: Clock::default(),
            pending: [NONE; PADS + 1],
            follow_at: [(f64::NAN, 0); PADS + 1],
            midi_on: [false; PADS + 1],
            followed: [false; PADS + 1],
            events: [Event::NextStep; EVENTS],
            n_events: 0,
            ended: [(0, 0); 8],
            n_ended: 0,
            warp: None,
            lane_for: [None; PADS + 1],
            expect: f64::NAN,
            chain: 0,
        }
    }

    pub fn kit(&self) -> &Kit {
        &self.kit
    }

    /// The warp lanes a worker fills (`crate::warp`); without them Warp plays as Repitch.
    pub fn set_warp(&mut self, lanes: std::sync::Arc<crate::warp::Lanes>) {
        self.warp = Some(lanes);
    }

    /// Where the song transport is now; call at the start of every period, before hits.
    pub fn set_clock(&mut self, c: Clock) {
        let spb = if c.spb.is_finite() && c.spb > 1.0 { c.spb } else { 22050.0 };
        let bar = if c.bar_beats.is_finite() && c.bar_beats > 0.0 { c.bar_beats } else { 4.0 };
        let beat = if c.beat.is_finite() { c.beat } else { 0.0 };
        let was_running = self.clock.running;
        self.clock = Clock { beat, spb, bar_beats: bar, ..c };
        if was_running && !c.running {
            self.transport_stopped();
        } else if c.running && was_running && !self.expect.is_nan() && (beat - self.expect).abs() > NUDGE {
            self.transport_jumped(beat - self.expect);
        }
        self.expect = if c.running { beat } else { f64::NAN };
    }

    /// The transport stopped (no song): nothing waits for it any more, and what was to stop on
    /// its bar stops now.
    fn transport_stopped(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.on && !v.stop_at.is_nan()) {
            v.stop_at = f64::NAN;
            v.looping = false;
            Self::fade_out(v, CUT_FRAMES);
        }
        for i in 0..=PADS {
            self.pending[i] = NONE;
            self.follow_at[i] = (f64::NAN, 0);
            self.unclaim(i);
            // A note a follow action started waited for its end on the transport.
            self.end_followed(i);
        }
    }

    /// The note a follow action started on pad `pad`, if it still sounds, ends now.
    fn end_followed(&mut self, pad: usize) {
        if !std::mem::take(&mut self.followed[pad]) || !self.midi_on[pad] {
            return;
        }
        if let Some(m) = self.kit.pads.get(pad).and_then(|p| p.timing.midi).filter(|m| m.release[0] != 0) {
            self.midi_on[pad] = false;
            self.emit(Event::Midi { port: m.port, msg: m.release, len: 3, frame: 0 });
        }
    }

    /// The transport jumped `d` beats (bar 1 again, a nudge of tempo following): a waiting
    /// press lands on its next boundary from here, what follows keeps its distance, a loop
    /// plays on from where it is, and what was to stop on a bar stops on the next one.
    fn transport_jumped(&mut self, d: f64) {
        let (beat, bar) = (self.clock.beat, self.clock.bar_beats);
        for i in 0..=PADS {
            if self.pending[i].at.is_nan() {
                continue;
            }
            let every = self.kit.pads.get(i).map_or(0.0, |p| p.timing.every);
            self.pending[i].at = if every > 0.0 { boundary(beat, every) } else { (self.pending[i].at + d).max(beat) };
            self.unclaim(i);
        }
        for i in 0..PADS {
            if !self.follow_at[i].0.is_nan() {
                self.follow_at[i].0 += d;
            }
            self.unclaim(i);
        }
        for v in self.voices.iter_mut().filter(|v| v.on) {
            v.origin += d;
            if !v.stop_at.is_nan() {
                v.stop_at = boundary(beat, bar).min(v.stop_at + d).max(beat);
            }
            if let (Some(k), Some(w)) = (v.warp, &self.warp) {
                w.shift(k as usize, d);
            }
        }
    }

    /// What happened that the render loop must act on, oldest first.
    pub fn events(&mut self, mut f: impl FnMut(Event)) {
        for e in &self.events[..self.n_events] {
            f(*e);
        }
        self.n_events = 0;
    }

    fn emit(&mut self, e: Event) {
        if self.n_events < EVENTS {
            self.events[self.n_events] = e;
            self.n_events += 1;
        }
    }

    /// Bits of the pads (0..64) playing now, and of those waiting for their boundary.
    pub fn state(&self) -> (u64, u64) {
        let mut playing = 0u64;
        for v in self.voices.iter().filter(|v| v.on && !v.old && (v.pad as usize) < PADS && v.fade == 0) {
            playing |= 1 << v.pad;
        }
        for (i, on) in self.midi_on.iter().enumerate().take(PADS) {
            if *on {
                playing |= 1 << i;
            }
        }
        let mut waiting = 0u64;
        for (i, p) in self.pending.iter().enumerate().take(PADS) {
            if !p.at.is_nan() {
                waiting |= 1 << i;
            }
        }
        for (i, (at, _)) in self.follow_at.iter().enumerate().take(PADS) {
            if !at.is_nan() {
                if let Follow::Pad(t) = self.kit.pads.get(i).map_or(Follow::Nothing, |p| p.timing.follow) {
                    if (t as usize) < PADS {
                        waiting |= 1 << t;
                    }
                }
            }
        }
        (playing, waiting)
    }

    /// Put in a new kit. Voices of the kit it replaces play on from it; if an even older kit was
    /// still playing, those voices stop now and that kit comes back to be dropped off-thread. A
    /// loop the new kit has on the same pad with the same audio plays on into it; another loop
    /// stops at the next bar (at once without the transport).
    pub fn swap(&mut self, new: Box<Kit>) -> Option<Box<Kit>> {
        let mut out = None;
        if self.old.is_some() {
            for v in self.voices.iter_mut().filter(|v| v.on && v.old) {
                v.on = false;
                if let (Some(k), Some(w)) = (v.warp.take(), &self.warp) {
                    w.release(k as usize);
                }
            }
            out = self.old.take();
        }
        let next_bar = if self.clock.running { boundary(self.clock.beat, self.clock.bar_beats) } else { f64::NAN };
        // Pads the new kit has unchanged (the same audio, or the same MIDI, the same way): what
        // plays, waits or follows on them goes on as if nothing happened (a kit is sent again
        // for any edit of another pad, or a device coming or going).
        let mut same = [false; PADS + 1];
        for (i, s) in same.iter_mut().enumerate() {
            *s = match (self.kit.pads.get(i), new.pads.get(i)) {
                (Some(a), Some(b)) => {
                    let audio = match (&a.buf, &b.buf) {
                        (Some(x), Some(y)) => std::sync::Arc::ptr_eq(x, y),
                        (None, None) => a.timing.midi.is_some(),
                        _ => false,
                    };
                    audio && a.mode == b.mode && a.timing == b.timing && a.choke == b.choke
                }
                _ => false,
            };
        }
        let mut kept = [false; PADS + 1];
        for v in self.voices.iter_mut().filter(|v| v.on && !v.old) {
            let i = v.pad as usize;
            let mode = self.kit.pads.get(i).map(|p| p.mode);
            // A loop the new kit has with the same audio and length plays on, even if other
            // settings changed.
            let loop_on = v.looping
                && v.fade == 0
                && match (self.kit.pads.get(i), new.pads.get(i)) {
                    (Some(a), Some(b)) => a.buf.as_ref().zip(b.buf.as_ref()).is_some_and(|(x, y)| std::sync::Arc::ptr_eq(x, y)) && b.mode == Mode::Loop && a.timing.lock == b.timing.lock,
                    _ => false,
                };
            if same.get(i).copied().unwrap_or(false) || loop_on {
                kept[i] = true;
                continue;
            }
            v.old = true;
            v.follow_end = false;
            // A loop or a held pad of the old kit would never get its release/stop hit.
            if v.looping || mode == Some(Mode::Hold) {
                if v.looping && !next_bar.is_nan() && mode != Some(Mode::Hold) {
                    v.stop_at = next_bar;
                } else {
                    v.looping = false;
                    Self::fade_out(v, CUT_FRAMES);
                }
            }
        }
        // On a changed pad: a held MIDI note ends now, and waiting presses and follow actions
        // go (they were for the old pad), but a loop that plays on keeps its own.
        for i in 0..=PADS {
            if same[i] {
                continue;
            }
            if self.midi_on[i] {
                if let Some(m) = self.kit.pads.get(i).and_then(|p| p.timing.midi) {
                    if m.release[0] != 0 {
                        let e = Event::Midi { port: m.port, msg: m.release, len: 3, frame: 0 };
                        if self.n_events < EVENTS {
                            self.events[self.n_events] = e;
                            self.n_events += 1;
                        }
                    }
                }
            }
            self.midi_on[i] = false;
            self.followed[i] = false;
            if !kept[i] {
                self.pending[i] = NONE;
                self.follow_at[i] = (f64::NAN, 0);
            } else if self.pending[i].act == Act::Start {
                self.pending[i] = NONE;
            }
            self.unclaim(i);
        }
        // Follow actions due at the next period stay only for unchanged pads.
        let mut n = 0;
        for k in 0..self.n_ended {
            let (pad, vel) = self.ended[k];
            if same.get(pad as usize).copied().unwrap_or(false) {
                self.ended[n] = (pad, vel);
                n += 1;
            }
        }
        self.n_ended = n;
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
        self.voices.iter().any(|v| v.on && !v.old && v.pad as usize == pad && v.fade == 0 && v.stop_at.is_nan())
    }

    /// Something keeps time on the pads: a locked or timed voice plays, or a press waits.
    fn timed_active(&self) -> bool {
        self.voices.iter().any(|v| v.on && !v.old && v.fade == 0 && (v.lock > 0.0 || self.kit.pads.get(v.pad as usize).is_some_and(|p| p.timing.every > 0.0)))
            || self.pending.iter().any(|p| !p.at.is_nan())
    }

    /// When a press on a pad that waits `every` beats lands: now (None) or a beat, at least
    /// `lead` frames away. A press with nothing else keeping time in a Free song makes bar 1
    /// then.
    fn when(&mut self, every: f64, lead: u32) -> Option<f64> {
        if !self.clock.running || (every <= 0.0 && lead == 0) {
            return None;
        }
        let ahead = lead as f64 / self.clock.spb;
        if every > 0.0 && self.clock.free && !self.timed_active() {
            self.emit(Event::Bar1 { lead });
            // What keeps its own time (a follow action or a stop some beats after a start)
            // stays where it was in time: only the counting starts over.
            let d = -ahead - self.clock.beat;
            for f in self.follow_at.iter_mut().filter(|f| !f.0.is_nan()) {
                f.0 += d;
            }
            for v in self.voices.iter_mut().filter(|v| v.on) {
                v.origin += d;
                if !v.stop_at.is_nan() {
                    v.stop_at += d;
                }
                if let (Some(k), Some(w)) = (v.warp, &self.warp) {
                    w.shift(k as usize, d);
                }
            }
            self.clock.beat = -ahead;
            self.expect = -ahead;
            return (lead > 0).then_some(0.0);
        }
        let earliest = self.clock.beat + ahead;
        let at = if every > 0.0 { boundary(earliest, every) } else { earliest };
        (at - self.clock.beat > 1e-9).then_some(at)
    }

    /// Pad `pad` stretches through a warp lane when it starts.
    fn warps(&self, pad: usize) -> bool {
        self.warp.is_some()
            && self.clock.running
            && self.kit.pads.get(pad).is_some_and(|p| {
                // Past four times its speed a loop plays as Repitch (the worker feeds at most that).
                p.mode == Mode::Loop
                    && p.timing.sync == Sync::Warp
                    && p.timing.lock > 0.0
                    && p.timing.midi.is_none()
                    && p.buf.as_ref().is_some_and(|b| b.frames() > 1 && b.frames() as f64 / (p.timing.lock * self.clock.spb) <= crate::warp::MAX_RATE)
            })
    }

    /// Give back the lane claimed ahead for pad `pad`.
    fn unclaim(&mut self, pad: usize) {
        if let (Some((k, _)), Some(w)) = (self.lane_for.get_mut(pad).and_then(|l| l.take()), &self.warp) {
            w.release(k as usize);
        }
    }

    /// A pad hit (`velocity` 1..=127) or release (0). `pad` 0-based, `PREVIEW` for the preview.
    pub fn hit(&mut self, pad: usize, velocity: u8) {
        if pad > PADS {
            return;
        }
        let Some(p) = self.kit.pads.get(pad) else { return };
        let (mode, t) = (p.mode, p.timing);
        self.chain = 0;
        if velocity == 0 {
            // A note pad let go before its boundary never sounds (or its note would hang).
            let note = t.midi.is_some_and(|m| m.release[0] != 0);
            if (mode == Mode::Hold || note) && !self.pending[pad].at.is_nan() && self.pending[pad].act == Act::Start {
                self.pending[pad] = NONE;
            }
            if mode == Mode::Hold {
                for v in self.voices.iter_mut().filter(|v| v.on && !v.old && v.pad as usize == pad) {
                    Self::fade_out(v, RELEASE_FRAMES);
                }
            }
            if let Some(m) = t.midi {
                if m.release[0] != 0 && self.midi_on[pad] {
                    self.midi_on[pad] = false;
                    self.emit(Event::Midi { port: m.port, msg: m.release, len: 3, frame: 0 });
                }
            }
            return;
        }
        // A second press before it landed takes the first one back.
        if !self.pending[pad].at.is_nan() {
            let was = self.pending[pad].act;
            self.pending[pad] = NONE;
            self.unclaim(pad);
            // A stop asked for twice stops now.
            if was == Act::Stop {
                self.stop_pad(pad, 0);
            }
            return;
        }
        if let Some(m) = t.midi {
            if m.alt[0] != 0 && self.midi_on[pad] {
                // A toggle's second press: at once, as it stops something.
                self.midi_on[pad] = false;
                self.emit(Event::Midi { port: m.port, msg: m.alt, len: 3, frame: 0 });
                return;
            }
        }
        let lead = if self.warps(pad) { crate::warp::LEAD } else { 0 };
        let timed_loop = matches!(mode, Mode::Toggle | Mode::Loop);
        if timed_loop && self.playing(pad) {
            let act = if mode == Mode::Loop && t.retrigger { Act::Restart } else { Act::Stop };
            match self.when(t.every, if act == Act::Restart { lead } else { 0 }) {
                Some(at) => self.pending[pad] = Pending { at, act, vel: velocity },
                None if act == Act::Restart => self.start(pad, velocity, 0, None),
                None => self.stop_pad(pad, 0),
            }
            return;
        }
        match self.when(t.every, lead) {
            Some(at) => self.pending[pad] = Pending { at, act: Act::Start, vel: velocity },
            None => self.start(pad, velocity, 0, None),
        }
    }

    /// Fade out what pad `pad` plays, `delay` frames into the period.
    fn stop_pad(&mut self, pad: usize, delay: u32) {
        let at = self.clock.beat + delay as f64 / self.clock.spb;
        for v in self.voices.iter_mut().filter(|v| v.on && !v.old && v.pad as usize == pad) {
            if delay == 0 {
                Self::fade_out(v, CUT_FRAMES);
            } else {
                v.stop_at = at;
            }
        }
        if pad <= PADS {
            self.follow_at[pad] = (f64::NAN, 0);
            self.end_followed(pad);
        }
    }

    /// Start pad `pad` `delay` frames into the period: its MIDI, or a voice. `at`: the exact beat
    /// it was waiting for (the frame is that beat rounded), so a lane claimed for it fits.
    fn start(&mut self, pad: usize, velocity: u8, delay: u32, at: Option<f64>) {
        if pad > PADS {
            return;
        }
        let Some(p) = self.kit.pads.get(pad) else { return };
        let (mode, choke, t) = (p.mode, p.choke, p.timing);
        let origin = at.unwrap_or(self.clock.beat + delay as f64 / self.clock.spb);
        if pad < PADS {
            let after = if t.after > 0.0 {
                t.after
            } else if t.follow != Follow::Nothing && t.lock > 0.0 && mode == Mode::Loop {
                t.lock
            } else {
                0.0
            };
            self.follow_at[pad] = if after > 0.0 && self.clock.running { (origin + after, velocity) } else { (f64::NAN, 0) };
        }
        if let Some(m) = t.midi {
            self.followed[pad] = false;
            for k in 0..(m.n as usize).min(3) {
                let mut msg = m.on[k];
                // A note pad's note plays at the velocity the pad is hit with.
                if m.release[0] != 0 && msg[0] & 0xF0 == 0x90 {
                    msg[2] = velocity.clamp(1, 127);
                }
                self.emit(Event::Midi { port: m.port, msg, len: m.lens[k], frame: delay });
            }
            self.midi_on[pad] = m.alt[0] != 0 || m.release[0] != 0;
            // A MIDI pad with a follow action on its end follows at once.
            if t.after <= 0.0 && t.follow != Follow::Nothing && pad < PADS && self.n_ended < self.ended.len() {
                self.ended[self.n_ended] = (pad as u16, velocity);
                self.n_ended += 1;
            }
            return;
        }
        let Some(buf) = p.buf.as_ref().filter(|b| b.frames() > 0) else { return };
        let frames = buf.frames();
        let (gain, speed, pan) = (p.gain, p.speed, p.pan);
        for v in self.voices.iter_mut().filter(|v| v.on && !v.old) {
            let same = v.pad as usize == pad;
            let choked = choke != 0 && v.pad as usize != pad && self.kit.pads.get(v.pad as usize).is_some_and(|q| q.choke == choke);
            if same || choked {
                if delay == 0 {
                    Self::fade_out(v, CUT_FRAMES);
                } else {
                    v.stop_at = origin;
                }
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
        let lock = if mode == Mode::Loop && t.sync != Sync::Off && t.lock.is_finite() && t.lock > 0.0 { t.lock } else { 0.0 };
        let speed = if lock > 0.0 {
            frames as f64 / (lock * self.clock.spb)
        } else if speed.is_finite() && speed > 0.0 {
            speed as f64
        } else {
            1.0
        };
        let warp = if lock > 0.0 && t.sync == Sync::Warp && self.clock.running {
            let pre = self.lane_for[pad].take();
            let w = self.warp.as_ref();
            match (pre, w) {
                (Some((k, _)), Some(w)) if w.is_for(k as usize, buf, lock, origin) => Some(k),
                (pre, Some(w)) => {
                    if let Some((k, _)) = pre {
                        w.release(k as usize);
                    }
                    w.claim(buf, lock, origin)
                }
                _ => None,
            }
        } else {
            None
        };
        // The voice it takes over gives back its lane.
        if let (Some(k), Some(w)) = (self.voices[slot].warp, &self.warp) {
            if self.voices[slot].on {
                w.release(k as usize);
            }
        }
        self.clock_n += 1;
        self.voices[slot] = Voice {
            on: true,
            old: false,
            pad: pad as u16,
            pos: 0.0,
            speed,
            gl: g * (1.0 - pan.max(0.0)),
            gr: g * (1.0 + pan.min(0.0)),
            fade: 0,
            fade_len: 0,
            looping: mode == Mode::Loop,
            age: self.clock_n,
            delay,
            origin,
            lock,
            stop_at: f64::NAN,
            follow_end: t.follow != Follow::Nothing && t.after <= 0.0 && lock <= 0.0 && pad < PADS,
            vel: velocity,
            warp,
        };
    }

    /// The follow action of pad `pad` (velocity `vel`), `delay` frames into the period.
    fn follow(&mut self, pad: usize, vel: u8, delay: u32, at: Option<f64>) {
        let Some(t) = self.kit.pads.get(pad).map(|p| p.timing) else { return };
        // A loop or a sample still playing stops where what follows starts.
        self.stop_pad(pad, delay);
        match t.follow {
            Follow::Nothing => {}
            Follow::NextStep => self.emit(Event::NextStep),
            Follow::Pad(to) => {
                let to = to as usize;
                if to < PADS {
                    self.pending[to] = NONE;
                    self.start(to, vel.max(1), delay, at);
                    self.followed_note(to, delay, at);
                }
            }
        }
    }

    /// Pad `pad` was just started by a follow action: a note it holds has no hand to let it go,
    /// so it ends with the pad's own follow action or timed stop (`stop_pad`). Ours: without
    /// one, a beat after it started (at the next period without the transport).
    fn followed_note(&mut self, pad: usize, delay: u32, at: Option<f64>) {
        let Some(t) = self.kit.pads.get(pad).map(|p| p.timing) else { return };
        if !t.midi.is_some_and(|m| m.release[0] != 0) || !self.midi_on[pad] {
            return;
        }
        self.followed[pad] = true;
        let own_end = t.follow != Follow::Nothing || !self.follow_at[pad].0.is_nan();
        if own_end {
            return;
        }
        if self.clock.running {
            let origin = at.unwrap_or(self.clock.beat + delay as f64 / self.clock.spb);
            self.follow_at[pad] = (origin + 1.0, 0);
        } else if self.n_ended < self.ended.len() {
            self.ended[self.n_ended] = (pad as u16, 0);
            self.n_ended += 1;
        } else {
            self.end_followed(pad);
        }
    }

    /// Stop every voice quickly (panic, leaving a screen); waiting presses and follow actions
    /// are dropped and held MIDI notes end.
    pub fn stop_all(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.on) {
            Self::fade_out(v, CUT_FRAMES);
            v.follow_end = false;
        }
        for i in 0..=PADS {
            if self.midi_on[i] {
                if let Some(m) = self.kit.pads.get(i).and_then(|p| p.timing.midi) {
                    if m.release[0] != 0 {
                        self.emit(Event::Midi { port: m.port, msg: m.release, len: 3, frame: 0 });
                    }
                }
            }
            self.midi_on[i] = false;
            self.followed[i] = false;
            self.pending[i] = NONE;
            self.follow_at[i] = (f64::NAN, 0);
            self.unclaim(i);
        }
        self.n_ended = 0;
    }

    /// The preview voice's position in frames, if it plays.
    pub fn preview_pos(&self) -> Option<u64> {
        self.preview_at.map(|p| p as u64)
    }

    /// Presses and follow actions that land inside this period of `n` frames, each at its
    /// frame.
    fn land(&mut self, n: usize) {
        // Follow actions of samples that ended last period: at the start of this one.
        let ended = self.n_ended;
        self.n_ended = 0;
        if ended == 0 {
            self.chain = 0;
        }
        for k in 0..ended {
            let (pad, vel) = self.ended[k];
            self.chain += 1;
            if self.chain > PADS {
                continue; // a ring of pads following at once: it rests until the next press
            }
            self.follow(pad as usize, vel, 0, None);
        }
        if !self.clock.running {
            return;
        }
        let (beat, spb) = (self.clock.beat, self.clock.spb);
        if self.warp.is_some() {
            self.prepare(beat + (n as u32 + PREPARE) as f64 / spb);
        }
        // The frame in this period a beat lands on, if it does (rounded, so a beat a hair
        // before the next period lands there, on its frame).
        let off = |at: f64| -> Option<u32> {
            let f = ((at - beat) * spb).round();
            (!at.is_nan() && f < n as f64).then_some(f.max(0.0) as u32)
        };
        for pad in 0..PADS {
            let (at, vel) = self.follow_at[pad];
            if let Some(d) = off(at) {
                self.follow_at[pad] = (f64::NAN, 0);
                self.follow(pad, vel, d, Some(at));
            }
        }
        for pad in 0..=PADS {
            let p = self.pending[pad];
            let Some(d) = off(p.at) else { continue };
            self.pending[pad] = NONE;
            match p.act {
                Act::Start | Act::Restart => self.start(pad, p.vel, d, Some(p.at)),
                Act::Stop => self.stop_pad(pad, d),
            }
        }
    }

    /// Warp lanes for the starts that land before beat `until` (presses waiting for their beat,
    /// follow actions), so their stretched audio is ready when they sound; lanes claimed for a
    /// start that is no longer coming are given back.
    fn prepare(&mut self, until: f64) {
        let mut want: [f64; PADS] = [f64::NAN; PADS];
        for pad in 0..PADS {
            let p = self.pending[pad];
            if !p.at.is_nan() && p.act != Act::Stop {
                want[pad] = p.at;
            }
        }
        for pad in 0..PADS {
            let (at, _) = self.follow_at[pad];
            if at.is_nan() {
                continue;
            }
            if let Some(Follow::Pad(to)) = self.kit.pads.get(pad).map(|p| p.timing.follow) {
                if (to as usize) < PADS {
                    want[to as usize] = at;
                }
            }
        }
        for pad in 0..PADS {
            let at = want[pad];
            match self.lane_for[pad] {
                Some((_, o)) if !at.is_nan() && (o - at).abs() < 1e-6 => {}
                Some(_) => self.unclaim(pad),
                None => {}
            }
            if !at.is_nan() && at < until && self.lane_for[pad].is_none() && self.warps(pad) {
                let p = &self.kit.pads[pad];
                if let (Some(buf), Some(w)) = (p.buf.as_ref(), self.warp.as_ref()) {
                    if let Some(k) = w.claim(buf, p.timing.lock, at) {
                        self.lane_for[pad] = Some((k, at));
                    }
                }
            }
        }
    }

    /// Add this period's sound to `out` and the kit's sends to `send` (reverb, delay), all
    /// multiplied by `master`.
    pub fn render(&mut self, out: (&mut [f32], &mut [f32]), send: [(&mut [f32], &mut [f32]); 2], master: f32) {
        let (ol, or) = out;
        let [(r0l, r0r), (r1l, r1r)] = send;
        let n = ol.len().min(or.len()).min(r0l.len()).min(r0r.len()).min(r1l.len()).min(r1r.len());
        self.land(n);
        let kit_now = (self.kit.gain, self.kit.sends);
        let kit_old = self.old.as_ref().map_or(kit_now, |k| (k.gain, k.sends));
        let (beat, spb, running) = (self.clock.beat, self.clock.spb, self.clock.running);
        self.expect = if running { beat + n as f64 / spb } else { f64::NAN };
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
            // A locked loop's place comes from the transport each period, so it never drifts
            // from the song, the arp or the parts, and follows every change of tempo.
            if v.lock > 0.0 && running && v.delay == 0 {
                let phase = ((beat - v.origin).rem_euclid(v.lock) / v.lock).clamp(0.0, 1.0);
                v.pos = phase * span;
                v.speed = span / (v.lock * spb);
            }
            let stop_off = if v.stop_at.is_nan() {
                usize::MAX
            } else {
                ((v.stop_at - beat) * spb).round().max(0.0) as usize
            };
            // Stretched audio for this voice, when its lane has this period's.
            let mut lane = match (v.warp, &self.warp) {
                (Some(k), Some(w)) if (v.delay as usize) < n => w.read(k as usize, v.delay as usize, n - v.delay as usize),
                _ => None,
            };
            let mut ended = false;
            for f in 0..n {
                if v.delay > 0 {
                    v.delay -= 1;
                    continue;
                }
                if f == stop_off {
                    v.looping = false;
                    v.stop_at = f64::NAN;
                    Self::fade_out(&mut v, CUT_FRAMES);
                }
                if !v.pos.is_finite() || v.pos < 0.0 {
                    v.on = false;
                    break;
                }
                if v.pos >= span {
                    if v.looping {
                        v.pos = v.pos.rem_euclid(span);
                        if v.follow_end {
                            v.follow_end = false;
                            ended = true;
                        }
                    } else {
                        v.on = false;
                        ended = v.follow_end;
                        break;
                    }
                }
                let (mut sl, mut sr) = match lane.as_mut().and_then(|l| l.next()) {
                    Some(s) => s,
                    None => {
                        let i = (v.pos as usize).min(len - 2);
                        let t = (v.pos - i as f64).clamp(0.0, 1.0) as f32;
                        let (a0, a1) = buf.frame(i);
                        let (b0, b1) = buf.frame(i + 1);
                        (a0 + (b0 - a0) * t, a1 + (b1 - a1) * t)
                    }
                };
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
            if !v.on {
                if let (Some(k), Some(w)) = (v.warp.take(), &self.warp) {
                    w.release(k as usize);
                }
            }
            if ended && !v.old && self.n_ended < self.ended.len() {
                v.follow_end = false;
                self.ended[self.n_ended] = (v.pad, v.vel);
                self.n_ended += 1;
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
            k.pads[*i] = Pad { buf: Some(std::sync::Arc::new(Buf::from_planar(&[data.clone()]))), gain: 1.0, speed: 1.0, pan: 0.0, mode: *mode, choke: *choke, timing: Timing::default() };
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
            timing: Timing::default(),
        };
        // Non-finite speed falls back to 1.0.
        k.pads[1] = Pad {
            buf: Some(std::sync::Arc::new(Buf::from_planar(&[vec![0.5; 100]]))),
            gain: 1.0,
            speed: f32::INFINITY,
            pan: f32::NAN,
            mode: Mode::OneShot,
            choke: 0,
            timing: Timing::default(),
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

    // ---- keeping the song's time

    /// A transport for tests: `spb` samples a beat, 4/4, running from `beat`.
    struct T {
        beat: f64,
        spb: f64,
        free: bool,
    }

    impl T {
        fn new(beat: f64, spb: f64) -> T {
            T { beat, spb, free: false }
        }
        fn clock(&self) -> Clock {
            Clock { beat: self.beat, spb: self.spb, bar_beats: 4.0, running: true, free: self.free }
        }
        /// Periods of `block` frames for `n` frames: the left channel.
        fn play(&mut self, s: &mut Sampler, n: usize, block: usize) -> Vec<f32> {
            let mut out = Vec::new();
            let mut done = 0;
            while done < n {
                let b = block.min(n - done);
                s.set_clock(self.clock());
                out.extend(run(s, b).0);
                self.beat += b as f64 / self.spb;
                done += b;
            }
            out
        }
    }

    fn timed(mode: Mode, len: usize, timing: Timing) -> Pad {
        Pad { buf: Some(std::sync::Arc::new(Buf::from_planar(&[vec![0.5; len]]))), gain: 1.0, speed: 1.0, pan: 0.0, mode, choke: 0, timing }
    }

    fn kit_of(pads: Vec<(usize, Pad)>) -> Box<Kit> {
        let mut k = Kit::default();
        for (i, p) in pads {
            k.pads[i] = p;
        }
        Box::new(k)
    }

    fn first_sound(l: &[f32]) -> Option<usize> {
        l.iter().position(|x| x.abs() > 1e-6)
    }

    fn last_sound(l: &[f32]) -> Option<usize> {
        l.iter().rposition(|x| x.abs() > 1e-6)
    }

    #[test]
    fn a_press_waits_for_the_next_bar_to_the_frame() {
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, timed(Mode::OneShot, 10_000, Timing { every: 4.0, ..Default::default() }))]));
        let mut t = T::new(0.5, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        let l = t.play(&mut s, 600, 64);
        assert_eq!(first_sound(&l), Some(350), "bar 2 is 3.5 beats of 100 frames away");
        assert_eq!(s.state().0 & 1, 1);
    }

    #[test]
    fn a_press_on_the_boundary_plays_at_once() {
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, timed(Mode::OneShot, 10_000, Timing { every: 1.0, ..Default::default() }))]));
        let mut t = T::new(8.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        assert_eq!(first_sound(&t.play(&mut s, 64, 64)), Some(0));
    }

    #[test]
    fn in_a_free_song_the_first_timed_press_makes_bar_1() {
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 1000, Timing { every: 4.0, ..Default::default() })), (1, timed(Mode::Loop, 1000, Timing { every: 4.0, ..Default::default() }))]));
        let mut t = T::new(2.7, 100.0);
        t.free = true;
        s.set_clock(t.clock());
        s.hit(0, 127);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert_eq!(ev, vec![Event::Bar1 { lead: 0 }]);
        t.beat = 0.0; // the render loop restarted the transport
        assert_eq!(first_sound(&t.play(&mut s, 64, 64)), Some(0));
        // The second loop now waits for bar 2: something keeps time.
        s.set_clock(t.clock());
        s.hit(1, 127);
        s.events(|e| ev.push(e));
        assert_eq!(ev.len(), 1, "no second bar 1");
        assert_eq!(s.state().1 & 2, 2, "pad 2 waits");
    }

    #[test]
    fn a_toggle_stops_on_its_boundary_and_twice_stops_now() {
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 1000, Timing { every: 4.0, ..Default::default() }))]));
        let mut t = T::new(4.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        t.play(&mut s, 100, 64);
        s.set_clock(t.clock());
        s.hit(0, 127); // at beat 5: stops at beat 8
        let l = t.play(&mut s, 400, 64);
        let end = last_sound(&l).unwrap();
        assert!((300..300 + CUT_FRAMES as usize + 2).contains(&end), "faded at bar 3: {end}");
        // Again, and a double press stops at once.
        s.set_clock(t.clock());
        s.hit(0, 127);
        let l = t.play(&mut s, 64, 64);
        assert!(first_sound(&l).is_some() || s.state().1 & 1 == 1);
        let l = t.play(&mut s, 400, 64);
        assert!(l[399].abs() > 0.0, "playing");
        s.set_clock(t.clock());
        s.hit(0, 127);
        s.hit(0, 127);
        let l = t.play(&mut s, 200, 64);
        assert!(last_sound(&l).unwrap() < CUT_FRAMES as usize + 2, "stopped at once");
    }

    #[test]
    fn a_locked_loop_fits_its_beats_and_follows_the_tempo() {
        let mut s = Sampler::new();
        // 401 frames locked to 4 beats: at 100 frames a beat it plays at speed 1.
        let mut ramp = Pad { buf: Some(std::sync::Arc::new(Buf::from_planar(&[(0..401).map(|i| i as f32 / 1000.0).collect()]))), ..timed(Mode::Loop, 1, Timing { every: 4.0, lock: 4.0, sync: Sync::Repitch, ..Default::default() }) };
        ramp.gain = 1.0;
        s.swap(kit_of(vec![(0, ramp)]));
        let mut t = T::new(0.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        let l = t.play(&mut s, 200, 50);
        assert!((l[100] - 0.1).abs() < 0.002, "{}", l[100]);
        // Twice the tempo: half the samples a beat; the loop keeps its place in the bar.
        t.spb = 50.0;
        let l = t.play(&mut s, 50, 50);
        // Beat 2.0 is 2/4 through the loop: frame 200.
        assert!((l[0] - 0.2).abs() < 0.002, "{}", l[0]);
        assert!((l[25] - 0.25).abs() < 0.003, "twice as fast: {}", l[25]);
    }

    #[test]
    fn follow_to_next_after_bars_hands_over_on_the_beat() {
        let mut s = Sampler::new();
        let a = timed(Mode::Loop, 1000, Timing { every: 4.0, after: 4.0, follow: Follow::Pad(1), ..Default::default() });
        let mut b = timed(Mode::Loop, 1000, Timing { every: 4.0, ..Default::default() });
        b.gain = 0.5;
        s.swap(kit_of(vec![(0, a), (1, b)]));
        let mut t = T::new(0.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        let l = t.play(&mut s, 600, 64);
        assert!((l[399] - 0.5).abs() < 1e-3, "pad 1 at full: {}", l[399]);
        assert!((l[400 + CUT_FRAMES as usize + 5] - 0.25).abs() < 1e-3, "pad 2 alone after the hand-over: {}", l[400 + CUT_FRAMES as usize + 5]);
        assert_eq!(s.state().0 & 3, 2);
    }

    #[test]
    fn a_one_shot_that_ends_starts_the_next_and_next_step_is_asked() {
        let mut s = Sampler::new();
        let a = timed(Mode::OneShot, 100, Timing { follow: Follow::Pad(1), ..Default::default() });
        let b = timed(Mode::OneShot, 100, Timing { follow: Follow::NextStep, ..Default::default() });
        s.swap(kit_of(vec![(0, a), (1, b)]));
        let mut t = T::new(0.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        let l = t.play(&mut s, 320, 64);
        assert!(l[150].abs() > 0.0, "pad 2 plays after pad 1's end");
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert_eq!(ev, vec![Event::NextStep]);
    }

    #[test]
    fn midi_pads_send_on_their_boundary_and_toggle_and_release() {
        let mut s = Sampler::new();
        let pc = PadMidi { port: 1, on: [[0xB1, 0, 2], [0xC1, 5, 0], [0; 3]], lens: [3, 2, 0], n: 2, ..Default::default() };
        let cc = PadMidi { port: 2, on: [[0xB0, 64, 127], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, alt: [0xB0, 64, 0], ..Default::default() };
        let note = PadMidi { port: 2, on: [[0x90, 60, 100], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, release: [0x80, 60, 0], ..Default::default() };
        let m = |midi: PadMidi, every: f64| Pad { timing: Timing { every, midi: Some(midi), ..Default::default() }, ..Pad::default() };
        s.swap(kit_of(vec![(0, m(pc, 4.0)), (1, m(cc, 0.0)), (2, m(note, 0.0))]));
        let mut t = T::new(1.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert!(ev.is_empty(), "waits for the bar");
        t.play(&mut s, 400, 64);
        s.events(|e| ev.push(e));
        // The bar (beat 4, 300 frames on) lands 44 frames into the period of 256..320: the
        // MIDI carries that frame, so it goes out there and not at the period's start.
        assert_eq!(ev, vec![Event::Midi { port: 1, msg: [0xB1, 0, 2], len: 3, frame: 44 }, Event::Midi { port: 1, msg: [0xC1, 5, 0], len: 2, frame: 44 }]);
        ev.clear();
        s.hit(1, 127);
        s.hit(1, 0);
        s.hit(1, 127);
        s.hit(2, 100);
        s.hit(2, 0);
        s.events(|e| ev.push(e));
        assert_eq!(
            ev,
            vec![
                Event::Midi { port: 2, msg: [0xB0, 64, 127], len: 3, frame: 0 },
                Event::Midi { port: 2, msg: [0xB0, 64, 0], len: 3, frame: 0 },
                Event::Midi { port: 2, msg: [0x90, 60, 100], len: 3, frame: 0 },
                Event::Midi { port: 2, msg: [0x80, 60, 0], len: 3, frame: 0 },
            ]
        );
    }

    #[test]
    fn a_held_midi_note_ends_on_panic() {
        let mut s = Sampler::new();
        let note = PadMidi { port: 3, on: [[0x90, 60, 100], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, release: [0x80, 60, 0], ..Default::default() };
        s.swap(kit_of(vec![(0, Pad { timing: Timing { midi: Some(note), ..Default::default() }, ..Pad::default() })]));
        s.hit(0, 127);
        s.stop_all();
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert_eq!(ev.last(), Some(&Event::Midi { port: 3, msg: [0x80, 60, 0], len: 3, frame: 0 }));
    }

    #[test]
    fn a_loop_on_the_same_pad_plays_on_into_the_next_kit_and_others_stop_at_the_bar() {
        let buf = std::sync::Arc::new(Buf::from_planar(&[vec![0.5; 1000]]));
        let lp = |b: &std::sync::Arc<Buf>| Pad { buf: Some(b.clone()), gain: 1.0, speed: 1.0, mode: Mode::Loop, ..Pad::default() };
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, lp(&buf)), (1, timed(Mode::Loop, 1000, Timing::default()))]));
        let mut t = T::new(0.5, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        s.hit(1, 127);
        t.play(&mut s, 64, 64);
        s.set_clock(t.clock());
        s.swap(kit_of(vec![(0, lp(&buf))]));
        // Bar 2 is 286 frames on (beat 1.14 to 4).
        let l = t.play(&mut s, 500, 64);
        assert!((l[280] - 1.0).abs() < 1e-3, "both until the bar: {}", l[280]);
        assert!((l[286 + CUT_FRAMES as usize + 4] - 0.5).abs() < 1e-3, "pad 1 alone after it: {}", l[286 + CUT_FRAMES as usize + 4]);
        assert_eq!(s.state().0 & 1, 1, "pad 1 belongs to the new kit");
    }

    #[test]
    fn a_warp_loop_reads_its_lane_and_gives_it_back() {
        use crate::warp::{Lanes, LEAD};
        let lanes = std::sync::Arc::new(Lanes::new());
        let mut s = Sampler::new();
        s.set_warp(lanes.clone());
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 1000, Timing { every: 0.0, lock: 4.0, sync: Sync::Warp, ..Default::default() }))]));
        let mut t = T::new(3.0, 100.0);
        let mut frame = 0u64;
        let mut out = Vec::new();
        for p in 0..40 {
            s.set_clock(t.clock());
            lanes.tick(frame, t.beat, t.spb, true);
            if p == 0 {
                s.hit(0, 127);
            }
            // A worker that "stretches" to a level of 0.3.
            for k in 0..crate::warp::LANES {
                if let Some(_job) = lanes.job(k) {
                    if lanes.head(k) == 0 {
                        lanes.restart(k, frame);
                    }
                    let room = lanes.room(k);
                    lanes.push(k, &vec![(0.3, 0.3); room]);
                }
            }
            out.extend(run(&mut s, 64).0);
            t.beat += 64.0 / t.spb;
            frame += 64;
        }
        let start = first_sound(&out).unwrap();
        assert!(start >= LEAD as usize && start < LEAD as usize + 64, "waits its lead: {start}");
        assert!((out[start + 10] - 0.3).abs() < 1e-3, "plays the lane: {}", out[start + 10]);
        s.stop_all();
        run(&mut s, 256);
        for k in 0..crate::warp::LANES {
            lanes.job(k);
        }
        assert!(lanes.claim(&std::sync::Arc::new(Buf::default()), 1.0, 0.0).is_some());
        let free = (0..crate::warp::LANES).filter(|&k| lanes.job(k).is_none()).count();
        assert_eq!(free, crate::warp::LANES - 1, "every lane but the new claim is free again");
    }

    // ---- found in review (2026-12-13)

    #[test]
    fn a_warp_loop_waiting_for_its_bar_takes_the_lane_made_ready_for_it() {
        use crate::warp::Lanes;
        let lanes = std::sync::Arc::new(Lanes::new());
        let mut s = Sampler::new();
        s.set_warp(lanes.clone());
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 1000, Timing { every: 4.0, lock: 4.0, sync: Sync::Warp, ..Default::default() }))]));
        // 2.9 beats in at 1037 samples a beat: bar 2 lands a fraction of a frame off the grid.
        let mut t = T::new(2.9, 1037.3);
        let mut frame = 0u64;
        let mut claims = std::collections::HashSet::new();
        for p in 0..40 {
            s.set_clock(t.clock());
            lanes.tick(frame, t.beat, t.spb, true);
            if p == 0 {
                s.hit(0, 127);
            }
            for k in 0..crate::warp::LANES {
                if lanes.job(k).is_some() {
                    claims.insert(k);
                }
            }
            run(&mut s, 64);
            t.beat += 64.0 / t.spb;
            frame += 64;
        }
        assert_eq!(claims.len(), 1, "one lane, claimed ahead and played: {claims:?}");
        assert!(s.voices.iter().any(|v| v.on && v.warp.is_some()), "the loop reads its lane");
    }

    #[test]
    fn bar_1_again_brings_a_waiting_press_along() {
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 400, Timing { every: 4.0, ..Default::default() }))]));
        let mut t = T::new(41.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127); // waits for beat 44
        t.play(&mut s, 64, 64);
        t.beat = 0.0; // PLAY START: bar 1 now
        let out = t.play(&mut s, 256, 64);
        assert_eq!(first_sound(&out), Some(0), "lands on the new bar 1");
    }

    #[test]
    fn a_loop_of_the_last_song_stops_on_the_new_songs_first_bar() {
        let mut s = Sampler::new();
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 400, Timing::default()))]));
        let mut t = T::new(67.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        t.play(&mut s, 64, 64);
        // The next song: another kit (the loop goes to its next bar, beat 68), then bar 1 again.
        s.swap(kit_of(vec![(0, timed(Mode::Loop, 300, Timing::default()))]));
        t.beat = 0.0;
        let out = t.play(&mut s, 640, 64);
        assert!(last_sound(&out).unwrap_or(0) < 200, "the old loop stops at once, not 17 bars on");
    }

    #[test]
    fn sending_the_same_kit_again_keeps_what_waits_and_what_is_on() {
        let mut s = Sampler::new();
        let cc = PadMidi { port: 2, on: [[0xB0, 64, 127], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, alt: [0xB0, 64, 0], ..Default::default() };
        // The brain keeps each slice's buffer, so a kit sent again holds the same audio.
        let lp = timed(Mode::Loop, 400, Timing { every: 4.0, ..Default::default() });
        let kit = || kit_of(vec![(0, lp.clone()), (1, Pad { timing: Timing { midi: Some(cc), ..Default::default() }, ..Pad::default() })]);
        s.swap(kit());
        let mut t = T::new(1.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127); // waits for beat 4
        s.hit(1, 127); // CC on
        s.swap(kit());
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert_eq!(ev, vec![Event::Midi { port: 2, msg: [0xB0, 64, 127], len: 3, frame: 0 }], "no off sent by the resend");
        let out = t.play(&mut s, 400, 64);
        assert_eq!(first_sound(&out), Some(300), "the press still lands on its bar");
        s.hit(1, 127);
        s.events(|e| ev.push(e));
        assert_eq!(ev.last(), Some(&Event::Midi { port: 2, msg: [0xB0, 64, 0], len: 3, frame: 0 }), "the next press is still the off");
    }

    #[test]
    fn a_note_pad_let_go_before_its_bar_never_sounds() {
        let mut s = Sampler::new();
        let note = PadMidi { port: 3, on: [[0x90, 60, 100], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, release: [0x80, 60, 0], ..Default::default() };
        s.swap(kit_of(vec![(0, Pad { mode: Mode::OneShot, timing: Timing { every: 4.0, midi: Some(note), ..Default::default() }, ..Pad::default() })]));
        let mut t = T::new(1.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        s.hit(0, 0);
        t.play(&mut s, 400, 64);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert!(ev.is_empty(), "nothing sent: {ev:?}");
    }

    #[test]
    fn a_ring_of_midi_pads_following_at_once_rests() {
        let mut s = Sampler::new();
        let pc = PadMidi { port: 1, on: [[0xC0, 1, 0], [0; 3], [0; 3]], lens: [2, 0, 0], n: 1, ..Default::default() };
        let m = |to: u16| Pad { timing: Timing { midi: Some(pc), follow: Follow::Pad(to), ..Default::default() }, ..Pad::default() };
        s.swap(kit_of(vec![(0, m(1)), (1, m(0))]));
        let mut t = T::new(0.0, 100.0);
        s.set_clock(t.clock());
        s.hit(0, 127);
        t.play(&mut s, 64 * 400, 64);
        let mut n = 0;
        s.events(|_| n += 1);
        assert!(n <= PADS + 2, "stops sending: {n}");
    }

    #[test]
    fn a_note_pad_a_follow_action_starts_never_hangs() {
        let note = PadMidi { port: 3, on: [[0x90, 60, 100], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, release: [0x80, 60, 0], ..Default::default() };
        for running in [true, false] {
            let mut s = Sampler::new();
            let lead = timed(Mode::OneShot, 50, Timing { follow: Follow::Pad(1), ..Default::default() });
            s.swap(kit_of(vec![(0, lead), (1, Pad { mode: Mode::Hold, timing: Timing { midi: Some(note), ..Default::default() }, ..Pad::default() })]));
            let mut t = T::new(0.0, 100.0);
            let mut ev = Vec::new();
            if running {
                s.set_clock(t.clock());
                s.hit(0, 127);
                t.play(&mut s, 64 * 20, 64);
            } else {
                s.hit(0, 127);
                for _ in 0..20 {
                    run(&mut s, 64);
                }
            }
            s.events(|e| ev.push(e));
            assert_eq!(ev.first(), Some(&Event::Midi { port: 3, msg: [0x90, 60, 127], len: 3, frame: 0 }), "running {running}");
            assert_eq!(ev.last(), Some(&Event::Midi { port: 3, msg: [0x80, 60, 0], len: 3, frame: 0 }), "the note ends (running {running}): {ev:?}");
            assert_eq!(s.state().0 & 2, 0);
        }
    }

    #[test]
    fn bar_1_made_by_a_press_keeps_a_follow_action_in_its_time() {
        let pc = |port: u8| PadMidi { port, on: [[0xC0, 1, 0], [0; 3], [0; 3]], lens: [2, 0, 0], n: 1, ..Default::default() };
        let mut s = Sampler::new();
        let first = timed(Mode::OneShot, 100_000, Timing { after: 4.0, follow: Follow::Pad(2), ..Default::default() });
        let bar = Pad { timing: Timing { every: 4.0, midi: Some(pc(1)), ..Default::default() }, ..Pad::default() };
        let then = Pad { timing: Timing { midi: Some(pc(9)), ..Default::default() }, ..Pad::default() };
        s.swap(kit_of(vec![(0, first), (1, bar), (2, then)]));
        let mut t = T::new(10.0, 100.0);
        t.free = true;
        s.set_clock(t.clock());
        s.hit(0, 127);
        t.play(&mut s, 30, 30);
        s.set_clock(t.clock());
        s.hit(1, 127);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert!(ev.contains(&Event::Bar1 { lead: 0 }), "{ev:?}");
        t.beat = 0.0; // the render loop restarts the transport there
        t.play(&mut s, 300, 50);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert!(!ev.iter().any(|e| matches!(e, Event::Midi { port: 9, .. })), "not yet: {ev:?}");
        t.play(&mut s, 200, 50);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert!(ev.iter().any(|e| matches!(e, Event::Midi { port: 9, .. })), "4 beats after its start: {ev:?}");
    }

    #[test]
    fn a_note_pad_plays_at_the_velocity_it_is_hit_with() {
        let mut s = Sampler::new();
        let note = PadMidi { port: 3, on: [[0x91, 60, 100], [0; 3], [0; 3]], lens: [3, 0, 0], n: 1, release: [0x81, 60, 0], ..Default::default() };
        s.swap(kit_of(vec![(0, Pad { mode: Mode::Hold, timing: Timing { midi: Some(note), ..Default::default() }, ..Pad::default() })]));
        s.hit(0, 37);
        let mut ev = Vec::new();
        s.events(|e| ev.push(e));
        assert_eq!(ev, vec![Event::Midi { port: 3, msg: [0x91, 60, 37], len: 3, frame: 0 }]);
    }

    #[test]
    fn pads_past_the_kit_are_ignored() {
        let mut s = Sampler::new();
        s.hit(PADS + 5, 127);
        s.hit(usize::MAX, 0);
    }
}
