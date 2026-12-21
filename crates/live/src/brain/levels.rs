// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Level match (docs/set-levelling.md): what each song plays is measured while the player
//! rehearses (perceived loudness, `engine::loudness`), and each song gets one level so the set
//! sounds even from song to song.
//!
//! Ours (2026-12-16, picked over one per step): the level is per song, measured over all its
//! steps, so a soft break stays softer than the chorus; steps far apart are pointed out, for the
//! layer levels. Match aims at the set's middle (the median song as heard), so it moves songs
//! toward each other without making the set louder or quieter; Output boost sets that after.
//! Proposals play at once and wait to be saved, or reverted.
//!
//! What is measured is the song's sounds, pads and their FX before its level and the master
//! volume (the line in is not: a keyboard on it is levelled on its own). Nothing is measured
//! while a scratch step or a preset being tried plays, while a sound is soloed, in the first
//! second after the song or step measured changes (the one before rings out), or with MAIN
//! VOLUME under -40 dB. Kept in levels.json beside the sounds folder: the levels and the
//! measurements.

use super::*;
use engine::loudness::{Blocks, Hist, Hop};
use rig::proto::{LevelRow, LevelsView};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A song counts as measured after this much playing with sound.
pub const MIN_SECONDS: f32 = 8.0;
/// A step counts in a song's spread after this much.
const STEP_SECONDS: f32 = 5.0;
/// Steps further apart than this are pointed out.
const SPREAD_DB: f32 = 6.0;
/// A song this quiet is pointed out and left alone by Match: more likely a sound that is off
/// (an organ with its swell shut) than a level to make up. Seen 2026-12-16: two plugin organs
/// at -53 and -48 dBFS where the rest of the set was -5 to -33.
pub const QUIET_LUFS: f32 = -45.0;
/// Match leaves a song's loudest moment at most here, dBFS, before the master volume and the
/// output boost: up to the limiter, never into it.
const PEAK_ROOM_DB: f32 = -1.0;
/// The share of hops whose peak Match keeps under the limiter (`StepLevel::peaks`).
const PEAK_SHARE: f64 = 0.995;
/// Nothing is measured this long after a change.
const SETTLE: Duration = Duration::from_secs(1);
/// Measurements are written at most this often while playing (and when the sheet closes, on a
/// save, and when Live OS stops).
const SAVE_EVERY: Duration = Duration::from_secs(600);

