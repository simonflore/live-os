// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine stats sheet (`Cmd::EngineStats`): per plugin host how long its blocks take against
//! the period, its misses and memory; per core how busy its hosts get together. Built about once
//! a second while the sheet is open, from what `Hosts::engine_stats` reads; the last minute of
//! looks is kept for the "worst this minute" columns, as the player looks after the crackle.

use super::*;
use rig::proto::{CoreStat, EngineStatsView, HostStat};
use std::collections::VecDeque;

/// How often the sheet is rebuilt while open.
const STATS_EVERY: Duration = Duration::from_secs(1);
/// How far back "this minute" reaches.
const STATS_WINDOW: Duration = Duration::from_secs(60);

/// What the engine and the system tell of the plugin hosts at one look (`Hosts::engine_stats`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawStats {
    pub block: u32,
    /// The time one block may take, µs.
    pub period_us: u32,
    /// Per slot (`SLOTS` of them).
    pub slots: Vec<RawSlot>,
    /// Per CPU: the busiest block of the hosts pinned to it, µs.
    pub core_us: Vec<u32>,
    /// Per CPU: busy and total clock ticks since boot (`/proc/stat`).
    pub cpu_ticks: Vec<(u64, u64)>,
    /// MemAvailable and MemFree, MB.
    pub mem: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawSlot {
    pub cpu: Option<u32>,
    /// Longest and 99th percentile block over the host's timing ring (about the last 1.5 s), µs.
    pub peak_us: u32,
    pub p99_us: u32,
    /// Major page faults so far, and resident memory.
    pub faults: Option<u64>,
    pub rss_mb: Option<u64>,
    /// Blocks its host ran with MIDI in, and with only audio in, so far (`SlotShared`).
    pub woke: Option<(u64, u64)>,
}

/// One look, kept for the minute.
struct Look {
    at: Instant,
    late: [u64; SLOTS],
    faults: Vec<Option<u64>>,
    woke: Vec<Option<(u64, u64)>>,
    peak_us: Vec<u32>,
    core_us: Vec<u32>,
}

/// The open sheet: the looks of the last minute and what it shows now.
#[derive(Default)]
pub(super) struct StatsSheet {
    looks: VecDeque<Look>,
    next: Option<Instant>,
    prev_ticks: Vec<(u64, u64)>,
    pub(super) view: Option<EngineStatsView>,
}

fn pct(us: u32, period_us: u32) -> u32 {
    if period_us == 0 {
        0
    } else {
        ((us as u64 * 100 + period_us as u64 / 2) / period_us as u64) as u32
    }
}

/// A step is too heavy from this share of a block on the busiest big core...
pub const HEAVY_PCT: u32 = 90;
/// How often the watch looks, and how fast a sound's time forgets a busy moment (per look).
const HEAVY_EVERY: Duration = Duration::from_secs(1);
const HEAVY_FORGET: f32 = 0.93;
/// The big cores the instruments share (the model's `CpuPlan::hosts`).
fn big_cores() -> usize {
    common::device::Profile::here().cpus.hosts.len()
}

/// The too-heavy watch: each sound's time per block, held at its highest while it decays, and
/// the steps measured too heavy (song id, step id -> %). Ours (2026-12-13).
#[derive(Default)]
pub(super) struct Heavy {
    weight_us: Vec<f32>,
    next: Option<Instant>,
    /// The step the weights are of: a new one starts from zero.
    step: Option<(String, String)>,
    steps: HashMap<(String, String), u32>,
}

impl Heavy {
    pub(super) fn pct(&self, k: &(String, String)) -> u32 {
        self.steps.get(k).copied().unwrap_or(0)
    }

    pub(super) fn forget(&mut self, k: &(String, String)) {
        self.steps.remove(k);
        self.weight_us.iter_mut().for_each(|w| *w = 0.0);
    }
}

impl Brain {
    /// The step the too-heavy watch speaks of: the song and the step whose sounds play.
    pub(super) fn heavy_key(&self) -> Option<(String, String)> {
        Some((self.song()?.song_id.clone(), self.source()?))
    }

    /// Every second: the current step's instruments, spread at best over the big cores; over
    /// `HEAVY_PCT` of a block, the step is marked too heavy (it stays until it is edited).
    fn heavy_tick(&mut self, h: &dyn Hosts, now: Instant) {
        if self.heavy.next.is_some_and(|t| now < t) {
            return;
        }
        self.heavy.next = Some(now + HEAVY_EVERY);
        let Some(key) = self.heavy_key() else { return };
        let Some((period, p99)) = h.host_times() else { return };
        if self.heavy.step.as_ref() != Some(&key) {
            self.heavy.step = Some(key.clone());
            self.heavy.weight_us = vec![0.0; p99.len()];
        }
        self.heavy.weight_us.resize(p99.len(), 0.0);
        let mask = self.current_mask;
        let instrument: Vec<bool> = (0..p99.len()).map(|s| s < 64 && mask >> s & 1 == 1 && !(self.is_rack(s) || self.is_insert(s) || self.is_fx_host(s))).collect();
        let mut on = Vec::new();
        for (s, (w, &t)) in self.heavy.weight_us.iter_mut().zip(&p99).enumerate() {
            *w = (t as f32).max(*w * HEAVY_FORGET);
            if instrument[s] {
                on.push(*w as u32);
            }
        }
        let p = pct(engine::balance::spread_worst(&on, big_cores()), period);
        if p >= HEAVY_PCT && p > self.heavy.pct(&key) {
            self.heavy.steps.insert(key, p);
            self.changed = true;
        }
    }

