//! Arp cases found in the review of 2026-12-10 (`live::arp`), hardware-free.

use live::arp::{Arp, Clock};
use rig::arp::Arp as ArpSet;

fn free(bpm: f64) -> Clock {
    Clock { sr: 48000.0, bpm, grid: None, bar_beats: 4.0, song_swing: 50.0 }
}

/// LATCH off arrives as new settings (`Arp::set`). With fewer keys down than the latched chord
/// had, the note order must be built again for the keys that are left.
#[test]
fn latch_off_by_new_settings_plays_only_the_keys_still_down() {
    let mut s = ArpSet::default().settings();
    s.on = true;
    s.latch = true;
    let mut a = Arp::new(s);
    let mut quiet = |_: usize, _: [u8; 3]| {};
    for k in [60u8, 64, 67, 71] {
        a.note_on(0, k, 100, &mut quiet);
    }
    let mut out: Vec<[u8; 3]> = Vec::new();
    for _ in 0..200 {
        a.render(256, &free(120.0), &mut |_, m| out.push(m));
    }
    assert!(out.iter().any(|m| m[0] & 0xF0 == 0x90), "the latched chord plays");
    // Two keys come up (the latch keeps all four), then LATCH goes off.
    a.note_off(0, 67, &mut quiet);
    a.note_off(0, 71, &mut quiet);
    s.latch = false;
    a.set(s, &mut quiet);
    out.clear();
    for _ in 0..800 {
        a.render(256, &free(120.0), &mut |_, m| out.push(m));
    }
    let played: Vec<u8> = out.iter().filter(|m| m[0] & 0xF0 == 0x90).map(|m| m[1]).collect();
    assert!(!played.is_empty(), "the two keys still down play on");
    assert!(played.iter().all(|n| [60, 64].contains(n)), "only the keys still down: {played:?}");
}

/// A key that went down before its slot had an arp sounded straight (its note-on never passed
/// the arp). Once the arp is there, the key's note-off must still reach the sound; a key the arp
/// took itself is ended by the arp and not passed through.
#[test]
fn a_key_down_before_the_arp_came_still_gets_its_note_off() {
    let mut s = ArpSet::default().settings();
    s.on = true;
    let mut a = Arp::new(s);
    let mut out: Vec<[u8; 3]> = Vec::new();
    a.note_off(0, 60, &mut |_, m| out.push(m));
    assert_eq!(out, vec![[0x80, 60, 0]], "the off of a key the arp never saw goes straight through");
    out.clear();
    a.note_on(0, 64, 100, &mut |_, m| out.push(m));
    a.note_off(0, 64, &mut |_, m| out.push(m));
    assert!(out.is_empty(), "a key the arp took is not passed through: {out:?}");
}

/// The pedal's release belongs to whoever got its press. Pressed while the arp took it and let
/// go after ARP went off, the arp must not stay latched when it comes on again; pressed while
/// the sound played straight and let go after the arp came on, the release must reach the sound.
#[test]
fn a_pedal_let_go_after_arp_was_switched_goes_where_its_press_went() {
    let mut on = ArpSet::default().settings();
    on.on = true;
    on.pedal_latches = true;
    let mut off = on;
    off.on = false;
    let mut a = Arp::new(on);
    let mut quiet = |_: usize, _: [u8; 3]| {};
    assert!(a.pedal(true), "the arp takes the press: it latches");
    a.set(off, &mut quiet);
    a.pedal(false);
    a.set(on, &mut quiet);
    a.note_on(0, 60, 100, &mut quiet);
    a.note_off(0, 60, &mut quiet);
    let mut held = [0u8; live::arp::MAX_HELD];
    assert_eq!(a.held_notes(&mut held), 0, "the pedal is up: a key let go is not kept");
    a.set(off, &mut quiet);
    assert!(!a.pedal(true), "arp off: the press is the sound's");
    a.set(on, &mut quiet);
    assert!(!a.pedal(false), "so its release reaches the sound too");
}

/// Ours (2026-12-10): a held note that the octave range pushes over 127 is left out (a rest),
/// as the lane's own octave shift does; it never plays as note 127.
#[test]
fn a_note_the_octave_range_pushes_over_127_is_left_out() {
    let mut s = ArpSet::default().settings();
    s.on = true;
    s.octaves = 4;
    let mut a = Arp::new(s);
    let mut quiet = |_: usize, _: [u8; 3]| {};
    a.note_on(0, 100, 100, &mut quiet);
    a.note_on(0, 110, 100, &mut quiet);
    let mut out: Vec<[u8; 3]> = Vec::new();
    for _ in 0..3000 {
        a.render(256, &free(120.0), &mut |_, m| out.push(m));
    }
    let played: Vec<u8> = out.iter().filter(|m| m[0] & 0xF0 == 0x90).map(|m| m[1]).collect();
    // 100 and 110, an octave up 112 and 122, two up 124 (134 is out), three up nothing.
    for n in [100u8, 110, 112, 122, 124] {
        assert!(played.contains(&n), "{n} plays: {played:?}");
    }
    assert!(played.iter().all(|n| [100, 110, 112, 122, 124].contains(n)), "nothing else, and never 127: {played:?}");
}
