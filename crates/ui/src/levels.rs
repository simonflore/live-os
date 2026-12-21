// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Level match sheet's text (levels.slint places it): per song of the set what was measured,
//! how it sits against the set's middle, its level and the level proposed.
//!
//! Ours (2026-12-16, docs/set-levelling.md): a song more than `OFF_DB` from the middle is an
//! outlier, drawn in orange; the bar shows where it sits, up to `BAR_DB` either way.

use rig::proto::{LevelRow, LevelsView};

/// Further from the set's middle than this, dB: an outlier.
pub const OFF_DB: f32 = 3.0;
/// The bar's reach either way, dB.
pub const BAR_DB: f32 = 12.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Line {
    pub song_id: String,
    pub title: String,
    pub current: bool,
    pub measured: String,
    pub loudness: String,
    /// Heard against the middle, dB (0 when not measured), and its text.
    pub off: f32,
    pub off_text: String,
    /// With a proposal playing: where it sat with its saved level (None: no proposal).
    pub was: Option<f32>,
    pub outlier: bool,
    pub level: String,
    pub proposed: String,
    pub pending: bool,
    pub note: String,
}

/// "Set's middle -21 LUFS · 12 of 30 songs measured".
pub fn summary(v: &LevelsView) -> String {
    let n = v.songs.iter().filter(|r| r.loudness.is_some()).count();
    let middle = match v.target {
        Some(t) => format!("Set's middle {t:.0} LUFS"),
        None => "Play two songs or more to find the set's middle".to_string(),
    };
    format!("{middle}  ·  {n} of {} songs measured", v.songs.len())
}

fn secs(s: f32) -> String {
    let s = s.round() as u32;
    match s {
        0 => "–".into(),
        s if s < 60 => format!("{s} s"),
        s => format!("{} min {:02}", s / 60, s % 60),
    }
}

fn db(x: f32) -> String {
    if x.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{x:+.1} dB")
    }
}

pub fn line(r: &LevelRow, target: Option<f32>) -> Line {
    let off = match (r.heard, target) {
        (Some(h), Some(t)) => h - t,
        _ => 0.0,
    };
    let measured = r.loudness.is_some();
    Line {
        song_id: r.song_id.clone(),
        title: r.title.clone(),
        current: r.current,
        measured: if measured || r.seconds == 0.0 { secs(r.seconds) } else { format!("{} · more", secs(r.seconds)) },
        loudness: r.heard.map(|h| format!("{h:.1} LUFS")).unwrap_or_else(|| "–".into()),
        off,
        off_text: if measured && target.is_some() { db(off) } else { String::new() },
        was: match (r.loudness, target, r.proposed_db) {
            (Some(l), Some(t), Some(_)) => Some(l + r.level_db - t),
            _ => None,
        },
        outlier: measured && target.is_some() && off.abs() > OFF_DB,
        level: db(r.level_db),
        proposed: r.proposed_db.map(|p| format!("→ {}", db(p))).unwrap_or_default(),
        pending: r.proposed_db.is_some(),
        note: r.note.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_read_as_meant() {
        let r = LevelRow { song_id: "g".into(), title: "Iris".into(), seconds: 95.0, loudness: Some(-30.0), heard: Some(-30.0), level_db: 0.0, proposed_db: Some(9.0), ..Default::default() };
        let l = line(&r, Some(-21.0));
        assert_eq!(l.measured, "1 min 35");
        assert_eq!(l.loudness, "-30.0 LUFS");
        assert_eq!(l.off_text, "-9.0 dB");
        assert!(l.outlier);
        assert_eq!(l.level, "0 dB");
        assert_eq!(l.proposed, "→ +9.0 dB");
        assert!(l.pending);
        assert_eq!(l.was, Some(-9.0), "where it sat before the proposal");
        let short = LevelRow { seconds: 4.0, ..Default::default() };
        let l = line(&short, Some(-21.0));
        assert_eq!((l.measured.as_str(), l.loudness.as_str(), l.off_text.as_str(), l.outlier), ("4 s · more", "–", "", false));
        assert_eq!(line(&LevelRow::default(), None).measured, "–");
        let v = LevelsView { target: None, songs: vec![r, short], pending: true };
        assert_eq!(summary(&v), "Play two songs or more to find the set's middle  ·  1 of 2 songs measured");
    }
}
