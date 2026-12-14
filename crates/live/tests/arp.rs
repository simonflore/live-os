// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The arpeggiator on the render thread (`live::arp`), hardware-free.

use live::arp::{Arp, Clock};
use rig::arp::{Arp as ArpSet, Kind, Mode, OctaveDir, Pick, Rate, Restart, Step};

const SR: f64 = 48000.0;
/// A 1/16 at 120 BPM.
const STEP: i64 = 6000;

fn free(bpm: f64) -> Clock {
    Clock { sr: SR, bpm, grid: None, bar_beats: 4.0, song_swing: 50.0 }
}

fn arp(f: impl FnOnce(&mut ArpSet)) -> Arp {
    let mut s = ArpSet::default();
    f(&mut s);
    Arp::new(s.settings())
}

/// Renders `blocks` blocks of `frames` and returns (absolute sample, message).
fn run(a: &mut Arp, start: i64, blocks: usize, frames: usize, clock: impl Fn(i64) -> Clock) -> Vec<(i64, [u8; 3])> {
    let mut out = Vec::new();
    for b in 0..blocks {
        let t0 = start + (b * frames) as i64;
        a.render(frames, &clock(t0), &mut |o, m| out.push((t0 + o as i64, m)));
    }
    out
}

fn ons(ev: &[(i64, [u8; 3])]) -> Vec<(i64, u8)> {
    ev.iter().filter(|(_, m)| m[0] & 0xF0 == 0x90 && m[2] > 0).map(|&(t, m)| (t, m[1])).collect()
}

fn notes(ev: &[(i64, [u8; 3])]) -> Vec<u8> {
    ons(ev).into_iter().map(|(_, n)| n).collect()
}

fn press(a: &mut Arp, keys: &[u8]) {
    for &k in keys {
        a.note_on(0, k, 100, &mut |_, _| panic!("an arp on sends nothing on a key"));
    }
}

fn release(a: &mut Arp, keys: &[u8]) {
    for &k in keys {
        a.note_off(0, k, &mut |_, _| {});
    }
}

/// Every note-on was ended by a note-off on the same key, in order.
fn balanced(ev: &[(i64, [u8; 3])]) -> bool {
    let mut open = [0i32; 128];
    for (_, m) in ev {
        match m[0] & 0xF0 {
            0x90 if m[2] > 0 => open[m[1] as usize] += 1,
            0x80 | 0x90 => open[m[1] as usize] -= 1,
            _ => {}
        }
        if open[m[1] as usize] < 0 || open[m[1] as usize] > 1 {
            return false;
        }
    }
    open.iter().all(|&o| o == 0)
}

#[test]
fn free_up_starts_at_the_press_and_steps_at_the_rate() {
    let mut a = arp(|_| {});
    press(&mut a, &[64, 60, 67]);
    let ev = run(&mut a, 0, 25, 1000, |_| free(120.0));
    assert_eq!(ons(&ev)[..4], [(0, 60), (STEP, 64), (2 * STEP, 67), (3 * STEP, 60)]);
}

#[test]
fn each_mode_walks_the_held_notes_its_own_way() {
    let cases: [(Mode, &[u8]); 5] = [
        (Mode::Down, &[67, 64, 60, 67]),
        (Mode::UpDown, &[60, 64, 67, 64, 60, 64]),
        (Mode::AsPlayed, &[64, 60, 67, 64]),
        (Mode::Thumb, &[60, 64, 60, 67, 60, 64]),
        (Mode::Up, &[60, 64, 67, 60]),
    ];
    for (mode, want) in cases {
        let mut a = arp(|s| s.mode = mode);
        press(&mut a, &[64, 60, 67]);
        let ev = run(&mut a, 0, want.len() * 6, 1000, |_| free(120.0));
        assert_eq!(&notes(&ev)[..want.len()], want, "{mode:?}");
    }
}

