// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The pack's sample codec: lossless 16-bit audio in blocks of [`BLOCK`] frames, each block on
//! its own so a voice can start anywhere and decode one block at a time on the audio thread
//! without allocating.
//!
//! Ours, written for Live Piano. The idea is the one every lossless audio codec uses: predict each
//! sample from the ones before (fixed polynomial predictors of order 0 to 4), pick the channel
//! pairing that leaves the smallest difference (left/right, left/side, right/side, mid/side), and
//! store what is left with Rice codes, one code width per run of [`PART`] samples. A piano's quiet
//! tail leaves tiny differences, so it shrinks a lot.
//!
//! Block layout (bit-packed, most significant bit first, padded to a whole byte):
//! - 2 bits pairing (stereo only)
//! - per channel: 3 bits predictor order, then `order` warm-up samples of 24 bits (two's
//!   complement), then the residuals in runs of [`PART`]: 5 bits code width `k`, then each
//!   residual zigzagged as a unary quotient (`q` zeros then a one) and `k` low bits.

/// Frames per block. 2048 frames is 43 ms at 48 kHz: the most a voice decodes ahead.
pub const BLOCK: usize = 2048;
/// Residuals per Rice run.
pub const PART: usize = 256;
const MAX_ORDER: usize = 4;
const WARM_BITS: u32 = 24;

/// How the two channels of a stereo block are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pairing {
    LeftRight = 0,
    LeftSide = 1,
    RightSide = 2,
    MidSide = 3,
}

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    fn new() -> BitWriter {
        BitWriter { out: Vec::new(), acc: 0, n: 0 }
    }

    fn put(&mut self, v: u32, bits: u32) {
        debug_assert!(bits <= 32);
        if bits == 0 {
            return;
        }
        let mask = if bits == 32 { u32::MAX } else { (1u32 << bits) - 1 };
        self.acc = (self.acc << bits) | (v & mask) as u64;
        self.n += bits;
        while self.n >= 8 {
            self.n -= 8;
            self.out.push((self.acc >> self.n) as u8);
        }
    }

    fn zeros(&mut self, mut count: u32) {
        while count >= 32 {
            self.put(0, 32);
            count -= 32;
        }
        self.put(0, count);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            let pad = 8 - self.n;
            self.put(0, pad);
        }
        self.out
    }
}

/// Reads bits from one block. Never reads past the slice: missing bytes read as zeros, and a
/// broken block decodes to garbage rather than out-of-bounds reads.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> BitReader<'a> {
        BitReader { data, pos: 0, acc: 0, n: 0 }
    }

    #[inline]
    fn refill(&mut self) {
        while self.n <= 56 {
            let b = if self.pos < self.data.len() { self.data[self.pos] } else { 0 };
            self.pos += 1;
            self.acc |= (b as u64) << (56 - self.n);
            self.n += 8;
        }
    }

    #[inline]
    fn get(&mut self, bits: u32) -> u32 {
        if bits == 0 {
            return 0;
        }
        if self.n < bits {
            self.refill();
        }
        let v = (self.acc >> (64 - bits)) as u32;
        self.acc <<= bits;
        self.n -= bits;
        v
    }

    /// Counts zero bits up to the next one bit and eats both. Capped, so garbage can't spin.
    #[inline]
    fn unary(&mut self) -> u32 {
        let mut q = 0;
        loop {
            if self.n == 0 || self.acc == 0 {
                if self.pos > self.data.len() + 8 {
                    return q;
                }
                // Whatever is buffered is zeros.
                q += self.n;
                self.acc = 0;
                self.n = 0;
                self.refill();
                if q > 1 << 20 {
                    return q;
                }
                continue;
            }
            let z = self.acc.leading_zeros();
            if z < self.n {
                self.acc <<= z + 1;
                self.n -= z + 1;
                return q + z;
            }
            q += self.n;
            self.acc = 0;
            self.n = 0;
            self.refill();
        }
    }
}

