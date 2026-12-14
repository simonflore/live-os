// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Mixer page, worked out from the live engine's view: one strip per sound of the step, the
//! line in and the two FX returns, then the master with its limiter, the spectrum and the
//! engine's health. Meters get hardware ballistics here: a peak-hold mark that waits and then
//! falls, and a clip light that stays lit long enough to be seen on a dark stage.
//!
//! Ours (2026-12-08): meters read dBFS from -60 to +6 (a sound alone can go over 0 dBFS before the
//! master; the limiter catches it); faders are linear in dB over each control's own range.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rig::proto::View;

use crate::sound;

/// The meters' range, dBFS.
pub const METER_LO_DB: f32 = -60.0;
pub const METER_HI_DB: f32 = 6.0;
/// The spectrum's range, dBFS.
pub const SPECTRUM_LO_DB: f32 = -78.0;
/// How long a peak-hold mark waits before it falls, and how fast it falls.
pub const HOLD: Duration = Duration::from_millis(1500);
pub const HOLD_FALL_DB_PER_S: f32 = 20.0;
/// How long a clip light stays lit after the last clip.
pub const CLIP_HOLD: Duration = Duration::from_secs(3);
/// A peak at or above this clips (0 dBFS).
pub const CLIP: f32 = 1.0;

/// A peak (linear) on a meter, 0..1.
pub fn meter_pos(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() - METER_LO_DB) / (METER_HI_DB - METER_LO_DB)).clamp(0.0, 1.0)
}

