// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine stats sheet's text (engine.slint places it): one line of totals, then each core
//! that runs plugins and each plugin host. Percentages are of one period, the time a block may
//! take: past 100% that block came late and the sound had a gap.
//!
//! Ours (2026-12-10): warn colours from 80% of a period (a spike away from a miss), a miss in the
//! last minute, or a page fault in the last minute (a sample read from storage while playing).

use rig::proto::{CoreStat, EngineStatsView, HostStat};

/// Over this share of a period a block is close to coming late.
pub const NEAR_PCT: u32 = 80;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HostLine {
    pub name: String,
    pub core: String,
    pub playing: bool,
    pub now_pct: u32,
    pub now: String,
    pub worst_pct: u32,
    pub worst: String,
    pub p99: String,
    pub late: String,
    pub late_warn: bool,
    pub mem: String,
    pub faults: String,
    pub faults_warn: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CoreLine {
    pub name: String,
    pub hosts: String,
    pub now_pct: u32,
    pub now: String,
    pub worst_pct: u32,
    pub worst: String,
    pub use_: String,
}

/// "64 frames · 1.45 ms a block · render 9% · 0 dropouts".
pub fn summary(v: &EngineStatsView) -> String {
    format!("{} frames · {:.2} ms a block · render {}% · {} dropout{}", v.block, v.period_us as f32 / 1000.0, v.load_pct, v.dropouts, if v.dropouts == 1 { "" } else { "s" })
}

/// "0.9 GB available · 33 MB free", and whether it is low.
pub fn memory(v: &EngineStatsView) -> (String, bool) {
    match (v.mem_available_mb, v.mem_free_mb) {
        (Some(a), Some(f)) => (format!("{:.1} GB available · {f} MB free", a as f32 / 1024.0), a < 700),
        _ => (String::new(), false),
    }
}

pub fn host_line(h: &HostStat) -> HostLine {
    HostLine {
        name: h.name.clone(),
        core: h.cpu.map(|c| format!("CPU {c}")).unwrap_or_else(|| "–".into()),
        playing: h.playing,
        now_pct: h.peak_pct,
        now: format!("{}%", h.peak_pct),
        worst_pct: h.worst_minute_pct,
        worst: format!("{}%", h.worst_minute_pct),
        p99: format!("{}%", h.p99_pct),
        late: if h.late_minute > 0 { format!("{} · {} total", h.late_minute, h.late) } else { h.late.to_string() },
        late_warn: h.late_minute > 0,
        mem: h.rss_mb.map(|m| format!("{m} MB")).unwrap_or_else(|| "–".into()),
        faults: h.faults_minute.to_string(),
        faults_warn: h.faults_minute > 0,
    }
}

pub fn core_line(c: &CoreStat) -> CoreLine {
    CoreLine {
        name: format!("CPU {}", c.cpu),
        hosts: format!("{} host{} · {} playing", c.hosts, if c.hosts == 1 { "" } else { "s" }, c.playing),
        now_pct: c.busiest_pct,
        now: format!("{}%", c.busiest_pct),
        worst_pct: c.worst_minute_pct,
        worst: format!("{}%", c.worst_minute_pct),
        use_: format!("{}% busy", c.use_pct),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_that_missed_blocks_this_minute_says_how_many_and_warns() {
        let h = HostStat { slot: 0, name: "Piano device".into(), cpu: Some(4), playing: true, late: 1134, late_minute: 12, peak_pct: 130, p99_pct: 40, worst_minute_pct: 210, rss_mb: Some(480), faults_minute: 0, ..Default::default() };
        let l = host_line(&h);
        assert_eq!((l.core.as_str(), l.now.as_str(), l.worst.as_str(), l.p99.as_str()), ("CPU 4", "130%", "210%", "40%"));
        assert_eq!((l.late.as_str(), l.late_warn), ("12 · 1134 total", true));
        assert_eq!((l.mem.as_str(), l.faults_warn), ("480 MB", false));
    }

    #[test]
    fn a_calm_host_shows_its_total_without_a_warning() {
        let h = HostStat { name: "FX rack 1".into(), late: 3, ..Default::default() };
        let l = host_line(&h);
        assert_eq!((l.late.as_str(), l.late_warn, l.core.as_str(), l.mem.as_str()), ("3", false, "–", "–"));
    }

    #[test]
    fn the_totals_and_memory_read_as_a_line() {
        let v = EngineStatsView { block: 64, period_us: 1451, load_pct: 9, dropouts: 1, mem_available_mb: Some(880), mem_free_mb: Some(33), ..Default::default() };
        assert_eq!(summary(&v), "64 frames · 1.45 ms a block · render 9% · 1 dropout");
        assert_eq!(memory(&v), ("0.9 GB available · 33 MB free".to_string(), false));
        let c = core_line(&CoreStat { cpu: 5, hosts: 6, playing: 2, busiest_pct: 95, worst_minute_pct: 180, use_pct: 22 });
        assert_eq!((c.name.as_str(), c.hosts.as_str(), c.worst.as_str(), c.use_.as_str()), ("CPU 5", "6 hosts · 2 playing", "180%", "22% busy"));
    }
}
