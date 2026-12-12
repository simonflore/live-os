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
    while i <= b.len().saturating_sub(8) {
        let id = &b[i..i + 4];
        let len = u32_at(i + 4) as usize;
        let body = i + 8;
        let end = body.checked_add(len).unwrap_or(b.len()).min(b.len());
        if id == b"fmt " {
            if len < 16 || end - body < 16 {
                return Err("truncated WAV fmt chunk".into());
            }
            let mut tag = u16_at(body);
            if tag == 0xFFFE {
                if len < 26 || end - body < 26 {
                    return Err("truncated WAV fmt chunk".into());
                }
                tag = u16_at(body + 24); // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes
            }
            fmt = Some((tag, u16_at(body + 2), u32_at(body + 4), u16_at(body + 14)));
        } else if id == b"data" {
            let (tag, ch, rate, bits) = fmt.ok_or("WAV data before its format")?;
            if rate == 0 {
                return Err("WAV sample rate is 0".into());
            }
            let bytes = match (tag, bits) {
                (1, 8) => 1,
                (1, 16) => 2,
                (1, 24) => 3,
                (1, 32) | (3, 32) => 4,
                _ => return Err(format!("WAV format {tag} at {bits} bits is not read here")),
            };
            let ch = ch.max(1) as usize;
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
                        _ => unreachable!(),
                    };
                    chan.push(v);
                }
            }
            return Ok(Audio { rate, chans });
        }
        let Some(next) = body.checked_add(len).and_then(|e| e.checked_add(len & 1)) else {
            break;
        };
        i = next;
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

    fn wav_with_fmt(tag: u16, ch: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&ch.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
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

    #[test]
    fn rejects_truncated_fmt_chunk() {
        // Declared len = 16, but only 10 bytes present.
        let mut b = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 10]);
        assert!(parse(&b).is_err());

        // Extensible format (0xFFFE) declaring len = 40, but truncated at 20 bytes.
        let mut ext = b"RIFF\x30\0\0\0WAVEfmt ".to_vec();
        ext.extend_from_slice(&40u32.to_le_bytes());
        ext.extend_from_slice(&0xFFFEu16.to_le_bytes());
        ext.extend_from_slice(&[0u8; 18]);
        assert!(parse(&ext).is_err());
    }

    #[test]
    fn rejects_zero_and_unsupported_bits() {
        assert!(parse(&wav_with_fmt(1, 1, 44100, 0, &[])).is_err());
        assert!(parse(&wav_with_fmt(1, 1, 44100, 0, &[0, 0, 0, 0])).is_err());
        assert!(parse(&wav_with_fmt(1, 1, 44100, 12, &[])).is_err());
    }

    #[test]
    fn rejects_zero_rate() {
        assert!(parse(&wav_with_fmt(1, 1, 0, 16, &[0, 0])).is_err());
    }

    #[test]
    fn handles_huge_chunk_length_without_panicking() {
        // JUNK chunk with u32::MAX length before anything else.
        let mut junk = b"RIFF\x24\0\0\0WAVEJUNK".to_vec();
        junk.extend_from_slice(&u32::MAX.to_le_bytes());
        junk.extend_from_slice(&[0u8; 16]);
        assert!(parse(&junk).is_err());

        // fmt chunk with u32::MAX length but truncated body.
        let mut fmt = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
        fmt.extend_from_slice(&u32::MAX.to_le_bytes());
        fmt.extend_from_slice(&[0u8; 8]);
        assert!(parse(&fmt).is_err());
    }
}
