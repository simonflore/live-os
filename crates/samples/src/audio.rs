// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Audio in memory: planar f32, one Vec per channel, at a known rate.

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Audio {
    pub rate: u32,
    /// One Vec per channel, all the same length.
    pub chans: Vec<Vec<f32>>,
}

impl Audio {
    pub fn new(rate: u32, chans: Vec<Vec<f32>>) -> Audio {
        Audio { rate, chans }
    }

    pub fn frames(&self) -> usize {
        self.chans.first().map_or(0, |c| c.len())
    }

    pub fn channels(&self) -> usize {
        self.chans.len()
    }

    pub fn seconds(&self) -> f64 {
        if self.rate == 0 {
            0.0
        } else {
            self.frames() as f64 / self.rate as f64
        }
    }

    /// All channels mixed to one (the average), for analysis.
    pub fn mono(&self) -> Vec<f32> {
        let n = self.channels().max(1) as f32;
        (0..self.frames()).map(|i| self.chans.iter().map(|c| c[i]).sum::<f32>() / n).collect()
    }

    /// More than two channels become stereo: odd channels left, even right (as a 5.1 file's
    /// fronts and surrounds fold down well enough for a sample).
    pub fn at_most_stereo(self) -> Audio {
        if self.channels() <= 2 {
            return self;
        }
        let f = self.frames();
        let mut l = vec![0.0f32; f];
        let mut r = vec![0.0f32; f];
        let (mut nl, mut nr) = (0.0f32, 0.0f32);
        for (k, c) in self.chans.iter().enumerate() {
            let dst = if k % 2 == 0 { nl += 1.0; &mut l } else { nr += 1.0; &mut r };
            for (d, s) in dst.iter_mut().zip(c) {
                *d += *s;
            }
        }
        l.iter_mut().for_each(|v| *v /= nl.max(1.0));
        r.iter_mut().for_each(|v| *v /= nr.max(1.0));
        Audio { rate: self.rate, chans: vec![l, r] }
    }

    /// The highest absolute sample value in frames `a..b`.
    pub fn peak(&self, a: usize, b: usize) -> f32 {
        let b = b.min(self.frames());
        self.chans.iter().flat_map(|c| c[a.min(b)..b].iter()).fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// A waveform overview for the screen: `columns` pairs of (lowest, highest) over the mono mix.
    pub fn overview(&self, columns: usize) -> Vec<(f32, f32)> {
        let f = self.frames();
        if columns == 0 || f == 0 {
            return vec![(0.0, 0.0); columns];
        }
        (0..columns)
            .map(|c| {
                let a = c * f / columns;
                let b = ((c + 1) * f / columns).max(a + 1).min(f);
                let mut lo = f32::MAX;
                let mut hi = f32::MIN;
                for i in a..b {
                    let v = self.chans.iter().map(|ch| ch[i]).sum::<f32>() / self.channels() as f32;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                (lo, hi)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surround_folds_to_stereo() {
        let a = Audio::new(44100, vec![vec![1.0; 4], vec![0.5; 4], vec![0.0; 4], vec![0.5; 4]]);
        let s = a.at_most_stereo();
        assert_eq!(s.channels(), 2);
        assert_eq!(s.chans[0][0], 0.5);
        assert_eq!(s.chans[1][0], 0.5);
    }

    #[test]
    fn overview_has_the_peaks() {
        let mut c = vec![0.0f32; 1000];
        c[10] = 0.9;
        c[990] = -0.7;
        let o = Audio::new(44100, vec![c]).overview(10);
        assert_eq!(o.len(), 10);
        assert_eq!(o[0].1, 0.9);
        assert_eq!(o[9].0, -0.7);
    }
}
