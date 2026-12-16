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
    /// Another song of the medley, shown beside the steps: a tap goes there. None for a step.
    pub song: Option<usize>,
    /// The step a tap goes to (for a step of this song).
    pub step: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowKind {
    #[default]
    Song,
    Break,
    Cue,
    Line,
}

/// A row of the running order, for the Coming-up list and the Setlist screen.
#[derive(Debug, Clone, PartialEq, Default)]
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
    /// A change to this song is not gapless: Gapless off, or no memory for its own device copies.
    pub not_gapless: bool,
    /// The first song (set index) of the medley this song runs in; None outside one.
    pub run: Option<usize>,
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
    /// The Perform strip: the song's steps, and inside a medley the medley's songs on either side.
    pub strip: Vec<StepCell>,
    /// "80s Medley · song 2 of 3" inside a medley, "" outside one.
    pub medley_line: String,
    /// The song's place in its medley, from 1; 0 outside one.
    pub medley_no: usize,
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
    Row { kind, number: String::new(), title, detail, medley: String::new(), song: None, current: false, done: false, kinds: Vec::new(), not_gapless: false, run: None }
}

/// The whole running order as rows, the current song marked and earlier songs and notes marked done.
/// Marks the songs (set indexes) whose change is not gapless (`View::not_gapless`).
pub fn mark_not_gapless(rows: &mut [Row], songs: &[usize]) {
    for r in rows {
        r.not_gapless = r.song.is_some_and(|i| songs.contains(&i));
    }
}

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
                    not_gapless: false,
                    run: shows_medley(set, song_i).then(|| medley_first(set, song_i)),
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

/// Song `i` is drawn as part of a medley on Perform: a named run. A set played as one continuous
/// run (medley mode on) is not a medley for the eye, unless the song is in a group of its own.
fn shows_medley(set: &Set, i: usize) -> bool {
    if !set.in_medley(i) || !set.medley_name(i).is_some_and(|n| !n.trim().is_empty()) {
        return false;
    }
    !set.medley_mode || set.song(i).is_some_and(|s| s.group.is_some())
}

/// The first song of the medley run around song `i`.
fn medley_first(set: &Set, i: usize) -> usize {
    let mut first = i;
    while first > 0 && set.continues_into_next(first - 1) {
        first -= 1;
    }
    first
}

/// The last song of the medley run around song `i`.
fn medley_last(set: &Set, i: usize) -> usize {
    let mut last = i;
    while set.continues_into_next(last) {
        last += 1;
    }
    last
}

/// Song tiles per line on Perform, and the line pitch and medley header height in px.
pub const GRID_COLS: usize = 2;
pub const GRID_PITCH: f32 = 92.0;
pub const GRID_HEADER: f32 = 26.0;

/// A medley's mark over its tiles on one line: from column `col` over `cols` tiles.
#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    /// The medley's first song (set index).
    pub run: usize,
    pub col: usize,
    pub cols: usize,
    /// Top of the header, px from the top of the grid.
    pub y: f32,
    /// The medley's name on its first line, "" on a line it wraps onto.
    pub name: String,
    /// The song playing now is in this medley.
    pub current: bool,
}

/// Where the Perform song tiles go: a medley starts on a new line under its name, and the song
/// after it starts a new line too.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grid {
    /// (column, y) per song row, in the rows' order.
    pub tiles: Vec<(usize, f32)>,
    pub bands: Vec<Band>,
    /// The ADD A SONG tile.
    pub add: (usize, f32),
    pub height: f32,
    /// y of the current song's line.
    pub current_y: f32,
}