#[test]
fn chord_mode_plays_every_held_note_on_each_step() {
    let mut a = arp(|s| s.mode = Mode::Chord);
    press(&mut a, &[60, 64, 67]);
    let ev = run(&mut a, 0, 12, 1000, |_| free(120.0));
    assert_eq!(ons(&ev), [(0, 60), (0, 64), (0, 67), (STEP, 60), (STEP, 64), (STEP, 67)]);
}

#[test]
fn octaves_extend_the_run_up_or_down() {
    let mut a = arp(|s| s.octaves = 2);
    press(&mut a, &[60, 64]);
    let ev = run(&mut a, 0, 30, 1000, |_| free(120.0));
    assert_eq!(&notes(&ev)[..5], [60, 64, 72, 76, 60]);
    let mut a = arp(|s| {
        s.octaves = 3;
        s.octave_dir = OctaveDir::UpDown;
    });
    press(&mut a, &[60]);
    let ev = run(&mut a, 0, 30, 1000, |_| free(120.0));
    assert_eq!(&notes(&ev)[..5], [60, 72, 84, 72, 60]);
}

#[test]
fn the_gate_sets_how_long_each_note_sounds() {
    let mut a = arp(|s| s.gate = 0.25);
    press(&mut a, &[60]);
    let ev = run(&mut a, 0, 6, 1000, |_| free(120.0));
    assert_eq!(ev[0], (0, [0x90, 60, 100]));
    assert_eq!(ev[1], (1500, [0x80, 60, 0]));
}

#[test]
fn on_the_grid_the_first_note_waits_for_the_next_sixteenth() {
    let mut a = arp(|_| {});
    // Grid at beat 0.1: the next 1/16 is beat 0.25, 0.15 beat = 3600 samples on.
    let grid = |t: i64| Clock { grid: Some(0.1 + t as f64 / 24000.0), ..free(120.0) };
    run(&mut a, 0, 1, 1, grid); // the arp has seen the grid before the press
    press(&mut a, &[60]);
    let ev = run(&mut a, 1, 10, 1000, |t| grid(t));
    assert_eq!(ons(&ev)[0].0, 3600);
}

#[test]
fn a_press_just_after_a_step_still_plays_it() {
    let mut a = arp(|_| {});
    // 10 ms (480 samples) after the step at beat 0.25.
    let grid = |t: i64| Clock { grid: Some(0.25 + (480 + t) as f64 / 24000.0), ..free(120.0) };
    run(&mut a, -1, 1, 1, |_| Clock { grid: Some(0.25 + 479.0 / 24000.0), ..free(120.0) });
    press(&mut a, &[60]);
    let ev = run(&mut a, 0, 10, 1000, grid);
    assert_eq!(ons(&ev)[0], (0, 60));
    // 60 ms late waits for the next one.
    let mut a = arp(|_| {});
    let late = |t: i64| Clock { grid: Some(0.25 + (2880 + t) as f64 / 24000.0), ..free(120.0) };
    run(&mut a, -1, 1, 1, |_| Clock { grid: Some(0.25 + 2879.0 / 24000.0), ..free(120.0) });
    press(&mut a, &[60]);
    let ev = run(&mut a, 0, 10, 1000, late);
    assert_eq!(ons(&ev)[0].0, STEP - 2880);
}

#[test]
fn latch_keeps_the_chord_and_a_new_chord_replaces_it() {
    let mut a = arp(|s| s.latch = true);
    press(&mut a, &[60, 64]);
    run(&mut a, 0, 6, 1000, |_| free(120.0));
    release(&mut a, &[60, 64]);
    let ev = run(&mut a, 6000, 12, 1000, |_| free(120.0));
    assert_eq!(notes(&ev), [64, 60], "keeps playing after the keys are up");
    press(&mut a, &[70]);
    press(&mut a, &[72]); // added while 70 is down: joins
    let ev = run(&mut a, 18000, 12, 1000, |_| free(120.0));
    assert_eq!(notes(&ev), [70, 72]);
    release(&mut a, &[70, 72]);
    a.set_latch(false); // nothing is down now
    let ev = run(&mut a, 30000, 24, 1000, |_| free(120.0));
    assert!(ons(&ev).is_empty());
    assert!(balanced(&ev) || ev.iter().all(|(_, m)| m[0] & 0xF0 == 0x80));
}

