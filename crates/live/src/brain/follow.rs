// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Following the drummer's tempo, per step (`sounds::StepTempo`): from the line in
//! (`crate::beat`) or from MIDI clock coming in (`sounds::TempoSource`). The tempo followed is
//! the song's tempo for everything that has one: the transport (arps, parts), MIDI clock out and
//! the plugins' delays. Ours (2026-12-11, design "tempo volgen, akkoordherkenning en
//! toonladder-slot").

use super::*;
use crate::beat::{Follower, State};
use sounds::{StepTempo, TempoSource};

/// Sound takes this long from the line in to the speakers, both ways together: the beat the
/// transport should be on is this much past the one heard. Ours, to tune on the unit (two
/// periods out, one in).
const ROUND_TRIP_S: f64 = 0.008;
/// lived's sample rate (`main.rs`).
const SAMPLE_RATE: u32 = 44_100;
/// The phase moves at most this many beats a nudge, a nudge at most every `NUDGE_EVERY`.
const NUDGE_MAX: f64 = 0.02;
const NUDGE_EVERY: Duration = Duration::from_millis(100);
/// Closer than this to the drummer's beat, the transport is left alone.
const NUDGE_NEAR: f64 = 0.01;

pub(super) struct Following {
    follower: Box<Follower>,
    /// The step the mode was read for (song id, step), and its mode.
    at: Option<(String, usize)>,
    pub(super) mode: StepTempo,
    /// The tempo followed now, for that song.
    pub(super) bpm: Option<(String, f64)>,
    pub(super) state: State,
    nudged: Option<Instant>,
    /// Decimated line-in frames taken so far (`push`), to know where the transport stood.
    taken: u64,
    /// Consecutive ticks where `taken != inp.count` (resyncs after a jump or dropped frames).
    lag_ticks: u8,
}

impl Default for Following {
    fn default() -> Following {
        Following { follower: Box::new(Follower::new(SAMPLE_RATE)), at: None, mode: StepTempo::Song, bpm: None, state: State::Searching, nudged: None, taken: 0, lag_ticks: 0 }
    }
}

/// What lived hands the brain each tick for following.
#[derive(Debug, Default)]
pub struct FollowInput<'a> {
    /// The line in, decimated (`crate::beat::DECIMATE`), left and right in turn.
    pub line: &'a [f32],
    /// Decimated frames the render loop has left so far, and the transport's beat at the
    /// newest of them (None stopped).
    pub count: u64,
    pub beat: Option<f64>,
    /// The tempo of MIDI clock coming in, while it comes.
    pub clock: Option<f64>,
}

impl Brain {
    /// Syncs the brain's decimated frame counter with the engine's (on brain restart or after a
    /// caught panic), so beat nudging does not stay stuck thinking frames are still in flight.
    pub fn sync_follow(&mut self, count: u64) {
        self.following.taken = count;
        self.following.lag_ticks = 0;
    }

    /// The song's tempo now: followed, else tapped, else the song's own, else 120.
    pub(super) fn song_bpm(&self) -> f64 {
        self.followed_bpm().or_else(|| self.tapped_bpm()).or(self.song().and_then(|s| s.tempo)).filter(|t| (20.0..=300.0).contains(t)).unwrap_or(120.0)
    }

    /// The drummer's tempo, while the step follows and something was heard.
    pub(super) fn followed_bpm(&self) -> Option<f64> {
        let g = &self.song()?.song_id;
        (self.following.mode != StepTempo::Song).then_some(())?;
        self.following.bpm.as_ref().filter(|(s, _)| s == g).map(|&(_, b)| b)
    }

    /// The current step's tempo setting.
    pub(super) fn step_tempo(&self) -> StepTempo {
        let Some(song) = self.song() else { return StepTempo::Song };
        self.loaded.get(&song.song_id).map_or(StepTempo::Song, |l| l.sounds.tempo_at(&Self::sequence(song), self.pos.step))
    }

    /// Whether lived should hand over the line in.
    pub fn listening(&self) -> bool {
        self.following.mode != StepTempo::Song && self.tempo_source != TempoSource::MidiClock
    }

