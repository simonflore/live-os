// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sample desk: the brain's side of the Samples, Chop and Clean screens (`docs/samples.md`).
//! It browses the sources, imports, holds the sample being edited with its undo, and renders
//! slices into the buffers the engine's sampler plays (cached, so a step change only builds a kit
//! from buffers already made). It knows nothing of songs: Send hands back pad assignments for the
//! brain to store.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::sampler::{Buf, Follow, Kit, Mode, Pad, PadMidi, Sync, Timing, PREVIEW};
use rig::samples::{ChopMode, CleanView, Dest, EditView, EntryView, MidiKind, PadAssign, PadMode, Press, SampleOp, SamplesView, SourceView, Then, Wave};
use samples::{chop, clean, media, Audio, Clean, Library, Sample, RATE};

/// Columns in the waveform the screen draws.
pub const WAVE_COLUMNS: usize = 616;
const UNDO_DEPTH: usize = 64;

struct Edit {
    id: String,
    meta: Sample,
    audio: Arc<Audio>,
    mono: Arc<Vec<f32>>,
    selected: usize,
    mode: ChopMode,
    sensitivity: f32,
    beats: f32,
    parts: usize,
    window: (u64, u64),
    whole: bool,
    undo: Vec<Sample>,
    redo: Vec<Sample>,
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Folder(PathBuf),
    File(PathBuf),
    Sample(String),
}

/// What the brain does after an op.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effect {
    /// The kit changed (preview or the chop kit): send a new one.
    pub kit: bool,
    /// Hit this kit pad now (the preview is `PREVIEW`), velocity 0 stops it.
    pub hit: Option<(usize, u8)>,
    /// Store these pads: (assignments, for the whole song).
    pub send: Option<(Vec<PadAssign>, bool)>,
}

pub struct Desk {
    pub lib: Library,
    pub inbox: PathBuf,
    audio: HashMap<String, Arc<Audio>>,
    bufs: HashMap<String, Arc<Buf>>,
    source: String,
    root: Option<PathBuf>,
    dir: Option<PathBuf>,
    items: Vec<(Item, String)>,
    ticked: BTreeSet<usize>,
    selected: usize,
    edit: Option<Edit>,
    preview: Option<Arc<Buf>>,
    /// What the preview plays: None the whole sample, Some(i) a slice. Its start frame.
    preview_of: Option<(Option<usize>, u64)>,
    pub playhead: Option<u64>,
    message: String,
    pub drop_url: String,
    /// The view or the wave changed since last taken.
    view_due: bool,
    wave_due: bool,
}

impl Desk {
    pub fn new(lib: Library, inbox: PathBuf) -> Desk {
        let mut d = Desk {
            lib,
            inbox,
            audio: HashMap::new(),
            bufs: HashMap::new(),
            source: "library".into(),
            root: None,
            dir: None,
            items: Vec::new(),
            ticked: BTreeSet::new(),
            selected: 0,
            edit: None,
            preview: None,
            preview_of: None,
            playhead: None,
            message: String::new(),
            drop_url: String::new(),
            view_due: true,
            wave_due: true,
        };
        d.relist();
        d
    }

    pub fn editing(&self) -> Option<&str> {
        self.edit.as_ref().map(|e| e.id.as_str())
    }

    /// Slices of the edited sample (0 when nothing is edited).
    /// The slice picked in the editor.
    pub fn selected_slice(&self) -> Option<usize> {
        self.edit.as_ref().map(|e| e.selected)
    }

    pub fn slices_len(&self) -> usize {
        self.edit.as_ref().map_or(0, |e| e.meta.playable().len())
    }

    pub fn chop_mode(&self) -> Option<ChopMode> {
        self.edit.as_ref().map(|e| e.mode)
    }

    fn sources(&self) -> Vec<SourceView> {
        let drives = media::drives();
        let drive = |k: media::Kind| drives.iter().find(|d| d.kind == k);
        let inbox_n = media::list(&self.inbox).iter().filter(|e| !e.folder).count();
        let lib_n = self.lib.list().len();
        let mut v = Vec::new();
        for (src, kind, label) in [("usb", media::Kind::Usb, "USB stick"), ("sd", media::Kind::Sd, "SD card")] {
            let d = drive(kind);
            v.push(SourceView { source: src.into(), label: label.into(), detail: d.map_or("Nothing in".into(), |d| d.label.clone()), present: d.is_some() });
        }
        v.push(SourceView { source: "web".into(), label: "From phone or Mac".into(), detail: if inbox_n > 0 { format!("{inbox_n} waiting") } else { "Drop page".into() }, present: true });
        v.push(SourceView { source: "library".into(), label: "My samples".into(), detail: format!("{lib_n} samples"), present: true });
        v
    }

    fn relist(&mut self) {
        self.items.clear();
        self.ticked.clear();
        self.selected = 0;
        match self.source.as_str() {
            "library" => {
                for (id, s) in self.lib.list() {
                    let detail = format!("{:.1} s", s.frames as f64 / RATE as f64);
                    self.items.push((Item::Sample(id), format!("{}\u{1f}{detail}", s.name)));
                }
            }
            _ => {
                if let Some(dir) = &self.dir {
                    for e in media::list(dir) {
                        let it = if e.folder { Item::Folder(e.path) } else { Item::File(e.path) };
                        self.items.push((it, e.name));
                    }
                }
            }
        }
        self.view_due = true;
    }

    fn set_source(&mut self, source: &str) {
        self.source = source.to_string();
        let root = match source {
            "usb" => media::drives().into_iter().find(|d| d.kind == media::Kind::Usb).map(|d| d.path),
            "sd" => media::drives().into_iter().find(|d| d.kind == media::Kind::Sd).map(|d| d.path),
            "web" => {
                let _ = std::fs::create_dir_all(&self.inbox);
                Some(self.inbox.clone())
            }
            _ => None,
        };
        self.root = root.clone();
        self.dir = root;
        if source != "library" && self.dir.is_none() {
            self.message = "Nothing in".into();
        }
        self.relist();
    }

    /// Browse a folder directly (tests, and a drive given on the command line).
    pub fn browse(&mut self, source: &str, dir: &Path) {
        self.source = source.into();
        self.root = Some(dir.to_path_buf());
        self.dir = Some(dir.to_path_buf());
        self.relist();
    }

