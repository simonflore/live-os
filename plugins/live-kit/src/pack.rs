// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Live Piano pack (`.lpk`): one file holding a whole piano, packed small the way stage
//! pianos keep theirs, and read in place.
//!
//! Layout: `LPK1`, a little-endian u32 with the manifest's length, the manifest (JSON: samples and
//! regions), then each sample's blocks ([`crate::codec`]) and its block index (u32 byte offsets,
//! one more than the blocks). Offsets in the manifest are from the start of the file.
//!
//! Reading maps the file into memory. Only the pages a voice touches are read from disk, they
//! stay shared between every Live Piano that plays the same pack, and the kernel can drop them
//! again under pressure (they are file pages, not the process's own memory). The start of every
//! sample is read and pinned at load, so a key never waits on the disk; [`Pack::touch`] reads
//! ahead of playing voices from a helper thread.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::codec::{encode_block, BLOCK};
use crate::sfz::{Instrument, Region};

pub const MAGIC: &[u8; 4] = b"LPK1";
/// Blocks of every sample read and pinned at load: 4 blocks = 170 ms at 48 kHz.
pub const PRELOAD_BLOCKS: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SampleInfo {
    pub name: String,
    pub frames: usize,
    pub channels: usize,
    pub rate: u32,
    /// Offset of the first block.
    pub data: u64,
    /// Offset of the block index.
    pub index: u64,
    pub blocks: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackRegion {
    pub sample: usize,
    pub region: Region,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    /// Credit line from the set's licence, shown with the kit.
    #[serde(default)]
    pub credit: String,
    /// Where the kit sits in the list ("Grand", "Upright", "Electric"); empty reads as "Piano".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    pub block: usize,
    pub samples: Vec<SampleInfo>,
    pub regions: Vec<PackRegion>,
}

impl Manifest {
    /// The kit holds its notes while a key is down (a loop): strings, organs, pads, winds.
    /// Plucks, keys and short articulations play out.
    pub fn holds(&self) -> bool {
        self.regions.iter().any(|r| self.samples.get(r.sample).is_some_and(|s| r.region.looped(s.frames).is_some()))
    }
}

enum Backing {
    Mapped { ptr: *mut u8, len: usize },
    Owned(Vec<u8>),
}

// The mapping is read-only and lives as long as the Pack.
unsafe impl Send for Backing {}
unsafe impl Sync for Backing {}

impl Drop for Backing {
    fn drop(&mut self) {
        if let Backing::Mapped { ptr, len } = *self {
            unsafe {
                libc::munmap(ptr as *mut libc::c_void, len);
            }
        }
    }
}

pub struct Pack {
    pub manifest: Manifest,
    /// Per sample, the byte offset of each block from `data`, plus the end.
    index: Vec<Vec<u32>>,
    backing: Backing,
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

impl Pack {
    fn bytes(&self) -> &[u8] {
        match &self.backing {
            Backing::Mapped { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            Backing::Owned(v) => v,
        }
    }

    fn parse(backing: Backing) -> io::Result<Pack> {
        let mut p = Pack {
            manifest: Manifest { name: String::new(), credit: String::new(), category: String::new(), block: BLOCK, samples: vec![], regions: vec![] },
            index: vec![],
            backing,
        };
        let b = p.bytes();
        if b.len() < 8 || &b[..4] != MAGIC {
            return Err(bad("not a Live Piano pack"));
        }
        let mlen = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        let mjson = b.get(8..8 + mlen).ok_or_else(|| bad("manifest cut short"))?;
        let manifest: Manifest = serde_json::from_slice(mjson).map_err(|e| bad(e.to_string()))?;
        if manifest.block != BLOCK {
            return Err(bad(format!("block size {} not supported", manifest.block)));
        }
        let mut index = Vec::with_capacity(manifest.samples.len());
        for s in &manifest.samples {
            if s.channels == 0 || s.channels > 2 || s.blocks != s.frames.div_ceil(BLOCK) {
                return Err(bad(format!("sample {} is malformed", s.name)));
            }
            let at = s.index as usize;
            let raw = b.get(at..at + (s.blocks + 1) * 4).ok_or_else(|| bad("index cut short"))?;
            let offs: Vec<u32> = raw.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            let end = s.data as usize + *offs.last().unwrap_or(&0) as usize;
            if offs.windows(2).any(|w| w[0] > w[1]) || end > b.len() {
                return Err(bad(format!("sample {} points outside the file", s.name)));
            }
            index.push(offs);
        }
        for r in &manifest.regions {
            if r.sample >= manifest.samples.len() {
                return Err(bad("region names a missing sample"));
            }
        }
        p.manifest = manifest;
        p.index = index;
        Ok(p)
    }

    /// A pack held in memory (tests, small kits).
    pub fn from_bytes(data: Vec<u8>) -> io::Result<Pack> {
        Pack::parse(Backing::Owned(data))
    }

    /// The manifest of a pack file alone, without mapping it (for lists of kits).
    pub fn peek(path: &Path) -> io::Result<Manifest> {
        let mut f = File::open(path)?;
        let mut head = [0u8; 8];
        f.read_exact(&mut head)?;
        if &head[..4] != MAGIC {
            return Err(bad("not a Live Piano pack"));
        }
        let mlen = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if mlen > 64 << 20 {
            return Err(bad("manifest too big"));
        }
        let mut json = vec![0u8; mlen];
        f.read_exact(&mut json)?;
        serde_json::from_slice(&json).map_err(|e| bad(e.to_string()))
    }

    /// Maps a pack file and reads in the start of every sample.
    pub fn open(path: &Path) -> io::Result<Pack> {
        use std::os::unix::io::AsRawFd;
        let f = File::open(path)?;
        let len = f.metadata()?.len() as usize;
        if len < 8 {
            return Err(bad("not a Live Piano pack"));
        }
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, f.as_raw_fd(), 0) };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        unsafe {
            // A host that locks all its memory (mlockall MCL_FUTURE) would pin the whole pack:
            // unpin it, the start of each sample is pinned again below.
            libc::munlock(ptr, len);
            libc::madvise(ptr, len, libc::MADV_RANDOM);
        }
        let pack = Pack::parse(Backing::Mapped { ptr: ptr as *mut u8, len })?;
        for i in 0..pack.manifest.samples.len() {
            let blocks = pack.manifest.samples[i].blocks.min(PRELOAD_BLOCKS);
            if let Some(r) = pack.range(i, 0, blocks) {
                unsafe {
                    let base = ptr as usize;
                    let page = 4096;
                    let start = (base + r.start) & !(page - 1);
                    let end = base + r.end;
                    libc::mlock(start as *const libc::c_void, end - start);
                }
                pack.touch_range(r);
            }
        }
        Ok(pack)
    }

    /// Byte range of `count` blocks of sample `s` from block `first`.
    fn range(&self, s: usize, first: usize, count: usize) -> Option<std::ops::Range<usize>> {
        let info = self.manifest.samples.get(s)?;
        let idx = &self.index[s];
        let a = first.min(info.blocks);
        let b = (first + count).min(info.blocks);
        if a >= b {
            return None;
        }
        Some(info.data as usize + idx[a] as usize..info.data as usize + idx[b] as usize)
    }

    fn touch_range(&self, r: std::ops::Range<usize>) {
        let b = self.bytes();
        let mut sum = 0u8;
        let mut i = r.start;
        while i < r.end {
            sum = sum.wrapping_add(unsafe { std::ptr::read_volatile(&b[i]) });
            i += 4096;
        }
        if r.end > r.start {
            sum = sum.wrapping_add(unsafe { std::ptr::read_volatile(&b[r.end - 1]) });
        }
        std::hint::black_box(sum);
    }

    /// Reads `count` blocks of sample `s` from block `first` into memory, if they aren't yet.
    /// Called off the audio thread, ahead of playing voices.
    pub fn touch(&self, s: usize, first: usize, count: usize) {
        if let Some(r) = self.range(s, first, count) {
            self.touch_range(r);
        }
    }

    /// The bytes of one block.
    pub fn block(&self, s: usize, b: usize) -> &[u8] {
        match self.range(s, b, 1) {
            Some(r) => &self.bytes()[r],
            None => &[],
        }
    }

    /// Frames in block `b` of sample `s`.
    pub fn block_frames(&self, s: usize, b: usize) -> usize {
        let info = &self.manifest.samples[s];
        info.frames.saturating_sub(b * BLOCK).min(BLOCK)
    }

    /// Size of the file.
    pub fn len(&self) -> usize {
        self.bytes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A sample read from a WAV file: 16-bit channels (one or two) and its rate.
pub struct Audio {
    pub rate: u32,
    pub chans: Vec<Vec<f32>>,
    /// The first loop the file's `smpl` chunk names: first and last frame.
    pub loop_points: Option<(u32, u32)>,
}

/// Reads PCM (16, 24, 32-bit) or float WAV files; channels past the second are dropped.
pub fn read_wav(path: &Path) -> io::Result<Audio> {
    let mut b = Vec::new();
    File::open(path)?.read_to_end(&mut b)?;
    if b.len() < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err(bad(format!("{} is not a WAV file", path.display())));
    }
    let mut pos = 12;
    let (mut fmt, mut chans, mut rate, mut bits) = (0u16, 0usize, 0u32, 0u16);
    let mut data: Option<&[u8]> = None;
    let mut loop_points = None;
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let len = u32::from_le_bytes([b[pos + 4], b[pos + 5], b[pos + 6], b[pos + 7]]) as usize;
        let body = &b[pos + 8..(pos + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            fmt = u16::from_le_bytes([body[0], body[1]]);
            chans = u16::from_le_bytes([body[2], body[3]]) as usize;
            rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            bits = u16::from_le_bytes([body[14], body[15]]);
            if fmt == 0xFFFE && body.len() >= 26 {
                fmt = u16::from_le_bytes([body[24], body[25]]);
            }
        } else if id == b"data" {
            data = Some(body);
        } else if id == b"smpl" && body.len() >= 36 + 24 {
            let word = |at: usize| u32::from_le_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]);
            // Only a forward loop (type 0): ping-pong and backward loops are not played.
            if word(28) > 0 && word(36 + 4) == 0 {
                // The first loop: cue id, type, start, end, fraction, play count.
                loop_points = Some((word(36 + 8), word(36 + 12)));
            }
        }
        pos += 8 + len + (len & 1);
    }
    let data = data.ok_or_else(|| bad(format!("{} has no audio", path.display())))?;
    // Below 1 kHz is no audio anyone recorded: a broken header.
    if chans == 0 || rate < 1000 {
        return Err(bad(format!("{} has no format", path.display())));
    }
    let width = (bits as usize).div_ceil(8);
    let frame = width * chans;
    let frames = data.len() / frame.max(1);
    let keep = chans.min(2);
    let mut out = vec![Vec::with_capacity(frames); keep];
    for f in 0..frames {
        for (c, ch) in out.iter_mut().enumerate() {
            let s = &data[f * frame + c * width..f * frame + (c + 1) * width];
            let v = match (fmt, width) {
                (1, 2) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                (1, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                (1, 4) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
                (3, 4) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                (1, 1) => (s[0] as f32 - 128.0) / 128.0,
                _ => return Err(bad(format!("{}: format {fmt}/{bits} bit not supported", path.display()))),
            };
            ch.push(v);
        }
    }
    if frames == 0 {
        return Err(bad(format!("{} has no audio", path.display())));
    }
    Ok(Audio { rate, chans: out, loop_points })
}

/// How the converter shapes each sample before packing.
#[derive(Clone, Debug)]
pub struct PackOptions {
    /// Cut where the sound stays this far under its peak (dB), with a short fade.
    pub trim_db: f32,
    /// Longest a sample may run (seconds), faded at the end; 0 keeps it whole.
    pub max_seconds: f32,
    /// A loop named only in the WAV file stays unused when the SFZ says `no_loop` or nothing
    /// (pianos); otherwise it plays as `loop_continuous`, as samplers do.
    pub keep_no_loop: bool,
    /// A sample without a loop that runs at least 1.5 s gets one, crossfaded into the data, and
    /// plays it while the key is held (`loop_sustain`): strings, organs and pads hold.
    pub auto_loop: bool,
    /// Raise or lower the whole kit (every region alike, so its dynamics stay) until a key struck
    /// at velocity 100 is this loud, in dBFS RMS over its loudest tenth of a second (three keys
    /// across the range, the middle one counts: `played_loudness`), without letting any sample
    /// peak past +6 dBFS; 0 leaves the levels as recorded. Sets are recorded 20-30 dB apart.
    pub normalize_db: f32,
    pub name: String,
    pub credit: String,
    pub category: String,
}

impl Default for PackOptions {
    fn default() -> Self {
        PackOptions { trim_db: 60.0, max_seconds: 0.0, keep_no_loop: true, auto_loop: false, normalize_db: 0.0, name: String::new(), credit: String::new(), category: String::new() }
    }
}

/// How loud a sample is: its loudest tenth of a second, RMS over its channels.
fn loudness(a: &Audio) -> f32 {
    let win = (a.rate as usize / 10).max(1);
    let frames = a.chans[0].len();
    (0..frames)
        .step_by((win / 2).max(1))
        .map(|s| {
            let e = (s + win).min(frames);
            let sum: f32 = a.chans.iter().map(|c| c[s..e].iter().map(|v| v * v).sum::<f32>()).sum();
            (sum / ((e - s).max(1) * a.chans.len()) as f32).sqrt()
        })
        .fold(0.0, f32::max)
}

/// Most a note is raised or lowered to sit with its neighbours.
const EVEN_MAX_DB: f32 = 12.0;

/// Evens out notes recorded at uneven levels: within each velocity layer, every key's regions
/// (the ones that start together: same keys and velocities) move together towards the layer's
/// middle level (loudest tenth of a second, their powers added), so a scale does not jump 10 dB
/// from one key to the next while parts layered on a key keep their balance. Layers keep their
/// distance from each other, so dynamics stay; release regions follow their key.
/// Ours (2026-12-20): Seen in VCSL sets, notes of one layer 16 dB apart (Ocarina).
fn even_notes(regions: &mut [PackRegion], louds: &[f32]) {
    use crate::sfz::Trigger;
    let attack = |pr: &PackRegion| pr.region.trigger == Trigger::Attack;
    let group = |pr: &PackRegion| (pr.region.lovel, pr.region.hivel, pr.region.lokey, pr.region.hikey);
    let mut groups: Vec<(u8, u8, i32, i32)> = regions.iter().filter(|pr| attack(pr)).map(group).collect();
    groups.sort();
    groups.dedup();
    // Each group's level in dB.
    let level = |g: &(u8, u8, i32, i32), regions: &[PackRegion]| -> Option<f32> {
        let p: f32 = regions
            .iter()
            .filter(|pr| attack(pr) && group(pr) == *g)
            .filter_map(|pr| louds.get(pr.sample).map(|l| (l * 10f32.powf(pr.region.volume_db / 20.0)).powi(2)))
            .sum();
        (p > 1e-12).then(|| 10.0 * p.log10())
    };
    let levels: Vec<Option<f32>> = groups.iter().map(|g| level(g, regions)).collect();
    let mut moves: Vec<((i32, i32), (u8, u8), f32)> = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        let Some(d) = levels[gi] else { continue };
        let mut layer: Vec<f32> = groups.iter().zip(&levels).filter(|(o, _)| (o.0, o.1) == (g.0, g.1)).filter_map(|(_, l)| *l).collect();
        if layer.len() < 2 {
            continue;
        }
        layer.sort_by(f32::total_cmp);
        let shift = (layer[layer.len() / 2] - d).clamp(-EVEN_MAX_DB, EVEN_MAX_DB);
        moves.push(((g.2, g.3), (g.0, g.1), shift));
    }
    for pr in regions.iter_mut() {
        let r = &pr.region;
        let found = if r.trigger == Trigger::Attack {
            moves.iter().find(|m| m.0 == (r.lokey, r.hikey) && m.1 == (r.lovel, r.hivel))
        } else {
            // A release region follows the attack group whose keys it shares.
            moves.iter().find(|m| m.0 == (r.lokey, r.hikey))
        };
        if let Some(m) = found {
            pr.region.volume_db += m.2;
        }
    }
}

