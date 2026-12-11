// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the screens show, worked out from the set and the position: plain strings and numbers, so the rules
//! are tested without drawing anything. The Slint side only lays these out.

use setlist::{EndRule, Entry, NoteKind, Position, Set, Song};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Past,
    Current,
    Upcoming,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepCell {
    /// "3 Chorus"
    pub label: String,
    pub state: StepState,
    /// rig::kind::StepKind::index of the step's name.
    pub kind: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Song,
    Break,
    Cue,
    Line,
}

/// A row of the running order, for the Coming-up list and the Setlist screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    /// "7" for a song; "" for a note.
    pub number: String,
    pub title: String,
    /// "Bm · 96" for a song; "15 min" for a timed break.
    pub detail: String,
    /// The medley or section the song runs in, "" outside one.
    pub medley: String,
    /// Song index (for a pick), None for a note.
    pub song: Option<usize>,
    pub current: bool,
    /// Already played (before the current song).
    pub done: bool,
    /// A song's steps as rig::kind indexes; empty for a note.
    pub kinds: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PerformView {
    /// "Song 3 of 7 · SET 1"
    pub set_line: String,
    pub song: String,
    /// The medley the song is part of, "" when none.
    pub medley: String,
    pub key: String,
    /// "96" or "138.5"; "" when the set has none.
    pub tempo: String,
    /// "4/4"
    pub meter: String,
    pub prev_name: String,
    /// Previous goes to the previous song (this is its first step).
    pub prev_is_song: bool,
    /// Nothing before this position.
    pub at_start: bool,
    pub cur_name: String,
    /// The device program this step sends, "KEYS A:23"; "" when none.
    pub cur_program: String,
    pub step_no: usize,
    pub step_count: usize,
    pub next_name: String,
    pub next_hint: String,
    /// Next moves to another song.
    pub next_is_song: bool,
    /// Next does nothing: last step of the last song.
    pub at_end: bool,
    /// The next song's title, "" for the last song.
    pub next_song: String,
    pub steps: Vec<StepCell>,
    /// The chords-only chart of this song, "" when none.
    pub chords: String,
    /// The rows after this song, songs and notes, up to `COMING`.
    pub coming: Vec<Row>,
}

/// How many rows the Coming-up list holds.
pub const COMING: usize = 4;

fn tempo_text(t: Option<f64>) -> String {
    match t {
        Some(t) if (t - t.round()).abs() < 0.005 => format!("{}", t.round() as i64),
        Some(t) => format!("{:.2}", t).trim_end_matches('0').trim_end_matches('.').to_string(),
        None => String::new(),
    }
}

/// Step names along the song's sequence, a repeated name numbered from its second use ("Chorus 2").
pub fn step_names(song: &Song) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(song.step_sequence.len());
    for (i, id) in song.step_sequence.iter().enumerate() {
        let base = song.step(id).and_then(|s| s.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Step {}", i + 1));
        let seen = out.iter().zip(&song.step_sequence).filter(|(_, prev)| *prev == id).count();
        out.push(if seen == 0 { base } else { format!("{base} {}", seen + 1) });
    }
    out
}

fn program_text(set: &Set, song: &Song, step: usize) -> String {
    let prog = match song.step_at(step) {
        Some(s) => s.program.as_ref(),
        None if song.step_sequence.is_empty() => song.program.as_ref(),
        None => None,
    };
    prog.map(|p| if set.device.is_empty() { p.label.clone() } else { format!("{} {}", set.device, p.label) }).unwrap_or_default()
}

fn song_detail(song: &Song) -> String {
    let mut parts: Vec<String> = Vec::new();
    // Added on the MPC during the gig: the set shows it is not the planned order.
    if song.is_jam() {
        parts.push("jam".into());
    } else if song.is_extra() {
        parts.push("added".into());
    }
    if let Some(k) = &song.key {
        parts.push(k.clone());
    }
    let t = tempo_text(song.tempo);
    if !t.is_empty() {
        parts.push(t);
    }
    parts.join(" · ")
}

fn note_row(n: &setlist::Note) -> Row {
    let kind = match n.kind {
        NoteKind::Break => RowKind::Break,
        NoteKind::Cue => RowKind::Cue,
        NoteKind::Line => RowKind::Line,
    };
    let detail = n.break_seconds.filter(|s| *s > 0).map(|s| format!("{} min", s.div_ceil(60))).unwrap_or_default();
    // A break row that only says "Break" (or pauze, pause) needs no words next to its BREAK label.
    let bare = ["break", "pauze", "pause"].iter().any(|w| n.text.trim().eq_ignore_ascii_case(w));
    let title = if kind == RowKind::Break && (bare || n.text.trim().is_empty()) { String::new() } else { n.text.clone() };
    Row { kind, number: String::new(), title, detail, medley: String::new(), song: None, current: false, done: false, kinds: Vec::new() }
}