    fn library_audio(&mut self, id: &str) -> Result<Arc<Audio>, String> {
        if let Some(a) = self.audio.get(id) {
            return Ok(a.clone());
        }
        let a = Arc::new(self.lib.audio(id)?);
        self.audio.insert(id.to_string(), a.clone());
        Ok(a)
    }

    /// The buffer for slice `slice` of sample `id` with its clean settings (cached).
    pub fn buf(&mut self, id: &str, slice: usize) -> Option<Arc<Buf>> {
        let meta = if self.edit.as_ref().is_some_and(|e| e.id == id) { self.edit.as_ref()?.meta.clone() } else { self.lib.meta(id).ok()? };
        let s = meta.playable().get(slice)?.clone();
        let c = meta.clean_for(slice);
        let key = format!("{id}#{}-{}#{}", s.start, s.end, serde_json::to_string(&c).unwrap_or_default());
        if let Some(b) = self.bufs.get(&key) {
            return Some(b.clone());
        }
        let audio = self.library_audio(id).ok()?;
        let r = clean::render(&audio, s.start as usize, s.end as usize, &c);
        let b = Arc::new(Buf::from_planar(&r.chans));
        if self.bufs.len() > 512 {
            self.bufs.clear(); // kits hold their own references
        }
        self.bufs.insert(key, b.clone());
        Some(b)
    }

    /// A kit from pad assignments (the song's pads), with the preview if one is loaded. `time`
    /// gives the song's bar and finds a MIDI pad's device.
    pub fn kit(&mut self, pads: &[PadAssign], time: &KitTime) -> Box<Kit> {
        let mut k = Kit::default();
        for p in pads {
            let Some(slot) = (p.pad as usize).lt(&PREVIEW).then_some(p.pad as usize) else { continue };
            let midi = p.midi.as_ref().and_then(|m| pad_midi(m, p.mode, time));
            if p.midi.is_some() {
                // A MIDI pad without its device plugged in does nothing.
                let Some(midi) = midi else { continue };
                k.pads[slot] = Pad { buf: None, gain: 0.0, speed: 1.0, pan: 0.0, mode: mode_of(p.mode), choke: 0, timing: timing(p, None, time, Some(midi)) };
                continue;
            }
            let Some(buf) = self.buf(&p.sample, p.slice) else { continue };
            let seconds = buf.frames() as f32 / RATE as f32;
            let tempo = self.lib.meta(&p.sample).ok().and_then(|m| m.tempo);
            k.pads[slot] = Pad {
                buf: Some(buf),
                gain: clean::db_to_gain(p.level_db),
                speed: 2f32.powf(p.pitch as f32 / 12.0),
                pan: p.pan,
                mode: mode_of(p.mode),
                choke: p.choke,
                timing: timing(p, Some((seconds, tempo)), time, None),
            };
        }
        k.pads[PREVIEW] = Pad { buf: self.preview.clone(), gain: 1.0, speed: 1.0, pan: 0.0, mode: Mode::OneShot, choke: 0, timing: Timing::default() };
        Box::new(k)
    }

    /// A library sample's name and how many slices it plays as.
    pub fn sample_name(&mut self, id: &str) -> Option<(String, usize)> {
        let m = if self.edit.as_ref().is_some_and(|e| e.id == id) { self.edit.as_ref()?.meta.clone() } else { self.lib.meta(id).ok()? };
        Some((m.name.clone(), m.playable().len()))
    }

    /// A loop's length in bars as it plays: its own, else from its length and tempo.
    pub fn loop_bars(&mut self, p: &PadAssign, bar_beats: f32) -> f32 {
        if p.bars > 0.0 {
            return p.bars;
        }
        let Some(buf) = self.buf(&p.sample, p.slice) else { return 1.0 };
        let tempo = self.lib.meta(&p.sample).ok().and_then(|m| m.tempo);
        rig::samples::loop_bars(buf.frames() as f32 / RATE as f32, tempo, bar_beats)
    }

    /// The kit the Chop screen plays: slice i on pad i (bank A onward), plus the preview.
    pub fn chop_kit(&mut self) -> Box<Kit> {
        let Some(e) = &self.edit else { return self.kit(&[], &KitTime::default()) };
        let id = e.id.clone();
        let n = e.meta.playable().len().min(64);
        let pads: Vec<PadAssign> = (0..n).map(|i| PadAssign::new(i as u8, &id, i)).collect();
        self.kit(&pads, &KitTime::default())
    }

    fn open_edit(&mut self, id: &str) -> Result<(), String> {
        let meta = self.lib.meta(id)?;
        let audio = self.library_audio(id)?;
        let mono = Arc::new(audio.mono());
        let frames = meta.frames;
        self.edit = Some(Edit {
            id: id.to_string(),
            meta,
            audio,
            mono,
            selected: 0,
            mode: ChopMode::Tap,
            sensitivity: 0.5,
            beats: 1.0,
            parts: 8,
            window: (0, frames),
            whole: true,
            undo: Vec::new(),
            redo: Vec::new(),
        });
        self.preview = None;
        self.preview_of = None;
        self.wave_due = true;
        Ok(())
    }

    /// Keep the edit before a change, for Undo.
    fn checkpoint(&mut self) {
        if let Some(e) = &mut self.edit {
            e.undo.push(e.meta.clone());
            if e.undo.len() > UNDO_DEPTH {
                e.undo.remove(0);
            }
            e.redo.clear();
        }
    }

    fn save_edit(&mut self) {
        if let Some(e) = &self.edit {
            if let Err(err) = self.lib.save(&e.id, &e.meta) {
                self.message = err;
            }
        }
    }

    /// Replace the slices from the current mode (Transient, Grid, Even).
    fn rechop(&mut self) {
        let Some(e) = &mut self.edit else { return };
        let (a, b) = e.meta.range();
        e.meta.slices = match e.mode {
            ChopMode::Tap => return,
            ChopMode::Transient => chop::transients(&e.mono, RATE, a, b, e.sensitivity),
            ChopMode::Grid => chop::grid(a, b, RATE, e.meta.tempo.unwrap_or(120.0), e.beats),
            ChopMode::Even => chop::even(a, b, e.parts),
        };
        e.selected = e.selected.min(e.meta.slices.len().saturating_sub(1));
    }

