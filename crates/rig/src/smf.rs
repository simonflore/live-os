// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A small Standard MIDI File reader: notes, tempo and meter, enough to bring a figure from a
//! song's MIDI file into an arp lane (and later a sequencer part). Format 0 and 1; running
//! status, sysex and meta events are skipped over. Ours (2026-12-10): no dependency, read-only.

/// One note, in ticks from the start of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    pub track: u16,
    pub channel: u8,
    pub key: u8,
    pub vel: u8,
    pub start: u32,
    pub len: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Smf {
    /// Ticks per quarter note.
    pub ppq: u16,
    /// The first tempo in the file, beats per minute (None: the file sets none, 120 by the spec).
    pub bpm: Option<f64>,
    /// The first time signature: beats per bar and the beat's note value.
    pub meter: Option<(u8, u8)>,
    /// Each track's name ("" when it has none), by track number.
    pub names: Vec<String>,
    /// Every note, sorted by start.
    pub notes: Vec<Note>,
    /// Markers (meta 0x06; cue points 0x07 when a file has no markers): tick and text, sorted.
    /// A song's sections ("Verse", "Chorus") in most DAW exports.
    pub markers: Vec<(u32, String)>,
    /// The last event's tick over all tracks: where the song ends.
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    NotMidi,
    /// SMPTE time division, which nobody uses for songs.
    Smpte,
    Truncated,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::NotMidi => "not a MIDI file",
            Error::Smpte => "SMPTE timing is not supported",
            Error::Truncated => "the file is cut short",
        })
    }
}

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cur<'_> {
    fn u8(&mut self) -> Result<u8, Error> {
        let v = *self.b.get(self.i).ok_or(Error::Truncated)?;
        self.i += 1;
        Ok(v)
    }
    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let end = self.i.checked_add(n).ok_or(Error::Truncated)?;
        let s = self.b.get(self.i..end).ok_or(Error::Truncated)?;
        self.i = end;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn var(&mut self) -> Result<u32, Error> {
        let mut v = 0u32;
        for _ in 0..4 {
            let b = self.u8()?;
            v = (v << 7) | (b & 0x7f) as u32;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(Error::Truncated)
    }
}

pub fn parse(b: &[u8]) -> Result<Smf, Error> {
    let mut c = Cur { b, i: 0 };
    if c.take(4).map_err(|_| Error::NotMidi)? != b"MThd" {
        return Err(Error::NotMidi);
    }
    let hlen = c.u32()? as usize;
    let _format = c.u16()?;
    let ntrk = c.u16()?;
    let div = c.u16()?;
    if div & 0x8000 != 0 {
        return Err(Error::Smpte);
    }
    c.take(hlen.saturating_sub(6))?;
    let mut smf = Smf { ppq: div.max(1), ..Default::default() };
    let mut cues: Vec<(u32, String)> = Vec::new();
    for t in 0..ntrk {
        // Skip chunks that are not tracks.
        let (id, len) = loop {
            let id: [u8; 4] = c.take(4)?.try_into().unwrap();
            let len = c.u32()? as usize;
            if &id == b"MTrk" {
                break (id, len);
            }
            c.take(len)?;
        };
        let _ = id;
        let end = c.i.checked_add(len).filter(|&e| e <= b.len()).ok_or(Error::Truncated)?;
        let mut tc = Cur { b: &b[..end], i: c.i };
        c.i = end;
        let mut now = 0u32;
        let mut status = 0u8;
        let mut name = String::new();
        // Sounding notes: (channel, key) -> (start, vel).
        let mut on: Vec<(u8, u8, u32, u8)> = Vec::new();
        while tc.i < end {
            now = now.saturating_add(tc.var()?);
            let mut s = tc.u8()?;
            if s < 0x80 {
                // Running status: this byte is the first data byte.
                tc.i -= 1;
                s = status;
            }
            match s {
                0xff => {
                    let kind = tc.u8()?;
                    let n = tc.var()? as usize;
                    let d = tc.take(n)?;
                    match kind {
                        0x03 if name.is_empty() => name = String::from_utf8_lossy(d).trim().to_string(),
                        0x51 if d.len() == 3 && smf.bpm.is_none() => {
                            let us = ((d[0] as u32) << 16) | ((d[1] as u32) << 8) | d[2] as u32;
                            if us > 0 {
                                smf.bpm = Some(60_000_000.0 / us as f64);
                            }
                        }
                        0x58 if d.len() >= 2 && smf.meter.is_none() => smf.meter = Some((d[0], 1u8 << d[1].min(5))),
                        0x06 => smf.markers.push((now, String::from_utf8_lossy(d).trim().to_string())),
                        0x07 => cues.push((now, String::from_utf8_lossy(d).trim().to_string())),
                        0x2f => break,
                        _ => {}
                    }
                }
                0xf0 | 0xf7 => {
                    let n = tc.var()? as usize;
                    tc.take(n)?;
                }
                0x80..=0xef => {
                    status = s;
                    let ch = s & 0x0f;
                    let a = tc.u8()?;
                    let two = !matches!(s & 0xf0, 0xc0 | 0xd0);
                    let v = if two { tc.u8()? } else { 0 };
                    let off = s & 0xf0 == 0x80 || (s & 0xf0 == 0x90 && v == 0);
                    if s & 0xf0 == 0x90 && v > 0 {
                        on.push((ch, a, now, v));
                    } else if off {
                        if let Some(p) = on.iter().position(|&(c2, k, _, _)| c2 == ch && k == a) {
                            let (_, _, start, vel) = on.remove(p);
                            smf.notes.push(Note { track: t, channel: ch, key: a, vel, start, len: now - start });
                        }
                    }
                }
                _ => {
                    // System common/real-time bytes have no place in a file; stop this track.
                    break;
                }
            }
        }
        smf.end = smf.end.max(now);
        // Notes never let go end with the track.
        for (ch, key, start, vel) in on {
            smf.notes.push(Note { track: t, channel: ch, key, vel, start, len: now.saturating_sub(start) });
        }
        smf.names.push(name);
    }
    smf.notes.sort_by_key(|n| (n.start, n.key));
    if smf.markers.is_empty() {
        smf.markers = cues;
    }
    smf.markers.retain(|(_, m)| !m.is_empty());
    smf.markers.sort_by_key(|(t, _)| *t);
    Ok(smf)
}

