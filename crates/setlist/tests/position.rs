// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
// Where the player is in the set, and how Next, a step tap and a song pick move it
// (docs/superpowers/specs/2026-12-07-core-ux-workflow-design.md, "On stage").

use std::path::PathBuf;

use setlist::{Position, Set};

/// The set-a fixture.
fn set_a() -> Set {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/set-a.json");
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap()
}

fn pos(song: usize, step: usize) -> Position {
    Position { song, step }
}

#[test]
fn next_walks_the_step_sequence_then_the_next_song() {
    let s = set_a();
    let first = s.song(0).unwrap();
    let n = first.sequence_len();
    assert!(n > 1, "set-a song 1 has steps");
    let mut p = Position::start();
    for i in 1..n {
        p = s.next_position(p).unwrap();
        assert_eq!(p, pos(0, i));
    }
    assert_eq!(s.next_position(p), Some(pos(1, 0)));
}

#[test]
fn a_song_without_steps_is_one_position() {
    let s = set_a();
    let (i, _) = s.songs().enumerate().find(|(_, x)| x.step_sequence.is_empty()).expect("a song without steps");
    assert_eq!(s.next_position(pos(i, 0)), Some(pos(i + 1, 0)));
}

#[test]
fn past_the_last_step_of_the_last_song_nothing_happens() {
    let s = set_a();
    let last = s.songs().count() - 1;
    let end = pos(last, s.song(last).unwrap().sequence_len() - 1);
    assert_eq!(s.next_position(end), None);
    assert!(s.is_last_position(end));
    assert!(!s.is_last_position(Position::start()));
}

#[test]
fn going_back_walks_the_steps_then_the_previous_songs_start() {
    // Ours (2026-12-08): at a song's first step, Previous goes to the previous song.
    let s = set_a();
    assert_eq!(s.prev_position(pos(0, 2)), Some(pos(0, 1)));
    assert_eq!(s.prev_position(pos(1, 0)), Some(pos(0, 0)));
    assert_eq!(s.prev_position(pos(0, 0)), None);
}

#[test]
fn jumps_are_clamped_to_what_exists() {
    let s = set_a();
    let n = s.song(0).unwrap().sequence_len();
    assert_eq!(s.step_position(0, 1), Some(pos(0, 1)));
    assert_eq!(s.step_position(0, n), None);
    assert_eq!(s.song_position(1), Some(pos(1, 0)));
    assert_eq!(s.song_position(99), None);
    // A position read back after the set changed (a resync) lands on something that exists.
    assert_eq!(s.clamp_position(pos(0, 99)), pos(0, n - 1));
    let last = s.songs().count() - 1;
    assert_eq!(s.clamp_position(pos(99, 3)), pos(last, 0));
}

#[test]
fn position_reads_back_from_its_text_form() {
    assert_eq!(Position::parse("3 2\n"), Some(pos(3, 2)));
    assert_eq!(Position::parse("x"), None);
    assert_eq!(pos(3, 2).to_string(), "3 2");
}