    fn setting_text(e: &Edit) -> String {
        match e.mode {
            ChopMode::Tap => String::new(),
            ChopMode::Transient => format!("{:.0} %", e.sensitivity * 100.0),
            ChopMode::Grid => match e.beats {
                b if b < 1.0 => format!("1/{} beat", (1.0 / b).round()),
                b if b == 1.0 => "1 beat".into(),
                b if b % 4.0 == 0.0 => format!("{} bar{}", b / 4.0, if b == 4.0 { "" } else { "s" }),
                b => format!("{b} beats"),
            },
            ChopMode::Even => format!("{} parts", e.parts),
        }
    }

    /// Load a preview buffer of the edited sample: the whole used range, or one slice.
    fn load_preview(&mut self, slice: Option<usize>) -> bool {
        let Some(e) = &self.edit else { return false };
        let (a, b, c) = match slice {
            None => {
                let (a, b) = e.meta.range();
                (a, b, e.meta.clean)
            }
            Some(i) => match e.meta.playable().get(i) {
                Some(s) => (s.start, s.end, e.meta.clean_for(i)),
                None => return false,
            },
        };
        // The whole sample previews without fades or reverse, so taps land where they sound.
        let c = if slice.is_none() { Clean { fade_in: 0, fade_out: 0, reverse: false, ..c } } else { c };
        let r = clean::render(&e.audio, a as usize, b as usize, &c);
        self.preview = Some(Arc::new(Buf::from_planar(&r.chans)));
        self.preview_of = Some((slice, a));
        true
    }

    /// Where the preview is, as a frame of the sample.
    pub fn preview_frame(&self, at: u64) -> Option<u64> {
        self.preview_of.map(|(_, start)| start + at)
    }

    /// A chop pad hit (PAD 1..=16 on bank A) while the preview plays at `at` (its own frames).
    pub fn tap(&mut self, pad: u8, velocity: u8, at: Option<u64>) -> Effect {
        let mut fx = Effect::default();
        if velocity == 0 {
            return fx;
        }
        let playing_whole = matches!(self.preview_of, Some((None, _))) && at.is_some();
        // Not on an empty range (a damaged meta file): there is nowhere to cut.
        let tap_mode = self.edit.as_ref().is_some_and(|e| e.mode == ChopMode::Tap && !empty_range(&e.meta));
        if playing_whole && tap_mode {
            let frame = self.preview_frame(at.unwrap_or(0)).unwrap_or(0);
            self.checkpoint();
            let e = self.edit.as_mut().unwrap();
            let (a, b) = e.meta.range();
            if e.meta.slices.is_empty() {
                e.meta.slices.push(samples::Slice { start: a, end: b, clean: None });
            }
            let i = chop::tap(&mut e.meta.slices, frame.clamp(a, b.saturating_sub(1)), b, RATE);
            // The first tap after the start replaces the whole-sample slice's start only if it
            // is the first marker: keep a lead-in slice before it (pad 1 is the lead-in).
            e.selected = i;
            self.save_edit();
            self.view_due = true;
            self.wave_due = false;
            fx.kit = true;
            return fx;
        }
        let i = pad.saturating_sub(1) as usize;
        if let Some(e) = &mut self.edit {
            if i < e.meta.playable().len() {
                e.selected = i;
                self.view_due = true;
                fx.hit = Some((i, velocity));
            }
        }
        fx
    }

