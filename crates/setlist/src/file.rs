// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A set from a plain file on the device, for anyone without a setlist service. Two forms:
//!
//! - `*.json`: a `Set` as the cache writes it (`format` 1).
//! - anything else: the text form below, meant to be written by hand.
//!
//! ```text
//! # A comment, at the start of a line or after a space ("C#m" is not one). Header lines come first.
//! title: Wedding 20 Dec
//! date: 2026-12-20
//! medley: off                     # on = songs run into each other unless a break or cue stops them
//!
//! == SET 1                        # section marker for the songs that follow; "==" alone clears it
//! Opening Song | key=C#m | bpm=128 | meter=4/4 | count-in=2 | end=stop
//!     Intro                       # indented lines are the song's steps, in the order they are played
//!     Verse | pc=5                # a program change for the step (ch, msb, lsb and label optional)
//!     Chorus | pc=12 | ch=2 | msb=0 | lsb=1 | label=A:13
//!     Verse                       # the same name again is the same step again
//! Ballad | bpm=72 | pc=3          # a song without steps can carry one program for the whole song
//! ! Break | 15                    # a break, with its length in minutes
//! > Speech by the bride           # a cue card
//! - Tune the guitar               # a plain line
//! << 90s Medley                   # songs up to ">>" are one group; "<< Name | bundle" stops between them
//! Medley Song One
//! Medley Song Two | medley=off    # this song stops before the next one, whatever the group says
//! >>
//! ```
//!
//! Song attributes: `key`, `bpm`, `meter`, `count-in`, `end` (stop, continue_click, advance), `medley`
//! (on, off), `id` (the key its sounds are saved under, when not the title's) and the program ones. Unknown attributes are errors, so a typo is caught before the gig.
//!
//! Ids come from the titles and step names, not from line numbers, so sounds saved for a song keep
//! following it when the order changes. Renaming a song or a step is a new song or step.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::*;
use crate::source::{Source, SourceError};

/// A set read from one file.
#[derive(Debug, Clone)]
pub struct FileSource {
    path: PathBuf,
}

impl FileSource {
    pub fn new(path: impl Into<PathBuf>) -> FileSource {
        FileSource { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads and parses the file.
    pub fn read(&self) -> Result<Set, FileError> {
        let text = fs::read_to_string(&self.path).map_err(|e| FileError::Io(self.path.clone(), e.kind()))?;
        if self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            let set: Set = serde_json::from_str(&text).map_err(|e| FileError::Json(e.to_string()))?;
            if set.format != FORMAT {
                return Err(FileError::Json(format!("format {} (this build reads {FORMAT})", set.format)));
            }
            Ok(set)
        } else {
            parse_text(&text)
        }
    }
}

impl Source for FileSource {
    fn name(&self) -> &str {
        "file"
    }

    /// One file holds one set, so `wanted` and `current` do not matter.
    fn fetch(&self, _wanted: Option<&str>, _current: Option<&Set>, _today: &str) -> Result<Set, SourceError> {
        Ok(self.read()?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    Io(PathBuf, std::io::ErrorKind),
    Json(String),
    /// A line of the text form that cannot be read, counted from 1.
    Line { line: usize, why: String },
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileError::Io(p, k) => write!(f, "{}: {k}", p.display()),
            FileError::Json(e) => write!(f, "setlist file: {e}"),
            FileError::Line { line, why } => write!(f, "setlist file, line {line}: {why}"),
        }
    }
}

impl std::error::Error for FileError {}

/// Lower case letters and digits joined by '-': the base of an id.
pub(crate) fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

/// "Title | k=v | k=v" -> title and attributes, in order.
fn split_attrs(s: &str) -> (String, Vec<(String, String)>) {
    let mut parts = s.split('|');
    let head = parts.next().unwrap_or("").trim().to_string();
    let attrs = parts
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), v.trim().to_string()),
            None => (p.trim().to_ascii_lowercase(), String::new()),
        })
        .collect();
    (head, attrs)
}

fn on_off(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" => Some(true),
        "off" | "no" | "false" => Some(false),
        _ => None,
    }
}

fn midi_byte(v: &str, max: u8, what: &str) -> Result<u8, String> {
    v.parse::<u8>().ok().filter(|n| *n <= max).ok_or_else(|| format!("{what} must be 0..{max}, not '{v}'"))
}

