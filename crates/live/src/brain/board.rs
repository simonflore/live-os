// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The pad board (Samples sheet, PADS; `docs/samples.md`, "Pad board"): every pad of the song as
//! it plays now, and the selected pad's settings in plain rows: how it plays, how a loop keeps
//! the tempo, and what follows it. A MIDI pad's rows say what it sends instead.
//!
//! Ours (2026-12-13): only the rows that mean something for the pad are shown (no tempo for a
//! one-shot, no "when" for a one-shot that only stops at its end), so a pad never shows more than it does.

use super::*;
use rig::samples::{BoardField, BoardPad, BoardView, Launch, MidiKind, PadAssign, PadMidi, PadMode, Press, Sync, Then, BAR_CHOICES};

/// "After N bars" steps a follow action waits.
const AFTER: [u16; 11] = [0, 1, 2, 3, 4, 6, 8, 12, 16, 24, 32];
const MODES: [PadMode; 4] = [PadMode::OneShot, PadMode::Hold, PadMode::Toggle, PadMode::Loop];
const STARTS: [Launch; 4] = [Launch::Now, Launch::Beat, Launch::Bar, Launch::TwoBars];

fn mode_label(m: PadMode) -> &'static str {
    match m {
        PadMode::OneShot => "One shot",
        PadMode::Hold => "Hold",
        PadMode::Toggle => "On / off",
        PadMode::Loop => "Loop",
    }
}

fn start_label(l: Launch) -> &'static str {
    match l {
        Launch::Now => "At once",
        Launch::Beat => "Next beat",
        Launch::Bar => "Next bar",
        Launch::TwoBars => "In 2 bars",
    }
}

fn bars_label(b: f32) -> String {
    match b {
        b if b < 0.3 => "1/4 bar".into(),
        b if b < 0.75 => "1/2 bar".into(),
        b if (b - 1.0).abs() < 0.01 => "1 bar".into(),
        b => format!("{} bars", b.round() as u32),
    }
}

/// `list` stepped `delta` from `cur` (the first when `cur` is not in it), stopping at the ends.
fn step<T: PartialEq + Copy>(list: &[T], cur: T, delta: i32) -> T {
    let i = list.iter().position(|&x| x == cur).unwrap_or(0) as i32;
    list[(i + delta).clamp(0, list.len() as i32 - 1) as usize]
}

fn field(key: &str, label: &str, value: impl Into<String>) -> BoardField {
    BoardField { key: key.into(), label: label.into(), value: value.into() }
}

impl Brain {
    /// The song's pad `p` as it plays now, and whether the step sets it.
    fn board_pad(&self, p: u8) -> Option<(PadAssign, bool)> {
        let song = self.song()?;
        let l = self.loaded.get(&song.song_id)?;
        let step = self.source().and_then(|s| l.sounds.steps.get(&s)).and_then(|st| st.pads.iter().find(|a| a.pad == p));
        match step {
            Some(a) => Some((a.clone(), true)),
            None => l.sounds.pads.iter().find(|a| a.pad == p).map(|a| (a.clone(), false)),
        }
    }

    /// Change pad `p` where it is set: the step's own, else the song's. False when it is empty.
    fn edit_board_pad(&mut self, p: u8, f: impl FnOnce(&mut PadAssign)) -> bool {
        let Some(g) = self.song().map(|s| s.song_id.clone()) else { return false };
        let src = self.source();
        let Some(l) = self.loaded.get_mut(&g) else { return false };
        let in_step = src.and_then(|s| l.sounds.steps.get_mut(&s)).and_then(|st| st.pads.iter_mut().find(|a| a.pad == p));
        let a = match in_step {
            Some(a) => a,
            None => match l.sounds.pads.iter_mut().find(|a| a.pad == p) {
                Some(a) => a,
                None => return false,
            },
        };
        f(a);
        true
    }

