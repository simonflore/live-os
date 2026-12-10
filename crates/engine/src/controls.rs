// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The surface, decoded by the control map Seen on 2026-12-07 (docs/HARDWARE.md, "Control map").
//! Buttons are notes on channel 1, their LEDs CC with the same number. The keybed, mod and bend
//! are on channel 16, the pads notes on channel 10. Q-Links (CC 16-19) and the data wheel
//! (CC 100) are relative. The surface sends all of it on one port, which one changes between
//! boots, so `decode` doesn't care which port the bytes came from.

use crate::midi::{Msg, Parsed};

/// The surface buttons, by the panel's labels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Button {
    OctDown, OctUp, Automation, Copy, FullLevel, Levels16, Erase, NoteRepeat,
    BankA, BankB, BankC, BankD, Sounds, Menu, Main, TrackEdit, GridEdit, Mixer, QLink, Undo,
    Arp, Latch, WheelPush, Minus, Plus, Browser, TapTempo, TcOnOff, Shift, SampleEdit, Arrange,
    TrackMute, NextSeq, KeyRanges, Rec, Overdub, Stop, Play, PlayStart,
}

const BUTTONS: [(Button, u8); 39] = [
    (Button::OctDown, 7), (Button::OctUp, 10), (Button::Automation, 43), (Button::Copy, 122),
    (Button::FullLevel, 39), (Button::Levels16, 40), (Button::Erase, 9), (Button::NoteRepeat, 11),
    (Button::BankA, 35), (Button::BankB, 36), (Button::BankC, 37), (Button::BankD, 38),
    (Button::Sounds, 121), (Button::Menu, 123), (Button::Main, 52), (Button::TrackEdit, 2),
    (Button::GridEdit, 117), (Button::Mixer, 116), (Button::QLink, 0), (Button::Undo, 67),
    (Button::Arp, 75), (Button::Latch, 12), (Button::WheelPush, 111), (Button::Minus, 55),
    (Button::Plus, 54), (Button::Browser, 50), (Button::TapTempo, 42), (Button::TcOnOff, 6),
    (Button::Shift, 49), (Button::SampleEdit, 118), (Button::Arrange, 119), (Button::TrackMute, 112),
    (Button::NextSeq, 120), (Button::KeyRanges, 53), (Button::Rec, 73), (Button::Overdub, 80),
    (Button::Stop, 81), (Button::Play, 82), (Button::PlayStart, 83),
];

/// Pad notes on channel 10, PAD 1 to PAD 16.
const PAD_NOTES: [u8; 16] = [37, 36, 42, 82, 40, 38, 46, 44, 48, 47, 45, 43, 49, 55, 51, 53];
const KNOB_CC: u8 = 16; // Q-Links: CC 16..=19
const KNOB_TOUCH: u8 = 84; // touch: notes 84..=87
const WHEEL_CC: u8 = 100;

impl Button {
    /// The button's note on channel 1, which is also its LED's CC number.
    pub fn note(self) -> u8 {
        BUTTONS.iter().find(|(b, _)| *b == self).map(|&(_, n)| n).expect("every button is mapped")
    }

    pub fn from_note(n: u8) -> Option<Button> {
        BUTTONS.iter().find(|&&(_, note)| note == n).map(|&(b, _)| b)
    }
}

/// One thing that happened on the surface.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Channel 16: keybed notes, bend, controllers (mod, pedals), channel and poly aftertouch.
    Keys([u8; 3]),
    /// Pad 1..=16; velocity 0 is the release.
    Pad { pad: u8, velocity: u8 },
    PadPressure { pad: u8, value: u8 },
    Button { button: Button, down: bool },
    /// Q-Link 1..=4, positive clockwise.
    Knob { knob: u8, delta: i8 },
    KnobTouch { knob: u8, down: bool },
    /// The data wheel, positive clockwise.
    Wheel(i8),
    /// MAIN VOLUME, 0..=127.
    Volume(u8),
}

/// 1..=63 is +n, 65..=127 is n-128 (two's complement in 7 bits).
fn relative(v: u8) -> i8 {
    if v < 64 { v as i8 } else { (v as i16 - 128) as i8 }
}

