// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A kit from sample files alone: each file's note, dynamic and take are read from its name
//! (`Vibes_soft_D4_v1_rr1`, `FMPiano_G#2_vl3`, `Marimba_C2_loud_01`), and the keys between
//! recorded notes and the velocities between dynamics are shared out.
//!
//! Ours. Names follow `<anything>_<note><octave>_<dynamic>_<take>` in many shapes; middle C is C4
//! (60) unless the source says otherwise (`octave_offset`).

use std::path::{Path, PathBuf};

use crate::sfz::{Instrument, LoopMode, Region, Trigger};

/// A note name (`C4`, `D#1`, `Bb3`, `c-1`) as a MIDI note, middle C = C4 = 60.
pub fn note_of(token: &str) -> Option<i32> {
    let mut c = token.chars();
    let base = match c.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = c.collect();
    let (acc, oct) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b').filter(|r| !r.is_empty()) {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    if oct.is_empty() || !oct.trim_start_matches('-').chars().all(|c| c.is_ascii_digit()) || oct.len() > 2 {
        return None;
    }
    let n = base + acc + (oct.parse::<i32>().ok()? + 1) * 12;
    (0..=127).contains(&n).then_some(n)
}

/// How loud a dynamic word is, for ordering layers (None: not a dynamic).
fn dynamic_rank(token: &str) -> Option<i32> {
    let t = token.to_ascii_lowercase();
    let word = match t.as_str() {
        "ppp" => 0,
        "pp" => 10,
        "p" | "soft" | "quiet" => 20,
        "mp" => 30,
        "mf" | "med" | "medium" | "mid" => 40,
        "f" | "loud" | "hard" => 50,
        "ff" => 60,
        "fff" => 70,
        _ => -1,
    };
    if word >= 0 {
        return Some(word);
    }
    // v1, vl2, vel3, dyn2, and the same with a take number glued on (mf1, f2).
    for prefix in ["vel", "vl", "v", "dyn", "ppp", "pp", "mp", "mf", "ff", "fff", "p", "f"] {
        if let Some(n) = t.strip_prefix(prefix).filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            let base = dynamic_rank(prefix).unwrap_or(0);
            return Some(base + n.parse::<i32>().unwrap_or(0).min(9) * if base > 0 { 0 } else { 1 });
        }
    }
    None
}

/// One file as read from its name.
#[derive(Debug, Clone)]
pub struct Named {
    pub path: PathBuf,
    pub note: i32,
    /// Its dynamic's rank (louder is higher), 0 when the name has none.
    pub dynamic: i32,
}

/// Reads the note and dynamic from a file's name; None when no note is in it.
pub fn read_name(path: &Path, octave_offset: i32) -> Option<Named> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let tokens: Vec<&str> = stem.split(['_', ' ', '-', '.']).filter(|t| !t.is_empty()).collect();
    // The last token that reads as a note (names often start with words like "Bass"), but not
    // one that also reads as a dynamic (`f2`, forte take 2) when another token is a note.
    let notes: Vec<usize> = (0..tokens.len()).filter(|&i| note_of(tokens[i]).is_some()).collect();
    let at = notes.iter().rev().copied().find(|&i| dynamic_rank(tokens[i]).is_none()).or_else(|| notes.last().copied())?;
    let note = note_of(tokens[at])?;
    // Words and numbers add up: `soft_v2` is louder than `soft_v1`.
    let dynamic = tokens.iter().enumerate().filter(|&(i, _)| i != at).filter_map(|(_, t)| dynamic_rank(t)).sum();
    let note = note + octave_offset * 12;
    if !(0..=127).contains(&note) {
        return None;
    }
    Some(Named { path: path.to_path_buf(), note, dynamic })
}

