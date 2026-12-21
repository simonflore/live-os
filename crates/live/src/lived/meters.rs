// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the render loop leaves for the brain to read, and the small files lived keeps (volume, position).

use super::*;

/// Levels for the screen, written by the render loop.
pub(super) struct Meters {
    /// Each slot's peak, then each MIDI out layer's activity (1 when it sent something).
    pub(super) slots: [AtomicU32; SLOTS + MAX_OUT],
    pub(super) line: AtomicU32,
    /// The USB audio input (`engine::usbin`), before any gain.
    pub(super) usb: AtomicU32,
    pub(super) out: AtomicU32,
    /// The limiter's deepest gain reduction, as positive dB.
    pub(super) limit: AtomicU32,
    /// Output and line-in xruns so far.
    pub(super) xruns: std::sync::atomic::AtomicU64,
    /// The busiest period's render time, as a fraction of the period (held like a peak).
    pub(super) load: AtomicU32,
    /// Blocks each slot's host has missed so far (`Engine::missed`).
    pub(super) missed: [std::sync::atomic::AtomicU64; SLOTS],
    /// Of `missed`, the heard ones (`Engine::missed_heard`).
    pub(super) missed_heard: [std::sync::atomic::AtomicU64; SLOTS],
    /// The mix before the master EQ and limiter, and each FX unit's return (reverb, delay).
    pub(super) mix: AtomicU32,
    pub(super) fx: [AtomicU32; 2],
    /// The main out, mono, for the Mixer page's spectrum (dropped when the brain falls behind).
    pub(super) scope: Ring<f32, 8192>,
    /// Per MIDI port: the last message in (packed, plus 1; 0 none) and whether any went out.
    pub(super) port_rx: [AtomicU32; MAX_PORTS],
    pub(super) port_tx: [AtomicBool; MAX_PORTS],
    /// The sequencer: each part's `live::parts::Report` packed, the transport's beat (f64
    /// bits), and bit 0 parts playing, bit 1 transport running.
    pub(super) parts: [AtomicU32; rig::parts::MAX_PARTS],
    pub(super) beat: std::sync::atomic::AtomicU64,
    pub(super) seq: AtomicU32,
    /// The sample pads playing and waiting for their boundary (a bit per pad), and the bank shown.
    pub(super) pads: [std::sync::atomic::AtomicU64; 2],
    pub(super) pad_bank: AtomicU32,
    /// The keys held now (`live::zone::KeysDown::bits`), for the keyboards on screen.
    pub(super) keys: [std::sync::atomic::AtomicU64; 2],
    /// Tempo following (`live::beat`): the brain asks for the line in (`listen`), the render
    /// loop leaves it decimated (`live::beat::DECIMATE`), left and right in turn, with how many
    /// frames it has left so far and the transport's beat at the newest (f64 bits, NaN stopped).
    pub(super) listen: AtomicBool,
    pub(super) line_dec: Ring<f32, 8192>,
    pub(super) dec_count: std::sync::atomic::AtomicU64,
    pub(super) dec_beat: std::sync::atomic::AtomicU64,
    /// Level match (`engine::loudness`): each 100 ms hop of the sounds' mix before the song
    /// level and the master volume (dropped when the brain falls behind).
    pub(super) loud: Ring<engine::loudness::Hop, 256>,
}

impl Meters {
    pub(super) fn new() -> Meters {
        Meters { slots: std::array::from_fn(|_| AtomicU32::new(0)), line: AtomicU32::new(0), usb: AtomicU32::new(0), out: AtomicU32::new(0), limit: AtomicU32::new(0), xruns: std::sync::atomic::AtomicU64::new(0), load: AtomicU32::new(0), missed: std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)), missed_heard: std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)), mix: AtomicU32::new(0), fx: [AtomicU32::new(0), AtomicU32::new(0)], scope: Ring::new(0.0), port_rx: std::array::from_fn(|_| AtomicU32::new(0)), port_tx: std::array::from_fn(|_| AtomicBool::new(false)), parts: std::array::from_fn(|_| AtomicU32::new(0)), beat: std::sync::atomic::AtomicU64::new(0), seq: AtomicU32::new(0), pads: [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)], pad_bank: AtomicU32::new(0), keys: [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)], listen: AtomicBool::new(false), line_dec: Ring::new(0.0), dec_count: std::sync::atomic::AtomicU64::new(0), dec_beat: std::sync::atomic::AtomicU64::new(f64::NAN.to_bits()), loud: Ring::new(engine::loudness::Hop::default()) }
    }
    /// Keeps the highest value until the reader takes it.
    pub(super) fn hold(a: &AtomicU32, v: f32) {
        let _ = a.fetch_max(v.to_bits(), Ordering::Relaxed); // positive floats order like their bits
    }
    pub(super) fn take(a: &AtomicU32) -> f32 {
        f32::from_bits(a.swap(0, Ordering::Relaxed))
    }
}

/// MAIN VOLUME's last report (written by the render loop) and the file it is kept in, so the
/// next start plays at the knob's level (`live::volume`). Written once the knob has rested.
pub(super) struct VolumeFile {
    pub(super) path: PathBuf,
    pub(super) knob: &'static AtomicU8,
    pub(super) saved: u8,
    pub(super) seen: u8,
    pub(super) since: Instant,
}

impl VolumeFile {
    /// How long the knob must rest before its value goes to /storage.
    const REST: Duration = Duration::from_secs(2);

    pub(super) fn load(path: &Path) -> Option<u8> {
        std::fs::read_to_string(path).ok().and_then(|s| live::volume::parse(&s))
    }

    pub(super) fn keep(&mut self, now: Instant) {
        let v = self.knob.load(Ordering::Relaxed);
        if v != self.seen {
            self.seen = v;
            self.since = now;
        } else if v != self.saved && now.duration_since(self.since) >= Self::REST {
            self.save();
        }
    }

    pub(super) fn save(&mut self) {
        let v = self.knob.load(Ordering::Relaxed);
        if v == live::volume::NONE || v == self.saved {
            return;
        }
        match setlist::write_atomic(&self.path, format!("{v}\n").as_bytes()) {
            Ok(()) => self.saved = v,
            Err(e) => {
                eprintln!("lived: volume not kept: {e}");
                self.saved = v; // no retry every pass; the next move tries again
            }
        }
    }
}

/// Where the set position is kept: on tmpfs while playing, on /storage between shows.
pub(super) struct PositionFiles {
    pub(super) run: PathBuf,
    pub(super) storage: PathBuf,
}

impl PositionFiles {
    /// The one on tmpfs when there is one (lived restarted during a show), else the stored one.
    pub(super) fn load(&self) -> Position {
        [&self.run, &self.storage].into_iter().find_map(|p| std::fs::read_to_string(p).ok().and_then(|s| Position::parse(&s))).unwrap_or_default()
    }
}
