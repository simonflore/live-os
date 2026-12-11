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

/// A core for each host, in `hosts`' order, when that lowers the busiest core by at least
/// `min_gain_us`; None when the hosts are best left where they are. Hosts on a core outside
/// `cores` stay there and are not counted.
pub fn plan(hosts: &[Host], cores: &[usize], min_gain_us: u32) -> Option<Vec<usize>> {
    if cores.is_empty() {
        return None;
    }
    let now: Vec<usize> = hosts.iter().map(|h| h.cpu).collect();
    let mut order: Vec<usize> = (0..hosts.len()).filter(|&i| cores.contains(&hosts[i].cpu)).collect();
    // Heaviest first; among equals, the order they came in.
    order.sort_by_key(|&i| std::cmp::Reverse(hosts[i].weight_us));
    let mut load = vec![0u32; cores.len()];
    let mut next = now.clone();
    for i in order {
        let least = *load.iter().min().unwrap();
        // The least busy core; the host's own when it is one of them, so equal cores move nothing.
        let k = cores.iter().position(|&c| c == hosts[i].cpu && load[cores.iter().position(|&x| x == c).unwrap()] == least).unwrap_or_else(|| load.iter().position(|&l| l == least).unwrap());
        load[k] += hosts[i].weight_us;
        next[i] = cores[k];
    }
    (worst(hosts, &next, cores) + min_gain_us <= worst(hosts, &now, cores)).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(cpu: usize, weight_us: u32) -> Host {
        Host { cpu, weight_us }
    }

    /// Seen 2026-12-10: the organs shared cores with others; each now gets a core of its own.
    #[test]
    fn heavy_hosts_get_a_core_each_and_the_light_ones_fill_in() {
        let hosts = [h(4, 280), h(4, 500), h(5, 1400), h(5, 200), h(6, 900), h(6, 600), h(4, 60), h(5, 60)];
        let next = plan(&hosts, &[4, 5, 6], 100).expect("a better spread");
        assert_ne!(next[2], next[4], "the two organs on different cores");
        assert!(worst(&hosts, &next, &[4, 5, 6]) <= 1460, "{}", worst(&hosts, &next, &[4, 5, 6]));
        assert!(worst(&hosts, &next, &[4, 5, 6]) < worst(&hosts, &[4, 4, 5, 5, 6, 6, 4, 5], &[4, 5, 6]));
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
}