impl Smf {
    /// Tracks that have notes, with their note counts: (track, name, notes).
    pub fn tracks(&self) -> Vec<(u16, String, usize)> {
        let mut out: Vec<(u16, String, usize)> = Vec::new();
        for n in &self.notes {
            match out.iter_mut().find(|t| t.0 == n.track) {
                Some(t) => t.2 += 1,
                None => out.push((n.track, self.names.get(n.track as usize).cloned().unwrap_or_default(), 1)),
            }
        }
        out.sort_by_key(|t| t.0);
        out
    }
}

/// Writes a format-0 file of `notes` (for tests and, later, export).
pub fn write(ppq: u16, bpm: f64, notes: &[Note]) -> Vec<u8> {
    write_with_markers(ppq, bpm, notes, &[])
}

/// `write` with markers (meta 0x06) at their ticks: a song's sections.
pub fn write_with_markers(ppq: u16, bpm: f64, notes: &[Note], markers: &[(u32, &str)]) -> Vec<u8> {
    // (tick, order at that tick, bytes): markers first, then note-offs, then note-ons.
    let mut ev: Vec<(u32, u8, Vec<u8>)> = Vec::new();
    for (t, m) in markers {
        let mut b = vec![0xff, 0x06, m.len().min(127) as u8];
        b.extend(&m.as_bytes()[..m.len().min(127)]);
        ev.push((*t, 0, b));
    }
    for n in notes {
        ev.push((n.start, 2, vec![0x90 | n.channel, n.key, n.vel.max(1)]));
        ev.push((n.start + n.len, 1, vec![0x80 | n.channel, n.key, 0]));
    }
    ev.sort_by_key(|(t, o, _)| (*t, *o));
    let mut trk = Vec::new();
    let var = |mut v: u32, out: &mut Vec<u8>| {
        let mut buf = vec![(v & 0x7f) as u8];
        v >>= 7;
        while v > 0 {
            buf.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        buf.reverse();
        out.extend(buf);
    };
    let us = (60_000_000.0 / bpm).round() as u32;
    trk.extend([0x00, 0xff, 0x51, 0x03, (us >> 16) as u8, (us >> 8) as u8, us as u8]);
    let mut last = 0;
    for (t, _, m) in ev {
        var(t - last, &mut trk);
        trk.extend(m);
        last = t;
    }
    trk.extend([0x00, 0xff, 0x2f, 0x00]);
    let mut out = b"MThd".to_vec();
    out.extend(6u32.to_be_bytes());
    out.extend(0u16.to_be_bytes());
    out.extend(1u16.to_be_bytes());
    out.extend(ppq.to_be_bytes());
    out.extend(b"MTrk");
    out.extend((trk.len() as u32).to_be_bytes());
    out.extend(trk);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_back_notes_and_tempo() {
        let notes = [
            Note { track: 0, channel: 0, key: 60, vel: 100, start: 0, len: 120 },
            Note { track: 0, channel: 0, key: 64, vel: 80, start: 120, len: 120 },
            Note { track: 0, channel: 0, key: 67, vel: 90, start: 240, len: 400 },
        ];
        let smf = parse(&write(480, 125.0, &notes)).unwrap();
        assert_eq!(smf.ppq, 480);
        assert!((smf.bpm.unwrap() - 125.0).abs() < 0.01);
        assert_eq!(smf.notes, notes.to_vec());
        assert_eq!(smf.tracks(), vec![(0, String::new(), 3)]);
    }

    #[test]
    fn running_status_and_note_on_zero_velocity() {
        // Header, one track: on 60, (running) on 62, on 60 vel 0 (off), off 62 by 0x80.
        let mut b = b"MThd\0\0\0\x06\0\0\0\x01\x00\x60MTrk".to_vec();
        let trk = [0x00, 0x90, 60, 100, 0x10, 62, 90, 0x10, 60, 0, 0x10, 0x80, 62, 0, 0x00, 0xff, 0x2f, 0x00];
        b.extend((trk.len() as u32).to_be_bytes());
        b.extend(trk);
        let smf = parse(&b).unwrap();
        assert_eq!(smf.notes.len(), 2);
        assert_eq!((smf.notes[0].key, smf.notes[0].len), (60, 0x20));
        assert_eq!((smf.notes[1].key, smf.notes[1].start, smf.notes[1].len), (62, 0x10, 0x20));
    }

    #[test]
    fn markers_and_the_end_are_read() {
        let notes = [Note { track: 0, channel: 1, key: 40, vel: 100, start: 0, len: 1920 }];
        let smf = parse(&write_with_markers(480, 120.0, &notes, &[(0, "Intro"), (1920, "Verse")])).unwrap();
        assert_eq!(smf.markers, vec![(0, "Intro".to_string()), (1920, "Verse".to_string())]);
        assert_eq!(smf.end, 1920);
    }

    #[test]
    fn rejects_what_is_not_midi() {
        assert_eq!(parse(b"RIFF....").unwrap_err(), Error::NotMidi);
        assert_eq!(parse(b"MThd\0\0\0\x06\0\0\0\x01\xe7\x28").unwrap_err(), Error::Smpte);
    }

    #[test]
    fn rejects_malformed_huge_chunk_lengths() {
        // Huge header length (u32::MAX) must return Truncated, not overflow or wrap.
        let mut huge_hdr = b"MThd".to_vec();
        huge_hdr.extend(u32::MAX.to_be_bytes());
        huge_hdr.extend([0, 0, 0, 1, 0, 96]);
        assert_eq!(parse(&huge_hdr).unwrap_err(), Error::Truncated);

        // Huge unknown chunk length must return Truncated.
        let mut huge_junk = b"MThd\0\0\0\x06\0\0\0\x01\x00\x60JUNK".to_vec();
        huge_junk.extend(u32::MAX.to_be_bytes());
        assert_eq!(parse(&huge_junk).unwrap_err(), Error::Truncated);

        // Huge MTrk chunk length must return Truncated.
        let mut huge_trk = b"MThd\0\0\0\x06\0\0\0\x01\x00\x60MTrk".to_vec();
        huge_trk.extend(u32::MAX.to_be_bytes());
        assert_eq!(parse(&huge_trk).unwrap_err(), Error::Truncated);

        // Huge meta event length inside an MTrk must return Truncated.
        let mut huge_meta = b"MThd\0\0\0\x06\0\0\0\x01\x00\x60MTrk".to_vec();
        let trk = [0x00, 0xff, 0x03, 0xff, 0xff, 0xff, 0x7f];
        huge_meta.extend((trk.len() as u32).to_be_bytes());
        huge_meta.extend(trk);
        assert_eq!(parse(&huge_meta).unwrap_err(), Error::Truncated);
    }
}