/// A level in dB on a fader that runs from `lo` to `hi` dB, 0..1.
pub fn fader_pos(db: f32, lo: f32, hi: f32) -> f32 {
    ((db - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// A dBFS reading as shown: "-3.2", "+1.4", "-∞" for silence.
pub fn dbfs_text(peak: f32) -> String {
    if peak <= 1e-5 {
        return "-∞".into();
    }
    let db = 20.0 * peak.log10();
    if db > -0.05 && db < 0.05 {
        "0.0".into()
    } else {
        format!("{db:+.1}")
    }
}

/// A fader's level as shown: "0.0", "-6.5", "+3.0".
pub fn level_text(db: f32) -> String {
    if db.abs() < 0.05 {
        "0.0".into()
    } else {
        format!("{db:+.1}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Level {
    /// Now, 0..1 on the meter.
    pub meter: f32,
    /// The peak-hold mark, 0..1 on the meter.
    pub hold: f32,
    pub clip: bool,
    /// The held peak, linear (for a dBFS readout).
    pub held_peak: f32,
}

#[derive(Debug, Clone, Copy)]
struct Hold {
    peak: f32,
    at: Instant,
    clip_at: Option<Instant>,
}

/// Peak-hold and clip lights per meter, kept between views.
#[derive(Default)]
pub struct Ballistics {
    meters: HashMap<String, Hold>,
}

impl Ballistics {
    pub fn update(&mut self, key: &str, peak: f32, now: Instant) -> Level {
        let h = self.meters.entry(key.to_string()).or_insert(Hold { peak: 0.0, at: now, clip_at: None });
        // The mark falls after it has waited.
        let waited = now.saturating_duration_since(h.at);
        let mut held = h.peak;
        if waited > HOLD && held > 0.0 {
            let fall_db = (waited - HOLD).as_secs_f32() * HOLD_FALL_DB_PER_S;
            held *= 10f32.powf(-fall_db / 20.0);
        }
        if peak >= held {
            h.peak = peak;
            h.at = now;
            held = peak;
        }
        if peak >= CLIP {
            h.clip_at = Some(now);
        }
        let clip = h.clip_at.is_some_and(|t| now.saturating_duration_since(t) < CLIP_HOLD);
        Level { meter: meter_pos(peak), hold: meter_pos(held), clip, held_peak: held }
    }
}

/// What a strip controls, for the command its fader and mute send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripKind {
    Sound,
    Line,
    Fx,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Strip {
    pub kind: StripKind,
    /// The sound's place in the step, or the FX unit.
    pub index: usize,
    pub name: String,
    pub detail: String,
    pub color: [u8; 3],
    pub level_db: f32,
    pub lo_db: f32,
    pub hi_db: f32,
    pub mute: bool,
    /// Plays on the step's scene II (sounds; true for the rest).
    pub in_ii: bool,
    /// Plays on the step's scene I (sounds; true for the rest).
    pub in_i: bool,
    /// Soloed (sounds).
    pub solo: bool,
    /// "loading", "stopped" or "" when it plays.
    pub status: String,
    /// Reverb, delay, Send 3 and Send 4 sends, 0..1 (sounds only).
    pub sends: [f32; 4],
    pub level: Level,
}

pub const LINE_RGB: [u8; 3] = [0xc8, 0xcb, 0xd4];
/// Reverb and delay, as on the FX page (`Palette.fx-reverb`, `fx-delay`, dark).
pub const FX_RGB: [[u8; 3]; 2] = [[0x50, 0x8c, 0xfe], [0x00, 0xe0, 0xcc]];
/// Send 3 and Send 4, as on the FX page (`Palette.fx-rack1`, `fx-rack2`, dark).
pub const SEND_RGB: [[u8; 3]; 2] = [[0xfe, 0x7a, 0x30], [0xc0, 0x60, 0xfe]];

/// The strips of the view's step, in order: sounds, the line in, then reverb, delay, Send 3 and
/// Send 4 when a sound sends there.
pub fn strips(v: &View, b: &mut Ballistics, now: Instant) -> Vec<Strip> {
    let mut out: Vec<Strip> = v
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| Strip {
            kind: StripKind::Sound,
            index: i,
            name: if l.name.is_empty() { sound::plugin_names(&l.plugin).0 } else { l.name.clone() },
            detail: l.preset.clone(),
            color: sound::layer_rgb(i),
            level_db: l.level_db,
            lo_db: -40.0,
            hi_db: 12.0,
            mute: l.mute,
            in_ii: l.in_ii,
            in_i: l.in_i,
            solo: l.solo,
            status: match l.status.as_str() {
                "loading" | "restarting" => "loading".into(),
                "stopped" => "stopped".into(),
                _ => String::new(),
            },
            sends: std::array::from_fn(|u| l.sends.get(u).copied().unwrap_or(0.0)),
            level: b.update(&format!("sound{i}"), l.peak, now),
        })
        .collect();
    out.push(Strip {
        kind: StripKind::Line,
        index: 0,
        name: "Line in".into(),
        detail: String::new(),
        color: LINE_RGB,
        level_db: v.line_db,
        lo_db: -40.0,
        hi_db: 12.0,
        mute: false,
        in_ii: true,
        in_i: true,
        solo: false,
        status: String::new(),
        sends: [0.0; 4],
        level: b.update("line", v.line_peak, now),
    });
    for (u, (name, db)) in [("Reverb", v.reverb_db), ("Delay", v.delay_db)].into_iter().enumerate() {
        // Only when a sound of the step sends to it (2026-12-08: not at all times).
        if !v.layers.iter().any(|l| l.sends.get(u).is_some_and(|&s| s > 0.0)) {
            continue;
        }
        let detail = if u == 0 { format!("{:.0} %", v.reverb_decay * 100.0) } else { v.delay_note.clone() };
        out.push(Strip {
            kind: StripKind::Fx,
            index: u,
            name: name.into(),
            detail,
            color: FX_RGB[u],
            level_db: db,
            lo_db: -40.0,
            hi_db: 6.0,
            mute: false,
            in_ii: true,
            in_i: true,
            solo: false,
            status: String::new(),
            sends: [0.0; 4],
            level: b.update(&format!("fx{u}"), v.fx_peaks.get(u).copied().unwrap_or(0.0), now),
        });
    }
    // The shared sends after them (Send 3 is bus 0, index 2), the same way.
    for (r, bus) in v.buses.iter().enumerate() {
        let u = 2 + r;
        if !v.layers.iter().any(|l| l.sends.get(u).is_some_and(|&s| s > 0.0)) {
            continue;
        }
        let detail = if bus.pedals.is_empty() { "empty".to_string() } else { bus.pedals.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" · ") };
        out.push(Strip {
            kind: StripKind::Fx,
            index: u,
            name: format!("Send {}", u + 1),
            detail,
            color: SEND_RGB[r % SEND_RGB.len()],
            level_db: bus.return_db,
            lo_db: -40.0,
            hi_db: 6.0,
            mute: false,
            in_ii: true,
            in_i: true,
            solo: false,
            status: String::new(),
            sends: [0.0; 4],
            level: b.update(&format!("fx{u}"), bus.peak, now),
        });
    }
    out
}

/// The spectrum's bands, 0..1 over `SPECTRUM_LO_DB`..0 dBFS.
pub fn spectrum(v: &View) -> Vec<f32> {
    v.spectrum.iter().map(|&db| ((db - SPECTRUM_LO_DB) / -SPECTRUM_LO_DB).clamp(0.0, 1.0)).collect()
}

/// The limiter's gain reduction on its meter, 0..1 over 0..12 dB.
pub fn reduction_pos(limit_db: f32) -> f32 {
    (-limit_db / 12.0).clamp(0.0, 1.0)
}

/// The demo view with the Mixer's meters busy: the bass clipping on its own, the limiter
/// catching the mix, a spectrum with a low end and a falling top (screenshots and tests).
pub fn demo_view() -> View {
    let mut v = sound::demo_view();
    v.layers[2].peak = 1.06;
    v.layers[1].mute = true;
    v.mix_peak = 1.12;
    v.out_peak = 0.89;
    v.limit_db = -2.4;
    v.limiter = true;
    v.fx_peaks = vec![0.18, 0.07];
    v.load_pct = 38;
    v.mem_free_mb = Some(2150);
    v.spectrum = (0..32)
        .map(|b| {
            let x = b as f32 / 31.0;
            // A bass bump, a mid body and a top that falls away, a little uneven.
            -14.0 - 10.0 * (x - 0.18).abs() * 3.0 - 34.0 * x * x + 4.0 * ((b * 7 % 5) as f32 / 4.0 - 0.5)
        })
        .collect();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_read_minus_60_to_plus_6_dbfs() {
        assert_eq!(meter_pos(0.0), 0.0);
        assert!((meter_pos(1.0) - 60.0 / 66.0).abs() < 1e-4, "0 dBFS sits below the top: a sound can go over");
        assert_eq!(meter_pos(4.0), 1.0);
        assert_eq!(dbfs_text(0.0), "-∞");
        assert_eq!(dbfs_text(0.5), "-6.0");
        assert_eq!(dbfs_text(1.0), "0.0");
    }

    #[test]
    fn faders_are_linear_in_db_over_their_range() {
        assert_eq!(fader_pos(-40.0, -40.0, 12.0), 0.0);
        assert!((fader_pos(0.0, -40.0, 12.0) - 40.0 / 52.0).abs() < 1e-6);
        assert_eq!(fader_pos(20.0, -40.0, 12.0), 1.0);
        assert_eq!(level_text(0.01), "0.0");
        assert_eq!(level_text(-6.5), "-6.5");
    }

    #[test]
    fn the_hold_mark_waits_then_falls_and_a_clip_stays_lit_three_seconds() {
        let mut b = Ballistics::default();
        let t0 = Instant::now();
        let l = b.update("a", 1.2, t0);
        assert!(l.clip);
        let l = b.update("a", 0.1, t0 + Duration::from_millis(1000));
        assert_eq!(l.hold, meter_pos(1.2), "still holding the peak");
        assert!(l.meter < l.hold);
        let l = b.update("a", 0.1, t0 + Duration::from_millis(2500));
        assert!(l.hold < meter_pos(1.2), "the mark has started to fall");
        assert!(l.clip, "the clip light is still lit");
        assert!(!b.update("a", 0.1, t0 + Duration::from_millis(3100)).clip);
        assert!(!b.update("b", 0.99, t0).clip, "just under 0 dBFS is not a clip");
    }

    #[test]
    fn an_fx_return_shows_only_when_a_sound_of_the_step_sends_to_it() {
        // Ours (2026-12-08): reverb and delay need not be on the mixer at all times.
        let mut v = sound::demo_view();
        for l in &mut v.layers {
            l.sends = vec![0.0, 0.0];
        }
        let s = strips(&v, &mut Ballistics::default(), Instant::now());
        assert!(s.iter().all(|s| s.kind != StripKind::Fx));
        v.layers[0].sends = vec![0.0, 0.3];
        let s = strips(&v, &mut Ballistics::default(), Instant::now());
        let fx: Vec<_> = s.iter().filter(|s| s.kind == StripKind::Fx).collect();
        assert_eq!(fx.len(), 1);
        assert_eq!((fx[0].name.as_str(), fx[0].index), ("Delay", 1));
    }

    #[test]
    fn a_shared_send_shows_as_an_fx_return_when_a_sound_sends_to_it() {
        // Ours (2026-12-13): Send 3 and Send 4 are returns on the mixer like reverb and delay.
        let mut v = sound::demo_view();
        for l in &mut v.layers {
            l.sends = vec![0.0; 4];
        }
        let s = strips(&v, &mut Ballistics::default(), Instant::now());
        assert!(s.iter().all(|s| s.kind != StripKind::Fx));
        v.layers[1].sends[3] = 0.4;
        v.buses[1].peak = 0.5;
        v.buses[1].return_db = -3.0;
        let s = strips(&v, &mut Ballistics::default(), Instant::now());
        let fx: Vec<_> = s.iter().filter(|s| s.kind == StripKind::Fx).collect();
        assert_eq!(fx.len(), 1);
        assert_eq!((fx[0].name.as_str(), fx[0].index, fx[0].level_db), ("Send 4", 3, -3.0));
        assert_eq!(fx[0].detail, v.buses[1].pedals.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" · "));
        assert!(fx[0].level.meter > 0.0);
    }

    #[test]
    fn strips_are_the_sounds_then_line_in_then_the_fx_returns() {
        let mut v = sound::demo_view();
        for l in &mut v.layers {
            l.sends = vec![0.2, 0.1];
        }
        v.layers[1].mute = true;
        v.fx_peaks = vec![0.2, 0.0];
        let s = strips(&v, &mut Ballistics::default(), Instant::now());
        assert_eq!(s.len(), v.layers.len() + 3);
        assert_eq!(s[0].kind, StripKind::Sound);
        assert!(s[1].mute);
        let n = v.layers.len();
        assert_eq!((s[n].kind, s[n + 1].kind, s[n + 2].kind), (StripKind::Line, StripKind::Fx, StripKind::Fx));
        assert_eq!((s[n + 1].name.as_str(), s[n + 2].index), ("Reverb", 1));
        assert!(s[n + 1].level.meter > 0.0);
    }

    #[test]
    fn spectrum_and_reduction_fill_their_meters() {
        let v = View { spectrum: vec![0.0, -39.0, -120.0], ..Default::default() };
        assert_eq!(spectrum(&v), vec![1.0, 0.5, 0.0]);
        assert_eq!(reduction_pos(-6.0), 0.5);
        assert_eq!(reduction_pos(0.0), 0.0);
    }
}
