// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `sample.json`: what a sample is beside its audio. Slices are frame ranges into `audio.wav`;
//! clean settings are applied when a slice is rendered for playing, so the audio itself never
//! changes. Ours.

use serde::{Deserialize, Serialize};

pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub format: u32,
    /// What the player calls it; the file name without its ending at first.
    pub name: String,
    /// The original file's name, as it was on the stick (kept beside as `source.<ext>`).
    #[serde(default)]
    pub source: String,
    /// Length of `audio.wav` in frames at `crate::RATE`.
    pub frames: u64,
    pub channels: u16,
    /// Detected or set tempo, beats per minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<f32>,
    /// The part of the audio that is used at all (Trim and Silence on the whole sample).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim: Option<(u64, u64)>,
    /// Clean settings for the whole sample; a slice's own replace them.
    #[serde(default, skip_serializing_if = "Clean::is_plain")]
    pub clean: Clean,
    /// In order of their start. Empty means one slice: the whole (trimmed) sample.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slices: Vec<Slice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    pub start: u64,
    pub end: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<Clean>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Clean {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gain_db: f32,
    /// Raise (or lower) to -0.3 dB peak, before `gain_db`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub normalize: bool,
    /// Frames.
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub fade_in: u64,
    #[serde(default, skip_serializing_if = "is_zero_u")]
    pub fade_out: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}
fn is_zero_u(v: &u64) -> bool {
    *v == 0
}

impl Clean {
    pub fn is_plain(&self) -> bool {
        *self == Clean::default()
    }
}

impl Sample {
    pub fn new(name: &str, source: &str, frames: u64, channels: u16) -> Sample {
        Sample { format: FORMAT, name: name.into(), source: source.into(), frames, channels, tempo: None, trim: None, clean: Clean::default(), slices: Vec::new() }
    }

    /// The used range: the trim, or everything.
    pub fn range(&self) -> (u64, u64) {
        self.trim.map_or((0, self.frames), |(a, b)| (a.min(self.frames), b.min(self.frames).max(a.min(self.frames))))
    }

    /// The slices as they play: the stored ones, or the whole range as one.
    pub fn playable(&self) -> Vec<Slice> {
        if self.slices.is_empty() {
            let (a, b) = self.range();
            vec![Slice { start: a, end: b, clean: None }]
        } else {
            self.slices.clone()
        }
    }

    /// The clean settings slice `i` plays with.
    pub fn clean_for(&self, i: usize) -> Clean {
        self.slices.get(i).and_then(|s| s.clean).unwrap_or(self.clean)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_sample_writes_short_json_and_reads_back() {
        let mut s = Sample::new("Amen", "Amen Break.wav", 311_000, 2);
        let j = serde_json::to_string(&s).unwrap();
        assert!(!j.contains("clean") && !j.contains("slices"), "{j}");
        s.slices.push(Slice { start: 0, end: 100, clean: Some(Clean { reverse: true, ..Default::default() }) });
        let back: Sample = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert!(back.clean_for(0).reverse);
        assert!(!back.clean_for(1).reverse);
    }

    #[test]
    fn no_slices_plays_the_trimmed_whole() {
        let mut s = Sample::new("x", "x.wav", 1000, 1);
        s.trim = Some((100, 900));
        assert_eq!(s.playable(), vec![Slice { start: 100, end: 900, clean: None }]);
    }
}
