// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Which core each plugin host runs on. Hosts on one core take turns every block, so a core's
//! block is as long as its hosts' times added up; a heavy host beside others makes all of them
//! late (Seen: 2026-12-10, two heavy organ plugins at ~100% of a block each, every host beside them
//! late). `plan` spreads the hosts by their measured time: heaviest first, each on the core
//! with the least so far (longest processing time first).

/// One host as the balancer sees it: the core it is on and its time per block (µs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Host {
    pub cpu: usize,
    pub weight_us: u32,
}

/// The busiest core's time per block (µs) when the hosts run on `cpus`.
pub fn worst(hosts: &[Host], cpus: &[usize], cores: &[usize]) -> u32 {
    cores.iter().map(|&c| hosts.iter().zip(cpus).filter(|(_, &k)| k == c).map(|(h, _)| h.weight_us).sum::<u32>()).max().unwrap_or(0)
}

/// A core for each host, in `hosts`' order, when moving one host lowers the busiest core by at
/// least `min_gain_us`; None when the hosts are best left where they are. Hosts on a core outside
/// `cores` stay there and are not counted.
pub fn plan(hosts: &[Host], cores: &[usize], min_gain_us: u32) -> Option<Vec<usize>> {
    plan_holding(hosts, cores, min_gain_us, &vec![false; hosts.len()])
}

/// As `plan`, never moving the hosts `held` marks (moved lately); they still count where they are.
/// One host moves per plan: from the busiest core, the one whose move to another core lowers the
/// busiest core most. A whole new layout from slightly changed weights moved half the hosts every
/// few seconds, some back and forth, and each move left its sounds with gaps (seen 2026-12-13);
/// one move that must clearly help settles instead of shuffling.
pub fn plan_holding(hosts: &[Host], cores: &[usize], min_gain_us: u32, held: &[bool]) -> Option<Vec<usize>> {
    let now: Vec<usize> = hosts.iter().map(|h| h.cpu).collect();
    let before = worst(hosts, &now, cores);
    let mut best: Option<(u32, Vec<usize>)> = None;
    for i in 0..hosts.len() {
        if held.get(i).copied().unwrap_or(false) || !cores.contains(&hosts[i].cpu) {
            continue;
        }
        for &c in cores {
            if c == hosts[i].cpu {
                continue;
            }
            let mut next = now.clone();
            next[i] = c;
            let w = worst(hosts, &next, cores);
            if best.as_ref().map_or(true, |(bw, _)| w < *bw) {
                best = Some((w, next));
            }
        }
    }
    best.filter(|(w, _)| w + min_gain_us <= before).map(|(_, next)| next)
}

/// The busiest big core this full (% of a block) before any host moves among them. Seen
/// 2026-12-14 on Domino played hard: cores 4/5/6 at 63/75/51%, none late, and the balancer still
/// moved the big hosts between them now and then; each move of a playing host is a likely click.
/// Under this, nothing is late, so nothing moves.
pub const BIG_TIGHT_PCT: u32 = 85;

/// A host this quiet (its 99th percentile, % of a block) is silent: the host skips a silent
/// plugin, so it takes almost nothing. Only such a host is moved to make room, so a move is
/// never heard; a host that plays waits until it is quiet.
pub const QUIET_PCT: u32 = 5;

/// As `plan_holding`, only when the busiest of `cores` is at least `BIG_TIGHT_PCT` of `period_us`.
pub fn plan_when_tight(hosts: &[Host], cores: &[usize], period_us: u32, held: &[bool]) -> Option<Vec<usize>> {
    let now: Vec<usize> = hosts.iter().map(|h| h.cpu).collect();
    if (worst(hosts, &now, cores) as u64) * 100 < BIG_TIGHT_PCT as u64 * period_us as u64 {
        return None;
    }
    plan_holding(hosts, cores, period_us / 10, held)
}

/// How many of `group`'s hosts are on core `c`.
fn count_on(hosts: &[Host], group: &[bool], c: usize) -> usize {
    hosts.iter().zip(group).filter(|(h, &g)| g && h.cpu == c).count()
}