/// How loud the kit plays: a key struck firmly (velocity 100) at a third, the middle and two thirds
/// of its range, each key's layers together (their volume and velocity tracking applied), the
/// middle of the three. What a player hears, so kits with many soft layers or a few hot notes are
/// not set apart by them. Ours (2026-12-20): the median of every sample left kits ~13 dB apart.
fn played_loudness(regions: &[PackRegion], louds: &[f32]) -> Option<f32> {
    let attack = || regions.iter().filter(|pr| pr.region.trigger == crate::sfz::Trigger::Attack);
    let lo = attack().map(|pr| pr.region.lokey).min()?;
    let hi = attack().map(|pr| pr.region.hikey).max()?;
    const VEL: u8 = 100;
    let mut per_key: Vec<f32> = [0.3f32, 0.5, 0.7]
        .iter()
        .filter_map(|f| {
            let key = lo + ((hi - lo) as f32 * f).round() as i32;
            // The first round-robin take of each layer the key starts.
            let power: f32 = attack()
                .filter(|pr| (pr.region.lokey..=pr.region.hikey).contains(&key) && (pr.region.lovel..=pr.region.hivel).contains(&VEL) && pr.region.lorand <= 0.0)
                .filter_map(|pr| {
                    let l = *louds.get(pr.sample)?;
                    let vt = (pr.region.amp_veltrack / 100.0).clamp(0.0, 1.0);
                    let g = 10f32.powf(pr.region.volume_db / 20.0) * (1.0 - vt + vt * VEL as f32 / 127.0);
                    Some((l * g).powi(2))
                })
                .sum();
            (power > 0.0).then(|| power.sqrt())
        })
        .collect();
    if per_key.is_empty() {
        // No key starts anything at that velocity: every sample's level, the middle one.
        per_key = louds.to_vec();
    }
    per_key.sort_by(f32::total_cmp);
    per_key.get(per_key.len() / 2).copied()
}