/// Takes the program attributes (pc, ch, msb, lsb, label) out of `attrs`.
fn take_program(attrs: &mut Vec<(String, String)>) -> Result<Option<Program>, String> {
    let mut pc = None;
    let mut channel = None;
    let mut msb = None;
    let mut lsb = None;
    let mut label = None;
    let mut rest = Vec::new();
    for (k, v) in attrs.drain(..) {
        match k.as_str() {
            "pc" => pc = Some(midi_byte(&v, 127, "pc")?),
            "ch" => {
                let c = midi_byte(&v, 16, "ch")?;
                if c == 0 {
                    return Err("ch must be 1..16".into());
                }
                channel = Some(c);
            }
            "msb" => msb = Some(midi_byte(&v, 127, "msb")?),
            "lsb" => lsb = Some(midi_byte(&v, 127, "lsb")?),
            "label" => label = Some(v),
            _ => rest.push((k, v)),
        }
    }
    *attrs = rest;
    match pc {
        None if channel.is_some() || msb.is_some() || lsb.is_some() || label.is_some() => {
            Err("ch, msb, lsb and label need a pc".into())
        }
        None => Ok(None),
        Some(pc) => Ok(Some(Program {
            label: label.unwrap_or_else(|| format!("PC {pc}")),
            wire: Some(Wire { channel, msb, lsb, pc }),
        })),
    }
}

struct Group {
    gref: GroupRef,
}