    pub fn op(&mut self, op: SampleOp) -> Effect {
        let mut fx = Effect::default();
        self.view_due = true;
        self.message.clear();
        match op {
            SampleOp::Source { source } => self.set_source(&source),
            SampleOp::Open { index } => match self.items.get(index).map(|x| x.0.clone()) {
                Some(Item::Folder(p)) => {
                    self.dir = Some(p);
                    self.relist();
                }
                Some(Item::File(p)) => {
                    self.selected = index;
                    match samples::decode::decode(&p).and_then(|a| samples::decode::resample(a.at_most_stereo(), RATE)) {
                        Ok(a) => {
                            self.preview = Some(Arc::new(Buf::from_planar(&a.chans)));
                            self.preview_of = None;
                            fx.kit = true;
                            fx.hit = Some((PREVIEW, 127));
                        }
                        Err(e) => self.message = e,
                    }
                }
                Some(Item::Sample(id)) => {
                    self.selected = index;
                    if let Some(b) = self.buf(&id, 0) {
                        self.preview = Some(b);
                        self.preview_of = None;
                        fx.kit = true;
                        fx.hit = Some((PREVIEW, 127));
                    }
                }
                None => {}
            },
            SampleOp::Hear { path } => {
                // Only the library's previews: the screen asks for files it fetched itself.
                let p = Path::new(&path);
                let ok = p.is_absolute() && p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == ".previews") && !p.components().any(|c| matches!(c, std::path::Component::ParentDir));
                if !ok {
                    self.message = "not a preview".into();
                } else {
                    match samples::decode::decode(p).and_then(|a| samples::decode::resample(a.at_most_stereo(), RATE)) {
                        Ok(a) => {
                            self.preview = Some(Arc::new(Buf::from_planar(&a.chans)));
                            self.preview_of = None;
                            fx.kit = true;
                            fx.hit = Some((PREVIEW, 127));
                        }
                        Err(e) => self.message = e,
                    }
                }
            }
            SampleOp::Up => {
                if let (Some(d), Some(root)) = (&self.dir, &self.root) {
                    if d != root {
                        self.dir = d.parent().map(Path::to_path_buf);
                        self.relist();
                    }
                }
            }
            SampleOp::Tick { index } => {
                if !self.ticked.remove(&index) && matches!(self.items.get(index), Some((Item::File(_), _))) {
                    self.ticked.insert(index);
                }
            }
            SampleOp::TickAll => {
                let files: Vec<usize> = (0..self.items.len()).filter(|&i| matches!(self.items[i].0, Item::File(_))).collect();
                if files.iter().all(|i| self.ticked.contains(i)) {
                    self.ticked.clear();
                } else {
                    self.ticked = files.into_iter().collect();
                }
            }
            SampleOp::Import => {
                let mut picks: Vec<usize> = self.ticked.iter().copied().collect();
                if picks.is_empty() {
                    picks.push(self.selected);
                }
                let mut first = None;
                let (mut ok, mut failed) = (0, Vec::new());
                for i in picks {
                    if let Some((Item::File(p), name)) = self.items.get(i).cloned() {
                        match self.lib.import(&p) {
                            Ok(id) => {
                                ok += 1;
                                first.get_or_insert(id);
                                if self.source == "web" {
                                    let _ = std::fs::remove_file(&p); // the inbox empties as it imports
                                }
                            }
                            Err(e) => failed.push(format!("{name}: {e}")),
                        }
                    }
                }
                self.message = match (ok, failed.first()) {
                    (_, Some(f)) => f.clone(),
                    (1, None) => "Imported".into(),
                    (n, None) => format!("Imported {n}"),
                };
                if let Some(id) = first {
                    if let Err(e) = self.open_edit(&id) {
                        self.message = e;
                    }
                    fx.kit = true;
                }
                self.relist();
            }
            SampleOp::Edit { id } => {
                if let Err(e) = self.open_edit(&id) {
                    self.message = e;
                }
                fx.kit = true;
            }
            SampleOp::Play { slice } => {
                let again = self.preview_of.map(|p| p.0) == Some(slice) && self.playhead.is_some();
                if again {
                    fx.hit = Some((PREVIEW, 0));
                    fx.kit = false;
                    self.stop_preview_now(&mut fx);
                } else if self.load_preview(slice) {
                    fx.kit = true;
                    fx.hit = Some((PREVIEW, 127));
                }
            }
            SampleOp::Stop | SampleOp::Close => {
                self.stop_preview_now(&mut fx);
                if matches!(op, SampleOp::Close) {
                    self.edit = None;
                    self.relist();
                }
            }
            SampleOp::Mode { mode } => {
                if let Some(e) = &mut self.edit {
                    if e.mode != mode {
                        e.mode = mode;
                        if mode != ChopMode::Tap {
                            self.checkpoint();
                            self.rechop();
                            self.save_edit();
                            fx.kit = true;
                        }
                    }
                }
            }
            SampleOp::Setting { delta } => {
                if let Some(e) = &mut self.edit {
                    match e.mode {
                        ChopMode::Tap => {}
                        ChopMode::Transient => e.sensitivity = (e.sensitivity + delta as f32 * 0.05).clamp(0.0, 1.0),
                        ChopMode::Grid => {
                            const STEPS: [f32; 7] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0];
                            let i = STEPS.iter().position(|&b| b == e.beats).unwrap_or(2) as i32;
                            e.beats = STEPS[(i + delta).clamp(0, 6) as usize];
                        }
                        ChopMode::Even => {
                            const PARTS: [usize; 6] = [2, 4, 8, 16, 32, 64];
                            let i = PARTS.iter().position(|&p| p == e.parts).unwrap_or(2) as i32;
                            e.parts = PARTS[(i + delta).clamp(0, 5) as usize];
                        }
                    }
                    if e.mode != ChopMode::Tap {
                        self.checkpoint();
                        self.rechop();
                        self.save_edit();
                        fx.kit = true;
                    }
                }
            }
            SampleOp::Tap { frame } => {
                let room = self.edit.as_ref().is_some_and(|e| !empty_range(&e.meta)); // nowhere to cut otherwise
                if let Some(at) = frame.or(self.playhead.and_then(|p| self.preview_frame(p))).filter(|_| room) {
                    self.checkpoint();
                    if let Some(e) = &mut self.edit {
                        let (a, b) = e.meta.range();
                        if e.meta.slices.is_empty() {
                            e.meta.slices.push(samples::Slice { start: a, end: b, clean: None });
                        }
                        e.selected = chop::tap(&mut e.meta.slices, at.clamp(a, b.saturating_sub(1)), b, RATE);
                    }
                    self.save_edit();
                    fx.kit = true;
                }
            }
            SampleOp::Select { slice } => {
                if let Some(e) = &mut self.edit {
                    e.selected = slice.min(e.meta.playable().len().saturating_sub(1));
                    fx.hit = Some((e.selected, 127));
                }
            }
            SampleOp::Remove => {
                self.checkpoint();
                if let Some(e) = &mut self.edit {
                    if e.meta.slices.len() > 1 {
                        chop::remove(&mut e.meta.slices, e.selected);
                        e.selected = e.selected.saturating_sub(1);
                    }
                }
                self.save_edit();
                fx.kit = true;
            }
            SampleOp::Nudge { end, frames } => {
                self.checkpoint();
                if let Some(e) = &mut self.edit {
                    let (a, b) = e.meta.range();
                    if e.meta.slices.is_empty() {
                        e.meta.slices.push(samples::Slice { start: a, end: b, clean: None });
                    }
                    let i = e.selected.min(e.meta.slices.len() - 1);
                    let e_old = e.meta.slices.clone();
                    let shift = |v: u64| (v as i64 + frames).clamp(a as i64, b as i64) as u64;
                    let s = &mut e.meta.slices;
                    if end {
                        let hi = s.get(i + 1).map_or(b, |n| n.end.saturating_sub(1));
                        let new = shift(s[i].end).clamp(s[i].start + 1, hi);
                        if let Some(n) = s.get_mut(i + 1).filter(|n| n.start == s_end_of(&e_old, i)) {
                            n.start = new;
                        }
                        s[i].end = new;
                    } else {
                        let lo = if i > 0 { s[i - 1].start + 1 } else { a };
                        let new = shift(s[i].start).clamp(lo, s[i].end.saturating_sub(1));
                        if i > 0 && s[i - 1].end == s[i].start {
                            s[i - 1].end = new;
                        }
                        s[i].start = new;
                    }
                }
                self.save_edit();
                fx.kit = true;
            }
            SampleOp::Snap => {
                self.checkpoint();
                if let Some(e) = &mut self.edit {
                    if let Some(s) = e.meta.slices.get(e.selected).cloned() {
                        let z = chop::snap_zero(&e.mono, s.start as usize, RATE as usize / 100) as u64;
                        let i = e.selected;
                        if i > 0 && e.meta.slices[i - 1].end == s.start {
                            e.meta.slices[i - 1].end = z;
                        }
                        e.meta.slices[i].start = z.min(s.end.saturating_sub(1));
                    }
                }
                self.save_edit();
                fx.kit = true;
            }
            SampleOp::Zoom { delta } => {
                // A sample of no length (a damaged meta file) has nothing to zoom into.
                if let Some(e) = self.edit.as_mut().filter(|e| !empty_range(&e.meta)) {
                    let (a, b) = e.meta.range();
                    let full = (b - a).max(1);
                    let cur = (e.window.1 - e.window.0).max(1);
                    let want = if delta > 0 { cur / 2 } else { cur * 2 }.clamp((RATE as u64 / 20).min(full), full);
                    let centre = e.meta.playable().get(e.selected).map_or(a + full / 2, |s| (s.start + s.end) / 2);
                    let lo = centre.saturating_sub(want / 2).max(a).min(b - want);
                    e.window = (lo, lo + want);
                    self.wave_due = true;
                }
            }
            SampleOp::Undo | SampleOp::Redo => {
                if let Some(e) = &mut self.edit {
                    let (from, to) = if matches!(op, SampleOp::Undo) { (&mut e.undo, &mut e.redo) } else { (&mut e.redo, &mut e.undo) };
                    if let Some(m) = from.pop() {
                        to.push(std::mem::replace(&mut e.meta, m));
                        e.selected = e.selected.min(e.meta.playable().len().saturating_sub(1));
                    }
                }
                self.save_edit();
                self.wave_due = true;
                fx.kit = true;
            }
            SampleOp::Whole { whole } => {
                if let Some(e) = &mut self.edit {
                    e.whole = whole;
                }
            }
            SampleOp::Tool { tool, delta } => {
                self.checkpoint();
                self.tool(&tool, delta);
                self.save_edit();
                self.wave_due = true;
                fx.kit = true;
                // Hear the result at once.
                if let Some(e) = &self.edit {
                    let slice = if e.whole { None } else { Some(e.selected) };
                    if self.load_preview(slice) {
                        fx.hit = Some((PREVIEW, 127));
                    }
                }
            }
            SampleOp::Send { dest, pad, song } => {
                if let Some(e) = &self.edit {
                    let id = e.id.clone();
                    let assigns: Vec<PadAssign> = match dest {
                        Dest::Pads => (0..e.meta.playable().len()).filter_map(|i| u8::try_from(pad as usize + i).ok().filter(|&p| p < rig::samples::PADS).map(|p| PadAssign::new(p, &id, i))).collect(),
                        Dest::One | Dest::Loop => {
                            // The whole sample as one slice: only possible without slices, or
                            // slice 0 if the sample has one slice.
                            let mut a = PadAssign::new(pad.min(rig::samples::PADS - 1), &id, 0);
                            if dest == Dest::Loop {
                                a.mode = PadMode::Loop;
                            }
                            vec![a]
                        }
                    };
                    match assigns.as_slice() {
                        [] => self.message = "No pad in range".into(),
                        [one] => {
                            self.message = format!("On pad {}", pad_name(one.pad));
                            fx.send = Some((assigns, song));
                        }
                        [first, .., last] => {
                            self.message = format!("On pads {}-{}", pad_name(first.pad), pad_name(last.pad));
                            fx.send = Some((assigns, song));
                        }
                    }
                }
            }
            // The pad board's: the brain's (`brain::board`).
            SampleOp::PadSelect { .. } | SampleOp::PadSet { .. } | SampleOp::PadMidi { .. } | SampleOp::PadClear { .. } => {}
            SampleOp::Delete { id } => {
                if self.edit.as_ref().is_some_and(|e| e.id == id) {
                    self.edit = None;
                }
                self.audio.remove(&id);
                self.message = match self.lib.remove(&id) {
                    Ok(()) => "In the trash".into(),
                    Err(e) => e,
                };
                self.relist();
            }
        }
        fx
    }

    fn stop_preview_now(&mut self, fx: &mut Effect) {
        fx.hit = Some((PREVIEW, 0));
        self.playhead = None;
    }

    fn tool(&mut self, tool: &str, delta: i32) {
        let Some(e) = &mut self.edit else { return };
        let i = e.selected.min(e.meta.playable().len().saturating_sub(1));
        let whole = e.whole || e.meta.slices.is_empty();
        let mut c = if whole { e.meta.clean } else { e.meta.clean_for(i) };
        match tool {
            "trim" => {
                // Whole: the used range becomes the selected slice's; a slice: no change (its
                // range is its trim).
                if let Some(s) = e.meta.playable().get(i).cloned() {
                    e.meta.trim = Some((s.start, s.end));
                    e.meta.slices.retain(|x| x.end > s.start && x.start < s.end);
                    for x in e.meta.slices.iter_mut() {
                        x.start = x.start.max(s.start);
                        x.end = x.end.min(s.end);
                    }
                    e.window = (s.start, s.end);
                }
                return;
            }
            "silence" => {
                let (a, b) = if whole { e.meta.range() } else { e.meta.playable().get(i).map_or(e.meta.range(), |s| (s.start, s.end)) };
                let (s, t) = clean::silence_bounds(&e.audio, a as usize, b as usize);
                if t > s {
                    if whole {
                        e.meta.trim = Some((s as u64, t as u64));
                        for x in e.meta.slices.iter_mut() {
                            x.start = x.start.max(s as u64);
                            x.end = x.end.min(t as u64);
                        }
                        e.meta.slices.retain(|x| x.end > x.start);
                        e.window = (s as u64, t as u64);
                    } else if let Some(x) = e.meta.slices.get_mut(i) {
                        x.start = s as u64;
                        x.end = t as u64;
                    }
                }
                return;
            }
            "normalize" => c.normalize = !c.normalize,
            "reverse" => c.reverse = !c.reverse,
            "mono" => c.mono = !c.mono,
            "gain" => c.gain_db = (c.gain_db + delta as f32 * 0.5).clamp(-24.0, 24.0),
            "fade_in" => c.fade_in = (c.fade_in as i64 + delta as i64 * (RATE as i64 / 100)).max(0) as u64,
            "fade_out" => c.fade_out = (c.fade_out as i64 + delta as i64 * (RATE as i64 / 100)).max(0) as u64,
            "reset" => {
                c = Clean::default();
                if whole {
                    e.meta.trim = None;
                    e.window = (0, e.meta.frames);
                }
            }
            _ => return,
        }
        if whole {
            e.meta.clean = c;
            for s in e.meta.slices.iter_mut() {
                s.clean = None;
            }
        } else if let Some(s) = e.meta.slices.get_mut(i) {
            s.clean = Some(c);
        }
    }

    /// The view, when it changed since last taken (or `force`).
    pub fn take_view(&mut self, force: bool) -> Option<SamplesView> {
        if !std::mem::take(&mut self.view_due) && !force {
            return None;
        }
        let edit = self.edit.as_ref().map(|e| {
            let c = if e.whole || e.meta.slices.is_empty() { e.meta.clean } else { e.meta.clean_for(e.selected) };
            EditView {
                id: e.id.clone(),
                name: e.meta.name.clone(),
                frames: e.meta.frames,
                seconds: e.meta.frames as f32 / RATE as f32,
                channels: e.meta.channels,
                tempo: e.meta.tempo,
                range: e.meta.range(),
                slices: e.meta.playable().iter().map(|s| (s.start, s.end)).collect(),
                selected: e.selected,
                mode: e.mode,
                setting: Self::setting_text(e),
                window: e.window,
                whole: e.whole,
                clean: CleanView {
                    gain_db: c.gain_db,
                    normalize: c.normalize,
                    fade_in_ms: (c.fade_in * 1000 / RATE as u64) as u32,
                    fade_out_ms: (c.fade_out * 1000 / RATE as u64) as u32,
                    reverse: c.reverse,
                    mono: c.mono,
                    trimmed: e.meta.trim.is_some(),
                },
                can_undo: !e.undo.is_empty(),
                can_redo: !e.redo.is_empty(),
            }
        });
        let path = match (&self.root, &self.dir) {
            (Some(r), Some(d)) => {
                let rel = d.strip_prefix(r).map(|p| p.display().to_string()).unwrap_or_default();
                let top = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if rel.is_empty() { top } else { format!("{top} / {}", rel.replace('/', " / ")) }
            }
            _ => "My samples".into(),
        };
        Some(SamplesView {
            sources: self.sources(),
            source: self.source.clone(),
            path,
            entries: self
                .items
                .iter()
                .enumerate()
                .map(|(i, (it, name))| {
                    let (name, detail) = name.split_once('\u{1f}').map_or((name.clone(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
                    EntryView { name, folder: matches!(it, Item::Folder(_)), ticked: self.ticked.contains(&i), id: if let Item::Sample(id) = it { id.clone() } else { String::new() }, detail }
                })
                .collect(),
            selected: self.selected,
            edit,
            drop_url: if self.drop_url.is_empty() { drop_address() } else { self.drop_url.clone() },
            message: self.message.clone(),
        })
    }

    /// The waveform, when the sample or its window changed.
    pub fn take_wave(&mut self, force: bool) -> Option<Wave> {
        if !std::mem::take(&mut self.wave_due) && !force {
            return None;
        }
        let e = self.edit.as_ref()?;
        let (a, b) = e.window;
        let part = Audio { rate: RATE, chans: e.audio.chans.iter().map(|c| c[(a as usize).min(c.len())..(b as usize).min(c.len())].to_vec()).collect() };
        Some(Wave { id: e.id.clone(), window: e.window, columns: part.overview(WAVE_COLUMNS) })
    }

    /// A new screen: the next view carries everything.
    pub fn resend(&mut self) {
        self.view_due = true;
        self.wave_due = true;
    }

    pub fn set_playhead(&mut self, at: Option<u64>) {
        if self.playhead != at {
            self.playhead = at;
        }
    }
}

/// What a kit needs to know of the song: its bar in quarter notes, and the render loop's port of
/// each MIDI device plugged in.
pub struct KitTime<'a> {
    pub bar_beats: f64,
    pub port_of: &'a dyn Fn(&str) -> Option<u8>,
}

impl Default for KitTime<'_> {
    fn default() -> Self {
        KitTime { bar_beats: 4.0, port_of: &|_| None }
    }
}