pub fn song_grid(songs: &[Row]) -> Grid {
    let mut g = Grid::default();
    let (mut col, mut line_y) = (0usize, 0f32);
    // The line being filled has a medley header above its tiles.
    let mut header = false;
    let mut prev_run: Option<usize> = None;
    for r in songs {
        let starts = r.run.is_some() && r.run != prev_run;
        let ends = prev_run.is_some() && r.run != prev_run;
        if (starts || ends) && col != 0 {
            line_y += GRID_PITCH + if header { GRID_HEADER } else { 0.0 };
            (col, header) = (0, false);
        }
        if let Some(run) = r.run {
            if starts || col == 0 {
                header = true;
                g.bands.push(Band { run, col, cols: 0, y: line_y, name: if starts { r.medley.clone() } else { String::new() }, current: false });
            }
            if let Some(b) = g.bands.last_mut() {
                b.cols += 1;
            }
        }
        if r.current {
            g.current_y = line_y;
        }
        g.tiles.push((col, line_y + if header { GRID_HEADER } else { 0.0 }));
        prev_run = r.run;
        col += 1;
        if col == GRID_COLS {
            line_y += GRID_PITCH + if header { GRID_HEADER } else { 0.0 };
            (col, header) = (0, false);
        }
    }
    // ADD A SONG is not part of a medley: it starts its own line after one.
    if prev_run.is_some() && col != 0 {
        line_y += GRID_PITCH + if header { GRID_HEADER } else { 0.0 };
        col = 0;
    }
    let cur_run = songs.iter().find(|r| r.current).and_then(|r| r.run);
    for b in &mut g.bands {
        b.current = Some(b.run) == cur_run;
    }
    g.add = (col, line_y);
    g.height = line_y + GRID_PITCH;
    g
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

/// The Perform strip inside a medley. A song with steps has the song before and after it in the
/// medley on either side of its steps, so a long medley still fits. A song played whole has no
/// steps to show, so the strip shows the whole medley, a song per cell, the one playing lit.
/// Outside a medley it is the steps.
fn medley_strip(set: &Set, pos: Position, steps: &[StepCell]) -> (Vec<StepCell>, String, usize) {
    if !shows_medley(set, pos.song) {
        return (steps.to_vec(), String::new(), 0);
    }
    let (first, last) = (medley_first(set, pos.song), medley_last(set, pos.song));
    let title = |i: usize| set.song(i).map(|s| s.title.clone()).unwrap_or_default();
    let song_cell = |i: usize, label: String| StepCell {
        label,
        state: if i < pos.song { StepState::Past } else { StepState::Upcoming },
        kind: 0,
        song: Some(i),
        step: 0,
    };
    let mut out = Vec::with_capacity(steps.len() + 2);
    if steps.len() <= 1 {
        for i in first..=last {
            if i == pos.song {
                out.push(StepCell { label: title(i), state: StepState::Current, kind: steps.first().map_or(0, |c| c.kind), song: None, step: 0 });
            } else {
                out.push(song_cell(i, title(i)));
            }
        }
    } else {
        if pos.song > first {
            out.push(song_cell(pos.song - 1, format!("◀ {}", title(pos.song - 1))));
        }
        out.extend(steps.iter().cloned());
        if pos.song < last {
            out.push(song_cell(pos.song + 1, format!("{} ▶", title(pos.song + 1))));
        }
    }
    let name = set.medley_name(pos.song).unwrap_or_default();
    (out, format!("{name} · song {} of {}", pos.song - first + 1, last - first + 1), pos.song - first + 1)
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

    let steps: Vec<StepCell> = names
        .iter()
        .enumerate()
        .map(|(i, n)| StepCell {
            label: format!("{} {}", i + 1, n),
            kind: rig::kind::StepKind::of(n).index(),
            song: None,
            step: i,
            state: match i.cmp(&pos.step) {
                std::cmp::Ordering::Less => StepState::Past,
                std::cmp::Ordering::Equal => StepState::Current,
                std::cmp::Ordering::Greater => StepState::Upcoming,
            },
        })
        .collect();

    let (strip, medley_line, medley_no) = medley_strip(set, pos, &steps);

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
        strip,
        medley_line,
        medley_no,
        chords: song.chords.clone().unwrap_or_default(),
        coming,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn songs_whose_change_is_not_gapless_are_marked() {
        let mut rows = vec![
            super::Row { song: Some(0), ..Default::default() },
            super::Row { song: None, ..Default::default() },
            super::Row { song: Some(1), ..Default::default() },
        ];
        super::mark_not_gapless(&mut rows, &[1]);
        assert_eq!(rows.iter().map(|r| r.not_gapless).collect::<Vec<_>>(), [false, false, true]);
    }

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

    /// The demo with Slow River (song 5) added to the 80s Medley: songs 3-5 run as one medley.
    fn long_medley() -> Set {
        let mut set = demo_set();
        let g = set.song(2).and_then(|s| s.group.clone());
        if let Some(Entry::Song(s)) = set.entries.iter_mut().filter(|e| matches!(e, Entry::Song(_))).nth(4) {
            s.group = g;
        }
        set
    }

    fn songs_of(set: &Set, pos: Position) -> Vec<Row> {
        setlist_rows(set, pos).into_iter().filter(|r| r.kind == RowKind::Song).collect()
    }

    #[test]
    fn a_medley_starts_its_own_line_under_its_name_and_the_next_song_a_new_one() {
        let set = demo_set();
        let g = song_grid(&songs_of(&set, Position { song: 3, step: 0 }));
        let p = GRID_PITCH;
        let h = GRID_HEADER;
        assert_eq!(g.tiles, vec![(0, 0.0), (1, 0.0), (0, p + h), (1, p + h), (0, 2.0 * p + h), (1, 2.0 * p + h)]);
        assert_eq!(g.bands.len(), 1);
        let b = &g.bands[0];
        assert_eq!((b.col, b.cols, b.y, b.name.as_str(), b.current), (0, 2, p, "80s Medley", true));
        assert_eq!(g.add, (0, 3.0 * p + h));
        assert_eq!(g.height, 4.0 * p + h);
        assert_eq!(g.current_y, p);
    }

    #[test]
    fn a_medley_longer_than_a_line_wraps_with_its_rule_and_without_its_name() {
        let mut set = Set::empty("long");
        let group = setlist::GroupRef { id: "g".into(), instance_id: Some("gi".into()), name: Some("Big".into()), kind: Some(setlist::GroupKind::Medley) };
        for i in 0..6 {
            let mut s = Song::jam(&format!("S{i}"), &format!("t{i}"));
            s.medley_override = None;
            s.group = (1..=5).contains(&i).then(|| group.clone());
            set.entries.push(Entry::Song(s));
        }
        let g = song_grid(&songs_of(&set, Position::start()));
        let (p, h) = (GRID_PITCH, GRID_HEADER);
        assert_eq!(
            g.tiles[1..].to_vec(),
            vec![(0, p + h), (1, p + h), (0, 2.0 * p + 2.0 * h), (1, 2.0 * p + 2.0 * h), (0, 3.0 * p + 3.0 * h)]
        );
        assert_eq!(
            g.bands.iter().map(|b| (b.col, b.cols, b.name.as_str(), b.current)).collect::<Vec<_>>(),
            [(0, 2, "Big", false), (0, 2, "", false), (0, 1, "", false)]
        );
        assert_eq!(g.add, (0, 4.0 * p + 3.0 * h), "ADD A SONG starts its own line after a medley");
    }

    #[test]
    fn a_set_without_medleys_keeps_two_songs_a_line() {
        let mut set = demo_set();
        for e in &mut set.entries {
            if let Entry::Song(s) = e {
                s.group = None;
            }
        }
        let g = song_grid(&songs_of(&set, Position::start()));
        assert!(g.bands.is_empty());
        assert_eq!(g.tiles.iter().map(|t| t.0).collect::<Vec<_>>(), [0, 1, 0, 1, 0, 1]);
        assert_eq!(g.add, (0, 3.0 * GRID_PITCH));
    }

    #[test]
    fn inside_a_medley_its_neighbour_songs_sit_beside_the_steps() {
        let set = long_medley();
        let v = perform(&set, Position { song: 3, step: 2 });
        let labels: Vec<&str> = v.strip.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels.first(), Some(&"◀ Neon Tide"));
        assert_eq!(labels.last(), Some(&"Slow River ▶"));
        assert_eq!(v.strip.len(), v.steps.len() + 2);
        assert_eq!((v.strip[0].song, v.strip.last().unwrap().song), (Some(2), Some(4)));
        assert!(v.strip[1..v.strip.len() - 1].iter().zip(&v.steps).all(|(a, b)| a == b), "the steps as they are");
        assert_eq!((v.medley_line.as_str(), v.medley_no), ("80s Medley · song 2 of 3", 2));
        // The first song of the medley has nothing before it.
        let first = perform(&set, Position { song: 2, step: 0 });
        assert_eq!(first.strip[0].song, None);
        assert_eq!(first.strip.last().unwrap().label, "Satellite Hearts ▶");
    }

    #[test]
    fn a_medley_song_played_whole_shows_the_whole_medley_in_the_strip() {
        let v = perform(&long_medley(), Position { song: 4, step: 0 });
        let cells: Vec<(&str, Option<usize>, StepState)> = v.strip.iter().map(|c| (c.label.as_str(), c.song, c.state)).collect();
        assert_eq!(cells, [("Neon Tide", Some(2), StepState::Past), ("Satellite Hearts", Some(3), StepState::Past), ("Slow River", None, StepState::Current)]);
        assert_eq!((v.medley_line.as_str(), v.medley_no), ("80s Medley · song 3 of 3", 3));
    }

    #[test]
    fn a_set_played_as_one_run_is_not_drawn_as_a_medley() {
        let mut set = demo_set();
        set.medley_mode = true;
        for e in &mut set.entries {
            if let Entry::Song(s) = e {
                s.group = None;
                s.section_marker = None;
            }
        }
        let rows = songs_of(&set, Position { song: 4, step: 0 });
        assert!(rows.iter().all(|r| r.run.is_none()));
        assert!(song_grid(&rows).bands.is_empty());
        let v = perform(&set, Position { song: 4, step: 0 });
        assert!(v.strip.len() <= 1 && v.medley_line.is_empty(), "the one-step layout, no medley line");
    }

    #[test]
    fn outside_a_medley_the_strip_is_the_steps() {
        let v = perform(&demo_set(), Position::start());
        assert_eq!(v.strip, v.steps);
        assert_eq!((v.medley_line.as_str(), v.medley_no), ("", 0));
        let whole = perform(&demo_set(), Position { song: 4, step: 0 });
        assert!(whole.strip.len() <= 1, "a song played whole outside a medley keeps the one-step layout");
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