#[test]
fn a_tempo_change_keeps_the_place_in_the_pattern() {
    let mut a = arp(|_| {});
    press(&mut a, &[60, 64, 67]);
    let mut ev = run(&mut a, 0, 9, 1000, |_| free(120.0)); // steps at 0 and 6000; 9000 is half way
    ev.extend(run(&mut a, 9000, 30, 1000, |_| free(60.0)));
    // Half a step left at 60 BPM (6000 samples) to the third note.
    assert_eq!(ons(&ev)[2], (15000, 67));
}

#[test]
fn new_settings_apply_from_the_next_note_and_keep_the_phase() {
    let mut a = arp(|_| {});
    press(&mut a, &[60, 64, 67]);
    let mut ev = run(&mut a, 0, 9, 1000, |_| free(120.0));
    let mut s = ArpSet::default();
    s.gate = 0.9;
    a.set(s.settings(), &mut |_, _| {});
    ev.extend(run(&mut a, 9000, 9, 1000, |_| free(120.0)));
    assert_eq!(ons(&ev)[2], (12000, 67));
    let off = ev.iter().find(|(t, m)| *t > 12000 && m[0] == 0x80).unwrap();
    assert_eq!(off.0, 12000 + 5400);
}

#[test]
fn lane_steps_rest_tie_ratchet_and_pick_notes() {
    let mut a = arp(|s| {
        s.lane = vec![
            Step { pick: Pick::Held(1), ..Step::default() },
            Step { pick: Pick::Held(3), ratchet: 2, ..Step::default() },
            Step { kind: Kind::Rest, ..Step::default() },
            Step { pick: Pick::Held(2), octave: 1, ..Step::default() },
            Step { kind: Kind::Tie, ..Step::default() },
        ];
    });
    press(&mut a, &[60, 64, 67, 71]);
    let ev = run(&mut a, 0, 30, 1000, |_| free(120.0));
    assert_eq!(ons(&ev)[..4], [(0, 60), (STEP, 67), (STEP + 3000, 67), (3 * STEP, 76)]);
    // The tie holds 76 through the next step: off at 4.5 steps (gate 0.5).
    let off76 = ev.iter().find(|(_, m)| m[0] == 0x80 && m[1] == 76).unwrap();
    assert_eq!(off76.0, 3 * STEP + STEP + STEP / 2);
}

#[test]
fn fill_thins_and_fills_the_same_way_every_time() {
    let at = |fill: f32| {
        let mut a = arp(|s| {
            s.fill = fill;
            s.lane = (0..16).map(|i| Step { kind: if i % 4 == 3 { Kind::Rest } else { Kind::Play }, ..Step::default() }).collect();
        });
        press(&mut a, &[60]);
        ons(&run(&mut a, 0, 96, 1000, |_| free(120.0))).len()
    };
    assert_eq!(at(0.5), 12, "as written");
    assert_eq!(at(0.0), 1, "only the downbeat");
    assert!(at(0.4) < 12);
    assert_eq!(at(0.9), 16, "rests filled with ghost notes");
    assert_eq!(at(0.3), at(0.3));
}

#[test]
fn swing_moves_every_second_step_later() {
    let mut a = arp(|_| {});
    press(&mut a, &[60]);
    let ev = run(&mut a, 0, 24, 1000, |_| Clock { song_swing: 75.0, ..free(120.0) });
    assert_eq!(ons(&ev)[..3].iter().map(|o| o.0).collect::<Vec<_>>(), [0, STEP + STEP / 2, 2 * STEP]);
}

