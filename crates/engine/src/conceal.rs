// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Hides a host that missed its deadline: the last good block fades out, then silence, and the
//! next good block fades in.

#[derive(Copy, Clone, PartialEq, Eq)]
enum Mode {
    /// The last block was real audio (or nothing has played yet, which is silence anyway).
    Good,
    /// The fade-out has played; the output is silent until a block arrives.
    Silent,
}

pub struct Concealer {
    last_l: Vec<f32>,
    last_r: Vec<f32>,
    mode: Mode,
}

/// 0 at frame 0 rising to 1 at the last frame.
fn ramp_up(i: usize, n: usize) -> f32 {
    if n < 2 {
        1.0
    } else {
        i as f32 / (n - 1) as f32
    }
}

impl Concealer {
    /// `block` is the period length in frames; everything is allocated here.
    pub fn new(block: usize) -> Concealer {
        Concealer { last_l: vec![0.0; block], last_r: vec![0.0; block], mode: Mode::Good }
    }

    /// Adds this period's audio into `out_l` and `out_r`. `got` is the host's block, or `None`
    /// for a miss (or a host that is not running). Never allocates.
    pub fn apply(&mut self, got: Option<(&[f32], &[f32])>, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len().min(out_r.len()).min(self.last_l.len()).min(self.last_r.len());
        match (got, self.mode) {
            (Some((l, r)), Mode::Good) => {
                let m = n.min(l.len()).min(r.len());
                for i in 0..m {
                    out_l[i] += l[i];
                    out_r[i] += r[i];
                }
                self.last_l[..m].copy_from_slice(&l[..m]);
                self.last_r[..m].copy_from_slice(&r[..m]);
                self.last_l[m..n].fill(0.0);
                self.last_r[m..n].fill(0.0);
            }
            (Some((l, r)), Mode::Silent) => {
                let m = n.min(l.len()).min(r.len());
                for i in 0..m {
                    let g = ramp_up(i, m);
                    out_l[i] += l[i] * g;
                    out_r[i] += r[i] * g;
                }
                self.last_l[..m].copy_from_slice(&l[..m]);
                self.last_r[..m].copy_from_slice(&r[..m]);
                self.last_l[m..n].fill(0.0);
                self.last_r[m..n].fill(0.0);
                self.mode = Mode::Good;
            }
            (None, Mode::Good) => {
                for i in 0..n {
                    let g = 1.0 - ramp_up(i, n);
                    out_l[i] += self.last_l[i] * g;
                    out_r[i] += self.last_r[i] * g;
                }
                self.mode = Mode::Silent;
            }
            (None, Mode::Silent) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 64;

    fn run(c: &mut Concealer, got: Option<f32>) -> ([f32; N], [f32; N]) {
        let (mut l, mut r) = ([0.0; N], [0.0; N]);
        let b = [got.unwrap_or(0.0); N];
        c.apply(got.map(|_| (&b[..], &b[..])), &mut l, &mut r);
        (l, r)
    }

    #[test]
    fn ready_after_ready_passes_through() {
        let mut c = Concealer::new(N);
        assert_eq!(run(&mut c, Some(0.3)).0, [0.3; N]);
        assert_eq!(run(&mut c, Some(0.6)).1, [0.6; N]);
    }

    #[test]
    fn first_miss_repeats_the_last_block_fading_out() {
        let mut c = Concealer::new(N);
        run(&mut c, Some(1.0));
        let (l, _) = run(&mut c, None);
        assert_eq!(l[0], 1.0);
        assert_eq!(l[N - 1], 0.0);
        assert!(l.windows(2).all(|w| w[1] < w[0]));
        assert_eq!(run(&mut c, None).0, [0.0; N]);
    }

    #[test]
    fn ready_after_a_miss_fades_in() {
        let mut c = Concealer::new(N);
        run(&mut c, Some(1.0));
        run(&mut c, None);
        let (l, _) = run(&mut c, Some(1.0));
        assert_eq!(l[0], 0.0);
        assert_eq!(l[N - 1], 1.0);
        assert!(l.windows(2).all(|w| w[1] > w[0]));
        assert_eq!(run(&mut c, Some(1.0)).0, [1.0; N]);
    }

    #[test]
    fn adds_into_the_outputs() {
        let mut c = Concealer::new(N);
        let (mut l, mut r) = ([1.0; N], [2.0; N]);
        let b = [0.5; N];
        c.apply(Some((&b, &b)), &mut l, &mut r);
        assert_eq!((l[0], r[0]), (1.5, 2.5));
    }

    #[test]
    fn shorter_input_slices_do_not_panic() {
        let mut c = Concealer::new(N);
        let (mut l, mut r) = ([0.0; N], [0.0; N]);
        let short_l = [0.5; 10];
        let short_r = [0.25; 6];
        c.apply(Some((&short_l, &short_r)), &mut l, &mut r);
        assert_eq!((l[5], r[5], l[6], r[6]), (0.5, 0.25, 0.0, 0.0));
        // Transition to Silent and back with short slices.
        c.apply(None, &mut l, &mut r);
        c.apply(Some((&short_l, &short_r)), &mut l, &mut r);
    }
}