#[inline]
fn zigzag(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

#[inline]
fn unzigzag(u: u32) -> i32 {
    ((u >> 1) as i32) ^ -((u & 1) as i32)
}

fn residual(x: &[i32], order: usize, out: &mut Vec<i32>) {
    out.clear();
    for n in order..x.len() {
        let e = match order {
            0 => x[n],
            1 => x[n] - x[n - 1],
            2 => x[n] - 2 * x[n - 1] + x[n - 2],
            3 => x[n] - 3 * x[n - 1] + 3 * x[n - 2] - x[n - 3],
            _ => x[n] - 4 * x[n - 1] + 6 * x[n - 2] - 4 * x[n - 3] + x[n - 4],
        };
        out.push(e);
    }
}

/// Bits a run of zigzagged residuals takes with code width `k`.
fn rice_bits(u: &[u32], k: u32) -> u64 {
    u.iter().map(|&v| (v >> k) as u64 + 1 + k as u64).sum()
}

fn best_k(u: &[u32]) -> u32 {
    if u.is_empty() {
        return 0;
    }
    let mean = u.iter().map(|&v| v as u64).sum::<u64>() / u.len() as u64;
    let guess = if mean == 0 { 0 } else { 63 - mean.leading_zeros() };
    let mut best = (rice_bits(u, guess.min(30)), guess.min(30));
    for k in [guess.saturating_sub(1), guess + 1] {
        let k = k.min(30);
        let b = rice_bits(u, k);
        if b < best.0 {
            best = (b, k);
        }
    }
    best.1
}

/// Picks the predictor order with the smallest total residual, and returns its cost in bits.
fn plan_channel(x: &[i32], scratch: &mut Vec<i32>) -> (usize, u64) {
    let mut best = (0, u64::MAX);
    for order in 0..=MAX_ORDER.min(x.len()) {
        residual(x, order, scratch);
        let u: Vec<u32> = scratch.iter().map(|&e| zigzag(e)).collect();
        let mut bits = 3 + order as u64 * WARM_BITS as u64;
        for run in u.chunks(PART) {
            bits += 5 + rice_bits(run, best_k(run));
        }
        if bits < best.1 {
            best = (order, bits);
        }
    }
    best
}

fn write_channel(w: &mut BitWriter, x: &[i32], order: usize, scratch: &mut Vec<i32>) {
    w.put(order as u32, 3);
    for &s in &x[..order] {
        w.put(s as u32, WARM_BITS);
    }
    residual(x, order, scratch);
    let u: Vec<u32> = scratch.iter().map(|&e| zigzag(e)).collect();
    for run in u.chunks(PART) {
        let k = best_k(run);
        w.put(k, 5);
        for &v in run {
            w.zeros(v >> k);
            w.put(1, 1);
            w.put(v, k);
        }
    }
}

/// Encodes one block of frames (`chans` channels of equal length, at most [`BLOCK`]).
pub fn encode_block(chans: &[&[i16]]) -> Vec<u8> {
    assert!(chans.len() == 1 || chans.len() == 2, "mono or stereo");
    let n = chans[0].len();
    assert!(n <= BLOCK && chans.iter().all(|c| c.len() == n));
    let mut w = BitWriter::new();
    let mut scratch = Vec::with_capacity(BLOCK);
    if chans.len() == 1 {
        let x: Vec<i32> = chans[0].iter().map(|&s| s as i32).collect();
        let (order, _) = plan_channel(&x, &mut scratch);
        write_channel(&mut w, &x, order, &mut scratch);
        return w.finish();
    }
    let l: Vec<i32> = chans[0].iter().map(|&s| s as i32).collect();
    let r: Vec<i32> = chans[1].iter().map(|&s| s as i32).collect();
    let side: Vec<i32> = l.iter().zip(&r).map(|(a, b)| a - b).collect();
    let mid: Vec<i32> = l.iter().zip(&r).map(|(a, b)| (a + b) >> 1).collect();
    let pl = plan_channel(&l, &mut scratch);
    let pr = plan_channel(&r, &mut scratch);
    let ps = plan_channel(&side, &mut scratch);
    let pm = plan_channel(&mid, &mut scratch);
    let options = [
        (Pairing::LeftRight, pl.1 + pr.1),
        (Pairing::LeftSide, pl.1 + ps.1),
        (Pairing::RightSide, pr.1 + ps.1),
        (Pairing::MidSide, pm.1 + ps.1),
    ];
    let pairing = options.iter().min_by_key(|o| o.1).unwrap().0;
    w.put(pairing as u32, 2);
    let (a, oa, b, ob) = match pairing {
        Pairing::LeftRight => (&l, pl.0, &r, pr.0),
        Pairing::LeftSide => (&l, pl.0, &side, ps.0),
        Pairing::RightSide => (&r, pr.0, &side, ps.0),
        Pairing::MidSide => (&mid, pm.0, &side, ps.0),
    };
    write_channel(&mut w, a, oa, &mut scratch);
    write_channel(&mut w, b, ob, &mut scratch);
    w.finish()
}

/// Decodes blocks without allocating: holds two channels of [`BLOCK`] samples.
pub struct Decoder {
    a: Box<[i32; BLOCK]>,
    b: Box<[i32; BLOCK]>,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder { a: Box::new([0; BLOCK]), b: Box::new([0; BLOCK]) }
    }

    fn read_channel(r: &mut BitReader, x: &mut [i32]) {
        let n = x.len();
        let order = (r.get(3) as usize).min(MAX_ORDER).min(n);
        for s in x.iter_mut().take(order) {
            let v = r.get(WARM_BITS);
            *s = ((v << (32 - WARM_BITS)) as i32) >> (32 - WARM_BITS);
        }
        let mut i = order;
        let mut in_run = 0;
        let mut k = 0;
        while i < n {
            if in_run == 0 {
                k = r.get(5).min(30);
                in_run = PART;
            }
            let q = r.unary();
            let u = (q << k) | r.get(k);
            let e = unzigzag(u);
            x[i] = match order {
                0 => e,
                1 => e.wrapping_add(x[i - 1]),
                2 => e.wrapping_add(2i32.wrapping_mul(x[i - 1])).wrapping_sub(x[i - 2]),
                3 => e
                    .wrapping_add(3i32.wrapping_mul(x[i - 1]))
                    .wrapping_sub(3i32.wrapping_mul(x[i - 2]))
                    .wrapping_add(x[i - 3]),
                _ => e
                    .wrapping_add(4i32.wrapping_mul(x[i - 1]))
                    .wrapping_sub(6i32.wrapping_mul(x[i - 2]))
                    .wrapping_add(4i32.wrapping_mul(x[i - 3]))
                    .wrapping_sub(x[i - 4]),
            };
            i += 1;
            in_run -= 1;
        }
    }

    /// Decodes `frames` frames of a block into `out` as interleaved stereo f32 (mono is copied to
    /// both sides), scaled to -1..1.
    pub fn decode(&mut self, data: &[u8], channels: usize, frames: usize, out: &mut [[f32; 2]]) {
        let frames = frames.min(BLOCK).min(out.len());
        let mut r = BitReader::new(data);
        const S: f32 = 1.0 / 32768.0;
        if channels == 1 {
            Self::read_channel(&mut r, &mut self.a[..frames]);
            for (o, &v) in out.iter_mut().zip(&self.a[..frames]) {
                let s = v as f32 * S;
                *o = [s, s];
            }
            return;
        }
        let pairing = r.get(2);
        Self::read_channel(&mut r, &mut self.a[..frames]);
        Self::read_channel(&mut r, &mut self.b[..frames]);
        for i in 0..frames {
            let (a, b) = (self.a[i], self.b[i]);
            let (l, rr) = match pairing {
                0 => (a, b),
                1 => (a, a.wrapping_sub(b)),
                2 => (a.wrapping_add(b), a),
                _ => {
                    let m = (a << 1) | (b & 1);
                    ((m.wrapping_add(b)) >> 1, (m.wrapping_sub(b)) >> 1)
                }
            };
            out[i] = [l as f32 * S, rr as f32 * S];
        }
    }

    /// The same block as 16-bit samples per channel (tests and tools).
    pub fn decode_i16(&mut self, data: &[u8], channels: usize, frames: usize) -> Vec<Vec<i16>> {
        let mut f = vec![[0.0f32; 2]; frames];
        self.decode(data, channels, frames, &mut f);
        (0..channels).map(|c| f.iter().map(|x| (x[c] * 32768.0).round() as i16).collect()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: &mut u32) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        (*seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn round_trip(chans: Vec<Vec<i16>>) -> usize {
        let refs: Vec<&[i16]> = chans.iter().map(|c| c.as_slice()).collect();
        let bytes = encode_block(&refs);
        let back = Decoder::new().decode_i16(&bytes, chans.len(), chans[0].len());
        assert_eq!(back, chans, "lossless");
        bytes.len()
    }

    #[test]
    fn it_is_lossless_for_every_kind_of_block() {
        let mut seed = 1u32;
        // A decaying piano-like tone with a little noise, stereo with a small difference.
        let tone: Vec<(i16, i16)> = (0..BLOCK)
            .map(|i| {
                let t = i as f32 / 48000.0;
                let a = 20000.0 * (-t * 3.0).exp() * (t * 440.0 * std::f32::consts::TAU).sin();
                let n = noise(&mut seed) * 30.0;
                ((a + n) as i16, (a * 0.9 - n) as i16)
            })
            .collect();
        let l: Vec<i16> = tone.iter().map(|t| t.0).collect();
        let r: Vec<i16> = tone.iter().map(|t| t.1).collect();
        let bytes = round_trip(vec![l.clone(), r.clone()]);
        assert!(bytes < BLOCK * 4 / 2, "a tone compresses: {bytes}");
        round_trip(vec![l.clone()]);
        // Short last blocks, silence, full-scale extremes and white noise.
        round_trip(vec![l[..3].to_vec(), r[..3].to_vec()]);
        round_trip(vec![vec![0; 700], vec![0; 700]]);
        let ext: Vec<i16> = (0..BLOCK).map(|i| if i % 2 == 0 { i16::MAX } else { i16::MIN }).collect();
        round_trip(vec![ext.clone(), ext.iter().map(|v| v.wrapping_neg()).collect()]);
        let wn: Vec<i16> = (0..BLOCK).map(|_| (noise(&mut seed) * 32767.0) as i16).collect();
        let wn2: Vec<i16> = (0..BLOCK).map(|_| (noise(&mut seed) * 32767.0) as i16).collect();
        round_trip(vec![wn, wn2]);
    }

    #[test]
    fn silence_is_tiny() {
        let bytes = encode_block(&[&[0i16; BLOCK], &[0i16; BLOCK]]);
        assert!(bytes.len() < 600, "{}", bytes.len());
    }

    #[test]
    fn broken_data_never_panics() {
        let mut d = Decoder::new();
        let mut out = vec![[0.0f32; 2]; BLOCK];
        d.decode(&[], 2, BLOCK, &mut out);
        d.decode(&[0xff; 10], 2, BLOCK, &mut out);
        d.decode(&[0x00; 3], 1, BLOCK, &mut out);
    }
}