#[test]
fn restart_on_a_new_chord_starts_the_lane_again() {
    let mut a = arp(|s| {
        s.restart = Restart::NewChord;
        s.mode = Mode::Up;
    });
    press(&mut a, &[60, 64, 67]);
    run(&mut a, 0, 12, 1000, |_| free(120.0));
    release(&mut a, &[60, 64, 67]);
    run(&mut a, 12000, 6, 1000, |_| free(120.0));
    press(&mut a, &[62, 65]);
    let ev = run(&mut a, 18000, 6, 1000, |_| free(120.0));
    assert_eq!(ons(&ev)[0], (18000, 62), "starts at the press, from the bottom");
}

#[test]
fn every_note_is_ended_through_changes_arp_off_and_panic() {
    let mut a = arp(|s| {
        s.mode = Mode::Chord;
        s.octaves = 2;
        s.lane = vec![Step { ratchet: 3, ..Step::default() }, Step { kind: Kind::Tie, ..Step::default() }, Step { long: true, ..Step::default() }];
    });
    let mut ev = Vec::new();
    for k in [60, 64, 67] {
        a.note_on(0, k, 90, &mut |_, m| ev.push((0, m)));
    }
    ev.extend(run(&mut a, 0, 37, 700, |_| free(133.0)));
    let mut s = ArpSet::default();
    s.on = false;
    a.set(s.settings(), &mut |o, m| ev.push((25900 + o as i64, m))); // the keys play straight now
    ev.extend(run(&mut a, 25900, 5, 700, |_| free(133.0)));
    a.panic(&mut |o, m| ev.push((29400 + o as i64, m)));
    assert!(balanced(&ev), "{ev:?}");
}

#[test]
fn off_it_plays_the_keys_straight() {
    let mut a = arp(|s| s.on = false);
    let mut ev = Vec::new();
    a.note_on(2, 60, 80, &mut |o, m| ev.push((o, m)));
    a.note_off(2, 60, &mut |o, m| ev.push((o, m)));
    assert_eq!(ev, [(0, [0x92, 60, 80]), (0, [0x82, 60, 0])]);
    let _ = Rate::Sixteenth;
}

#[test]
fn on_the_grid_the_lane_sits_where_it_would_in_the_record() {
    let mut a = arp(|s| {
        s.restart = Restart::Never;
        s.lane = (1..=4).map(|k| Step { pick: Pick::Held(k), ..Step::default() }).collect();
    });
    // Pressed just before beat 0.5, which is lane step 3 of the bar grid.
    let grid = |t: i64| Clock { grid: Some(0.49 + t as f64 / 24000.0), ..free(120.0) };
    run(&mut a, -1, 1, 1, |_| Clock { grid: Some(0.49 - 1.0 / 24000.0), ..free(120.0) });
    press(&mut a, &[60, 64, 67, 71]);
    let ev = run(&mut a, 0, 20, 1000, grid);
    assert_eq!(notes(&ev)[..3], [67, 71, 60]);
}

#[test]
fn late_press_after_a_previous_step_still_obeys_catch_window() {
    let mut a = arp(|_| {});
    // Play step 0 at beat 0.0 so `last_step` becomes `Some(0)`.
    let grid = |t: i64| Clock { grid: Some(t as f64 / 24000.0), ..free(120.0) };
    press(&mut a, &[60]);
    let ev1 = run(&mut a, 0, 2, 1000, grid);
    assert_eq!(ons(&ev1)[0], (0, 60));
    release(&mut a, &[60]);
    // Advance silently past step 1 (beat 0.25 = sample 6000) to 60 ms after step 1 (sample 8880).
    let _ = run(&mut a, 2000, 6, 1000, grid); // to 8000
    let _ = run(&mut a, 8000, 1, 880, grid); // to 8880 (beat 0.25 + 60 ms)
    // Press a fresh chord 60 ms late (> CATCH_S): must NOT fire step 1, must wait for step 2 (sample 12000).
    press(&mut a, &[64]);
    let ev2 = run(&mut a, 8880, 10, 1000, grid);
    assert_eq!(ons(&ev2)[0], (12000, 64), "must wait for next grid step when > CATCH_S late after prior step: {ev2:?}");
}

