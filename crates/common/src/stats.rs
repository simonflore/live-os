// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Per-call timings -> percentiles against the period budget.
use serde::Serialize;

pub struct Timings {
    ns: Vec<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub calls: usize,
    pub budget_us: f64,
    pub p50_us: f64,
    pub p99_us: f64,
    pub p999_us: f64,
    pub max_us: f64,
    pub max_after_warmup_us: f64,
    pub over_budget: usize,
    pub load_p99_pct: f64,
}

fn us(ns: u64) -> f64 {
    ns as f64 / 1000.0
}

impl Timings {
    pub fn with_capacity(n: usize) -> Timings {
        Timings { ns: Vec::with_capacity(n) }
    }

    pub fn push(&mut self, ns: u64) {
        self.ns.push(ns);
    }

    /// Forgets every call and keeps the capacity, so a ring of runs never allocates.
    pub fn clear(&mut self) {
        self.ns.clear();
    }

    /// Nearest-rank percentiles on a sorted copy. The first `warmup_calls` count everywhere
    /// except in `max_after_warmup_us`, so a first-note spike stays visible.
    pub fn report(&self, block: u32, sample_rate: u32, warmup_calls: usize) -> Report {
        let budget_us = block as f64 / sample_rate as f64 * 1e6;
        let mut s = self.ns.clone();
        s.sort_unstable();
        let pct = |p: f64| -> f64 {
            if s.is_empty() {
                return 0.0;
            }
            let rank = (p * s.len() as f64).ceil().max(1.0) as usize;
            us(s[rank.min(s.len()) - 1])
        };
        let p99 = pct(0.99);
        Report {
            calls: s.len(),
            budget_us,
            p50_us: pct(0.50),
            p99_us: p99,
            p999_us: pct(0.999),
            max_us: s.last().map_or(0.0, |v| us(*v)),
            max_after_warmup_us: self.ns.iter().skip(warmup_calls).max().map_or(0.0, |v| us(*v)),
            over_budget: s.iter().filter(|v| us(**v) > budget_us).count(),
            load_p99_pct: p99 / budget_us * 100.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_and_percentiles() {
        let mut t = Timings::with_capacity(1000);
        for i in 0..1000 {
            t.push(if i == 500 { 2_000_000 } else { 300_000 });
        }
        let r = t.report(64, 44100, 0);
        assert!((r.budget_us - 1451.2).abs() < 0.1); // 64 / 44100 s
        assert_eq!(r.calls, 1000);
        assert_eq!(r.p50_us, 300.0);
        assert_eq!(r.max_us, 2000.0);
        assert_eq!(r.over_budget, 1);
        assert!((r.load_p99_pct - 300.0 / 1451.247 * 100.0).abs() < 0.01);
    }

    #[test]
    fn warmup_spike_stays_visible() {
        let mut t = Timings::with_capacity(10);
        t.push(5_000_000);
        for _ in 0..9 {
            t.push(100_000);
        }
        let r = t.report(64, 44100, 1);
        assert_eq!(r.max_us, 5000.0);
        assert_eq!(r.max_after_warmup_us, 100.0);
    }

    #[test]
    fn nearest_rank_p999() {
        let mut t = Timings::with_capacity(1000);
        for i in 1..=1000u64 {
            t.push(i * 1000);
        }
        let r = t.report(64, 44100, 0);
        assert_eq!((r.p50_us, r.p99_us, r.p999_us), (500.0, 990.0, 999.0));
    }
}
