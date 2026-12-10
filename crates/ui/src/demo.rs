// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A made-up set for tests, `mpc-ui --dry` and a first run without a cached set. Titles are invented.

use setlist::{EndRule, Entry, GroupKind, GroupRef, Meter, Note, NoteKind, Program, Set, Song, Step, FORMAT};

fn prog(label: &str) -> Option<Program> {
    Some(Program { label: label.into(), wire: None })
}

fn song(entry: &str, title: &str, key: &str, tempo: f64, steps: &[(&str, &str, &str)], seq: &[&str]) -> Song {
    Song {
        entry_id: entry.into(),
        song_id: format!("song-{entry}"),
        title: title.into(),
        key: Some(key.into()),
        tempo: Some(tempo),
        meter: Some(Meter { beats: 4, unit: 4 }),
        count_in_bars: Some(1),
        end_rule: EndRule::Stop,
        steps: steps.iter().map(|(id, name, p)| Step { step_id: (*id).into(), name: Some((*name).into()), program: prog(p) }).collect(),
        step_sequence: seq.iter().map(|s| (*s).into()).collect(),
        program: None,
        chords: None,
        section_marker: None,
        group: None,
        medley_override: None,
    }
}

pub fn demo_set() -> Set {
    let mut a = song(
        "e1",
        "Harbour Lights",
        "E",
        125.0,
        &[("a1", "Intro", "A:11"), ("a2", "Verse", "A:12"), ("a3", "Chorus", "A:13"), ("a4", "Outro", "A:14")],
        &["a1", "a2", "a3", "a2", "a3", "a4"],
    );
    a.section_marker = Some("SET 1".into());
    a.chords = Some(
        "[Intro]\nE  B/D#  C#m  A\n\n[Verse]\nE B C#m A x2\n\n[Chorus]\nA B E C#m\nA B E\n\n[×2]\nF#m B\n[/×]\n\n[Outro]\nE B A\n# ritardando, hold the last chord"
            .into(),
    );
    let mut b = song("e2", "Paper Moon", "Bm", 96.0, &[("b1", "Verse", "A:21"), ("b2", "Chorus", "A:22")], &["b1", "b2", "b1", "b2"]);
    b.chords = Some("[Verse]\nBm G D A\n\n[Chorus]\nG A Bm\nG A D".into());
    let medley = |_: &str| GroupRef { id: "g80".into(), instance_id: Some("gi1".into()), name: Some("80s Medley".into()), kind: Some(GroupKind::Medley) };
    let mut c = song("e3", "Neon Tide", "A", 118.0, &[("c1", "Verse", "B:11"), ("c2", "Chorus", "B:12")], &["c1", "c2"]);
    c.group = Some(medley("c"));
    c.end_rule = EndRule::Advance;
    let mut d = song("e4", "Satellite Hearts", "D", 122.0, &[("d1", "Verse", "B:21"), ("d2", "Hook", "B:22"), ("d3", "Solo", "B:23")], &["d1", "d2", "d1", "d2", "d3", "d2"]);
    d.group = Some(medley("d"));
    d.chords = Some("[Verse]\nD A Bm G\n\n[Hook]\nEm G A x4\n\n[Solo]\nBm G D A".into());
    let mut e = song("e5", "Slow River", "F", 72.5, &[], &[]);
    e.program = prog("B:40");
    e.meter = Some(Meter { beats: 6, unit: 8 });
    let f = song("e6", "Last Train Home", "G", 140.0, &[("f1", "Intro", "C:01"), ("f2", "Verse", "C:02"), ("f3", "Chorus", "C:03")], &["f1", "f2", "f3", "f2", "f3"]);
    Set {
        format: FORMAT,
        setlist_id: "demo".into(),
        name: "Demo set".into(),
        date: None,
        synced_at: None,
        medley_mode: false,
        device: "KEYS".into(),
        entries: vec![
            Entry::Song(a),
            Entry::Song(b),
            Entry::Note(Note { note_id: "n1".into(), text: "Break".into(), kind: NoteKind::Break, break_seconds: Some(900) }),
            Entry::Song(c),
            Entry::Song(d),
            Entry::Note(Note { note_id: "n2".into(), text: "Thank the venue".into(), kind: NoteKind::Line, break_seconds: None }),
            Entry::Song(e),
            Entry::Song(f),
        ],
    }
}