/// What a message from either surface port means, or None for what this OS doesn't use (the
/// transport CCs on Public, which repeat the notes on Private, and unknown messages).
pub fn decode(m: Parsed) -> Option<Event> {
    let Msg([status, d1, d2]) = match m {
        Parsed::Volume(v) => return Some(Event::Volume(v)),
        Parsed::Channel(m) => m,
    };
    let channel = status & 0x0F;
    let kind = status & 0xF0;
    match channel {
        15 => matches!(kind, 0x80 | 0x90 | 0xA0 | 0xB0 | 0xD0 | 0xE0).then_some(Event::Keys([status, d1, d2])),
        9 => {
            let pad = PAD_NOTES.iter().position(|&n| n == d1)? as u8 + 1;
            match kind {
                0x90 => Some(Event::Pad { pad, velocity: d2 }),
                0x80 => Some(Event::Pad { pad, velocity: 0 }),
                0xA0 => Some(Event::PadPressure { pad, value: d2 }),
                _ => None,
            }
        }
        0 => match kind {
            0x80 | 0x90 => {
                let down = kind == 0x90 && d2 > 0;
                if (KNOB_TOUCH..KNOB_TOUCH + 4).contains(&d1) {
                    return Some(Event::KnobTouch { knob: d1 - KNOB_TOUCH + 1, down });
                }
                Button::from_note(d1).map(|button| Event::Button { button, down })
            }
            0xB0 if (KNOB_CC..KNOB_CC + 4).contains(&d1) => {
                Some(Event::Knob { knob: d1 - KNOB_CC + 1, delta: relative(d2) })
            }
            0xB0 if d1 == WHEEL_CC => Some(Event::Wheel(relative(d2))),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(b: [u8; 3]) -> Option<Event> {
        decode(Parsed::Channel(Msg(b)))
    }

    const MAP: [(Button, u8); 39] = [
        (Button::OctDown, 7), (Button::OctUp, 10), (Button::Automation, 43), (Button::Copy, 122),
        (Button::FullLevel, 39), (Button::Levels16, 40), (Button::Erase, 9), (Button::NoteRepeat, 11),
        (Button::BankA, 35), (Button::BankB, 36), (Button::BankC, 37), (Button::BankD, 38),
        (Button::Sounds, 121), (Button::Menu, 123), (Button::Main, 52), (Button::TrackEdit, 2),
        (Button::GridEdit, 117), (Button::Mixer, 116), (Button::QLink, 0), (Button::Undo, 67),
        (Button::Arp, 75), (Button::Latch, 12), (Button::WheelPush, 111), (Button::Minus, 55),
        (Button::Plus, 54), (Button::Browser, 50), (Button::TapTempo, 42), (Button::TcOnOff, 6),
        (Button::Shift, 49), (Button::SampleEdit, 118), (Button::Arrange, 119), (Button::TrackMute, 112),
        (Button::NextSeq, 120), (Button::KeyRanges, 53), (Button::Rec, 73), (Button::Overdub, 80),
        (Button::Stop, 81), (Button::Play, 82), (Button::PlayStart, 83),
    ];

    #[test]
    fn every_mapped_button_decodes() {
        for (b, n) in MAP {
            assert_eq!(b.note(), n, "{b:?}");
            assert_eq!(d([0x90, n, 127]), Some(Event::Button { button: b, down: true }), "{b:?}");
            assert_eq!(d([0x90, n, 0]), Some(Event::Button { button: b, down: false }), "{b:?}");
            assert_eq!(d([0x80, n, 0]), Some(Event::Button { button: b, down: false }), "{b:?}");
        }
    }

    #[test]
    fn transport_ccs_on_public_are_ignored() {
        for cc in [119, 114, 117, 118, 113] {
            assert_eq!(d([0xB0, cc, 127]), None, "CC {cc}");
        }
    }

    #[test]
    fn pads_decode_by_the_mpc_drum_map() {
        let notes = [37, 36, 42, 82, 40, 38, 46, 44, 48, 47, 45, 43, 49, 55, 51, 53];
        for (i, n) in notes.into_iter().enumerate() {
            assert_eq!(d([0x99, n, 100]), Some(Event::Pad { pad: i as u8 + 1, velocity: 100 }), "note {n}");
        }
        assert_eq!(d([0x99, 42, 90]), Some(Event::Pad { pad: 3, velocity: 90 }));
        assert_eq!(d([0x89, 42, 0]), Some(Event::Pad { pad: 3, velocity: 0 }));
        assert_eq!(d([0xA9, 42, 30]), Some(Event::PadPressure { pad: 3, value: 30 }));
    }

    #[test]
    fn knobs_touch_and_wheel_are_relative() {
        assert_eq!(d([0xB0, 16, 1]), Some(Event::Knob { knob: 1, delta: 1 }));
        assert_eq!(d([0xB0, 19, 127]), Some(Event::Knob { knob: 4, delta: -1 }));
        assert_eq!(d([0xB0, 17, 5]), Some(Event::Knob { knob: 2, delta: 5 }));
        assert_eq!(d([0xB0, 18, 120]), Some(Event::Knob { knob: 3, delta: -8 }));
        assert_eq!(d([0x90, 85, 127]), Some(Event::KnobTouch { knob: 2, down: true }));
        assert_eq!(d([0x80, 87, 0]), Some(Event::KnobTouch { knob: 4, down: false }));
        assert_eq!(d([0xB0, 100, 127]), Some(Event::Wheel(-1)));
        assert_eq!(d([0xB0, 100, 1]), Some(Event::Wheel(1)));
    }

    #[test]
    fn keybed_goes_to_keys() {
        for m in [[0x9F, 60, 100], [0x8F, 60, 0], [0xEF, 0, 64], [0xBF, 1, 90], [0xDF, 50, 0], [0xBF, 64, 127]] {
            assert_eq!(d(m), Some(Event::Keys(m)), "{m:02X?}");
        }
        assert_eq!(d([0x90, 60, 100]), None, "an unknown note on channel 1");
        assert_eq!(d([0xCF, 3, 0]), None, "program change");
    }

    #[test]
    fn both_ports_decode_the_same() {
        // `decode` takes no port: bytes read from Private or Public decode alike.
        assert_eq!(decode(Parsed::Channel(Msg([0x90, 54, 127]))), Some(Event::Button { button: Button::Plus, down: true }));
    }

    #[test]
    fn volume_passes_through() {
        assert_eq!(decode(Parsed::Volume(90)), Some(Event::Volume(90)));
    }
}