/// Where a sample ends after trimming: the last 1024-frame stretch above the floor, plus 100 ms.
pub fn trimmed_len(a: &Audio, opts: &PackOptions) -> usize {
    let frames = a.chans[0].len();
    let peak = a.chans.iter().flat_map(|c| c.iter()).fold(0.0f32, |m, v| m.max(v.abs()));
    let floor = (peak * 10f32.powf(-opts.trim_db / 20.0)).max(10f32.powf(-90.0 / 20.0));
    let mut last = 0;
    for (i, blk) in (0..frames).step_by(1024).enumerate() {
        let end = (blk + 1024).min(frames);
        if a.chans.iter().any(|c| c[blk..end].iter().any(|v| v.abs() > floor)) {
            last = i + 1;
        }
    }
    let mut n = (last * 1024 + a.rate as usize / 10).min(frames);
    if opts.max_seconds > 0.0 {
        n = n.min((opts.max_seconds * a.rate as f32) as usize);
    }
    n.max(1)
}

/// 16-bit (rounded: recorded noise is far above the 16-bit step, so it needs no added dither),
/// faded out over the last 100 ms (or 0.5 s when cut short).
/// The first `keep` frames are never faded (a loop's frames: a looped voice plays them over and
/// over and reaches the tail only after its key is let go); with under 10 ms after them, there
/// is no fade.
pub fn to_i16(a: &Audio, n: usize, cut: bool, keep: usize) -> Vec<Vec<i16>> {
    let fade = ((if cut { 0.5 } else { 0.1 }) * a.rate as f32) as usize;
    let mut fade = fade.min(n / 2).max(1).min(n.saturating_sub(keep));
    if keep > 0 && fade < a.rate as usize / 100 {
        fade = 0;
    }
    a.chans
        .iter()
        .map(|c| {
            (0..n)
                .map(|i| {
                    let g = if fade > 0 && i + fade > n { (n - i) as f32 / fade as f32 } else { 1.0 };
                    (c[i] * g * 32767.0).round().clamp(-32768.0, 32767.0) as i16
                })
                .collect()
        })
        .collect()
}

