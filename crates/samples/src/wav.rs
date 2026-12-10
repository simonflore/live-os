// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! WAV files as the library stores them (PCM 16 or 24 bit) and reads them back fast at load.
//! Reading also takes 32-bit float and 8-bit PCM; anything else goes through `decode`.

use std::io::{Read, Write};
use std::path::Path;

use crate::Audio;

/// Write `a` as PCM WAV with `bits` 16 or 24, clipping at full scale.
pub fn write(path: &Path, a: &Audio, bits: u16) -> Result<(), String> {
    let bytes = (bits / 8) as usize;
    let ch = a.channels().max(1);
    let frames = a.frames();
    let data_len = frames * ch * bytes;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(ch as u16).to_le_bytes());
    out.extend_from_slice(&a.rate.to_le_bytes());
    out.extend_from_slice(&((a.rate as usize * ch * bytes) as u32).to_le_bytes());
    out.extend_from_slice(&((ch * bytes) as u16).to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for i in 0..frames {
        for c in &a.chans {
            let v = c[i].clamp(-1.0, 1.0);
            match bits {
                16 => out.extend_from_slice(&((v * 32767.0).round() as i16).to_le_bytes()),
                24 => {
                    let s = (v * 8_388_607.0).round() as i32;
                    out.extend_from_slice(&s.to_le_bytes()[..3]);
                }
                _ => return Err(format!("{bits}-bit WAV is not written")),
            }
        }
    }
    let tmp = path.with_extension("wav.part");
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(&out).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Read a PCM (8, 16, 24, 32 bit) or float (32 bit) WAV.
pub fn read(path: &Path) -> Result<Audio, String> {
    let mut b = Vec::new();
    std::fs::File::open(path).and_then(|mut f| f.read_to_end(&mut b)).map_err(|e| e.to_string())?;
    parse(&b)
}

pub fn parse(b: &[u8]) -> Result<Audio, String> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let mut i = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32_at(i + 4) as usize;
        let body = i + 8;
        let end = (body + len).min(b.len());
        if id == b"fmt " && len >= 16 {
            let mut tag = u16_at(body);
            if tag == 0xFFFE && len >= 26 {
                tag = u16_at(body + 24); // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes
            }
            fmt = Some((tag, u16_at(body + 2), u32_at(body + 4), u16_at(body + 14)));
        } else if id == b"data" {
            let (tag, ch, rate, bits) = fmt.ok_or("WAV data before its format")?;
            let ch = ch.max(1) as usize;
            let bytes = (bits as usize).div_ceil(8);
            let data = &b[body..end];
            let frames = data.len() / (bytes * ch);
            let mut chans = vec![Vec::with_capacity(frames); ch];
            for f in 0..frames {
                for (c, chan) in chans.iter_mut().enumerate() {
                    let o = (f * ch + c) * bytes;
                    let s = &data[o..o + bytes];
                    let v = match (tag, bits) {
                        (1, 8) => (s[0] as f32 - 128.0) / 128.0,
                        (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                        (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                        (1, 32) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
                        (3, 32) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                        _ => return Err(format!("WAV format {tag} at {bits} bits is not read here")),
                    };
                    chan.push(v);
                }
            }
            return Ok(Audio { rate, chans });
        }
        i = body + len + (len & 1);
    }
    Err("WAV without data".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("samples-wav-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join("a.wav")
    }

    #[test]
    fn round_trip_16_and_24() {
        let a = Audio::new(44100, vec![vec![0.0, 0.5, -0.5, 0.999], vec![0.25, -1.0, 1.0, 0.0]]);
        for bits in [16, 24] {
            let p = tmp(&bits.to_string());
            write(&p, &a, bits).unwrap();
            let b = read(&p).unwrap();
            assert_eq!(b.rate, 44100);
            assert_eq!(b.channels(), 2);
            let tol = if bits == 16 { 1.0 / 16000.0 } else { 1.0 / 4_000_000.0 };
            for c in 0..2 {
                for i in 0..4 {
                    assert!((a.chans[c][i] - b.chans[c][i]).abs() <= tol, "{bits} bit c{c} i{i}");
                }
            }
        }
    }
}
