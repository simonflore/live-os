// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine stats: how long each plugin host takes per block, how busy each core gets, and what
//! the hosts hold in memory. The engine's ticker publishes the timing (`publish`) into the shared
//! memory; the brain reads it with `/proc` when the stats sheet is open (`RealHosts::engine_stats`).

use super::*;
use engine::manager::busiest_together;
use hostlink::region::RING_LEN;

/// How often the ticker publishes. The timing ring covers about 1.5 s at 64 frames, so nothing
/// falls between two looks.
pub(super) const STATS_EVERY: Duration = Duration::from_millis(500);

/// Process times of each slot, newest first: kept by the ticker so a publish allocates nothing.
pub(super) struct StatsBufs(Vec<Vec<u64>>);

impl StatsBufs {
    pub(super) fn new(slots: usize) -> StatsBufs {
        StatsBufs((0..slots).map(|_| vec![0; RING_LEN]).collect())
    }
}

/// Writes each slot's timing and each core's busiest block where the brain reads them. Called
/// under the manager's lock.
pub(super) fn publish(m: &HostManager, slots: &[SlotId], block: u32, sh: &Shared, bufs: &mut StatsBufs) {
    let st = &sh.stats;
    let period_us = (block as u64 * 1_000_000 / SAMPLE_RATE as u64) as u32;
    st.block.store(block, Ordering::Relaxed);
    st.period_us.store(period_us, Ordering::Relaxed);
    let mut lens = [0usize; SLOTS];
    for (i, &id) in slots.iter().enumerate().take(SLOTS) {
        let n = m.recent_ns(id, &mut bufs.0[i]);
        lens[i] = n;
        let cpu = m.cpu(id).filter(|&c| c < CPUS).map_or(CPU_NONE, |c| c as u8);
        st.cpu[i].store(cpu, Ordering::Relaxed);
        let (peak, p99, over) = summary(&bufs.0[i][..n], period_us as u64 * 1000);
        st.peak_us[i].store((peak / 1000) as u32, Ordering::Relaxed);
        st.p99_us[i].store((p99 / 1000) as u32, Ordering::Relaxed);
        st.over[i].store(over, Ordering::Relaxed);
    }
    for c in 0..CPUS {
        let rings: Vec<&[u64]> = (0..slots.len().min(SLOTS)).filter(|&i| st.cpu[i].load(Ordering::Relaxed) as usize == c && m.state(slots[i]) == Some(HostState::Running)).map(|i| &bufs.0[i][..lens[i]]).collect();
        st.core_us[c].store((busiest_together(&rings) / 1000) as u32, Ordering::Relaxed);
    }
    st.gen.fetch_add(1, Ordering::Release);
}

/// Longest call, 99th percentile and calls over `period_ns`, from process times in any order.
fn summary(ns: &[u64], period_ns: u64) -> (u64, u64, u32) {
    if ns.is_empty() {
        return (0, 0, 0);
    }
    let mut sorted = ns.to_vec();
    sorted.sort_unstable();
    let p99 = sorted[(sorted.len() * 99).div_ceil(100).saturating_sub(1)];
    (sorted[sorted.len() - 1], p99, ns.iter().filter(|&&x| x > period_ns).count() as u32)
}

/// From `/proc/<pid>/stat`: major page faults so far (field 12) and the CPU it last ran on (39).
pub(super) fn proc_stat(pid: u32) -> Option<(u64, u32)> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&s)
}

fn parse_stat(s: &str) -> Option<(u64, u32)> {
    // The name (field 2) is in parentheses and may hold spaces: count from after it.
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // `rest` starts at field 3.
    Some((f.get(12 - 3)?.parse().ok()?, f.get(39 - 3)?.parse().ok()?))
}

/// From `/proc/meminfo`: MemAvailable and MemFree, MB.
pub(super) fn meminfo() -> Option<(u64, u64)> {
    let m = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |key: &str| m.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    Some((kb("MemAvailable:")? / 1024, kb("MemFree:")? / 1024))
}