/// Lays files out over the keyboard: each recorded note plays from halfway to the note below to
/// halfway to the one above (the lowest and highest a fifth further), each note's dynamics split
/// the velocities evenly, and takes of the same note and dynamic alternate at random.
pub fn layout(files: &[Named], loop_mode: LoopMode) -> Instrument {
    let mut notes: Vec<i32> = files.iter().map(|f| f.note).collect();
    notes.sort_unstable();
    notes.dedup();
    let mut dyns: Vec<i32> = files.iter().map(|f| f.dynamic).collect();
    dyns.sort_unstable();
    dyns.dedup();
    let mut inst = Instrument::default();
    for (ni, &note) in notes.iter().enumerate() {
        let lo = if ni == 0 { (note - 7).max(0) } else { (notes[ni - 1] + note) / 2 + 1 };
        let hi = if ni + 1 == notes.len() { (note + 7).min(127) } else { (note + notes[ni + 1]) / 2 };
        for (di, &d) in dyns.iter().enumerate() {
            let takes: Vec<&Named> = files.iter().filter(|f| f.note == note && f.dynamic == d).collect();
            if takes.is_empty() {
                continue;
            }
            // A dynamic this note lacks is covered by the nearest one it has: widen the range.
            let present: Vec<usize> = (0..dyns.len()).filter(|&k| files.iter().any(|f| f.note == note && f.dynamic == dyns[k])).collect();
            let pos = present.iter().position(|&k| k == di).unwrap_or(0);
            // The note's own dynamics share the velocities evenly.
            let lovel = (127 * pos / present.len()) as u8 + 1;
            let hivel = (127 * (pos + 1) / present.len()) as u8;
            for (t, f) in takes.iter().enumerate() {
                let n = takes.len() as f32;
                inst.regions.push(Region {
                    sample: f.path.clone(),
                    lokey: lo,
                    hikey: hi,
                    lovel,
                    hivel,
                    pitch_keycenter: note,
                    pitch_keytrack: 100.0,
                    tune_cents: 0.0,
                    volume_db: 0.0,
                    amp_veltrack: 100.0,
                    ampeg_release: 0.3,
                    trigger: Trigger::Attack,
                    rt_decay: 0.0,
                    lorand: t as f32 / n,
                    hirand: (t + 1) as f32 / n,
                    group: 0,
                    off_by: 0,
                    loop_mode,
                    loop_start: 0,
                    loop_end: 0,
                });
            }
        }
    }
    inst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_dynamics_and_takes_come_from_names() {
        let n = |s: &str| read_name(Path::new(s), 0).map(|f| (f.note, f.dynamic));
        assert_eq!(n("Vibes_soft_D4_v1_rr1_Main.wav"), Some((62, 21)));
        assert_eq!(n("NT5_Man3Quiet_D#1_rr1.wav").map(|x| x.0), Some(27));
        assert_eq!(n("FMPiano_G#2_vl3.wav"), Some((44, 3)));
        assert_eq!(n("Marimba_hit_Outrigger_C2_loud_01.wav"), Some((36, 50)));
        assert_eq!(n("KSHarp_G3_mf1.wav"), Some((55, 40)));
        // `f1`, `e2`: a dynamic or a take, not the note, when a real note is in the name.
        assert_eq!(n("KSHarp_B1_f1.wav"), Some((35, 50)));
        assert_eq!(n("KSHarp_D7_p1.wav"), Some((98, 20)));
        assert_eq!(n("Lead_F2.wav").map(|x| x.0), Some(41));
        // Moved off the keyboard: left out, not piled on note 0 or 127.
        assert_eq!(read_name(Path::new("X_G9.wav"), 1).map(|f| f.note), None);
        assert_eq!(n("glass2_F#4_Slow_1_Main.wav").map(|x| x.0), Some(66));
        assert_eq!(n("BrettTenor_Vib_Main_A#3_var3.wav").map(|x| x.0), Some(58));
        assert_eq!(n("Bass Drum.wav"), None);
        assert_eq!(read_name(Path::new("X_C4.wav"), -1).map(|f| f.note), Some(48));
    }

    #[test]
    fn keys_and_velocities_are_shared_out() {
        let f = |s: &str| read_name(Path::new(s), 0).unwrap();
        let files = vec![f("a_C4_p_rr1.wav"), f("a_C4_p_rr2.wav"), f("a_C4_f.wav"), f("a_E4_p.wav"), f("a_E4_f.wav"), f("a_C5_f.wav")];
        let inst = layout(&files, LoopMode::NoLoop);
        assert_eq!(inst.regions.len(), 6);
        let c4p: Vec<&Region> = inst.regions.iter().filter(|r| r.pitch_keycenter == 60 && r.hivel < 127).collect();
        assert_eq!(c4p.len(), 2, "two takes");
        assert_eq!((c4p[0].lokey, c4p[0].hikey, c4p[0].lovel), (53, 62, 1));
        assert_eq!((c4p[0].lorand, c4p[0].hirand, c4p[1].lorand), (0.0, 0.5, 0.5));
        let e4f = inst.regions.iter().find(|r| r.pitch_keycenter == 64 && r.hivel == 127).unwrap();
        assert_eq!((e4f.lokey, e4f.hikey, e4f.lovel), (63, 68, 64));
        // C5 has only the loud take: it plays every velocity.
        let c5 = inst.regions.iter().find(|r| r.pitch_keycenter == 72).unwrap();
        assert_eq!((c5.lovel, c5.hivel, c5.hikey), (1, 127, 79));
    }
}
