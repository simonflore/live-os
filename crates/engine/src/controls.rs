// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The surface, decoded by the model's control map (`common::device::SurfaceMap`; the Key 37
//! G2's, Seen on 2026-12-07, is in `common/src/device/models/key37_g2.rs`). The surface sends
//! all of it on one port, which one changes between boots, so `decode` doesn't care which port
//! the bytes came from.

use crate::midi::{Msg, Parsed};
pub use common::device::Button;
use common::device::SurfaceMap;

/// The channel `Event::Keys` carries, whatever channel the model's keybed sends on: the keybed's
/// own (Seen on the Key 37: 16). Code behind the decoder plays it as the MPC's keys.
pub const KEYS_CHANNEL: u8 = 0x0F;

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

/// What a message from either surface port means on a surface with map `map`, or None for what
/// this OS doesn't use (the transport CCs on Public, which repeat the notes on Private, and
/// unknown messages).
pub fn decode(map: &SurfaceMap, m: Parsed) -> Option<Event> {
    let Msg([status, d1, d2]) = match m {
        Parsed::Volume(v) => return Some(Event::Volume(v)),
        Parsed::Channel(m) => m,
    };
    let channel = status & 0x0F;
    let kind = status & 0xF0;
    if Some(channel) == map.keybed_channel {
        let keys = matches!(kind, 0x80 | 0x90 | 0xA0 | 0xB0 | 0xD0 | 0xE0);
        return keys.then_some(Event::Keys([kind | KEYS_CHANNEL, d1, d2]));
    }
    if channel == map.pads_channel {
        let pad = map.pad(d1)?;
        return match kind {
            0x90 => Some(Event::Pad { pad, velocity: d2 }),
            0x80 => Some(Event::Pad { pad, velocity: 0 }),
            0xA0 => Some(Event::PadPressure { pad, value: d2 }),
            _ => None,
        };
    }
    if channel != map.buttons_channel {
        return None;
    }
    let knobs = map.qlink_cc..map.qlink_cc.saturating_add(map.qlinks);
    match kind {
        0x80 | 0x90 => {
            let down = kind == 0x90 && d2 > 0;
            if let Some(t) = map.qlink_touch.filter(|t| (*t..t.saturating_add(map.qlinks)).contains(&d1)) {
                return Some(Event::KnobTouch { knob: d1 - t + 1, down });
            }
            map.button(d1).map(|button| Event::Button { button, down })
        }
        0xB0 if knobs.contains(&d1) => Some(Event::Knob { knob: d1 - map.qlink_cc + 1, delta: relative(d2) }),
        0xB0 if d1 == map.wheel_cc => Some(Event::Wheel(relative(d2))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use common::device::models::{key37_g2, one_g2};

    fn d(b: [u8; 3]) -> Option<Event> {
        decode(&key37_g2::SURFACE, Parsed::Channel(Msg(b)))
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
            assert_eq!(key37_g2::SURFACE.note(b), Some(n), "{b:?}");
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
        assert_eq!(d([0x90, 54, 127]), Some(Event::Button { button: Button::Plus, down: true }));
    }

    #[test]
    fn volume_passes_through() {
        assert_eq!(decode(&key37_g2::SURFACE, Parsed::Volume(90)), Some(Event::Volume(90)));
    }

    #[test]
    fn a_map_without_keys_ignores_channel_16() {
        let s = one_g2::PROFILE.surface;
        assert_eq!(decode(s, Parsed::Channel(Msg([0x9F, 60, 100]))), None);
        assert_eq!(decode(s, Parsed::Channel(Msg([0x99, 37, 100]))), Some(Event::Pad { pad: 1, velocity: 100 }));
    }

    #[test]
    fn keys_come_out_on_the_keys_channel_whatever_the_wire_says() {
        static S: SurfaceMap = SurfaceMap { keybed_channel: Some(1), ..key37_g2::SURFACE };
        assert_eq!(decode(&S, Parsed::Channel(Msg([0x91, 60, 100]))), Some(Event::Keys([0x9F, 60, 100])));
        assert_eq!(decode(&S, Parsed::Channel(Msg([0x9F, 60, 100]))), None);
    }

    #[test]
    fn another_map_moves_every_control() {
        static B: [(Button, u8); 1] = [(Button::Shift, 20)];
        static S: SurfaceMap = SurfaceMap {
            buttons_channel: 2, buttons: &B, pads_channel: 3, pad_notes: &[60, 61], keybed_channel: None,
            qlink_cc: 70, qlinks: 16, qlink_touch: None, wheel_cc: 10, ..key37_g2::SURFACE
        };
        let e = |b: [u8; 3]| decode(&S, Parsed::Channel(Msg(b)));
        assert_eq!(e([0x92, 20, 1]), Some(Event::Button { button: Button::Shift, down: true }));
        assert_eq!(e([0x90, 49, 1]), None, "the Key 37's SHIFT is not this one's");
        assert_eq!(e([0x93, 61, 9]), Some(Event::Pad { pad: 2, velocity: 9 }));
        assert_eq!(e([0xB2, 85, 2]), Some(Event::Knob { knob: 16, delta: 2 }));
        assert_eq!(e([0xB2, 10, 127]), Some(Event::Wheel(-1)));
        assert_eq!(e([0x92, 84, 127]), None, "no touch notes");
    }
}