fn mode_of(m: PadMode) -> Mode {
    match m {
        PadMode::OneShot => Mode::OneShot,
        PadMode::Hold => Mode::Hold,
        PadMode::Toggle => Mode::Toggle,
        PadMode::Loop => Mode::Loop,
    }
}

/// A pad's timing for the engine; `length` is the sample's seconds and tempo, when it has one.
fn timing(p: &PadAssign, length: Option<(f32, Option<f32>)>, time: &KitTime, midi: Option<PadMidi>) -> Timing {
    let bar = if time.bar_beats.is_finite() && time.bar_beats > 0.0 { time.bar_beats } else { 4.0 };
    let sync = p.sync();
    let lock = match (p.mode, sync, length) {
        (PadMode::Loop, rig::samples::Sync::Repitch | rig::samples::Sync::Warp, Some((secs, tempo))) => {
            let bars = if p.bars > 0.0 { p.bars } else { rig::samples::loop_bars(secs, tempo, bar as f32) };
            bars as f64 * bar
        }
        _ => 0.0,
    };
    let follow = match p.then {
        Then::Stop => Follow::Nothing,
        Then::NextStep => Follow::NextStep,
        _ => p.follow_pad().map_or(Follow::Nothing, |t| Follow::Pad(t as u16)),
    };
    Timing {
        every: p.start().every(bar),
        retrigger: p.press == Press::Trigger,
        lock,
        sync: match sync {
            rig::samples::Sync::Off => Sync::Off,
            rig::samples::Sync::Repitch => Sync::Repitch,
            rig::samples::Sync::Warp => Sync::Warp,
        },
        follow,
        after: p.after as f64 * bar,
        midi,
    }
}

