// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Environment every plugin host inherits: the `KEY=VALUE` lines of `PLUGIN_ENV_FILE`
//! (`$MPC_PLUGIN_ENV` elsewhere), for plugins that read settings from the environment. Ours
//! (2026-12-09): the core sets none of its own; what a plugin needs comes with that plugin's
//! setup. A variable already set (by hand, by superd for lived) is kept.
//!
//! ```text
//! # /storage/mpc-live-os/plugin-env
//! MYSYNTH_SYNC=off
//! MYSYNTH_CACHE_MB=200
//! ```

use std::path::PathBuf;

/// Where the variables are kept on the MPC.
pub const PLUGIN_ENV_FILE: &str = "/storage/mpc-live-os/plugin-env";

/// The file's variables: one `KEY=VALUE` per line; `#` starts a comment line; lines without `=`
/// or with a key that is not a plain name are skipped.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

/// Those of `vars` the environment (`get`) does not hold yet.
pub fn defaults(vars: Vec<(String, String)>, get: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    vars.into_iter().filter(|(k, _)| get(k).is_none()).collect()
}

/// The file's path: `$MPC_PLUGIN_ENV`, else `PLUGIN_ENV_FILE`.
pub fn path() -> PathBuf {
    std::env::var_os("MPC_PLUGIN_ENV").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(PLUGIN_ENV_FILE))
}

/// Sets the file's variables in this process, so every host it starts inherits them. Call it at
/// the top of `main`, before any thread starts. No file: nothing to set.
pub fn apply() {
    let Ok(text) = std::fs::read_to_string(path()) else { return };
    for (k, v) in defaults(parse(&text), |k| std::env::var(k).ok()) {
        // SAFETY: called before any other thread exists (see above).
        unsafe { std::env::set_var(k, v) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_variables_and_comments_and_junk_are_skipped() {
        let v = parse("# plugin settings\nMYSYNTH_SYNC=off\n\n  CACHE_MB = 200 \nno equals\nBAD KEY=1\n=x\n");
        assert_eq!(v, [("MYSYNTH_SYNC".to_string(), "off".to_string()), ("CACHE_MB".to_string(), "200".to_string())]);
    }

    #[test]
    fn a_value_already_set_is_kept() {
        let v = parse("A=1\nB=2");
        assert_eq!(defaults(v, |k| (k == "A").then(|| "on".into())), [("B".to_string(), "2".to_string())]);
    }
}