    /// The pad board's ops; false when the op is not one of them.
    pub(super) fn board_op(&mut self, op: &rig::samples::SampleOp, o: &mut dyn Out) -> bool {
        use rig::samples::SampleOp;
        match op {
            SampleOp::PadSelect { pad } => {
                self.board_selected = (*pad).min(rig::samples::PADS - 1);
            }
            SampleOp::PadSet { pad, field, delta } => {
                let bar = self.bar_beats() as f32;
                let auto_bars = self.board_pad(*pad).map(|(a, _)| self.desk.loop_bars(&a, bar)).unwrap_or(1.0);
                let outputs = self.midi.outputs();
                let (field, delta) = (field.as_str(), *delta);
                if !self.edit_board_pad(*pad, |a| set_field(a, field, delta, auto_bars, &outputs)) {
                    return true;
                }
                self.edited();
                self.refresh_pads(false, o);
            }
            SampleOp::PadMidi { pad } => {
                let device = self.midi.outputs().into_iter().next().unwrap_or_else(|| rig::midi::DIN.into());
                let midi = PadMidi::new(&device);
                if !self.edit_board_pad(*pad, |a| {
                    a.midi = Some(midi.clone());
                    a.sample.clear();
                    a.mode = PadMode::OneShot;
                }) {
                    if let Some(l) = self.song().map(|s| s.song_id.clone()).and_then(|g| self.loaded.get_mut(&g)) {
                        rig::samples::put(&mut l.sounds.pads, PadAssign::midi(*pad, midi));
                    }
                }
                self.board_selected = *pad;
                self.edited();
                self.refresh_pads(false, o);
            }
            SampleOp::PadClear { pad } => {
                let Some(g) = self.song().map(|s| s.song_id.clone()) else { return true };
                let src = self.source();
                if let Some(l) = self.loaded.get_mut(&g) {
                    let step = src.and_then(|s| l.sounds.steps.get_mut(&s)).filter(|st| st.pads.iter().any(|a| a.pad == *pad));
                    match step {
                        Some(st) => st.pads.retain(|a| a.pad != *pad),
                        None => l.sounds.pads.retain(|a| a.pad != *pad),
                    }
                }
                self.edited();
                self.refresh_pads(false, o);
            }
            _ => return false,
        }
        self.changed = true;
        true
    }

    /// The pad board as the Samples sheet shows it.
    pub(super) fn board_view(&mut self) -> BoardView {
        let pads = self.song_pads();
        let step_pads: Vec<u8> = pads.iter().filter(|a| self.board_pad(a.pad).is_some_and(|(_, s)| s)).map(|a| a.pad).collect();
        let mut v = BoardView { selected: self.board_selected, playing: self.pad_state.0[0], waiting: self.pad_state.0[1], ..Default::default() };
        for a in &pads {
            let label = match &a.midi {
                Some(m) => m.short(),
                None => match self.desk.sample_name(&a.sample) {
                    Some((name, n)) if n > 1 => format!("{name} · {}", a.slice + 1),
                    Some((name, _)) => name,
                    None => "Missing sample".into(),
                },
            };
            v.pads.push(BoardPad { pad: a.pad, label, midi: a.midi.is_some(), looping: a.mode == PadMode::Loop, follows: a.then != Then::Stop, step: step_pads.contains(&a.pad) });
        }
        let Some((a, in_step)) = self.board_pad(self.board_selected) else {
            return v;
        };
        v.place = if in_step { "STEP" } else { "SONG" }.into();
        let bar = self.bar_beats() as f32;
        let play = field("start", "STARTS", start_label(a.start()));
        let mut rows = Vec::new();
        match &a.midi {
            Some(m) => {
                v.kind = "midi".into();
                v.title = format!("MIDI · {}", m.device);
                v.detail = m.short();
                rows.push(vec![field("device", "DEVICE", m.device.clone()), field("channel", "CHANNEL", m.channel.to_string()), field("kind", "SENDS", m.kind.label())]);
                let number = match m.kind {
                    MidiKind::Program => field("number", "PROGRAM", (m.number as u16 + 1).to_string()),
                    MidiKind::Cc => field("number", "CONTROLLER", m.number.to_string()),
                    MidiKind::Note => field("number", "NOTE", format!("{}{}", rig::harmony::NAMES[m.number as usize % 12], m.number as i32 / 12 - 1)),
                };
                let mut second = vec![number];
                match m.kind {
                    MidiKind::Program => {
                        second.push(field("bank", "BANK", m.msb.map_or("Off".into(), |b| b.to_string())));
                        second.push(field("bank_lsb", "BANK LSB", m.lsb.map_or("Off".into(), |b| b.to_string())));
                    }
                    MidiKind::Cc => {
                        second.push(field("value", "VALUE", m.value.to_string()));
                        second.push(if a.mode == PadMode::Toggle { field("off", "NEXT PRESS", m.off.to_string()) } else { field("cc_mode", "NEXT PRESS", "Same again") });
                    }
                    MidiKind::Note => {}
                }
                // A short row takes when it starts; a full one leaves it a row of its own.
                if second.len() < 3 {
                    second.push(play);
                    rows.push(second);
                } else {
                    rows.push(second);
                    rows.push(vec![play]);
                }
            }
            None => {
                v.kind = "sample".into();
                v.title = self.desk.sample_name(&a.sample).map_or("Missing sample".into(), |(n, _)| n);
                v.detail = match self.desk.sample_name(&a.sample) {
                    Some((_, n)) if n > 1 => format!("Slice {} of {n}", a.slice + 1),
                    _ => "Whole sample".into(),
                };
                rows.push(vec![field("mode", "PLAYS", mode_label(a.mode)), play, field("level", "LEVEL", format!("{:+.0} dB", a.level_db))]);
                if a.mode == PadMode::Loop {
                    let bars = if a.bars > 0.0 { a.bars } else { self.desk.loop_bars(&a, bar) };
                    let tempo = match a.sync() {
                        Sync::Off => "Its own",
                        Sync::Repitch => "Repitch",
                        Sync::Warp => "Warp",
                    };
                    rows.push(vec![
                        field("sync", "TEMPO", tempo),
                        field("bars", "LENGTH", if a.sync() == Sync::Off { "As recorded".into() } else { bars_label(bars) }),
                        field("press", "PRESS AGAIN", if a.press == Press::Toggle { "Stops it" } else { "From the top" }),
                    ]);
                }
            }
        }
        rows.push(then_row(&a));
        v.rows = rows;
        v
    }
}