/// Parses the text form.
pub fn parse_text(text: &str) -> Result<Set, FileError> {
    let mut set = Set {
        format: FORMAT,
        setlist_id: String::new(),
        name: String::new(),
        date: None,
        synced_at: None,
        medley_mode: false,
        device: String::new(),
        entries: Vec::new(),
    };
    let mut section: Option<String> = None;
    let mut group: Option<Group> = None;
    let mut seen_song = false;
    let mut song_count: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_count: BTreeMap<String, usize> = BTreeMap::new();
    let mut notes = 0usize;

    for (n, raw) in text.lines().enumerate() {
        let line_no = n + 1;
        let err = |why: String| FileError::Line { line: line_no, why };
        // '#' starts a comment unless it is part of a word ("C#m", "#1 hit")
        let line = match raw.find(" #").or(if raw.trim_start().starts_with('#') { Some(0) } else { None }) {
            Some(i) => &raw[..i],
            None => raw,
        };
        if line.trim().is_empty() {
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        let t = line.trim();

        if indented {
            let Some(Entry::Song(song)) = set.entries.last_mut() else {
                return Err(err("a step must follow its song".into()));
            };
            let (name, mut attrs) = split_attrs(t);
            if name.is_empty() {
                return Err(err("a step needs a name".into()));
            }
            let program = take_program(&mut attrs).map_err(err)?;
            if let Some((k, _)) = attrs.first() {
                return Err(err(format!("unknown step attribute '{k}'")));
            }
            let id = format!("{}/{}", song.song_id, slug(&name));
            match song.steps.iter_mut().find(|s| s.step_id == id) {
                Some(existing) => {
                    if program.is_some() {
                        if existing.program.is_some() && existing.program != program {
                            return Err(err(format!("step '{name}' already has another program")));
                        }
                        existing.program = program;
                    }
                }
                None => song.steps.push(Step { step_id: id.clone(), name: Some(name), program }),
            }
            song.step_sequence.push(id);
            continue;
        }

        if !seen_song {
            if let Some((k, v)) = t.split_once(':') {
                let k = k.trim().to_ascii_lowercase();
                let v = v.trim();
                let header = match k.as_str() {
                    "title" | "name" => {
                        set.name = v.to_string();
                        true
                    }
                    "date" => {
                        let ok = v.len() == 10 && v.as_bytes()[4] == b'-' && v.as_bytes()[7] == b'-';
                        if !ok {
                            return Err(err(format!("date must be YYYY-MM-DD, not '{v}'")));
                        }
                        set.date = Some(v.to_string());
                        true
                    }
                    "medley" => {
                        set.medley_mode = on_off(v).ok_or_else(|| err(format!("medley must be on or off, not '{v}'")))?;
                        true
                    }
                    "device" => {
                        set.device = v.to_string();
                        true
                    }
                    "id" => {
                        set.setlist_id = v.to_string();
                        true
                    }
                    _ => false,
                };
                if header {
                    continue;
                }
            }
        }

        if let Some(rest) = t.strip_prefix("==") {
            let m = rest.trim();
            section = (!m.is_empty()).then(|| m.to_string());
            continue;
        }
        if let Some(rest) = t.strip_prefix("<<") {
            if group.is_some() {
                return Err(err("a group is still open: close it with '>>' first".into()));
            }
            let (name, attrs) = split_attrs(rest);
            if name.is_empty() {
                return Err(err("a group needs a name".into()));
            }
            let mut kind = GroupKind::Medley;
            for (k, _) in &attrs {
                match k.as_str() {
                    "medley" => kind = GroupKind::Medley,
                    "bundle" => kind = GroupKind::Bundle,
                    _ => return Err(err(format!("unknown group attribute '{k}'"))),
                }
            }
            let id = format!("file:group:{}", slug(&name));
            let c = group_count.entry(id.clone()).or_insert(0);
            *c += 1;
            group = Some(Group {
                gref: GroupRef { instance_id: Some(format!("{id}#{c}")), id, name: Some(name), kind: Some(kind) },
            });
            continue;
        }
        if t == ">>" {
            if group.take().is_none() {
                return Err(err("'>>' without a group".into()));
            }
            continue;
        }
        let note = |kind: NoteKind, body: &str, notes: &mut usize| {
            *notes += 1;
            let (text, attrs) = split_attrs(body);
            (format!("file:note:{notes}"), text, kind, attrs)
        };
        let made = if let Some(b) = t.strip_prefix('!') {
            Some(note(NoteKind::Break, b, &mut notes))
        } else if let Some(b) = t.strip_prefix('>') {
            Some(note(NoteKind::Cue, b, &mut notes))
        } else if let Some(b) = t.strip_prefix("- ") {
            Some(note(NoteKind::Line, b, &mut notes))
        } else {
            None
        };
        if let Some((id, text, kind, attrs)) = made {
            let mut break_seconds = None;
            for (k, _) in &attrs {
                match (kind, k.parse::<u32>()) {
                    (NoteKind::Break, Ok(min)) => break_seconds = Some(min * 60),
                    _ => return Err(err(format!("unknown note attribute '{k}'"))),
                }
            }
            set.entries.push(Entry::Note(Note { note_id: id, text, kind, break_seconds }));
            continue;
        }

        // a song
        seen_song = true;
        let (title, mut attrs) = split_attrs(t);
        if title.is_empty() {
            return Err(err("a song needs a title".into()));
        }
        let program = take_program(&mut attrs).map_err(err)?;
        let song_id = format!("file:{}", slug(&title));
        let c = song_count.entry(song_id.clone()).or_insert(0);
        *c += 1;
        let mut song = Song {
            entry_id: format!("{song_id}#{c}"),
            song_id: song_id,
            title,
            key: None,
            tempo: None,
            meter: None,
            count_in_bars: None,
            end_rule: EndRule::Stop,
            steps: Vec::new(),
            step_sequence: Vec::new(),
            program,
            chords: None,
            section_marker: section.clone(),
            group: group.as_ref().map(|g| g.gref.clone()),
            medley_override: None,
        };
        for (k, v) in attrs {
            match k.as_str() {
                "key" => song.key = Some(v),
                "bpm" | "tempo" => {
                    let b: f64 = v.parse().map_err(|_| err(format!("bpm must be a number, not '{v}'")))?;
                    if !(20.0..=400.0).contains(&b) {
                        return Err(err(format!("bpm must be 20..400, not '{v}'")));
                    }
                    song.tempo = Some(b);
                }
                "meter" => song.meter = Some(Meter::parse(&v).ok_or_else(|| err(format!("meter like 4/4, not '{v}'")))?),
                "count-in" => {
                    song.count_in_bars = Some(v.parse().map_err(|_| err(format!("count-in must be bars, not '{v}'")))?)
                }
                "end" => {
                    song.end_rule = match v.as_str() {
                        "stop" => EndRule::Stop,
                        "continue_click" | "continue-click" => EndRule::ContinueClick,
                        "advance" => EndRule::Advance,
                        _ => return Err(err(format!("end must be stop, continue_click or advance, not '{v}'"))),
                    }
                }
                "medley" => song.medley_override = Some(on_off(&v).ok_or_else(|| err(format!("medley must be on or off, not '{v}'")))?),
                // The key the song's sounds are saved under, when it is not the title's: a song made
                // on the MPC (a Jam) keeps its sounds through an export and an import.
                "id" if !v.is_empty() => {
                    song.entry_id = format!("{v}#{c}");
                    song.song_id = v;
                }
                _ => return Err(err(format!("unknown song attribute '{k}'"))),
            }
        }
        set.entries.push(Entry::Song(song));
    }
    if group.is_some() {
        return Err(FileError::Line { line: text.lines().count(), why: "a group is not closed with '>>'".into() });
    }
    if set.setlist_id.is_empty() {
        set.setlist_id = format!("file:{}", slug(if set.name.is_empty() { "set" } else { &set.name }));
    }
    if set.name.is_empty() {
        set.name = "Setlist".into();
    }
    Ok(set)
}

/// The set in the text form, for a person to read and edit (an export to a USB stick or card).
/// `parse_text` reads it back to the same songs, steps and ids; what the text form has no words
/// for (chord charts, step programs' bank bytes beyond `pc`) stays out. Ours (2026-12-11).
pub fn write_text(set: &Set) -> String {
    let mut out = String::new();
    // One line, no attribute bar, and no " #" (a comment); "C#m" stays.
    let one = |s: &str| s.replace(['\n', '\r', '|'], " ").replace(" #", " ").trim().to_string();
    out.push_str(&format!("title: {}\n", one(&set.name)));
    if let Some(d) = &set.date {
        out.push_str(&format!("date: {d}\n"));
    }
    if set.medley_mode {
        out.push_str("medley: on\n");
    }
    if !set.setlist_id.is_empty() {
        out.push_str(&format!("id: {}\n", one(&set.setlist_id)));
    }
    let mut section: Option<String> = None;
    let mut group: Option<String> = None;
    for e in &set.entries {
        let (marker, gid) = match e {
            Entry::Song(s) => (s.section_marker.clone(), s.group.as_ref().and_then(|g| g.instance_id.clone().or(Some(g.id.clone())))),
            Entry::Note(_) => (section.clone(), None),
        };
        if group.is_some() && group != gid {
            out.push_str(">>\n");
            group = None;
        }
        if marker != section {
            out.push_str(&match &marker {
                Some(m) => format!("\n== {}\n", one(m)),
                None => "\n==\n".into(),
            });
            section = marker;
        }
        match e {
            Entry::Note(n) => {
                let t = one(&n.text);
                out.push_str(&match n.kind {
                    NoteKind::Break => match n.break_seconds.filter(|s| *s > 0) {
                        Some(sec) => format!("! {t} | {}\n", sec.div_ceil(60)),
                        None => format!("! {t}\n"),
                    },
                    NoteKind::Cue => format!("> {t}\n"),
                    NoteKind::Line => format!("- {t}\n"),
                });
            }
            Entry::Song(s) => {
                if group.is_none() {
                    if let (Some(g), Some(id)) = (&s.group, &gid) {
                        let name = one(g.name.as_deref().unwrap_or("Group"));
                        let bundle = if g.kind == Some(GroupKind::Bundle) { " | bundle" } else { "" };
                        out.push_str(&format!("<< {name}{bundle}\n"));
                        group = Some(id.clone());
                    }
                }
                let mut line = one(&s.title);
                let mut attr = |k: &str, v: String| line.push_str(&format!(" | {k}={v}"));
                if let Some(k) = &s.key {
                    attr("key", one(k));
                }
                if let Some(t) = s.tempo {
                    attr("bpm", format!("{t}"));
                }
                if let Some(m) = s.meter {
                    attr("meter", format!("{}/{}", m.beats, m.unit));
                }
                if let Some(c) = s.count_in_bars {
                    attr("count-in", c.to_string());
                }
                match s.end_rule {
                    EndRule::Stop => {}
                    EndRule::ContinueClick => attr("end", "continue_click".into()),
                    EndRule::Advance => attr("end", "advance".into()),
                }
                if let Some(m) = s.medley_override {
                    attr("medley", if m { "on" } else { "off" }.into());
                }
                if let Some(pc) = s.program.as_ref().and_then(|p| p.wire) {
                    attr("pc", pc.pc.to_string());
                }
                if s.song_id != format!("file:{}", slug(&s.title)) {
                    attr("id", one(&s.song_id));
                }
                out.push_str(&line);
                out.push('\n');
                for id in &s.step_sequence {
                    let name = s.step(id).and_then(|st| st.name.clone()).unwrap_or_else(|| "Step".into());
                    out.push_str(&format!("    {}\n", one(&name)));
                }
            }
        }
    }
    if group.is_some() {
        out.push_str(">>\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("Don't Stop Me Now!"), "don-t-stop-me-now");
        assert_eq!(slug("  "), "_");
        assert_eq!(slug("Één"), "één");
    }
}
