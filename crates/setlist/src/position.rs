// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Where the player is in the set: a song and a position in its step sequence. Next walks the steps and then
//! the songs, and never wraps (spec 2026-12-07, "On stage": past the last step of the last song nothing
//! happens). Previous walks back the same way, landing on a song's start, and stops at the set's start.

use std::fmt;

use crate::model::Set;

/// A place in the set. `song` counts songs only (notes are not positions); `step` is the index in the song's
/// step sequence (a follower's `stepIndex`), 0 for a song without steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Position {
    pub song: usize,
    pub step: usize,
}

impl Position {
    pub fn start() -> Position {
        Position::default()
    }

    /// The text form, "<song> <step>", as kept in /run between UI restarts.
    pub fn parse(s: &str) -> Option<Position> {
        let mut it = s.split_whitespace();
        let song = it.next()?.parse().ok()?;
        let step = it.next()?.parse().ok()?;
        it.next().is_none().then_some(Position { song, step })
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.song, self.step)
    }
}

impl Set {
    /// Next: the next step, after the last step the next song's first, after the last song None.
    pub fn next_position(&self, p: Position) -> Option<Position> {
        let song = self.song(p.song)?;
        if p.step + 1 < song.sequence_len() {
            return Some(Position { song: p.song, step: p.step + 1 });
        }
        self.song(p.song + 1).map(|_| Position { song: p.song + 1, step: 0 })
    }

    /// Previous: one step back, at a song's first step the previous song's start (2026-12-08),
    /// at the set's first step None.
    pub fn prev_position(&self, p: Position) -> Option<Position> {
        self.song(p.song)?;
        if p.step > 0 {
            return Some(Position { song: p.song, step: p.step - 1 });
        }
        p.song.checked_sub(1).and_then(|s| self.song_position(s))
    }

    /// Nothing comes after this position.
    pub fn is_last_position(&self, p: Position) -> bool {
        self.next_position(p).is_none()
    }

    /// A tap on the step strip.
    pub fn step_position(&self, song: usize, step: usize) -> Option<Position> {
        let s = self.song(song)?;
        (step < s.sequence_len()).then_some(Position { song, step })
    }

    /// A pick from the setlist: the song's first step.
    pub fn song_position(&self, song: usize) -> Option<Position> {
        self.song(song).map(|_| Position { song, step: 0 })
    }

    /// The nearest position that exists, for a position kept across a resync. A song past the end becomes the
    /// last song's start; a step past the end the song's last step. A set without songs gives the start.
    pub fn clamp_position(&self, p: Position) -> Position {
        let n = self.songs().count();
        if n == 0 {
            return Position::start();
        }
        if p.song >= n {
            return Position { song: n - 1, step: 0 };
        }
        let len = self.song(p.song).map_or(1, |s| s.sequence_len());
        Position { song: p.song, step: p.step.min(len - 1) }
    }
}