/// A MIDI pad's messages for the engine; None when its device is not plugged in.
fn pad_midi(m: &rig::samples::PadMidi, mode: PadMode, time: &KitTime) -> Option<PadMidi> {
    let port = (time.port_of)(&m.device)?;
    let mut out = PadMidi { port, ..PadMidi::default() };
    for (k, (msg, len)) in m.press(false).into_iter().take(3).enumerate() {
        out.on[k] = msg;
        out.lens[k] = len;
        out.n = k as u8 + 1;
    }
    let ch = m.channel.clamp(1, 16) - 1;
    match m.kind {
        MidiKind::Cc if mode == PadMode::Toggle => out.alt = m.press(true)[0].0,
        MidiKind::Note => out.release = [0x80 | ch, m.number.min(127), 0],
        _ => {}
    }
    Some(out)
}

/// Where a phone or the Mac opens the drop page (mpc-ui serves it on port 8790): this unit's
/// address on the network (no packet is sent to find it), else its name with `.local`.
fn drop_address() -> String {
    let ip = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").map(|_| s)).and_then(|s| s.local_addr()).ok().map(|a| a.ip());
    match ip {
        Some(ip) if !ip.is_loopback() && !ip.is_unspecified() => format!("http://{ip}:8790/drop"),
        _ => {
            let host = std::fs::read_to_string("/proc/sys/kernel/hostname").map(|h| h.trim().to_string()).unwrap_or_default();
            format!("http://{}.local:8790/drop", if host.is_empty() { "mpc" } else { &host })
        }
    }
}