    pub(super) fn engine_stats_open(&mut self, open: bool) {
        self.stats_sheet = open.then(StatsSheet::default);
        self.changed = true;
    }

    /// Rebuilds the sheet when it is open and due. From the brain's loop.
    pub fn stats_tick(&mut self, h: &dyn Hosts, now: Instant) {
        self.heavy_tick(h, now);
        let due = self.stats_sheet.as_ref().is_some_and(|s| s.next.is_none_or(|t| now >= t));
        if !due {
            return;
        }
        let Some(raw) = h.engine_stats() else {
            if let Some(s) = self.stats_sheet.as_mut() {
                s.next = Some(now + STATS_EVERY);
            }
            return;
        };
        let inputs = self.inputs.get();
        let labels: Vec<Option<String>> = (0..SLOTS).map(|s| (h.status(s) != SlotStatus::Empty).then(|| self.slot_label(s))).collect();
        let (mask, late, load_pct, dropouts) = (self.current_mask, self.late, self.load_pct, self.dropouts);
        let Some(sheet) = self.stats_sheet.as_mut() else { return };
        sheet.next = Some(now + STATS_EVERY);
        sheet.looks.push_back(Look {
            at: now,
            late,
            faults: raw.slots.iter().map(|s| s.faults).collect(),
            woke: raw.slots.iter().map(|s| s.woke).collect(),
            peak_us: raw.slots.iter().map(|s| s.peak_us).collect(),
            core_us: raw.core_us.clone(),
        });
        while sheet.looks.front().is_some_and(|l| now.duration_since(l.at) > STATS_WINDOW) {
            sheet.looks.pop_front();
        }
        let first = sheet.looks.front().expect("just pushed");
        let period = raw.period_us;
        let playing = |s: usize| s < 64 && mask >> s & 1 == 1;

        let mut hosts: Vec<HostStat> = (0..SLOTS.min(raw.slots.len()))
            .filter_map(|s| {
                let name = labels[s].clone()?;
                let r = &raw.slots[s];
                let worst = sheet.looks.iter().filter_map(|l| l.peak_us.get(s).copied()).max().unwrap_or(0);
                let faults_minute = match (r.faults, first.faults.get(s).copied().flatten()) {
                    (Some(now_f), Some(then)) => now_f.saturating_sub(then),
                    _ => 0,
                };
                Some(HostStat {
                    slot: s as u32,
                    name,
                    cpu: r.cpu,
                    playing: playing(s),
                    late: late[s],
                    late_minute: late[s].saturating_sub(first.late[s]),
                    peak_pct: pct(r.peak_us, period),
                    p99_pct: pct(r.p99_us, period),
                    worst_minute_pct: pct(worst, period),
                    rss_mb: r.rss_mb,
                    faults_minute,
                    input: inputs[s],
                    woke_midi_minute: match (r.woke, first.woke.get(s).copied().flatten()) {
                        (Some((now_m, _)), Some((then, _))) => now_m.saturating_sub(then),
                        _ => 0,
                    },
                    woke_input_minute: match (r.woke, first.woke.get(s).copied().flatten()) {
                        (Some((_, now_i)), Some((_, then))) => now_i.saturating_sub(then),
                        _ => 0,
                    },
                })
            })
            .collect();
        hosts.sort_by(|a, b| b.playing.cmp(&a.playing).then(b.worst_minute_pct.cmp(&a.worst_minute_pct)).then(a.slot.cmp(&b.slot)));

        let mut cpus: Vec<u32> = hosts.iter().filter_map(|x| x.cpu).collect();
        cpus.sort_unstable();
        cpus.dedup();
        let cores = cpus
            .into_iter()
            .map(|c| {
                let ci = c as usize;
                let on: Vec<&HostStat> = hosts.iter().filter(|x| x.cpu == Some(c)).collect();
                let use_pct = match (raw.cpu_ticks.get(ci), sheet.prev_ticks.get(ci)) {
                    (Some(&(b1, t1)), Some(&(b0, t0))) if t1 > t0 => ((b1.saturating_sub(b0)) * 100 / (t1 - t0)) as u32,
                    _ => 0,
                };
                CoreStat {
                    cpu: c,
                    hosts: on.len() as u32,
                    playing: on.iter().filter(|x| x.playing).count() as u32,
                    busiest_pct: pct(raw.core_us.get(ci).copied().unwrap_or(0), period),
                    worst_minute_pct: pct(sheet.looks.iter().filter_map(|l| l.core_us.get(ci).copied()).max().unwrap_or(0), period),
                    use_pct,
                }
            })
            .collect();
        sheet.prev_ticks = raw.cpu_ticks.clone();
        sheet.view = Some(EngineStatsView {
            block: raw.block,
            period_us: period,
            load_pct,
            dropouts,
            mem_available_mb: raw.mem.map(|m| m.0),
            mem_free_mb: raw.mem.map(|m| m.1),
            cores,
            hosts,
        });
        self.changed = true;
    }
}
