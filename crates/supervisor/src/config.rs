// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `superd`'s config: what to run in normal and in safe mode.
//!
//! ```text
//! # comment
//! [normal]
//! /run/mpc-live/bin/engined
//! /storage/VST2 Plugins/sd88me - VST - JN-106
//! --live
//! [safe]
//! /run/mpc-live/bin/engined
//! ...
//! ```
//!
//! One argument per line, taken as is after trimming, so paths with spaces need no quoting. Blank
//! lines and lines starting with `#` are skipped. Both sections are required and must not be empty.
//!
//! An optional `[ui]` section names the screen: superd keeps it running next to the engine, in
//! either mode, and restarts it on its own when it exits. The engine never waits on it.
//!
//! An optional `[watchdog]` section turns on the hang watchdog (`crate::watchdog`): its first line
//! is the seconds without a heartbeat after which the engine is killed and restarted, an optional
//! second line the heartbeat file (default `/run/mpc-live/heartbeat`).

use crate::policy::Mode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub normal: Vec<String>,
    pub safe: Vec<String>,
    pub ui: Option<Vec<String>>,
    /// The hang watchdog: how long without a heartbeat, and the file the engine beats in.
    pub watchdog: Option<(std::time::Duration, std::path::PathBuf)>,
}

/// Where the engine beats when `[watchdog]` names no file.
pub const HEARTBEAT_FILE: &str = "/run/mpc-live/heartbeat";

impl Config {
    pub fn argv(&self, mode: Mode) -> &[String] {
        match mode {
            Mode::Normal => &self.normal,
            Mode::Safe => &self.safe,
        }
    }
}

pub fn parse(text: &str) -> Result<Config, String> {
    let (mut normal, mut safe, mut ui) = (None::<Vec<String>>, None::<Vec<String>>, None::<Vec<String>>);
    let mut watchdog = None::<Vec<String>>;
    // 0 normal, 1 safe, 2 ui, 3 watchdog
    let mut current: Option<u8> = None;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let section = match line {
            "[normal]" => Some((0, &mut normal)),
            "[safe]" => Some((1, &mut safe)),
            "[ui]" => Some((2, &mut ui)),
            "[watchdog]" => Some((3, &mut watchdog)),
            _ if line.starts_with('[') => return Err(format!("line {}: unknown section {line}", n + 1)),
            _ => None,
        };
        if let Some((mode, slot)) = section {
            if slot.is_some() {
                return Err(format!("line {}: {line} appears twice", n + 1));
            }
            *slot = Some(Vec::new());
            current = Some(mode);
            continue;
        }
        let slot = match current {
            Some(0) => normal.as_mut(),
            Some(1) => safe.as_mut(),
            Some(2) => ui.as_mut(),
            Some(_) => watchdog.as_mut(),
            None => return Err(format!("line {}: '{line}' before [normal] or [safe]", n + 1)),
        };
        slot.expect("section opened").push(line.to_string());
    }
    let need = |v: Option<Vec<String>>, name: &str| match v {
        Some(v) if !v.is_empty() => Ok(v),
        Some(_) => Err(format!("[{name}] is empty")),
        None => Err(format!("[{name}] is missing")),
    };
    let ui = match ui {
        Some(v) if v.is_empty() => return Err("[ui] is empty".into()),
        u => u,
    };
    let watchdog = match watchdog.as_deref() {
        None => None,
        Some([secs]) | Some([secs, _]) => {
            let s: f64 = secs.parse().ok().filter(|s: &f64| s.is_finite() && *s >= 1.0).ok_or_else(|| format!("[watchdog]: '{secs}' is not a number of seconds, 1 or more"))?;
            let file = watchdog.as_ref().and_then(|w| w.get(1)).map_or(HEARTBEAT_FILE, |f| f.as_str());
            Some((std::time::Duration::from_secs_f64(s), std::path::PathBuf::from(file)))
        }
        Some(_) => return Err("[watchdog] takes the seconds, then at most a file".into()),
    };
    Ok(Config { normal: need(normal, "normal")?, safe: need(safe, "safe")?, ui, watchdog })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_hold_one_argument_per_line() {
        let c = parse(
            "# live rig\n[normal]\n/bin/engined\n  /storage/VST2 Plugins/JN 106  \n--live\n\n[safe]\n/bin/engined\n--status-led\n52\n",
        )
        .unwrap();
        assert_eq!(c.normal, ["/bin/engined", "/storage/VST2 Plugins/JN 106", "--live"]);
        assert_eq!(c.argv(Mode::Safe), ["/bin/engined", "--status-led", "52"]);
        assert_eq!(c.ui, None);
    }

    #[test]
    fn the_ui_section_is_optional() {
        let c = parse("[ui]\n/bin/mpc-ui\n--engine\n/run/e.sock\n[normal]\na\n[safe]\nb\n").unwrap();
        assert_eq!(c.ui.as_deref(), Some(&["/bin/mpc-ui".to_string(), "--engine".into(), "/run/e.sock".into()][..]));
        assert!(parse("[normal]\na\n[safe]\nb\n[ui]\n").unwrap_err().contains("[ui] is empty"));
    }

    #[test]
    fn both_sections_are_required_and_non_empty() {
        assert!(parse("[normal]\na\n").unwrap_err().contains("[safe] is missing"));
        assert!(parse("[normal]\na\n[safe]\n").unwrap_err().contains("[safe] is empty"));
        assert!(parse("a\n[normal]\nb\n[safe]\nc\n").unwrap_err().contains("before"));
        assert!(parse("[normal]\na\n[normal]\nb\n[safe]\nc\n").unwrap_err().contains("twice"));
        assert!(parse("[normal]\na\n[extra]\n").unwrap_err().contains("unknown section"));
    }

    #[test]
    fn the_watchdog_section_is_optional_and_takes_seconds_and_a_file() {
        let base = "[normal]\na\n[safe]\nb\n";
        assert_eq!(parse(base).unwrap().watchdog, None);
        let c = parse(&format!("{base}[watchdog]\n5\n")).unwrap();
        assert_eq!(c.watchdog, Some((std::time::Duration::from_secs(5), HEARTBEAT_FILE.into())));
        let c = parse(&format!("[watchdog]\n2.5\n/tmp/beat\n{base}")).unwrap();
        assert_eq!(c.watchdog, Some((std::time::Duration::from_millis(2500), "/tmp/beat".into())));
        for bad in ["[watchdog]\n", "[watchdog]\nsoon\n", "[watchdog]\n0\n", "[watchdog]\n5\na\nb\n"] {
            assert!(parse(&format!("{base}{bad}")).is_err(), "{bad:?}");
        }
    }
}
