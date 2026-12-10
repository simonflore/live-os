// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What kind of part a step is, from its name in the setlist, so a verse looks the same everywhere:
//! on the pads, on the step strip and in the chord chart. Ours.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Other,
    Verse,
    Chorus,
    Bridge,
    IntroOutro,
    Solo,
}

impl StepKind {
    /// English and Dutch names, any case, numbers and extra words ignored ("Chorus 2", "Pre-chorus").
    pub fn of(name: &str) -> StepKind {
        let n = name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
        if has(&["pre", "bridge", "brug", "middle"]) {
            StepKind::Bridge
        } else if has(&["chorus", "refrein", "hook"]) {
            StepKind::Chorus
        } else if has(&["verse", "couplet", "strofe"]) {
            StepKind::Verse
        } else if has(&["intro", "intr", "outro", "end", "slot", "coda"]) {
            StepKind::IntroOutro
        } else if has(&["solo", "break", "drop", "instr"]) {
            StepKind::Solo
        } else {
            StepKind::Other
        }
    }

    /// For the screen: 0 other, 1 verse, 2 chorus, 3 bridge, 4 intro/outro, 5 solo.
    pub fn index(self) -> i32 {
        self as i32
    }

    /// The pad colour (0..=127 per channel, as the surface takes it).
    pub fn pad_rgb(self) -> [u8; 3] {
        match self {
            StepKind::Verse => [0, 90, 127],
            StepKind::Chorus => [127, 100, 0],
            StepKind::Bridge => [80, 0, 127],
            StepKind::IntroOutro => [0, 127, 40],
            StepKind::Solo => [127, 0, 20],
            StepKind::Other => [100, 100, 100],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_real_sets() {
        assert_eq!(StepKind::of("Chorus 2"), StepKind::Chorus);
        assert_eq!(StepKind::of("Pre-chorus"), StepKind::Bridge);
        assert_eq!(StepKind::of("Verse 2"), StepKind::Verse);
        assert_eq!(StepKind::of("Intr"), StepKind::IntroOutro);
        assert_eq!(StepKind::of("Drop end"), StepKind::IntroOutro);
        assert_eq!(StepKind::of("Drop"), StepKind::Solo);
        assert_eq!(StepKind::of("Refrein"), StepKind::Chorus);
        assert_eq!(StepKind::of("Default"), StepKind::Other);
    }
}