/// The peak `share` of the counted hop peaks stay at or under, dB (None: none counted).
fn peak_at(peaks: &BTreeMap<i16, u32>, share: f64) -> Option<f32> {
    let n: u64 = peaks.values().map(|&c| c as u64).sum();
    if n == 0 {
        return None;
    }
    let want = (n as f64 * share).ceil() as u64;
    let mut seen = 0u64;
    for (&db, &c) in peaks {
        seen += c as u64;
        if seen >= want {
            return Some(db as f32);
        }
    }
    peaks.keys().next_back().map(|&d| d as f32)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepLevel {
    #[serde(default)]
    pub hist: Hist,
    /// The loudest sample, dBFS, before the song's level and the master volume.
    #[serde(default = "no_peak")]
    pub peak_db: f32,
    /// Each hop's peak counted by whole dB (rounded up), so one glitch does not hold a song's
    /// level back for good: Match takes the peak only `PEAK_SHARE` of the hops pass.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub peaks: BTreeMap<i16, u32>,
}

fn no_peak() -> f32 {
    -120.0
}

impl Default for StepLevel {
    fn default() -> StepLevel {
        StepLevel { hist: Hist::default(), peak_db: no_peak(), peaks: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SongLevel {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub level_db: f32,
    /// By step id (the step whose sounds played).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub steps: BTreeMap<String, StepLevel>,
}

fn is_zero(x: &f32) -> bool {
    *x == 0.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelFile {
    pub format: u32,
    #[serde(default)]
    pub songs: BTreeMap<String, SongLevel>,
}

impl Default for LevelFile {
    fn default() -> LevelFile {
        LevelFile { format: 1, songs: BTreeMap::new() }
    }
}

impl LevelFile {
    pub fn path(sounds_dir: &Path) -> PathBuf {
        sounds_dir.with_file_name("levels.json")
    }

    /// The file, or none yet; Err for a file that could not be read (then never saved over).
    pub fn load(sounds_dir: &Path) -> Result<LevelFile, String> {
        let p = Self::path(sounds_dir);
        match std::fs::read(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LevelFile::default()),
            Err(e) => Err(format!("{}: {e}", p.display())),
            Ok(b) => {
                let mut f: LevelFile = serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?;
                for s in f.songs.values_mut() {
                    s.level_db = engine::volume::song_level_db(s.level_db);
                }
                Ok(f)
            }
        }
    }

    pub fn save(&self, sounds_dir: &Path) -> Result<(), String> {
        let p = Self::path(sounds_dir);
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        setlist::write_atomic(&p, &text).map_err(|e| format!("{}: {e}", p.display()))
    }

    pub fn level(&self, song_id: &str) -> f32 {
        self.songs.get(song_id).map_or(0.0, |s| s.level_db)
    }
}

/// What was measured of one song, summed over its steps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measured {
    pub seconds: f32,
    pub loudness: Option<f32>,
    pub peak_db: Option<f32>,
    pub spread_db: Option<f32>,
}

pub fn measured(s: &SongLevel) -> Measured {
    let mut all = Hist::default();
    let mut peaks: BTreeMap<i16, u32> = BTreeMap::new();
    let mut steps = Vec::new();
    for st in s.steps.values() {
        all.merge(&st.hist);
        for (&db, &c) in &st.peaks {
            *peaks.entry(db).or_default() += c;
        }
        if st.hist.seconds() >= STEP_SECONDS {
            steps.extend(st.hist.integrated());
        }
    }
    let seconds = all.seconds();
    let loudness = if seconds >= MIN_SECONDS { all.integrated() } else { None };
    let peak = peak_at(&peaks, PEAK_SHARE);
    let spread_db = (steps.len() >= 2).then(|| steps.iter().cloned().fold(f32::MIN, f32::max) - steps.iter().cloned().fold(f32::MAX, f32::min));
    Measured { seconds, loudness, peak_db: peak, spread_db }
}

/// The set's middle: the median of the measured songs as heard with `level` (song id to dB).
pub fn target(songs: &[(String, Measured)], level: impl Fn(&str) -> f32) -> Option<f32> {
    let mut heard: Vec<f32> = songs.iter().filter_map(|(g, m)| m.loudness.filter(|&l| l > QUIET_LUFS).map(|l| l + level(g))).collect();
    if heard.len() < 2 {
        return None;
    }
    heard.sort_by(|a, b| a.total_cmp(b));
    let n = heard.len();
    Some(if n % 2 == 1 { heard[n / 2] } else { (heard[n / 2 - 1] + heard[n / 2]) / 2.0 })
}

/// The level Match proposes for a song measured `m`, toward `target`: to the half dB, within
/// the song level's range, its loudest moment kept under the limiter. None for a song not
/// measured or too quiet to trust.
pub fn proposal(m: &Measured, target: f32) -> Option<f32> {
    let l = m.loudness.filter(|&l| l > QUIET_LUFS)?;
    let mut db = target - l;
    if let Some(p) = m.peak_db {
        db = db.min(PEAK_ROOM_DB - p);
    }
    let db = engine::volume::song_level_db(db);
    Some((db * 2.0).round() / 2.0)
}

/// What to look at in a song's row.
pub fn note(m: &Measured, target: Option<f32>) -> String {
    let mut n = Vec::new();
    if m.loudness.is_some_and(|l| l <= QUIET_LUFS) {
        n.push("Very quiet: check its sounds".to_string());
    } else if let (Some(l), Some(t)) = (m.loudness, target) {
        let want = t - l;
        let (lo, hi) = engine::volume::SONG_LEVEL_DB;
        if want > hi {
            n.push(format!("Needs more than +{hi:.0} dB"));
        } else if want < lo {
            n.push(format!("Needs more than {lo:.0} dB"));
        } else if m.peak_db.is_some_and(|p| want > PEAK_ROOM_DB - p + 0.5) {
            n.push("Peaks hold it back".to_string());
        }
    }
    if let Some(s) = m.spread_db.filter(|&s| s > SPREAD_DB) {
        n.push(format!("Steps {s:.0} dB apart"));
    }
    n.join(" · ")
}

/// Level match's state in the brain.
pub(super) struct Levels {
    pub(super) file: LevelFile,
    /// Why levels.json could not be read: then it is never saved over.
    pub(super) unreadable: Option<String>,
    /// Proposed levels by song id, playing and waiting to be saved.
    pub(super) proposed: BTreeMap<String, f32>,
    pub(super) open: bool,
    blocks: Blocks,
    /// Where the blocks being built belong: song id and step id, and since when (nothing
    /// counts for `SETTLE` after it changes).
    at: Option<(String, String)>,
    at_since: Option<Instant>,
    dirty: bool,
    saved_at: Instant,
    /// What was measured of each song, worked out when asked and kept until it changes (the view
    /// asks many times a second).
    cache: std::cell::RefCell<HashMap<String, Measured>>,
}

impl Levels {
    pub(super) fn load(sounds_dir: &Path) -> Levels {
        let (file, unreadable) = match LevelFile::load(sounds_dir) {
            Ok(f) => (f, None),
            Err(e) => {
                eprintln!("lived: levels not read: {e}");
                (LevelFile::default(), Some(e))
            }
        };
        Levels { file, unreadable, proposed: BTreeMap::new(), open: false, blocks: Blocks::default(), at: None, at_since: None, dirty: false, saved_at: Instant::now(), cache: Default::default() }
    }

    /// What was measured of a song (`measured`), from the cache.
    pub(super) fn measured(&self, song_id: &str) -> Measured {
        let mut c = self.cache.borrow_mut();
        c.entry(song_id.to_string()).or_insert_with(|| self.file.songs.get(song_id).map(measured).unwrap_or_default()).clone()
    }

    /// The level that plays for a song: proposed, else saved.
    pub(super) fn playing(&self, song_id: &str) -> f32 {
        self.proposed.get(song_id).copied().unwrap_or_else(|| self.file.level(song_id))
    }

    fn write(&mut self, sounds_dir: &Path, now: Instant) -> Result<(), String> {
        if let Some(e) = &self.unreadable {
            return Err(format!("{e} could not be read. Fix or remove it, then restart."));
        }
        self.saved_at = now;
        self.file.save(sounds_dir)?;
        self.dirty = false;
        Ok(())
    }
}

impl Brain {
    /// Takes the loudness hops the render loop measured since the last pass.
    pub fn loudness(&mut self, hops: &[Hop], now: Instant) {
        if hops.is_empty() {
            return;
        }
        let here = self.measuring_at();
        let lv = &mut self.levels;
        if here != lv.at {
            lv.blocks.clear();
            lv.at = here.clone();
            lv.at_since = Some(now);
        }
        let Some((g, step)) = here else { return };
        if lv.at_since.is_some_and(|t| now.duration_since(t) < SETTLE) {
            return;
        }
        let mut added = false;
        let st = lv.file.songs.entry(g.clone()).or_default().steps.entry(step).or_default();
        for h in hops {
            if let Some(b) = lv.blocks.push(h.ms) {
                let before = st.hist.blocks();
                st.hist.add(b);
                added |= st.hist.blocks() > before;
            }
            // Peaks of hops with sound only: a hop of silence says nothing of the song.
            if h.ms.is_finite() && engine::loudness::lufs(h.ms as f64) >= engine::loudness::ABSOLUTE_GATE && h.peak > 0.0 {
                let db = 20.0 * h.peak.log10();
                st.peak_db = st.peak_db.max(db);
                *st.peaks.entry(db.ceil().clamp(-120.0, 40.0) as i16).or_default() += 1;
                added = true;
            }
        }
        if added {
            lv.dirty = true;
            lv.cache.borrow_mut().remove(&g);
            if lv.open {
                self.changed = true;
            }
        }
        // Kept now and then while playing, as autosave keeps edits; never while Locked, a show
        // where nothing may change (then at the next clean stop).
        let due = now.duration_since(self.levels.saved_at) >= SAVE_EVERY;
        if self.levels.dirty && due && self.levels.unreadable.is_none() && self.save_mode != SaveMode::Locked {
            if let Err(e) = self.levels.write(&self.paths.sounds, now) {
                eprintln!("lived: levels not kept: {e}");
            }
        }
    }

    /// The song and step being measured now, if what plays is to be measured.
    fn measuring_at(&self) -> Option<(String, String)> {
        if self.scratch.is_some() || self.trying.is_some() || !self.solo.is_empty() {
            return None;
        }
        let g = self.song()?.song_id.clone();
        Some((g, self.source()?))
    }

    /// Tells the render loop the current song's level.
    pub(super) fn tell_song_level(&self, o: &mut dyn Out) {
        let db = self.song().map_or(0.0, |s| self.levels.playing(&s.song_id));
        o.render(ToRender::SongLevel(db));
    }

    /// Every song of the set once, in set order, with what was measured of it.
    fn level_songs(&self) -> Vec<(String, String, Measured)> {
        let mut seen = HashSet::new();
        self.set
            .songs()
            .filter(|s| seen.insert(s.song_id.clone()))
            .map(|s| (s.song_id.clone(), s.title.clone(), self.levels.measured(&s.song_id)))
            .collect()
    }

    pub(super) fn levels_view(&self) -> Option<LevelsView> {
        self.levels.open.then(|| self.levels_all())
    }

    /// Level match as the sheet shows it.
    pub(super) fn levels_all(&self) -> LevelsView {
        let songs = self.level_songs();
        let pairs: Vec<(String, Measured)> = songs.iter().map(|(g, _, m)| (g.clone(), m.clone())).collect();
        let target = target(&pairs, |g| self.levels.file.level(g));
        let cur = self.song().map(|s| s.song_id.clone());
        let rows = songs
            .into_iter()
            .map(|(g, title, m)| {
                let level_db = self.levels.file.level(&g);
                let proposed_db = self.levels.proposed.get(&g).copied().filter(|p| (p - level_db).abs() > 0.01);
                LevelRow {
                    current: cur.as_deref() == Some(g.as_str()),
                    seconds: m.seconds,
                    loudness: m.loudness,
                    heard: m.loudness.map(|l| l + self.levels.playing(&g)),
                    level_db,
                    proposed_db,
                    peak_db: m.peak_db,
                    spread_db: m.spread_db,
                    note: note(&m, target),
                    song_id: g,
                    title,
                }
            })
            .collect();
        LevelsView { target, songs: rows, pending: !self.levels.proposed.is_empty() }
    }

    /// The control socket's `Ask::LevelMatch`.
    pub(super) fn remote_level_match(&mut self, action: &str, song_id: Option<&str>, db: Option<f32>, o: &mut dyn Out) -> Result<serde_json::Value, String> {
        let song = || -> Result<&str, String> {
            let g = song_id.ok_or("song_id is needed")?;
            if self.set.songs().any(|s| s.song_id == g) {
                Ok(g)
            } else {
                Err(format!("No song {g} in the set"))
            }
        };
        match action {
            "match" => self.levels_match(o),
            "save" => self.levels_save(o),
            "revert" => self.levels_revert(o),
            "nudge" => {
                let g = song()?.to_string();
                let d = db.filter(|d| d.is_finite()).ok_or("db is needed, a finite number")?;
                self.levels_nudge(&g, d, o);
            }
            "forget" => {
                let g = song()?.to_string();
                self.levels_forget(&g);
            }
            _ => return Err(format!("No action '{action}': match, save, revert, nudge or forget")),
        }
        Ok(serde_json::json!({ "message": self.message, "levels": self.levels_all() }))
    }

    /// Songs measured long enough to match.
    pub(super) fn levels_measured(&self) -> u32 {
        let mut seen = HashSet::new();
        self.set.songs().filter(|s| seen.insert(s.song_id.as_str())).filter(|s| self.levels.measured(&s.song_id).loudness.is_some()).count() as u32
    }

    /// The song id of row `row` on the sheet (every song of the set once, in set order).
    pub(super) fn levels_row(&self, row: usize) -> Option<String> {
        let mut seen = HashSet::new();
        self.set.songs().filter(|s| seen.insert(s.song_id.as_str())).nth(row).map(|s| s.song_id.clone())
    }

    pub(super) fn levels_open(&mut self, open: bool) {
        if self.levels.open && !open && self.levels.dirty && self.levels.unreadable.is_none() {
            if let Err(e) = self.levels.write(&self.paths.sounds, Instant::now()) {
                self.message = format!("Levels not kept: {e}");
            }
        }
        self.levels.open = open;
        self.changed = true;
    }

    /// Proposes a level for every measured song: to the set's middle.
    pub(super) fn levels_match(&mut self, o: &mut dyn Out) {
        let songs = self.level_songs();
        let pairs: Vec<(String, Measured)> = songs.iter().map(|(g, _, m)| (g.clone(), m.clone())).collect();
        let Some(t) = target(&pairs, |g| self.levels.file.level(g)) else {
            self.message = format!("Play at least two songs for {MIN_SECONDS:.0} s each first, then match");
            self.changed = true;
            return;
        };
        let mut moved = 0;
        for (g, m) in &pairs {
            if let Some(db) = proposal(m, t) {
                if (db - self.levels.file.level(g)).abs() > 0.01 {
                    moved += 1;
                }
                self.levels.proposed.insert(g.clone(), db);
            }
        }
        self.message = if moved == 0 { "Every measured song already sits at the set's middle".into() } else { format!("{moved} song level(s) proposed: they play now. Save to keep them") };
        self.tell_song_level(o);
        self.changed = true;
    }

    pub(super) fn levels_nudge(&mut self, song_id: &str, db: f32, o: &mut dyn Out) {
        if !db.is_finite() || !self.set.songs().any(|s| s.song_id == song_id) {
            return;
        }
        let now = self.levels.playing(song_id);
        let new = (engine::volume::song_level_db(now + db) * 2.0).round() / 2.0;
        self.levels.proposed.insert(song_id.to_string(), new);
        self.tell_song_level(o);
        self.changed = true;
    }

    pub(super) fn levels_save(&mut self, o: &mut dyn Out) {
        if self.levels.proposed.is_empty() {
            return;
        }
        let proposed = std::mem::take(&mut self.levels.proposed);
        let before: BTreeMap<String, f32> = proposed.keys().map(|g| (g.clone(), self.levels.file.level(g))).collect();
        for (g, db) in &proposed {
            self.levels.file.songs.entry(g.clone()).or_default().level_db = *db;
        }
        match self.levels.write(&self.paths.sounds, Instant::now()) {
            Ok(()) => self.message = format!("{} song level(s) saved", proposed.len()),
            Err(e) => {
                // Not kept: the proposals wait again, the file's levels as they were.
                for (g, db) in before {
                    self.levels.file.songs.entry(g).or_default().level_db = db;
                }
                self.levels.proposed = proposed;
                self.message = format!("Levels not saved: {e}");
            }
        }
        self.tell_song_level(o);
        self.changed = true;
    }

    pub(super) fn levels_revert(&mut self, o: &mut dyn Out) {
        if std::mem::take(&mut self.levels.proposed).is_empty() {
            return;
        }
        self.message = "Proposed levels dropped".into();
        self.tell_song_level(o);
        self.changed = true;
    }

    pub(super) fn levels_forget(&mut self, song_id: &str) {
        if let Some(s) = self.levels.file.songs.get_mut(song_id) {
            if !s.steps.is_empty() {
                s.steps.clear();
                self.levels.dirty = true;
                self.levels.cache.borrow_mut().remove(song_id);
                if self.levels.at.as_ref().is_some_and(|(g, _)| g == song_id) {
                    self.levels.blocks.clear();
                }
                self.changed = true;
            }
        }
    }

    /// At a clean stop: the measurements so far.
    pub(super) fn levels_keep(&mut self) {
        if self.levels.dirty && self.levels.unreadable.is_none() {
            if let Err(e) = self.levels.write(&self.paths.sounds, Instant::now()) {
                eprintln!("lived: levels not kept: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hist(lufs: f32, secs: f32) -> Hist {
        let mut h = Hist::default();
        for _ in 0..(secs * 10.0) as usize {
            h.add(lufs);
        }
        h
    }

    fn song(steps: &[(&str, f32, f32, f32)]) -> SongLevel {
        SongLevel { level_db: 0.0, steps: steps.iter().map(|&(id, l, s, p)| (id.to_string(), StepLevel { hist: hist(l, s), peak_db: p, peaks: [(p.ceil() as i16, (s * 10.0) as u32)].into() })).collect() }
    }

    #[test]
    fn a_song_is_measured_over_all_its_steps() {
        let m = measured(&song(&[("a", -20.0, 10.0, -6.0), ("b", -30.0, 10.0, -12.0)]));
        assert_eq!(m.seconds, 20.0);
        let l = m.loudness.unwrap();
        // The energy mean of -20 and -30 is about -22.6; -30 is over its relative gate (-32.6).
        assert!(l > -23.5 && l < -22.0, "{l}");
        assert_eq!(m.peak_db, Some(-6.0));
        assert!((m.spread_db.unwrap() - 10.0).abs() < 0.3);
        // Too short to count.
        assert_eq!(measured(&song(&[("a", -20.0, 3.0, -6.0)])).loudness, None);
    }

    #[test]
    fn match_aims_at_the_set_middle_and_flags_rather_than_masks() {
        let songs: Vec<(String, Measured)> = [("a", -14.0), ("b", -20.0), ("c", -26.0), ("organ", -52.0)]
            .iter()
            .map(|&(g, l)| (g.to_string(), measured(&song(&[("s", l, 20.0, l + 12.0)]))))
            .collect();
        // The very quiet organ is left out of the middle.
        let t = target(&songs, |_| 0.0).unwrap();
        assert!((t + 20.0).abs() < 0.2, "{t}");
        let p: Vec<Option<f32>> = songs.iter().map(|(_, m)| proposal(m, t)).collect();
        assert_eq!(p[0], Some(-6.0));
        assert_eq!(p[1], Some(0.0));
        assert_eq!(p[2], Some(6.0));
        assert_eq!(p[3], None);
        assert_eq!(note(&songs[3].1, Some(t)), "Very quiet: check its sounds");
        // The levels already set count in the middle.
        let t2 = target(&songs, |g| if g == "a" { -6.0 } else { 0.0 }).unwrap();
        assert!((t2 + 20.0).abs() < 0.2, "{t2}");
        // Fewer than two measured: no middle.
        assert!(target(&songs[..1], |_| 0.0).is_none());
    }

    #[test]
    fn match_keeps_peaks_under_the_limiter_and_stays_in_range() {
        let loud_peaks = measured(&song(&[("s", -30.0, 20.0, -4.0)]));
        assert_eq!(proposal(&loud_peaks, -18.0), Some(3.0));
        assert_eq!(note(&loud_peaks, Some(-18.0)), "Peaks hold it back");
        let far = measured(&song(&[("s", -40.0, 20.0, -30.0)]));
        assert_eq!(proposal(&far, -18.0), Some(12.0));
        assert_eq!(note(&far, Some(-18.0)), "Needs more than +12 dB");
        let spread = measured(&song(&[("a", -18.0, 10.0, -9.0), ("b", -27.0, 10.0, -20.0)]));
        assert!(note(&spread, Some(-18.0)).contains("Steps 9 dB apart"), "{}", note(&spread, Some(-18.0)));
    }

    #[test]
    fn one_glitch_does_not_hold_a_song_back() {
        let mut st = song(&[("s", -30.0, 60.0, -20.0)]);
        st.steps.get_mut("s").unwrap().peaks.insert(0, 1);
        let m = measured(&st);
        assert_eq!(m.peak_db, Some(-20.0), "one hop at 0 dBFS in 601 is past the share");
        assert_eq!(proposal(&m, -18.0), Some(12.0));
        assert_eq!(peak_at(&BTreeMap::new(), PEAK_SHARE), None);
    }

    #[test]
    fn the_file_round_trips_and_a_bad_level_is_brought_in_range() {
        let dir = std::env::temp_dir().join(format!("levels-{}", std::process::id()));
        let sounds = dir.join("sounds");
        std::fs::create_dir_all(&sounds).unwrap();
        assert_eq!(LevelFile::load(&sounds).unwrap(), LevelFile::default());
        let mut f = LevelFile::default();
        f.songs.insert("g1".into(), song(&[("s1", -20.0, 10.0, -6.0)]));
        f.songs.get_mut("g1").unwrap().level_db = -3.5;
        f.save(&sounds).unwrap();
        assert_eq!(LevelFile::load(&sounds).unwrap(), f);
        std::fs::write(LevelFile::path(&sounds), br#"{"format":1,"songs":{"g":{"level_db":99}}}"#).unwrap();
        assert_eq!(LevelFile::load(&sounds).unwrap().level("g"), 12.0);
        std::fs::write(LevelFile::path(&sounds), b"{bad").unwrap();
        assert!(LevelFile::load(&sounds).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