/// Makes a loop in the steady middle of a sample (from 30 % to 80 % of it, at least 0.75 s
/// long) and crossfades its last stretch into what comes before its start, so playing from the
/// end straight back to the start has no seam. Returns `(start, end exclusive)`; None when the
/// sample is too short.
///
/// Ours. The fade is linear where the two stretches are alike (a steady tone adds up in phase)
/// and equal-power where they are not (an ensemble or noise adds up in power).
pub fn bake_loop(pcm: &mut [Vec<i16>], rate: u32) -> Option<(usize, usize)> {
    let n = pcm.first()?.len();
    let rate = rate as usize;
    // Keep clear of the faded tail (the last 100 ms) and of the attack.
    let usable = n.saturating_sub(rate / 5);
    if usable < rate * 3 / 2 {
        return None;
    }
    let start = n * 30 / 100;
    let end = (n * 80 / 100).min(usable);
    if end < start + rate * 3 / 4 {
        return None;
    }
    let xf = (rate * 3 / 10).min((end - start) / 3).min(start);
    // How alike the two stretches are.
    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
    for c in pcm.iter() {
        for i in 0..xf {
            let (a, b) = (c[end - xf + i] as f64, c[start - xf + i] as f64);
            ab += a * b;
            aa += a * a;
            bb += b * b;
        }
    }
    let alike = ab / (aa.sqrt() * bb.sqrt()).max(1.0) > 0.5;
    for c in pcm.iter_mut() {
        for i in 0..xf {
            let t = (i as f32 + 0.5) / xf as f32;
            let (go, come) = if alike { (1.0 - t, t) } else { ((std::f32::consts::FRAC_PI_2 * t).cos(), (std::f32::consts::FRAC_PI_2 * t).sin()) };
            let a = c[end - xf + i] as f32;
            let b = c[start - xf + i] as f32;
            c[end - xf + i] = (a * go + b * come).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
    Some((start, end))
}

/// Encodes one sample's channels into blocks; returns the data and the block offsets.
pub fn encode_sample(chans: &[Vec<i16>]) -> (Vec<u8>, Vec<u32>) {
    let frames = chans[0].len();
    let mut data = Vec::new();
    let mut offs = vec![0u32];
    for start in (0..frames).step_by(BLOCK) {
        let end = (start + BLOCK).min(frames);
        let refs: Vec<&[i16]> = chans.iter().map(|c| &c[start..end]).collect();
        data.extend_from_slice(&encode_block(&refs));
        offs.push(data.len() as u32);
    }
    (data, offs)
}

/// One sample ready to pack.
pub struct Packed {
    pub name: String,
    pub frames: usize,
    pub channels: usize,
    pub rate: u32,
    pub data: Vec<u8>,
    pub offs: Vec<u32>,
}

/// Packs already-encoded samples and the regions into a pack file's bytes.
pub fn write_pack(name: &str, credit: &str, category: &str, samples: &[Packed], regions: Vec<PackRegion>) -> Vec<u8> {
    // Offsets depend on the manifest's length, which depends on the offsets: lay out twice.
    let mut infos: Vec<SampleInfo> = samples
        .iter()
        .map(|s| SampleInfo {
            name: s.name.clone(),
            frames: s.frames,
            channels: s.channels,
            rate: s.rate,
            data: 0,
            index: 0,
            blocks: s.offs.len() - 1,
        })
        .collect();
    let mut manifest = Manifest { name: name.into(), credit: credit.into(), category: category.into(), block: BLOCK, samples: vec![], regions };
    let mut head_len = 0usize;
    for _ in 0..3 {
        let mut at = (head_len + 15) & !15;
        for (info, s) in infos.iter_mut().zip(samples) {
            info.data = at as u64;
            at += s.data.len();
            info.index = at as u64;
            at += s.offs.len() * 4;
        }
        manifest.samples = infos.clone();
        let json = serde_json::to_vec(&manifest).expect("manifest");
        let new_len = 8 + json.len();
        if new_len == head_len {
            break;
        }
        head_len = new_len;
    }
    let json = serde_json::to_vec(&manifest).expect("manifest");
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    while out.len() % 16 != 0 {
        out.push(0);
    }
    for s in samples {
        out.extend_from_slice(&s.data);
        for o in &s.offs {
            out.extend_from_slice(&o.to_le_bytes());
        }
    }
    out
}

/// What the converter did, for its report.
#[derive(Debug, Default)]
pub struct Report {
    pub samples: usize,
    pub regions: usize,
    pub source_bytes: u64,
    pub pcm16_bytes: u64,
    pub pack_bytes: u64,
}

/// Converts a parsed SFZ instrument into a pack file.
pub fn convert(inst: &Instrument, out: &Path, opts: &PackOptions) -> io::Result<Report> {
    let mut names: Vec<std::path::PathBuf> = Vec::new();
    let mut regions: Vec<PackRegion> = Vec::new();
    for r in &inst.regions {
        let i = match names.iter().position(|n| *n == r.sample) {
            Some(i) => i,
            None => {
                names.push(r.sample.clone());
                names.len() - 1
            }
        };
        let mut region = r.clone();
        region.sample = r.sample.file_name().map(std::path::PathBuf::from).unwrap_or_default();
        regions.push(PackRegion { sample: i, region });
    }
    let mut report = Report { regions: regions.len(), ..Default::default() };
    let mut samples = Vec::with_capacity(names.len());
    let (mut peaks, mut louds) = (Vec::new(), Vec::new());
    for (i, path) in names.iter().enumerate() {
        let a = read_wav(path)?;
        if opts.normalize_db < 0.0 {
            peaks.push(a.chans.iter().flat_map(|c| c.iter()).fold(0.0f32, |m, v| m.max(v.abs())));
            louds.push(loudness(&a));
        }
        report.source_bytes += std::fs::metadata(path)?.len();
        let frames = a.chans[0].len();
        // A loop the SFZ leaves at 0/0 comes from the file.
        if let Some((s, e)) = a.loop_points {
            for pr in regions.iter_mut().filter(|pr| pr.sample == i) {
                let r = &mut pr.region;
                if r.loop_start == 0 && r.loop_end == 0 {
                    (r.loop_start, r.loop_end) = (s, e);
                    if r.loop_mode == crate::sfz::LoopMode::NoLoop && !opts.keep_no_loop {
                        r.loop_mode = crate::sfz::LoopMode::Continuous;
                    }
                }
            }
        }
        // A looped sample keeps its loop whole, and a stretch after it for the release.
        let loop_end = regions.iter().filter(|pr| pr.sample == i).filter_map(|pr| pr.region.looped(frames)).map(|(_, e)| e).max();
        let mut n = trimmed_len(&a, opts);
        if let Some(e) = loop_end {
            n = n.max((e + a.rate as usize / 2).min(frames));
        }
        let mut pcm = to_i16(&a, n, opts.max_seconds > 0.0 && n < frames, loop_end.unwrap_or(0));
        // A sample the SFZ plays as a one-shot keeps playing that way.
        let one_shot = regions.iter().any(|pr| pr.sample == i && pr.region.loop_mode == crate::sfz::LoopMode::OneShot);
        if opts.auto_loop && loop_end.is_none() && !one_shot {
            if let Some((s, e)) = bake_loop(&mut pcm, a.rate) {
                for pr in regions.iter_mut().filter(|pr| pr.sample == i) {
                    (pr.region.loop_start, pr.region.loop_end) = (s as u32, e as u32 - 1);
                    pr.region.loop_mode = crate::sfz::LoopMode::Sustain;
                }
            }
        }
        report.pcm16_bytes += (n * pcm.len() * 2) as u64;
        let (data, offs) = encode_sample(&pcm);
        samples.push(Packed {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            frames: n,
            channels: pcm.len(),
            rate: a.rate,
            data,
            offs,
        });
    }
    report.samples = samples.len();
    if opts.normalize_db < 0.0 {
        even_notes(&mut regions, &louds);
        if let Some(mid) = played_loudness(&regions, &louds).filter(|&m| m > 1e-6) {
            // No region peaks past +6 dBFS, counting what evening gave it.
            let hottest = regions.iter().map(|pr| 20.0 * peaks[pr.sample].max(1e-6).log10() + pr.region.volume_db).fold(f32::MIN, f32::max);
            let gain = (opts.normalize_db - 20.0 * mid.log10()).min(6.0 - hottest);
            for pr in regions.iter_mut() {
                pr.region.volume_db += gain;
            }
        }
    }
    let bytes = write_pack(&opts.name, &opts.credit, &opts.category, &samples, regions);
    report.pack_bytes = bytes.len() as u64;
    File::create(out)?.write_all(&bytes)?;
    Ok(report)
}

#[cfg(test)]
mod loop_tests {
    use super::*;

    #[test]
    fn a_baked_loop_has_no_seam() {
        // A tone whose pitch drifts, so its loop points do not line up by themselves.
        let rate = 44100u32;
        let n = rate as usize * 4;
        let mut ph = 0.0f32;
        let tone: Vec<i16> = (0..n)
            .map(|i| {
                ph += std::f32::consts::TAU * (220.0 + 3.0 * (i as f32 / rate as f32)) / rate as f32;
                (ph.sin() * 12000.0) as i16
            })
            .collect();
        let mut pcm = vec![tone.clone()];
        let (s, e) = bake_loop(&mut pcm, rate).unwrap();
        assert!(e - s >= rate as usize * 3 / 4 && s > 0 && e < n);
        // Across the seam (end -> start) the step is no bigger than the tone's own steps.
        let c = &pcm[0];
        let seam = (c[s] as i32 - c[e - 1] as i32).abs();
        let biggest = c.windows(2).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap();
        assert!(seam <= biggest + 50, "{seam} vs {biggest}");
        // Short samples get none.
        assert_eq!(bake_loop(&mut [vec![0i16; rate as usize]], rate), None);
    }
}

#[cfg(test)]
mod fade_tests {
    use super::*;

    #[test]
    fn the_end_fade_stays_out_of_a_loop() {
        let a = Audio { rate: 48000, chans: vec![vec![0.5; 48000]], loop_points: None };
        // A loop to the last frame: nothing is faded.
        let pcm = to_i16(&a, 48000, false, 48000);
        assert!(pcm[0].iter().all(|&v| v == 16384));
        // A loop ending 50 ms before the end: only those 50 ms fade.
        let pcm = to_i16(&a, 48000, false, 45600);
        assert!(pcm[0][..45600].iter().all(|&v| v == 16384));
        assert!(pcm[0][47999] < 100);
        // No loop: the last 100 ms fade.
        let pcm = to_i16(&a, 48000, false, 0);
        assert!(pcm[0][43100] == 16384 && pcm[0][43300] < 16384);
    }
}

#[cfg(test)]
mod even_tests {
    use super::*;

    #[test]
    fn notes_are_evened_and_layers_on_a_key_keep_their_balance() {
        let inst = crate::sfz::parse("<region> sample=a.wav key=60 <region> sample=b.wav key=62 <region> sample=c.wav key=62 <region> sample=d.wav key=64", Path::new("/x"));
        let mut regions: Vec<PackRegion> = inst.regions.into_iter().enumerate().map(|(i, region)| PackRegion { sample: i, region }).collect();
        // Key 60 at -20 dB, key 62 two parts (-12 and -18), key 64 at -30.
        let louds = [0.1, 0.25, 0.125, 0.0316];
        even_notes(&mut regions, &louds);
        let v: Vec<f32> = regions.iter().map(|r| r.region.volume_db).collect();
        assert!((v[1] - v[2]).abs() < 1e-4, "parts of one key move together: {v:?}");
        let level = |i: usize| 20.0 * louds[i].log10() + v[i];
        assert!((level(0) - level(3)).abs() < 0.1, "keys 60 and 64 now alike: {v:?}");
        assert!(v[0].abs() < 1e-4, "the middle key stays: {v:?}");
    }
}