/// The THEN row: what follows, when, and the pad it goes to. A sample pad that stops shows its
/// WHEN too, since a stop after some bars is a follow action of its own (and a WHEN set before
/// must not stop it unseen).
fn then_row(a: &PadAssign) -> Vec<BoardField> {
    let mut then = vec![field("then", "THEN", a.then.label())];
    if a.then != Then::Stop || (a.midi.is_none() && (a.after > 0 || a.mode != PadMode::OneShot)) {
        let when = match a.after {
            0 if a.then == Then::Stop && a.mode == PadMode::Loop => "Never".into(),
            0 => "At its end".into(),
            n => format!("After {} bar{}", n, if n == 1 { "" } else { "s" }),
        };
        then.push(field("after", "WHEN", when));
    }
    if a.then == Then::GoTo {
        then.push(field("goto", "GO TO", crate::desk::pad_name(a.goto)));
    }
    then
}

/// One setting of a pad stepped by `delta`. `auto_bars`: a loop's length worked out from its
/// sample, where stepping its length starts.
fn set_field(a: &mut PadAssign, field: &str, delta: i32, auto_bars: f32, outputs: &[String]) {
    match field {
        "mode" => a.mode = step(&MODES, a.mode, delta),
        "start" => a.start = Some(step(&STARTS, a.start(), delta)),
        "level" => a.level_db = (a.level_db + delta as f32).clamp(-40.0, 6.0),
        "sync" => a.sync = Some(step(&Sync::ALL, a.sync(), delta)),
        "bars" => {
            let cur = if a.bars > 0.0 { a.bars } else { auto_bars };
            let i = BAR_CHOICES.iter().position(|&b| (b - cur).abs() < 0.01).unwrap_or(2) as i32;
            a.bars = BAR_CHOICES[(i + delta).clamp(0, BAR_CHOICES.len() as i32 - 1) as usize];
        }
        "press" => a.press = step(&[Press::Toggle, Press::Trigger], a.press, delta),
        "then" => a.then = step(&Then::ALL, a.then, delta),
        "after" => a.after = step(&AFTER, a.after, delta),
        "goto" => a.goto = (a.goto as i32 + delta).clamp(0, rig::samples::PADS as i32 - 1) as u8,
        // A CC pad's next press: the same value again (one shot), or a second value (on / off);
        // below 0 the second value goes.
        "cc_mode" if delta > 0 => a.mode = PadMode::Toggle,
        "off" if delta < 0 && a.midi.as_ref().is_some_and(|m| m.off == 0) => a.mode = PadMode::OneShot,
        _ => {
            let Some(m) = a.midi.as_mut() else { return };
            match field {
                "device" if !outputs.is_empty() => {
                    let i = outputs.iter().position(|d| *d == m.device).map_or(0, |i| (i as i32 + delta).clamp(0, outputs.len() as i32 - 1) as usize);
                    m.device = outputs[i].clone();
                }
                "channel" => m.channel = (m.channel as i32 + delta).clamp(1, 16) as u8,
                "kind" => {
                    m.kind = step(&MidiKind::ALL, m.kind, delta);
                    // A note sounds while the pad is held; a program and a controller on a press.
                    a.mode = if m.kind == MidiKind::Note { PadMode::Hold } else { PadMode::OneShot };
                }
                "number" => m.number = (m.number as i32 + delta).clamp(0, 127) as u8,
                "bank" => {
                    m.msb = match m.msb.map_or(-1, |b| b as i32) + delta {
                        n if n < 0 => None,
                        n => Some(n.min(127) as u8),
                    }
                }
                "bank_lsb" => {
                    m.lsb = match m.lsb.map_or(-1, |b| b as i32) + delta {
                        n if n < 0 => None,
                        n => Some(n.min(127) as u8),
                    }
                }
                "value" => m.value = (m.value as i32 + delta).clamp(0, 127) as u8,
                "off" => m.off = (m.off as i32 + delta).clamp(0, 127) as u8,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_stop_at_the_ends() {
        let mut a = PadAssign::new(0, "x", 0);
        set_field(&mut a, "mode", -1, 1.0, &[]);
        assert_eq!(a.mode, PadMode::OneShot);
        set_field(&mut a, "mode", 9, 1.0, &[]);
        assert_eq!(a.mode, PadMode::Loop);
        set_field(&mut a, "bars", 1, 2.0, &[]);
        assert_eq!(a.bars, 4.0, "a loop's length steps on from its worked-out length");
        set_field(&mut a, "then", 1, 1.0, &[]);
        set_field(&mut a, "after", 2, 1.0, &[]);
        assert_eq!((a.then, a.after), (Then::Next, 2));
    }

    #[test]
    fn a_stop_after_some_bars_is_shown() {
        let mut a = PadAssign::new(0, "x", 0);
        a.mode = PadMode::Loop;
        a.then = Then::Next;
        set_field(&mut a, "after", 3, 1.0, &[]);
        set_field(&mut a, "then", -1, 1.0, &[]);
        assert_eq!((a.then, a.after), (Then::Stop, 3));
        let row = then_row(&a);
        assert_eq!(row.iter().find(|f| f.key == "after").map(|f| f.value.as_str()), Some("After 3 bars"), "the loop stops after 3 bars: the row says so");
        a.after = 0;
        assert_eq!(then_row(&a)[1].value, "Never", "a loop that stops at nothing plays on");
        let one = PadAssign::new(1, "x", 0);
        assert_eq!(then_row(&one).len(), 1, "a one-shot that stops at its end needs no WHEN");
    }

    #[test]
    fn a_midi_pad_steps_its_message() {
        let mut a = PadAssign::midi(3, PadMidi::new("Piano"));
        let outs = vec!["Piano".to_string(), "MIDI OUT".to_string()];
        set_field(&mut a, "device", 1, 1.0, &outs);
        set_field(&mut a, "number", 11, 1.0, &outs);
        set_field(&mut a, "bank", 1, 1.0, &outs);
        let m = a.midi.clone().unwrap();
        assert_eq!((m.device.as_str(), m.number, m.msb), ("MIDI OUT", 11, Some(0)));
        set_field(&mut a, "bank", -1, 1.0, &outs);
        assert_eq!(a.midi.as_ref().unwrap().msb, None, "below 0 the bank goes");
        // The bank's LSB (CC 32) is set the same way (review 13 Dec).
        set_field(&mut a, "bank_lsb", 3, 1.0, &outs);
        assert_eq!(a.midi.as_ref().unwrap().lsb, Some(2));
        set_field(&mut a, "bank_lsb", -5, 1.0, &outs);
        assert_eq!(a.midi.as_ref().unwrap().lsb, None);
        set_field(&mut a, "kind", 2, 1.0, &outs);
        assert_eq!(a.mode, PadMode::Hold, "a note sounds while held");
        set_field(&mut a, "kind", -1, 1.0, &outs);
        set_field(&mut a, "cc_mode", 1, 1.0, &outs);
        assert_eq!(a.mode, PadMode::Toggle, "a CC pad with a second value");
    }
}