/// Busy time of each CPU since boot, in clock ticks (`/proc/stat`: all but idle and iowait).
pub(super) fn cpu_busy() -> Vec<(u64, u64)> {
    let Ok(s) = std::fs::read_to_string("/proc/stat") else { return Vec::new() };
    s.lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit()))
        .filter_map(|l| {
            let v: Vec<u64> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            let total: u64 = v.iter().take(8).sum();
            let idle = v.get(3)? + v.get(4).copied().unwrap_or(0);
            Some((total - idle, total))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_finds_the_longest_the_99th_and_the_calls_over_a_period() {
        let mut ns: Vec<u64> = (1..=100).collect();
        ns.reverse();
        assert_eq!(summary(&ns, 95), (100, 99, 5));
        assert_eq!(summary(&[], 10), (0, 0, 0));
    }

    #[test]
    fn faults_and_cpu_are_read_past_a_name_with_spaces() {
        let s = "1234 (Keys Piano Dev) S 1 2 3 4 5 6 7 8 42 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 5 0 0\n";
        assert_eq!(parse_stat(s), Some((42, 5)));
    }
}

/// How often the hosts may move to other cores, and how fast a host's weight forgets a busy
/// moment (per publish): about 10 s to halve, so a song's hits keep counting between them.
const BALANCE_EVERY: Duration = Duration::from_secs(3);
const FORGET: f32 = 0.965;
/// A host that moved stays on its core this long: a move costs its sounds a few late blocks.
const HOLD_AFTER_MOVE: Duration = Duration::from_secs(30);
/// An effect host that left the engine's core comes back only after the core has had room this
/// long. Seen 2026-12-14 on Domino: they left and came back every few seconds as the engine's
/// core went from full to calm and back, and each move was a likely click.
const LIGHT_RETURN_AFTER: Duration = Duration::from_secs(60);

/// A host whose blocks take this long plays (`QUIET_PCT`): moving it could be heard.
fn is_playing(p99_us: u32, period_us: u32) -> bool {
    p99_us as u64 * 100 >= engine::balance::QUIET_PCT as u64 * period_us as u64
}

/// Spreads the plugin hosts over the host cores by their time per block (`engine::balance`).
/// Ours: a host's weight is its 99th percentile, held while it decays, so one quiet second
/// does not pull an organ back beside the others.
pub(super) struct Balancer {
    weight_us: Vec<f32>,
    next: Instant,
    /// When each slot's host last moved.
    moved: Vec<Option<Instant>>,
    /// The light hosts' core's busy and total ticks at the last balance (`/proc/stat`).
    light_ticks: Option<(u64, u64)>,
    /// Since when the engine's core has had room for an effect host to come back.
    room_since: Option<Instant>,
}

impl Balancer {
    pub(super) fn new(slots: usize) -> Balancer {
        Balancer { weight_us: vec![0.0; slots], next: Instant::now() + BALANCE_EVERY, moved: vec![None; slots], light_ticks: None, room_since: None }
    }

    /// After each `publish`: takes in the hosts' times, and now and then moves hosts. `cores`:
    /// the instruments' (big) cores, spread among them; `light`: the effects' core beside the
    /// engine and the spare one they go to when it gets too busy. A host never moves between
    /// the two kinds.
    pub(super) fn tick(&mut self, m: &mut HostManager, slots: &[SlotId], sh: &Shared, cores: &[usize], light: (usize, usize), now: Instant) {
        let st = &sh.stats;
        for (i, w) in self.weight_us.iter_mut().enumerate().take(slots.len().min(SLOTS)) {
            *w = (st.p99_us[i].load(Ordering::Relaxed) as f32).max(*w * FORGET);
        }
        let mut ids = Vec::new();
        let mut hosts = Vec::new();
        let mut held = Vec::new();
        // Moved lately, or playing (only a silent host moves without being heard).
        let mut held_playing = Vec::new();
        let period_us = st.period_us.load(Ordering::Relaxed);
        for (i, &id) in slots.iter().enumerate().take(SLOTS) {
            if let (Some(cpu), Some(HostState::Running)) = (m.cpu(id), m.state(id)) {
                ids.push((i, id));
                hosts.push(engine::balance::Host { cpu, weight_us: self.weight_us[i] as u32 });
                let recent = self.moved.get(i).copied().flatten().is_some_and(|t| now < t + HOLD_AFTER_MOVE);
                let playing = is_playing(st.p99_us[i].load(Ordering::Relaxed), period_us);
                held.push(recent);
                held_playing.push(recent || playing);
            }
        }
        // The step's sounds on different cores, before it plays: the step playing now, then the
        // next one's that do not play now. A silent host moves unheard, so this waits for nothing.
        let mask = |k: usize| -> Vec<bool> {
            let bits = sh.together[k].load(Ordering::Relaxed);
            ids.iter().map(|&(i, _)| bits >> i & 1 == 1).collect()
        };
        let groups = [mask(0), mask(1)];
        let playing: Vec<bool> = hosts.iter().zip(&ids).map(|(_, &(i, _))| is_playing(st.p99_us[i].load(Ordering::Relaxed), period_us)).collect();
        let next_held: Vec<bool> = playing.iter().zip(&groups[0]).map(|(&p, &g)| p || g).collect();
        let spread = engine::balance::spread_step(&hosts, &groups[0], cores, &playing).or_else(|| engine::balance::spread_step(&hosts, &groups[1], cores, &next_held));
        if let Some((k, cpu)) = spread {
            let (i, id) = ids[k];
            if m.move_to(id, cpu) {
                if let Some(t) = self.moved.get_mut(i) {
                    *t = Some(now);
                }
                return; // one move per look
            }
        }
        if now < self.next {
            return;
        }
        self.next = now + BALANCE_EVERY;
        if let Some(next) = engine::balance::plan_keeping_apart(&hosts, cores, period_us, &held_playing, &groups) {
            for ((&(i, id), h), cpu) in ids.iter().zip(&hosts).zip(next) {
                if h.cpu != cpu && m.move_to(id, cpu) {
                    if let Some(t) = self.moved.get_mut(i) {
                        *t = Some(now);
                    }
                }
            }
            return; // one move per balance
        }
        // The light hosts: beside the engine while its core has room, else on the spare core.
        let ticks = cpu_busy().get(light.0).copied();
        let busy_pct = match (ticks, self.light_ticks) {
            (Some((b1, t1)), Some((b0, t0))) if t1 > t0 => (b1.saturating_sub(b0) * 100 / (t1 - t0)) as u32,
            _ => {
                self.light_ticks = ticks;
                return;
            }
        };
        self.light_ticks = ticks;
        // Also look at the busiest per-block sum of hosts on the engine's core (plus the engine's
        // own load): a 1-second transition burst can overflow a block while the 3 s average stays
        // below LIGHT_TIGHT_PCT.
        let core_block_pct = if period_us > 0 {
            let core_us = st.core_us.get(light.0).map_or(0, |x| x.load(Ordering::Relaxed));
            (core_us as u64 * 100 / period_us as u64) as u32
        } else {
            0
        };
        let effective_busy = busy_pct.max(core_block_pct);
        let tight = effective_busy >= engine::balance::LIGHT_TIGHT_PCT;
        if effective_busy < engine::balance::LIGHT_ROOM_PCT {
            self.room_since.get_or_insert(now);
        } else {
            self.room_since = None;
        }
        // Too busy: one leaves even while it plays (the whole engine late is worse than one
        // effect's click). Coming back waits for lasting room and an effect that is silent.
        if !tight && self.room_since.is_none_or(|t| now < t + LIGHT_RETURN_AFTER) {
            return;
        }
        let held = if tight { &held } else { &held_playing };
        if let Some((k, cpu)) = engine::balance::light_move(&hosts, held, effective_busy, period_us, light.0, light.1) {
            let (i, id) = ids[k];
            if m.move_to(id, cpu) {
                eprintln!("lived: light host on slot {i} to core {cpu} (core {} {effective_busy}% busy, avg {busy_pct}%, block {core_block_pct}%)", light.0);
                if let Some(t) = self.moved.get_mut(i) {
                    *t = Some(now);
                }
            }
        }
    }
}