/// The whole running order as rows, the current song marked and earlier songs and notes marked done.
pub fn setlist_rows(set: &Set, pos: Position) -> Vec<Row> {
    let mut rows = Vec::with_capacity(set.entries.len());
    let mut song_i = 0usize;
    for e in &set.entries {
        match e {
            Entry::Song(s) => {
                rows.push(Row {
                    kind: RowKind::Song,
                    number: (song_i + 1).to_string(),
                    title: s.title.clone(),
                    detail: song_detail(s),
                    medley: set.medley_name(song_i).unwrap_or_default(),
                    song: Some(song_i),
                    current: song_i == pos.song,
                    done: song_i < pos.song,
                    // A song without steps (played whole) has no shape to show.
                    kinds: if s.sequence_len() > 1 { step_names(s).iter().map(|n| rig::kind::StepKind::of(n).index()).collect() } else { Vec::new() },
                });
                song_i += 1;
            }
            Entry::Note(n) => {
                let mut r = note_row(n);
                r.done = song_i <= pos.song;
                rows.push(r);
            }
        }
    }
    rows
}

fn end_hint(set: &Set, song: usize) -> String {
    if set.continues_into_next(song) {
        return "Medley · runs straight on".into();
    }
    let rule = set.song(song).map(|s| s.end_rule).unwrap_or_default();
    match rule {
        EndRule::Stop => "Next song · waits for go".into(),
        EndRule::ContinueClick => "Next song · click keeps going".into(),
        EndRule::Advance => "Next song".into(),
    }
}