/// The hosts of one step (`group`) spread by number over `cores`: one move, (index in `hosts`,
/// core), from a core with at least two more of them than another; None when they are spread or
/// the ones to move are `held` (playing). By number, not by time: a step just loaded has not
/// played yet, and once it plays its hosts stay where they are. Seen 2026-12-23: a step's three
/// synths all on core 5 (61% of a block) while core 4 did nothing.
pub fn spread_step(hosts: &[Host], group: &[bool], cores: &[usize], held: &[bool]) -> Option<(usize, usize)> {
    let load = |c: usize| hosts.iter().filter(|h| h.cpu == c).map(|h| h.weight_us as u64).sum::<u64>();
    let to = cores.iter().copied().min_by_key(|&c| (count_on(hosts, group, c), load(c)))?;
    let few = count_on(hosts, group, to);
    let i = (0..hosts.len())
        .filter(|&i| group[i] && !held[i] && cores.contains(&hosts[i].cpu))
        .filter(|&i| count_on(hosts, group, hosts[i].cpu) >= few + 2)
        .max_by_key(|&i| (count_on(hosts, group, hosts[i].cpu), std::cmp::Reverse(hosts[i].weight_us)))?;
    Some((i, to))
}

/// As `plan_when_tight`, never a move that puts more of a step's hosts (`groups`) together than
/// there were on the core the host leaves: the balancer sees only what played lately, and would
/// put a step's silent synth beside its others (seen 2026-12-23, slot 21 from core 4 to 5).
pub fn plan_keeping_apart(hosts: &[Host], cores: &[usize], period_us: u32, held: &[bool], groups: &[Vec<bool>]) -> Option<Vec<usize>> {
    let mut held = held.to_vec();
    loop {
        let next = plan_when_tight(hosts, cores, period_us, &held)?;
        let i = (0..hosts.len()).find(|&i| next[i] != hosts[i].cpu)?;
        let stacks = groups.iter().any(|g| g[i] && count_on(hosts, g, next[i]) + 1 > count_on(hosts, g, hosts[i].cpu));
        if !stacks {
            return Some(next);
        }
        held[i] = true; // this one stays: is there another move that helps?
    }
}

/// The busiest of `cores` cores when hosts of these times per block are spread at best
/// (heaviest first, each on the core with the least so far).
pub fn spread_worst(weights_us: &[u32], cores: usize) -> u32 {
    let mut w = weights_us.to_vec();
    w.sort_unstable_by(|a, b| b.cmp(a));
    let mut bins = vec![0u32; cores.max(1)];
    for x in w {
        if let Some(b) = bins.iter_mut().min() {
            *b += x;
        }
    }
    bins.into_iter().max().unwrap_or(0)
}

/// The engine's core this busy (its own blocks and the light hosts beside it, %)...
pub const LIGHT_TIGHT_PCT: u32 = 70;
/// ...sends a light host to the spare core; one comes back while the core stays under this with it.
pub const LIGHT_ROOM_PCT: u32 = 50;