#[test]
fn dense_ratchet_chord_never_leaves_unpaired_notes_when_queue_fills() {
    // 16 held notes * 4 ratchets = 64 note pairs (128 events) per step; over many dense steps
    // in one large block, queue capacity is hit and every note-on must still get a note-off.
    let mut a = arp(|s| {
        s.mode = Mode::Chord;
        s.rate = Rate::ThirtySecond;
        s.lane = vec![Step { ratchet: 4, long: true, ..Step::default() }];
    });
    for k in 48..64u8 {
        a.note_on(0, k, 100, &mut |_, _| {});
    }
    let mut ev = run(&mut a, 0, 4, 24000, |_| free(240.0));
    a.panic(&mut |o, m| ev.push((96000 + o as i64, m)));
    assert!(balanced(&ev), "every emitted note-on must have a matching note-off");
}

#[test]
fn same_pitch_on_different_channels_pairs_offs_per_channel() {
    let mut a = arp(|s| {
        s.mode = Mode::Chord;
        s.gate = 0.8;
    });
    a.note_on(0, 60, 100, &mut |_, _| {});
    a.note_on(1, 60, 100, &mut |_, _| {});
    let mut ev = run(&mut a, 0, 12, 1000, |_| free(120.0));
    a.panic(&mut |o, m| ev.push((12000 + o as i64, m)));
    // Check note-on / note-off balance PER CHANNEL (not only across all channels).
    for ch in 0..2u8 {
        let on_cnt = ev.iter().filter(|(_, m)| m[0] == (0x90 | ch) && m[1] == 60 && m[2] > 0).count();
        let off_cnt = ev.iter().filter(|(_, m)| m[0] == (0x80 | ch) && m[1] == 60).count();
        assert!(on_cnt >= 2, "channel {ch} should have played notes: {ev:?}");
        assert_eq!(on_cnt, off_cnt, "channel {ch} unbalanced ons/offs: {ev:?}");
    }
}

/// Seen 13 Dec (Bad Name): a latched arp kept playing after the set moved to the next song, and
/// was there again when it came back. A latched arp whose sound leaves the step lets go of its
/// latch: it plays on only while keys are still down (gapless), and stops once they are up.
#[test]
fn a_latched_arp_stops_when_its_sound_leaves_the_step() {
    let mut a = arp(|s| s.latch = true);
    press(&mut a, &[60, 64]);
    release(&mut a, &[60, 64]);
    assert!(!ons(&run(&mut a, 0, 8, 1000, |_| free(120.0))).is_empty(), "latched: plays on");
    a.leave();
    let after = run(&mut a, 8000, 16, 1000, |_| free(120.0));
    assert!(ons(&after).is_empty(), "left the step: no new notes {after:?}");
    // A key still down when the step changes plays on until it is let go.
    let mut b = arp(|s| s.latch = true);
    press(&mut b, &[67]);
    b.leave();
    assert!(!ons(&run(&mut b, 0, 16, 1000, |_| free(120.0))).is_empty(), "held over the change: rings on");
    release(&mut b, &[67]);
    assert!(ons(&run(&mut b, 16000, 16, 1000, |_| free(120.0))).is_empty(), "let go: it stops");
    // Back on its step, it latches again.
    b.enter();
    press(&mut b, &[62]);
    release(&mut b, &[62]);
    assert!(!ons(&run(&mut b, 32000, 16, 1000, |_| free(120.0))).is_empty(), "latched again");
}