pub fn perform(set: &Set, pos: Position) -> PerformView {
    let pos = set.clamp_position(pos);
    let n_songs = set.songs().count();
    let Some(song) = set.song(pos.song) else {
        return PerformView { set_line: "No songs in this set".into(), song: set.name.clone(), at_end: true, ..Default::default() };
    };
    let names = step_names(song);
    let count = song.sequence_len();
    let cur_name = names.get(pos.step).cloned().unwrap_or_else(|| "Whole song".into());
    let at_start = pos.song == 0 && pos.step == 0;
    let prev_is_song = !at_start && pos.step == 0;
    let prev_name = if pos.step > 0 {
        names[pos.step - 1].clone()
    } else if prev_is_song {
        set.song(pos.song - 1).map(|s| s.title.clone()).unwrap_or_default()
    } else {
        "Start of set".into()
    };

    let mut set_line = format!("Song {} of {}", pos.song + 1, n_songs);
    if let Some(m) = &song.section_marker {
        set_line.push_str(" · ");
        set_line.push_str(m);
    }

    let at_end = set.is_last_position(pos);
    let next_is_song = !at_end && pos.step + 1 >= count;
    let (next_name, next_hint) = if at_end {
        ("End of set".to_string(), "Nothing after this".to_string())
    } else if next_is_song {
        let nxt = set.song(pos.song + 1).map(|s| s.title.clone()).unwrap_or_default();
        (nxt, end_hint(set, pos.song))
    } else {
        let prog = program_text(set, song, pos.step + 1);
        let hint = if prog.is_empty() { format!("Step {} of {}", pos.step + 2, count) } else { format!("Step {} of {} · {}", pos.step + 2, count, prog) };
        (names[pos.step + 1].clone(), hint)
    };

    let steps = names
        .iter()
        .enumerate()
        .map(|(i, n)| StepCell {
            label: format!("{} {}", i + 1, n),
            kind: rig::kind::StepKind::of(n).index(),
            state: match i.cmp(&pos.step) {
                std::cmp::Ordering::Less => StepState::Past,
                std::cmp::Ordering::Equal => StepState::Current,
                std::cmp::Ordering::Greater => StepState::Upcoming,
            },
        })
        .collect();

    let rows = setlist_rows(set, pos);
    let cur_row = rows.iter().position(|r| r.current).unwrap_or(0);
    let coming = rows.into_iter().skip(cur_row + 1).take(COMING).collect();

    PerformView {
        set_line,
        song: song.title.clone(),
        medley: set.medley_name(pos.song).unwrap_or_default(),
        key: song.key.clone().unwrap_or_default(),
        tempo: tempo_text(song.tempo),
        meter: {
            let m = song.meter_or_default();
            format!("{}/{}", m.beats, m.unit)
        },
        prev_name,
        prev_is_song,
        at_start,
        cur_name,
        cur_program: program_text(set, song, pos.step),
        step_no: pos.step + 1,
        step_count: count,
        next_name,
        next_hint,
        next_is_song,
        at_end,
        next_song: set.song(pos.song + 1).map(|s| s.title.clone()).unwrap_or_default(),
        steps,
        chords: song.chords.clone().unwrap_or_default(),
        coming,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_set;

    #[test]
    fn songs_added_during_the_gig_say_so_in_the_setlist() {
        let mut set = demo_set();
        set.insert_song_after(Some(0), Song::jam("Jam", "t1"));
        let mut extra = set.song(2).unwrap().clone().into_extra("t2");
        extra.title = "Encore".into();
        set.insert_song_after(Some(0), extra);
        let rows = setlist_rows(&set, Position::start());
        let songs: Vec<&Row> = rows.iter().filter(|r| r.song.is_some()).collect();
        assert_eq!((songs[1].title.as_str(), songs[1].detail.as_str()), ("Encore", "added · Bm · 96"));
        assert_eq!((songs[2].title.as_str(), songs[2].detail.as_str()), ("Jam", "jam"));
        assert_eq!(songs[3].detail, "Bm · 96", "a planned song as before");
    }

    #[test]
    fn first_song_first_step() {
        let set = demo_set();
        let v = perform(&set, Position::start());
        assert_eq!(v.set_line, "Song 1 of 6 · SET 1");
        assert_eq!(v.song, "Harbour Lights");
        assert_eq!(v.key, "E");
        assert_eq!(v.tempo, "125");
        assert_eq!(v.meter, "4/4");
        assert_eq!(v.prev_name, "Start of set");
        assert!(!v.prev_is_song && v.at_start);
        assert_eq!(v.cur_name, "Intro");
        assert_eq!(v.cur_program, "KEYS A:11");
        assert_eq!((v.step_no, v.step_count), (1, 6));
        assert_eq!(v.next_name, "Verse");
        assert_eq!(v.next_hint, "Step 2 of 6 · KEYS A:12");
        assert!(!v.next_is_song && !v.at_end);
        assert_eq!(v.steps[0].state, StepState::Current);
        assert_eq!(v.steps[1].state, StepState::Upcoming);
        assert!(v.chords.contains("[Verse]"));
    }

    #[test]
    fn repeated_steps_are_numbered() {
        let set = demo_set();
        let names = step_names(set.song(0).unwrap());
        assert_eq!(names, ["Intro", "Verse", "Chorus", "Verse 2", "Chorus 2", "Outro"]);
    }

    #[test]
    fn last_step_points_at_the_next_song_with_its_end_rule() {
        let set = demo_set();
        let v = perform(&set, Position { song: 0, step: 5 });
        assert!(v.next_is_song);
        assert_eq!(v.next_name, "Paper Moon");
        assert_eq!(v.next_hint, "Next song · waits for go");
        assert_eq!(v.prev_name, "Chorus 2");
        assert!(!v.prev_is_song && !v.at_start);
    }

    #[test]
    fn a_songs_first_step_points_back_at_the_previous_song() {
        let set = demo_set();
        let v = perform(&set, Position { song: 1, step: 0 });
        assert!(v.prev_is_song);
        assert_eq!(v.prev_name, "Harbour Lights");
    }

    #[test]
    fn inside_a_medley_the_hint_says_it_runs_on() {
        let set = demo_set();
        let i = (0..set.songs().count()).find(|i| set.continues_into_next(*i)).expect("a medley in the demo");
        let last = set.song(i).unwrap().sequence_len() - 1;
        let v = perform(&set, Position { song: i, step: last });
        assert_eq!(v.next_hint, "Medley · runs straight on");
        assert_eq!(v.medley, "80s Medley");
    }

    #[test]
    fn the_end_of_the_set_says_so() {
        let set = demo_set();
        let last = set.songs().count() - 1;
        let v = perform(&set, Position { song: last, step: set.song(last).unwrap().sequence_len() - 1 });
        assert!(v.at_end);
        assert_eq!(v.next_name, "End of set");
    }

    #[test]
    fn a_song_without_steps_is_one_whole_song() {
        let set = demo_set();
        let i = set.songs().position(|s| s.step_sequence.is_empty()).unwrap();
        let v = perform(&set, Position { song: i, step: 0 });
        assert_eq!(v.cur_name, "Whole song");
        assert_eq!(v.step_count, 1);
        assert!(v.steps.is_empty());
        assert_eq!(v.cur_program, "KEYS B:40");
    }

    #[test]
    fn coming_up_lists_what_follows_breaks_included() {
        let set = demo_set();
        let v = perform(&set, Position { song: 1, step: 0 });
        assert_eq!(v.coming[0].kind, RowKind::Break);
        assert_eq!(v.coming[0].detail, "15 min");
        assert_eq!(v.coming[0].title, "", "a bare Break needs no words next to its label");
        assert_eq!(v.coming[1].kind, RowKind::Song);
        assert_eq!(v.coming[1].number, "3");
    }

    #[test]
    fn setlist_rows_mark_current_and_done() {
        let set = demo_set();
        let rows = setlist_rows(&set, Position { song: 2, step: 0 });
        let cur: Vec<_> = rows.iter().filter(|r| r.current).collect();
        assert_eq!(cur.len(), 1);
        assert_eq!(cur[0].number, "3");
        assert!(rows.iter().filter(|r| r.song.is_some_and(|s| s < 2)).all(|r| r.done));
        assert!(rows.iter().filter(|r| r.song.is_some_and(|s| s > 2)).all(|r| !r.done));
        assert!(rows.iter().any(|r| r.medley == "80s Medley"));
    }

    #[test]
    fn tempos_drop_needless_decimals() {
        assert_eq!(tempo_text(Some(96.0)), "96");
        assert_eq!(tempo_text(Some(138.5)), "138.5");
        assert_eq!(tempo_text(Some(92.25)), "92.25");
        assert_eq!(tempo_text(None), "");
    }
}