/// One move of a light host (an effect) between the engine's core `home` and the `spare` core:
/// (index in `hosts`, core). `busy_pct`: how busy `home` was lately, all in. Too busy, the
/// heaviest light host there leaves; with room again, the lightest on `spare` that fits comes
/// back. Hosts `held` marks (moved lately) stay. Ours (2026-12-13).
pub fn light_move(hosts: &[Host], held: &[bool], busy_pct: u32, period_us: u32, home: usize, spare: usize) -> Option<(usize, usize)> {
    let free = |i: &usize| !held.get(*i).copied().unwrap_or(false);
    if busy_pct >= LIGHT_TIGHT_PCT {
        let i = (0..hosts.len()).filter(|i| hosts[*i].cpu == home).filter(free).max_by_key(|&i| hosts[i].weight_us)?;
        return Some((i, spare));
    }
    let pct = |us: u32| if period_us == 0 { 100 } else { us as u64 * 100 / period_us as u64 } as u32;
    let i = (0..hosts.len()).filter(|i| hosts[*i].cpu == spare).filter(free).min_by_key(|&i| hosts[i].weight_us)?;
    (busy_pct + pct(hosts[i].weight_us) < LIGHT_ROOM_PCT).then_some((i, home))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(cpu: usize, weight_us: u32) -> Host {
        Host { cpu, weight_us }
    }

    /// Seen 2026-12-10: the organs shared cores with others; plans one move at a time (as the
    /// ticker runs them) end with each organ on a core of its own and the busiest core lighter.
    #[test]
    fn heavy_hosts_get_a_core_each_and_the_light_ones_fill_in() {
        let mut hosts = vec![h(4, 280), h(4, 500), h(5, 1400), h(5, 200), h(6, 900), h(6, 600), h(4, 60), h(5, 60)];
        let start: Vec<usize> = hosts.iter().map(|x| x.cpu).collect();
        let mut moves = 0;
        while let Some(next) = plan(&hosts, &[4, 5, 6], 100) {
            for (x, c) in hosts.iter_mut().zip(next) {
                x.cpu = c;
            }
            moves += 1;
            assert!(moves < 10, "it settles");
        }
        let end: Vec<usize> = hosts.iter().map(|x| x.cpu).collect();
        assert_ne!(end[2], end[4], "the two organs on different cores");
        assert!(worst(&hosts, &end, &[4, 5, 6]) < worst(&hosts, &start, &[4, 5, 6]));
    }

    /// Seen 2026-12-13 on a song run-through: every 3 s a whole new layout from slightly changed
    /// weights moved half the hosts, some back and forth (an organ 6 -> 4 -> 5 in 6 s), and each
    /// move left its sounds with gaps. A plan moves one host, the one that helps most.
    #[test]
    fn a_plan_moves_one_host_at_a_time() {
        let hosts = [h(4, 280), h(4, 500), h(5, 1400), h(5, 200), h(6, 900), h(6, 600), h(4, 60), h(5, 60)];
        let now = [4, 4, 5, 5, 6, 6, 4, 5];
        let next = plan(&hosts, &[4, 5, 6], 100).expect("a better spread");
        assert_eq!(next.iter().zip(&now).filter(|(a, b)| a != b).count(), 1, "{next:?}");
        assert!(worst(&hosts, &next, &[4, 5, 6]) < worst(&hosts, &now, &[4, 5, 6]));
    }

    /// Weights that change a little between plans move nothing back.
    #[test]
    fn a_small_change_in_weights_does_not_move_a_host_back() {
        let a = [h(4, 900), h(4, 300), h(5, 700), h(6, 650)];
        let first = plan(&a, &[4, 5, 6], 100).unwrap();
        let moved: Vec<Host> = a.iter().zip(&first).map(|(x, &c)| h(c, x.weight_us)).collect();
        let jitter: Vec<Host> = moved.iter().enumerate().map(|(i, x)| h(x.cpu, x.weight_us + [20, 0, 30, 10][i])).collect();
        assert_eq!(plan(&jitter, &[4, 5, 6], 100), None);
    }

    /// Hosts the caller holds (`fixed`: moved lately) are not moved, but count where they are.
    #[test]
    fn held_hosts_stay_put() {
        let hosts = [h(4, 900), h(4, 800), h(5, 10)];
        let next = plan_holding(&hosts, &[4, 5], 100, &[true, false, false]).unwrap();
        assert_eq!(next, vec![4, 5, 5]);
        assert_eq!(plan_holding(&hosts, &[4, 5], 100, &[true, true, false]), None);
    }

    /// Seen 2026-12-14, Domino played hard: big cores at 63/75/51%, nothing late, hosts still
    /// moved now and then. Below `BIG_TIGHT_PCT` nothing moves; above it, a better spread does.
    #[test]
    fn big_hosts_move_only_when_a_core_is_nearly_full() {
        let period = 1450;
        let calm = [h(4, 900), h(4, 190), h(5, 1090), h(6, 740)]; // 75% at most
        assert_eq!(plan_when_tight(&calm, &[4, 5, 6], period, &[false; 4]), None);
        let full = [h(4, 1000), h(4, 300), h(5, 900), h(6, 200)]; // core 4 at 90%
        assert!(plan_when_tight(&full, &[4, 5, 6], period, &[false; 4]).is_some());
    }

    /// Runs `spread_step` until it settles.
    fn spread_all(hosts: &mut [Host], group: &[bool], held: &[bool]) -> usize {
        let mut moves = 0;
        while let Some((i, c)) = spread_step(hosts, group, &[4, 5, 6], held) {
            hosts[i].cpu = c;
            moves += 1;
            assert!(moves < 20, "it settles");
        }
        moves
    }

    /// Seen 2026-12-23: a jam's three synths (slots 7, 19, 21) all on core 5, core 4 idle.
    #[test]
    fn a_steps_silent_synths_get_a_core_each() {
        // The last two are other songs' hosts.
        let mut hosts = [h(5, 0), h(5, 0), h(5, 0), h(6, 40), h(4, 10)];
        let step = [true, true, true, false, false];
        assert_eq!(spread_all(&mut hosts, &step, &[false; 5]), 2);
        let mut cores: Vec<usize> = hosts[..3].iter().map(|x| x.cpu).collect();
        cores.sort_unstable();
        assert_eq!(cores, [4, 5, 6]);
        assert_eq!((hosts[3].cpu, hosts[4].cpu), (6, 4), "the others stay");
    }

    #[test]
    fn a_step_already_spread_or_playing_is_left_alone() {
        let step = [true; 5];
        assert_eq!(spread_step(&[h(4, 9), h(4, 9), h(5, 9), h(5, 9), h(6, 9)], &step, &[4, 5, 6], &[false; 5]), None);
        let stacked = [h(5, 300), h(5, 300), h(5, 0)];
        assert_eq!(spread_step(&stacked, &[true; 3], &[4, 5, 6], &[true; 3]), None, "all play");
        assert_eq!(spread_step(&stacked, &[true; 3], &[4, 5, 6], &[true, true, false]).map(|m| m.0), Some(2), "the silent one goes");
        assert_eq!(spread_step(&[h(2, 0), h(2, 0)], &[true; 2], &[4, 5, 6], &[false; 2]), None, "hosts on other cores stay");
    }

    #[test]
    fn among_equal_cores_the_calmest_is_taken() {
        let hosts = [h(5, 0), h(5, 0), h(4, 500), h(6, 100)];
        assert_eq!(spread_step(&hosts, &[true, true, false, false], &[4, 5, 6], &[false; 4]).map(|m| m.1), Some(6));
    }

    /// Seen 2026-12-23: with core 4 full of another song's piano, the balancer put the step's third
    /// synth, silent just then, on core 5 beside the other two.
    #[test]
    fn a_full_core_does_not_put_a_steps_synths_together() {
        let hosts = [h(4, 1100), h(4, 300), h(5, 100), h(5, 100), h(6, 900)];
        let held = [true, false, false, false, false];
        assert_eq!(plan_when_tight(&hosts, &[4, 5, 6], 1450, &held).map(|n| n[1]), Some(5), "by time alone it goes there");
        let step = vec![false, true, true, true, false];
        assert_eq!(plan_keeping_apart(&hosts, &[4, 5, 6], 1450, &held, &[step]), None);
        assert!(plan_keeping_apart(&hosts, &[4, 5, 6], 1450, &held, &[vec![false; 5]]).is_some(), "no step's: it goes");
    }

    #[test]
    fn a_small_gain_moves_nothing() {
        let hosts = [h(4, 500), h(5, 480), h(6, 450), h(4, 30)];
        assert_eq!(plan(&hosts, &[4, 5, 6], 100), None);
    }

    #[test]
    fn hosts_on_other_cores_stay_and_do_not_count() {
        let hosts = [h(4, 900), h(4, 800), h(2, 5000)];
        let next = plan(&hosts, &[4, 5], 100).unwrap();
        assert_eq!(next[2], 2);
        assert_ne!(next[0], next[1]);
    }

    #[test]
    fn a_light_host_leaves_the_engines_core_when_it_gets_too_busy() {
        // Hosts beside the engine (core 7) and one on the spare core (2); period 1450 µs.
        let hosts = [h(7, 100), h(7, 300), h(7, 50)];
        assert_eq!(light_move(&hosts, &[false; 3], 75, 1450, 7, 2), Some((1, 2)), "the heaviest goes");
        assert_eq!(light_move(&hosts, &[false, true, false], 75, 1450, 7, 2), Some((0, 2)), "one that just moved stays");
        assert_eq!(light_move(&hosts, &[false; 3], 50, 1450, 7, 2), None, "room enough: all stay");
    }

    #[test]
    fn a_light_host_comes_back_beside_the_engine_once_there_is_room() {
        let hosts = [h(7, 100), h(2, 290), h(2, 145)];
        // 30% busy + the lighter one (10%) fits under the room left: it comes back first.
        assert_eq!(light_move(&hosts, &[false; 3], 30, 1450, 7, 2), Some((2, 7)));
        // Busy enough that even the lighter one would crowd it: none comes back.
        assert_eq!(light_move(&hosts, &[false; 3], 45, 1450, 7, 2), None);
        assert_eq!(light_move(&hosts, &[false, false, true], 30, 1450, 7, 2), None, "held: stays, the other does not fit");
    }
}
