// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! lived's side of setups (`setup`, docs/setups.md): a restore asked for on the Setups sheet or
//! with `livectl --setup-restore` waits for lived's next start, before anything reads the setup,
//! so a song saved while playing can never land in the middle of it. Ours, 2026-12-10.

use std::path::Path;

/// lived's exit code that asks superd to start it again at once (superd's `policy::EXIT_RESTART`;
/// an older superd takes it for a crash and restarts after half a second).
pub const EXIT_RESTART: u8 = 13;

/// What a start found.
#[derive(Debug, Clone, PartialEq)]
pub struct AtStart {
    /// For the player: the restore done, or why it stopped (then nothing changed).
    pub say: String,
    /// Another setup is in place: the set starts from its first song.
    pub restored: bool,
}

/// Carries out a waiting restore under `root` (the Live OS folder), if one waits.
pub fn at_start(root: &Path) -> Option<AtStart> {
    at_start_beating(root, || {})
}

/// Like [`at_start`], calling `beat` before, after, and at every progress step so the engine's
/// brain-hang watch sees that a long restore is still moving.
pub fn at_start_beating(root: &Path, mut beat: impl FnMut()) -> Option<AtStart> {
    beat();
    let mut last = 0u64;
    let r = setup::resume(root, &mut |done, total, _| {
        beat();
        // Into the journal every ~100 MB, so a long copy of samples is not taken for a hang.
        if done >= last + (100 << 20) || (total > 0 && done == total && last != total) {
            last = done;
            eprintln!("lived: restoring setup: {} of {}", setup::size_text(done), setup::size_text(total));
        }
    });
    beat();
    match r {
        Ok(None) => None,
        Ok(Some(done)) => {
            eprintln!("lived: setup {} restored; the one before is in {}", done.name, done.backup.display());
            Some(AtStart { say: format!("Setup {} restored. The one before is kept: Settings › Setups", done.name), restored: true })
        }
        Err(e) => {
            eprintln!("lived: {e}");
            Some(AtStart { say: e, restored: false })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_waiting_says_nothing() {
        let d = std::env::temp_dir().join(format!("live-setups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(at_start(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn restore_beats_before_during_and_after() {
        let d = std::env::temp_dir().join(format!("live-setups-beat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (src, dst, out) = (d.join("src"), d.join("dst"), d.join("exports"));
        std::fs::create_dir_all(src.join("sounds")).unwrap();
        std::fs::create_dir_all(dst.join("sounds")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(src.join("sounds/a.json"), b"{}").unwrap();
        std::fs::write(src.join("sounds/b.json"), b"{}").unwrap();
        let opts = setup::ExportOptions { with_samples: false, made_by: "test".into() };
        let exported = setup::export(&src, &out, "Gig", &opts, &mut |_, _, _| {}).unwrap();
        setup::request(&dst, &exported).unwrap();

        let mut beats = 0u32;
        let res = at_start_beating(&dst, || beats += 1).expect("restore ran");
        assert!(res.restored, "{res:?}");
        // At least: before, one per file (2), final progress, and after = 5+.
        assert!(beats >= 5, "expected beats during restore, got {beats}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
