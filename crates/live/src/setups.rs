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
    let mut last = 0u64;
    let r = setup::resume(root, &mut |done, total, _| {
        // Into the journal every ~100 MB, so a long copy of samples is not taken for a hang.
        if done >= last + (100 << 20) || (total > 0 && done == total && last != total) {
            last = done;
            eprintln!("lived: restoring setup: {} of {}", setup::size_text(done), setup::size_text(total));
        }
    });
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
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(at_start(&d), None);
    }
}