/// The sample's used range holds no frame: a damaged meta file (a trim of no length, no frames).
fn empty_range(m: &Sample) -> bool {
    let (a, b) = m.range();
    b <= a
}

fn s_end_of(s: &[samples::Slice], i: usize) -> u64 {
    s[i].end
}

/// "A1".."D16".
pub fn pad_name(pad: u8) -> String {
    format!("{}{}", (b'A' + pad / 16) as char, pad % 16 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(rate: u32, secs: f32, at: &[f32]) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        let mut v = vec![0.0f32; n];
        let mut s: u64 = 99;
        for &t in at {
            let start = (t * rate as f32) as usize;
            for i in 0..(rate as usize / 5) {
                if start + i >= n {
                    break;
                }
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let r = ((s >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0;
                v[start + i] += r * 0.8 * (-(i as f32) / (rate as f32 * 0.03)).exp();
            }
        }
        v
    }

    fn desk(name: &str) -> (Desk, PathBuf) {
        let d = std::env::temp_dir().join(format!("desk-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("stick/Breaks")).unwrap();
        let m = hits(44100, 2.0, &[0.0, 0.5, 1.0, 1.5]);
        samples::wav::write(&d.join("stick/Breaks/Amen.wav"), &Audio::new(44100, vec![m.clone(), m]), 16).unwrap();
        std::fs::write(d.join("stick/readme.txt"), b"x").unwrap();
        let desk = Desk::new(Library::new(d.join("samples")), d.join("inbox"));
        (desk, d)
    }

    #[test]
    fn browse_import_and_edit() {
        let (mut k, d) = desk("import");
        k.browse("usb", &d.join("stick"));
        let v = k.take_view(true).unwrap();
        assert_eq!(v.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["Breaks"]);
        k.op(SampleOp::Open { index: 0 });
        let fx = k.op(SampleOp::Open { index: 0 });
        assert_eq!(fx.hit, Some((PREVIEW, 127)), "a file plays when opened");
        k.op(SampleOp::Tick { index: 0 });
        let fx = k.op(SampleOp::Import);
        assert!(fx.kit);
        assert_eq!(k.editing(), Some("amen"));
        let v = k.take_view(true).unwrap();
        assert_eq!(v.message, "Imported");
        let e = v.edit.unwrap();
        assert_eq!(e.slices, vec![(0, 88200)]);
        assert!(k.take_wave(true).unwrap().columns.len() == WAVE_COLUMNS);
    }

    #[test]
    fn tap_while_playing_drops_slices_and_undo_takes_them_back() {
        let (mut k, d) = desk("tap");
        k.browse("usb", &d.join("stick/Breaks"));
        k.op(SampleOp::Import);
        let fx = k.op(SampleOp::Play { slice: None });
        assert_eq!(fx.hit, Some((PREVIEW, 127)));
        for (pad, at) in [(2u8, 22050u64), (3, 44100), (4, 66150)] {
            let fx = k.tap(pad, 100, Some(at));
            assert!(fx.kit);
        }
        let e = k.take_view(true).unwrap().edit.unwrap();
        assert_eq!(e.slices, vec![(0, 22050), (22050, 44100), (44100, 66150), (66150, 88200)]);
        k.op(SampleOp::Undo);
        assert_eq!(k.take_view(true).unwrap().edit.unwrap().slices.len(), 3);
        // Stored with the sample.
        assert_eq!(k.lib.meta("amen").unwrap().slices.len(), 3);
        // A pad with a slice, not playing: hear it.
        let fx = k.tap(2, 90, None);
        assert_eq!(fx.hit, Some((1, 90)));
    }

    #[test]
    fn modes_rechop_and_send_puts_slices_on_pads() {
        let (mut k, d) = desk("modes");
        k.browse("usb", &d.join("stick/Breaks"));
        k.op(SampleOp::Import);
        k.op(SampleOp::Mode { mode: ChopMode::Transient });
        assert_eq!(k.take_view(true).unwrap().edit.unwrap().slices.len(), 4, "four hits");
        k.op(SampleOp::Mode { mode: ChopMode::Even });
        k.op(SampleOp::Setting { delta: 1 });
        let e = k.take_view(true).unwrap().edit.unwrap();
        assert_eq!(e.slices.len(), 16);
        assert_eq!(e.setting, "16 parts");
        let fx = k.op(SampleOp::Send { dest: Dest::Pads, pad: 16, song: true });
        let (pads, song) = fx.send.unwrap();
        assert!(song);
        assert_eq!(pads.len(), 16);
        assert_eq!((pads[0].pad, pads[15].pad, pads[15].slice), (16, 31, 15));
        assert_eq!(k.take_view(true).unwrap().message, "On pads B1-B16");
        let kit = k.kit(&pads, &KitTime::default());
        assert!(kit.pads[16].buf.is_some() && kit.pads[0].buf.is_none());
        assert_eq!(kit.pads[16].buf.as_ref().unwrap().frames(), 88200 / 16);
    }

    #[test]
    fn tools_change_the_slice_or_the_whole() {
        let (mut k, d) = desk("tools");
        k.browse("usb", &d.join("stick/Breaks"));
        k.op(SampleOp::Import);
        k.op(SampleOp::Tool { tool: "normalize".into(), delta: 0 });
        k.op(SampleOp::Tool { tool: "gain".into(), delta: -4 });
        let c = k.take_view(true).unwrap().edit.unwrap().clean;
        assert!(c.normalize);
        assert_eq!(c.gain_db, -2.0);
        k.op(SampleOp::Mode { mode: ChopMode::Even });
        k.op(SampleOp::Whole { whole: false });
        k.op(SampleOp::Select { slice: 2 });
        k.op(SampleOp::Tool { tool: "reverse".into(), delta: 0 });
        let s = k.lib.meta("amen").unwrap();
        assert!(s.clean_for(2).reverse && !s.clean_for(1).reverse);
        assert!(s.clean_for(2).normalize, "a slice starts from the whole's settings");
        // A reversed slice renders backwards.
        let b = k.buf("amen", 2).unwrap();
        assert!(b.frames() > 0);
    }

    #[test]
    fn silence_trims_the_quiet_ends() {
        let d = std::env::temp_dir().join(format!("desk-{}-silence", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut m = vec![0.0f32; 44100];
        for v in m[20000..30000].iter_mut() {
            *v = 0.5;
        }
        let lib = Library::new(d.join("samples"));
        let id = lib.add("Quiet", "", &Audio::new(RATE, vec![m]), None).unwrap();
        let mut k = Desk::new(lib, d.join("inbox"));
        k.op(SampleOp::Edit { id: id.clone() });
        k.op(SampleOp::Tool { tool: "silence".into(), delta: 0 });
        let e = k.take_view(true).unwrap().edit.unwrap();
        assert_eq!(e.range, (20000 - 220, 30000 + 220));
        assert!(e.clean.trimmed);
        k.op(SampleOp::Undo);
        assert_eq!(k.take_view(true).unwrap().edit.unwrap().range, (0, 44100));
    }
}

#[cfg(test)]
mod nudge_tests {
    use super::*;

    #[test]
    fn nudging_an_end_moves_the_next_start_with_it() {
        let d = std::env::temp_dir().join(format!("desk-{}-nudge", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let lib = Library::new(d.join("samples"));
        let id = lib.add("N", "", &Audio::new(RATE, vec![vec![0.1; 10000]]), None).unwrap();
        let mut k = Desk::new(lib, d.join("inbox"));
        k.op(SampleOp::Edit { id });
        k.op(SampleOp::Mode { mode: ChopMode::Even });
        k.op(SampleOp::Setting { delta: -1 }); // 4 parts
        k.op(SampleOp::Select { slice: 1 });
        k.op(SampleOp::Nudge { end: true, frames: 100 });
        k.op(SampleOp::Nudge { end: false, frames: -50 });
        let e = k.take_view(true).unwrap().edit.unwrap();
        assert_eq!(e.slices, vec![(0, 2450), (2450, 5100), (5100, 7500), (7500, 10000)]);
    }
}

#[cfg(test)]
mod damaged_tests {
    use super::*;

    /// A sample whose meta file says `frames` long and trimmed to `trim` (a damaged one).
    fn damaged(name: &str, frames: u64, trim: Option<(u64, u64)>) -> Desk {
        let d = std::env::temp_dir().join(format!("desk-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let lib = Library::new(d.join("samples"));
        let id = lib.add("D", "", &Audio::new(RATE, vec![vec![0.1; 10000]]), None).unwrap();
        let mut s = lib.meta(&id).unwrap();
        (s.frames, s.trim) = (frames, trim);
        lib.save(&id, &s).unwrap();
        let mut k = Desk::new(lib, d.join("inbox"));
        k.op(SampleOp::Edit { id });
        k
    }

    #[test]
    fn a_chop_on_an_empty_stored_range_is_no_panic() {
        let mut k = damaged("empty-range", 10000, Some((5000, 5000)));
        k.op(SampleOp::Tap { frame: Some(100) });
        k.op(SampleOp::Play { slice: None });
        k.tap(2, 100, Some(10));
        assert!(k.take_view(true).unwrap().edit.is_some());
    }

    #[test]
    fn zoom_on_a_zero_length_sample_is_no_panic() {
        let mut k = damaged("zero", 0, None);
        k.op(SampleOp::Zoom { delta: 1 });
        k.op(SampleOp::Zoom { delta: -1 });
        assert!(k.take_view(true).unwrap().edit.is_some());
    }

    #[test]
    fn sending_pads_past_last_pad_does_not_panic() {
        let mut k = damaged("pad-oob", 10000, None);
        let fx = k.op(SampleOp::Send { dest: Dest::Pads, pad: rig::samples::PADS, song: false });
        assert!(fx.send.is_none());
    }
}

#[cfg(test)]
mod hear_tests {
    use super::*;

    #[test]
    fn hear_plays_only_a_library_preview() {
        let d = std::env::temp_dir().join(format!("desk-{}-hear", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let previews = d.join("sounds/.previews");
        std::fs::create_dir_all(&previews).unwrap();
        let a = Audio::new(44100, vec![vec![0.2; 4410]]);
        samples::wav::write(&previews.join("vibes.wav"), &a, 16).unwrap();
        samples::wav::write(&d.join("other.wav"), &a, 16).unwrap();
        let mut k = Desk::new(Library::new(d.join("samples")), d.join("inbox"));
        let fx = k.op(SampleOp::Hear { path: d.join("other.wav").to_string_lossy().into() });
        assert!(fx.hit.is_none(), "a file outside .previews is not played");
        let fx = k.op(SampleOp::Hear { path: previews.join("vibes.wav").to_string_lossy().into() });
        assert_eq!(fx.hit, Some((PREVIEW, 127)));
        assert!(fx.kit);
        let fx = k.op(SampleOp::Stop);
        assert!(k.preview.is_none() || fx.hit == Some((PREVIEW, 0)));
        let _ = std::fs::remove_dir_all(&d);
    }
}
