// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
// A set from a plain file: the text form and a JSON copy, and the offline rule through `sync`.

use std::fs;
use std::path::PathBuf;

use setlist::{parse_text, sync, Cache, EndRule, Entry, FileError, FileSource, GroupKind, NoteKind, Program, Set, Source, Wire};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("setlist-file-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn example() -> Set {
    FileSource::new(fixture("example.txt")).read().unwrap()
}

fn line_err(text: &str) -> (usize, String) {
    match parse_text(text) {
        Err(FileError::Line { line, why }) => (line, why),
        other => panic!("expected a line error, got {other:?}"),
    }
}

#[test]
fn the_header_names_and_dates_the_set() {
    let s = example();
    assert_eq!(s.name, "Wedding 20 Dec");
    assert_eq!(s.date.as_deref(), Some("2026-12-20"));
    assert!(!s.medley_mode);
    assert_eq!(s.setlist_id, "file:wedding-20-dec");
    assert_eq!(s.songs().count(), 6);
}

#[test]
fn a_song_line_carries_its_attributes() {
    let s = example();
    let o = s.song(0).unwrap();
    assert_eq!(o.title, "Opening Song");
    assert_eq!(o.key.as_deref(), Some("C#m"), "a '#' inside a word is not a comment");
    assert_eq!(o.tempo, Some(128.0));
    assert_eq!((o.meter.unwrap().beats, o.meter.unwrap().unit), (4, 4));
    assert_eq!(o.count_in_bars, Some(2));
    assert_eq!(o.end_rule, EndRule::Stop);
    assert_eq!(o.section_marker.as_deref(), Some("SET 1"));
    assert_eq!(s.song(5).unwrap().end_rule, EndRule::Advance);
    assert_eq!(s.song(5).unwrap().section_marker, None, "'==' alone clears the marker");
}

#[test]
fn steps_repeat_by_name_and_carry_programs() {
    let o = example().song(0).unwrap().clone();
    assert_eq!(o.steps.len(), 3);
    assert_eq!(o.step_sequence, ["file:opening-song/intro", "file:opening-song/verse", "file:opening-song/chorus", "file:opening-song/verse"]);
    assert_eq!(o.step_at(0).unwrap().program, None);
    assert_eq!(
        o.step("file:opening-song/verse").unwrap().program,
        Some(Program { label: "PC 5".into(), wire: Some(Wire { channel: None, msb: None, lsb: None, pc: 5 }) })
    );
    assert_eq!(
        o.step("file:opening-song/chorus").unwrap().program,
        Some(Program { label: "A:13".into(), wire: Some(Wire { channel: Some(2), msb: Some(0), lsb: Some(1), pc: 12 }) })
    );
    assert_eq!(example().song(1).unwrap().program.as_ref().unwrap().wire.unwrap().pc, 3, "a program for a song without steps");
}

#[test]
fn notes_are_breaks_cues_and_lines() {
    let s = example();
    let notes: Vec<_> = s.entries.iter().filter_map(|e| if let Entry::Note(n) = e { Some(n.clone()) } else { None }).collect();
    assert_eq!(notes.len(), 3);
    assert_eq!((notes[0].kind, notes[0].text.as_str(), notes[0].break_seconds), (NoteKind::Break, "Break", Some(900)));
    assert_eq!((notes[1].kind, notes[1].text.as_str()), (NoteKind::Cue, "Speech by the bride"));
    assert_eq!((notes[2].kind, notes[2].text.as_str()), (NoteKind::Line, "Tune the guitar"));
}

#[test]
fn a_group_is_a_medley_with_overrides() {
    let s = example();
    let g = s.song(2).unwrap().group.clone().unwrap();
    assert_eq!((g.name.as_deref(), g.kind), (Some("90s Medley"), Some(GroupKind::Medley)));
    assert!(s.continues_into_next(2), "inside the medley");
    assert!(!s.continues_into_next(3), "medley=off on the second song");
    assert!(!s.continues_into_next(4), "out of the group, the setlist says off");
    assert!(!s.continues_into_next(0));
    assert_eq!(s.medley_name(2).as_deref(), Some("90s Medley"));
}

#[test]
fn a_bundle_stops_between_its_songs() {
    let s = parse_text("<< Two | bundle\nA\nB\n>>\n").unwrap();
    assert!(!s.continues_into_next(0));
    let s = parse_text("medley: on\nA\nB\n! Break\nC\n").unwrap();
    assert!(s.continues_into_next(0), "medley mode on");
    assert!(!s.continues_into_next(1), "a break stops it");
}

#[test]
fn ids_follow_titles_not_order() {
    let a = parse_text("One\n  Verse\nTwo\n").unwrap();
    let b = parse_text("Two\nOne\n  Verse\n").unwrap();
    assert_eq!(a.song(0).unwrap().song_id, b.song(1).unwrap().song_id);
    assert_eq!(a.song(0).unwrap().steps[0].step_id, b.song(1).unwrap().steps[0].step_id);
    let twice = parse_text("One\nTwo\nOne\n").unwrap();
    assert_eq!(twice.song(0).unwrap().song_id, twice.song(2).unwrap().song_id);
    assert_ne!(twice.song(0).unwrap().entry_id, twice.song(2).unwrap().entry_id, "two placements tell apart");
}

#[test]
fn mistakes_name_their_line() {
    assert_eq!(line_err("A | bmp=120\n"), (1, "unknown song attribute 'bmp'".into()));
    assert_eq!(line_err("  Verse\n").0, 1);
    assert_eq!(line_err("A\n  Verse | ch=2\n"), (2, "ch, msb, lsb and label need a pc".into()));
    assert_eq!(line_err("A | pc=128\n").0, 1);
    assert_eq!(line_err("A | bpm=fast\n").0, 1);
    assert_eq!(line_err("date: 20/12/2026\n").0, 1);
    assert_eq!(line_err("<< M\nA\n").1, "a group is not closed with '>>'");
    assert_eq!(line_err(">>\n").1, "'>>' without a group");
    assert_eq!(line_err("A\n  V | pc=1\n  V | pc=2\n").0, 3);
}

#[test]
fn a_json_copy_of_a_set_reads_back() {
    let d = tmpdir("json");
    let p = d.join("set.json");
    fs::write(&p, serde_json::to_string(&example()).unwrap()).unwrap();
    assert_eq!(FileSource::new(&p).read().unwrap(), example());
    fs::write(&p, serde_json::to_string(&example()).unwrap().replacen("\"format\":1", "\"format\":99", 1)).unwrap();
    assert!(matches!(FileSource::new(&p).read(), Err(FileError::Json(_))));
}

#[test]
fn sync_from_a_file_caches_it_and_a_missing_file_keeps_the_copy() {
    let d = tmpdir("sync");
    let cache = Cache::new(d.join("setlist.json"));
    let src = FileSource::new(fixture("example.txt"));
    assert_eq!(src.name(), "file");
    let out = sync(&src, &cache, None, "2026-12-20");
    assert!(out.fresh && out.error.is_none());
    assert!(cache.load().unwrap().synced_at.is_some());

    let gone = FileSource::new(d.join("nope.txt"));
    let out = sync(&gone, &cache, None, "2026-12-20");
    assert!(!out.fresh);
    assert_eq!(out.set.unwrap().name, "Wedding 20 Dec");
    assert!(out.error.unwrap().to_string().contains("nope.txt"));
}

#[test]
fn a_boxed_source_works_too() {
    let src: Box<dyn Source> = Box::new(FileSource::new(fixture("example.txt")));
    assert_eq!(src.fetch(None, None, "2026-12-20").unwrap().songs().count(), 6);
}
