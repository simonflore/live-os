// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Tempo and the MIDI clock: what the plugins and the instruments outside are told.

use super::*;

impl Brain {
    /// Tells every running plugin the song's tempo (120 when it has none), once per change:
    /// their delays, LFOs and arpeggiators sync to it.
    pub(super) fn tell_tempo(&mut self, h: &mut dyn Hosts) {
        let bpm = self.song_bpm();
        for s in 0..self.used.len() {
            if self.used[s] && self.tempo_told.get(&s) != Some(&bpm) && h.call(s, Req::Tempo { bpm }).is_some() {
                self.tempo_told.insert(s, bpm);
            }
        }
    }

    /// MIDI clock out: Start when a song becomes current, the new tempo when it changes
    /// inside a song (no restart), Stop when it is turned off or no song plays. Ours.
    pub(super) fn tell_clock(&mut self, o: &mut dyn Out) {
        let song = self.song().filter(|_| self.clock_out).map(|s| s.song_id.clone());
        let bpm = self.song_bpm();
        match (song, &self.clock_told) {
            (None, None) => {}
            (None, Some(_)) => {
                o.render(ToRender::ClockStop);
                self.clock_told = None;
            }
            (Some(g), Some((told, t))) if *told == g => {
                if *t != bpm {
                    o.render(ToRender::Clock { bpm, start: false });
                    self.clock_told = Some((g, bpm));
                }
            }
            (Some(g), _) => {
                o.render(ToRender::Clock { bpm, start: true });
                self.clock_told = Some((g, bpm));
            }
        }
        self.tell_transport(o);
    }

    /// MIDI clock out on or off (the Global setting), saved; the Settings page's toggle.
    /// The footswitch reads the wrong way round, or not: saved, and told to lived.
    pub fn set_footswitch_reversed(&mut self, on: bool, o: &mut dyn Out) {
        self.footswitch_reversed = on;
        self.save_global();
        o.footswitch_reversed(on);
        self.changed = true;
    }

    pub fn set_clock_out(&mut self, on: bool, o: &mut dyn Out) {
        self.clock_out = on;
        self.save_global();
        self.tell_clock(o);
        self.changed = true;
    }

    /// The tempo tapped for the current song, if any.
    pub(super) fn tapped_bpm(&self) -> Option<f64> {
        self.tapped.as_ref().filter(|(g, _)| self.song().is_some_and(|s| &s.song_id == g)).map(|&(_, t)| t)
    }

    /// A tap on TAP TEMPO: from the third tap within two seconds of each other, the plugins get
    /// the tempo of the taps (rounded to whole BPM) for the rest of this song. Ours.
    pub fn tap_tempo(&mut self, now: Instant) {
        if self.taps.last().is_some_and(|&t| now.duration_since(t) > Duration::from_secs(2)) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 8 {
            self.taps.remove(0);
        }
        if self.taps.len() < 3 {
            self.message = "Tap tempo: keep tapping".into();
            return;
        }
        let span = self.taps.last().unwrap().duration_since(self.taps[0]).as_secs_f64();
        let bpm = (60.0 * (self.taps.len() - 1) as f64 / span).round().clamp(20.0, 300.0);
        if let Some(g) = self.song().map(|s| s.song_id.clone()) {
            self.tapped = Some((g, bpm));
        }
        self.follow_tapped(bpm);
        self.message = format!("Tempo {bpm:.0} (tapped)");
        self.changed = true;
        self.fx_due = true; // the delay follows at the next surface event
    }
}
