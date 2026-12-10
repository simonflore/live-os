// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Any file people bring (WAV, AIFF, FLAC, MP3, M4A/AAC) into `Audio`, and resampling to the
//! engine's rate. Decoding: Symphonia (MPL-2.0). Resampling: rubato's FFT resampler (MIT).

use std::path::Path;

use rubato::{FftFixedInOut, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::Audio;

/// File endings we offer to import.
pub const EXTENSIONS: [&str; 8] = ["wav", "wave", "aif", "aiff", "flac", "mp3", "m4a", "aac"];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Decode the whole file, at its own rate.
pub fn decode(path: &Path) -> Result<Audio, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot open it ({e})"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("not an audio file we can read ({e})"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no audio in the file")?;
    let track_id = track.id;
    let mut rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("its audio can't be decoded ({e})"))?;
    let mut chans: Vec<Vec<f32>> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(format!("reading stopped ({e})")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = *buf.spec();
                let ch = spec.channels.count().max(1);
                rate = spec.rate;
                if chans.is_empty() {
                    chans = vec![Vec::new(); ch];
                }
                let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
                sb.copy_interleaved_ref(buf);
                for (i, v) in sb.samples().iter().enumerate() {
                    if let Some(c) = chans.get_mut(i % ch) {
                        c.push(*v);
                    }
                }
            }
            // A damaged packet (common at the ends of MP3s): skip it, as players do.
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(format!("decoding stopped ({e})")),
        }
    }
    if chans.is_empty() || chans[0].is_empty() {
        return Err("the file holds no sound".into());
    }
    if rate == 0 {
        return Err("the file doesn't say its sample rate".into());
    }
    Ok(Audio { rate, chans })
}

/// `a` at `rate`, same length in time. Unchanged when it already is.
pub fn resample(a: Audio, rate: u32) -> Result<Audio, String> {
    if a.rate == rate || a.frames() == 0 {
        return Ok(Audio { rate, ..a });
    }
    let ch = a.channels();
    let frames = a.frames();
    let mut r = FftFixedInOut::<f32>::new(a.rate as usize, rate as usize, 1024, ch).map_err(|e| e.to_string())?;
    let delay = r.output_delay();
    let want = (frames as u64 * rate as u64 / a.rate as u64) as usize;
    let mut out: Vec<Vec<f32>> = vec![Vec::with_capacity(want + delay + 2048); ch];
    let mut pos = 0;
    while out[0].len() < want + delay {
        let n = r.input_frames_next();
        let chunk: Vec<Vec<f32>> = a
            .chans
            .iter()
            .map(|c| (pos..pos + n).map(|i| c.get(i).copied().unwrap_or(0.0)).collect())
            .collect();
        let o = r.process(&chunk, None).map_err(|e| e.to_string())?;
        for (dst, src) in out.iter_mut().zip(o) {
            dst.extend_from_slice(&src);
        }
        pos += n;
    }
    for c in out.iter_mut() {
        c.drain(..delay);
        c.truncate(want);
    }
    Ok(Audio { rate, chans: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, secs: f32) -> Audio {
        let n = (rate as f32 * secs) as usize;
        Audio::new(rate, vec![(0..n).map(|i| (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.5).collect()])
    }

    #[test]
    fn decodes_a_wav_through_symphonia() {
        let d = std::env::temp_dir().join(format!("samples-dec-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("tone.wav");
        crate::wav::write(&p, &sine(48000, 440.0, 0.5), 16).unwrap();
        let a = decode(&p).unwrap();
        assert_eq!(a.rate, 48000);
        assert_eq!(a.frames(), 24000);
        assert!((a.peak(0, a.frames()) - 0.5).abs() < 0.01);
    }

    #[test]
    fn junk_is_refused_with_a_reason() {
        let d = std::env::temp_dir().join(format!("samples-junk-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("junk.mp3");
        std::fs::write(&p, b"this is not audio at all, just words").unwrap();
        assert!(decode(&p).is_err());
    }

    #[test]
    fn resample_keeps_length_pitch_and_level() {
        let a = resample(sine(48000, 1000.0, 1.0), 44100).unwrap();
        assert_eq!(a.rate, 44100);
        assert_eq!(a.frames(), 44100);
        // Count zero crossings in the middle second-half: 1000 Hz → ~2 per ms.
        let c = &a.chans[0];
        let crossings = c[4410..39690].windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((795..=805).contains(&crossings), "{crossings}");
        let peak = c[4410..39690].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.02, "{peak}");
        // Starts on time: the first quarter-period rises (no delay left in).
        assert!(c[5] > 0.0 && c[5] < c[10]);
    }

    #[test]
    fn knows_audio_endings() {
        assert!(is_audio(Path::new("/x/Break.MP3")));
        assert!(is_audio(Path::new("a.aiff")));
        assert!(!is_audio(Path::new("notes.txt")));
    }
}