    /// Where following stands, for the screen: "" not following, else "search", "lock" or "hold".
    pub(super) fn follow_label(&self) -> &'static str {
        if self.following.mode == StepTempo::Song || self.song().is_none() {
            return "";
        }
        match self.following.state {
            State::Searching => "search",
            State::Locked => "lock",
            State::Holding => "hold",
        }
    }

    /// Each brain tick (8 ms): reads the step's setting, listens, and moves the tempo and the
    /// transport's beat to the drummer's.
    pub fn follow_tick(&mut self, inp: FollowInput, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        self.follow_step();
        let frames = (inp.line.len() / 2) as u64;
        self.following.taken += frames;
        let current = if self.following.taken == inp.count {
            self.following.lag_ticks = 0;
            true
        } else if self.following.taken > inp.count || inp.count - self.following.taken > 4096 || self.following.lag_ticks >= 2 {
            // Count jumped (brain restart, caught panic, or dropped frames): resync without nudging this tick.
            self.following.taken = inp.count;
            self.following.lag_ticks = 0;
            false
        } else {
            self.following.lag_ticks += 1;
            false
        };
        if self.following.mode == StepTempo::Song {
            return;
        }
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return };
        let (state, bpm, phase) = match self.tempo_source {
            TempoSource::MidiClock => match inp.clock {
                Some(b) => (State::Locked, Some(b), None),
                None if self.following.bpm.is_some() => (State::Holding, None, None),
                None => (State::Searching, None, None),
            },
            src => {
                let mono: Vec<f32> = inp
                    .line
                    .chunks_exact(2)
                    .map(|p| match src {
                        TempoSource::LineLeft => p[0],
                        TempoSource::LineRight => p[1],
                        _ => 0.5 * (p[0] + p[1]),
                    })
                    .collect();
                self.following.follower.push(&mono);
                let f = self.following.follower.follow();
                (f.state, if f.state == State::Searching { None } else { f.bpm }, f.phase)
            }
        };
        if state != self.following.state {
            self.following.state = state;
            self.changed = true;
        }
        if let Some(b) = bpm.map(|b| (b * 10.0).round() / 10.0) {
            if self.following.bpm.as_ref().is_none_or(|(s, t)| *s != g || (t - b).abs() >= 0.05) {
                self.following.bpm = Some((g, b));
                self.changed = true;
                self.tell_tempo(h);
                self.render_fx(o);
                self.tell_clock(o);
            }
        }
        // The beat: a little at a time onto the drummer's, while locked and the transport runs.
        if let (Some(p), Some(at), Some(b)) = (phase, inp.beat, self.followed_bpm()) {
            if current && self.following.nudged.is_none_or(|t| now.duration_since(t) >= NUDGE_EVERY) {
                let target = p + ROUND_TRIP_S * b / 60.0;
                let off = (target - at).rem_euclid(1.0);
                let off = if off >= 0.5 { off - 1.0 } else { off };
                if off.abs() > NUDGE_NEAR {
                    o.render(ToRender::TransportNudge { beats: off.clamp(-NUDGE_MAX, NUDGE_MAX) });
                    self.following.nudged = Some(now);
                }
            }
        }
    }

    /// A new song or step: what its setting asks of the follower.
    fn follow_step(&mut self) {
        let here = self.song().map(|s| (s.song_id.clone(), self.pos.step));
        if here == self.following.at {
            return;
        }
        let mode = self.step_tempo();
        let new_song = here.as_ref().map(|h| &h.0) != self.following.at.as_ref().map(|a| &a.0);
        let was = self.following.mode;
        self.following.at = here;
        self.following.mode = mode;
        if mode == StepTempo::Song {
            self.changed |= was != StepTempo::Song;
            return;
        }
        // Lean towards the tempo held (the song's at first), so it never locks at half or double.
        let prior = self.followed_bpm().or_else(|| self.tapped_bpm()).or(self.song().and_then(|s| s.tempo));
        self.following.follower.set_prior(prior, mode == StepTempo::Catch);
        if new_song || was == StepTempo::Song || mode == StepTempo::Catch {
            // Catch listens anew each step; the tempo held stays until it locks again.
            self.following.follower.reset();
            self.following.state = State::Searching;
        }
        if new_song {
            self.following.bpm = None;
        }
        self.changed = true;
    }

    /// TAP TEMPO while following: the taps are the tempo now, and the follower leans on them.
    pub(super) fn follow_tapped(&mut self, bpm: f64) {
        if self.following.mode == StepTempo::Song {
            return;
        }
        if let Some(g) = self.song().map(|s| s.song_id.clone()) {
            self.following.bpm = Some((g, bpm));
        }
        let catch = self.following.mode == StepTempo::Catch;
        self.following.follower.set_prior(Some(bpm), catch);
        self.following.follower.reset();
        self.following.state = State::Searching;
    }

    /// The current step's tempo setting, saved with the song (`sounds::SongSounds::tempo`).
    pub(super) fn set_step_tempo(&mut self, mode: StepTempo) {
        let Some(song) = self.song() else { return };
        let (g, seq, step) = (song.song_id.clone(), Self::sequence(song), self.pos.step);
        let Some(id) = seq.get(step).cloned() else { return };
        let Some(l) = self.loaded.get_mut(&g) else { return };
        l.sounds.tempo.remove(&id);
        // The same as the steps before: no entry of its own, so it goes on inheriting.
        let before = if step == 0 { StepTempo::Song } else { l.sounds.tempo_at(&seq, step - 1) };
        if mode != before {
            l.sounds.tempo.insert(id, mode);
        }
        self.mark = Mark::Nothing;
        self.edited();
        self.following.at = None;
        self.follow_step();
        self.message = format!("Tempo: {}", mode.label());
        self.changed = true;
    }

    /// Where tempo following listens (the Global setting), saved.
    pub(super) fn set_tempo_source(&mut self, src: TempoSource) {
        self.tempo_source = src;
        self.save_global();
        self.following.follower.reset();
        self.following.state = State::Searching;
        self.message = format!("Tempo follows {}", src.label());
        self.changed = true;
    }
}
