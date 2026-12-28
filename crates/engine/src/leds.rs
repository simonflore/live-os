// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The surface lights, and what was last sent to each, so nothing is written twice.
//!
//! The brain names a light by what it is (a `Button`, a pad's colour index); the model's surface
//! map (`common::device::SurfaceMap`) says what bytes light it. Seen 2026-12-07 on the Key 37
//! G2: a button LED is CC n on channel 1, n the button's note, 3 lit, 1 dim and 0 off (MAIN
//! takes 1-4 for colours); pad colours and SOUNDS are SysEx on Public, 0..=15 for the pads and
//! 16 for SOUNDS. Reported 2026-12-21 on a Live III: four colours to a pad, pads that go dark by
//! themselves when let go (`repaint`), and button lamps that rest lit (`SurfaceMap::backlight`).

pub use common::device::Port;
use common::device::{Button, SurfaceMap};

/// One light to set.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Led {
    /// A button's light: 0 off, 1 dim, 3 lit (and MAIN's colours 1-4), as on the Key 37 G2.
    Button { button: Button, value: u8 },
    /// Colour index `index` (the pads from 0, then coloured buttons), r g b 0..=127.
    Pad { index: u8, rgb: [u8; 3] },
}

/// Colour indices kept: more than any model has.
const PADS: usize = 64;

/// The last state sent to every light; `None` until first set, so the first set is always sent.
pub struct Leds {
    map: &'static SurfaceMap,
    buttons: [Option<u8>; 128],
    pads: [Option<[u8; 3]>; PADS],
}

impl Leds {
    pub fn new(map: &'static SurfaceMap) -> Leds {
        Leds { map, buttons: [None; 128], pads: [None; PADS] }
    }

    /// Appends the bytes for `led` to `out` and says which port they go to, or returns None if
    /// the light already shows that (or doesn't exist on this model). Values above 127 are clamped.
    pub fn update(&mut self, led: Led, out: &mut Vec<u8>) -> Option<Port> {
        match led {
            Led::Button { button, value } => {
                let note = self.map.note(button)?.min(127);
                let value = value.min(127);
                if self.buttons[note as usize] == Some(value) {
                    return None;
                }
                self.buttons[note as usize] = Some(value);
                if self.map.not_lamps.is_some_and(|(a, b)| (a..=b).contains(&note)) {
                    return None;
                }
                let shown = match self.map.backlight.iter().find(|(cc, _)| *cc == note) {
                    Some(&(_, rest)) => over_rest(rest, value),
                    None => value,
                };
                out.extend_from_slice(&[0xB0 | (self.map.buttons_channel & 0x0F), note, shown]);
                Some(self.map.button_led_port)
            }
            Led::Pad { index, rgb } => {
                if index >= self.map.pad_leds {
                    return None;
                }
                let slot = self.pads.get_mut(index as usize)?;
                let rgb = rgb.map(|c| c.min(127));
                if *slot == Some(rgb) {
                    return None;
                }
                *slot = Some(rgb);
                self.pad_bytes(index, rgb, out);
                Some(self.map.pad_led_port)
            }
        }
    }

    fn pad_bytes(&self, index: u8, rgb: [u8; 3], out: &mut Vec<u8>) {
        let n = self.map.lights_per_pad;
        for light in 0..n {
            out.extend_from_slice(self.map.pad_led_prefix);
            out.extend_from_slice(&[index * n + light, rgb[0], rgb[1], rgb[2], 0xF7]);
        }
    }

    /// The lamps that rest lit, for a surface just started: nothing here would light those no one
    /// sets. Empty on a model without any.
    pub fn at_rest(&self, out: &mut Vec<u8>) -> Port {
        for &(cc, rest) in self.map.backlight {
            out.extend_from_slice(&[0xB0 | (self.map.buttons_channel & 0x0F), cc, rest]);
        }
        self.map.button_led_port
    }

    /// Every pad colour sent so far, again, where the surface puts pads out by itself; None on a
    /// model that keeps them.
    pub fn repaint(&self, out: &mut Vec<u8>) -> Option<Port> {
        if !self.map.repaint_pads {
            return None;
        }
        for (i, rgb) in self.pads.iter().enumerate() {
            if let Some(rgb) = rgb {
                self.pad_bytes(i as u8, *rgb, out);
            }
        }
        Some(self.map.pad_led_port)
    }
}

/// What a lamp that rests at `rest` shows for `value` (0 off, 1 dim, 3 lit): at rest unless lit,
/// then a step brighter. Reported 2026-12-21: 1 and 4 are the usual resting values, 3 and 5 the
/// brighter ones.
fn over_rest(rest: u8, value: u8) -> u8 {
    match (value, rest) {
        (0..=2, _) => rest,
        (_, 1) => 3,
        (_, 4) => 5,
        _ => rest,
    }
}

/// PAD `pad` (1..=16) lit white at the hit's velocity, or off for velocity 0. Ours: pad n is
/// colour index n-1 until the unit shows otherwise.
pub fn pad_hit(pad: u8, velocity: u8) -> Led {
    Led::Pad { index: pad.saturating_sub(1), rgb: [velocity.min(127); 3] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::device::models::key37_g2;

    fn key37() -> Leds {
        Leds::new(&key37_g2::SURFACE)
    }

    fn up(l: &mut Leds, led: Led) -> Option<(Port, Vec<u8>)> {
        let mut out = Vec::new();
        l.update(led, &mut out).map(|p| (p, out))
    }

    #[test]
    fn button_led_bytes_and_dedup() {
        let mut l = key37();
        assert_eq!(up(&mut l, Led::Button { button: Button::Main, value: 3 }), Some((Port::Private, vec![0xB0, 0x34, 0x03])));
        assert_eq!(up(&mut l, Led::Button { button: Button::Main, value: 3 }), None);
        assert_eq!(up(&mut l, Led::Button { button: Button::Main, value: 0 }), Some((Port::Private, vec![0xB0, 0x34, 0x00])));
        assert_eq!(up(&mut l, Led::Button { button: Button::Main, value: 200 }), Some((Port::Private, vec![0xB0, 0x34, 0x7F])));
        assert_eq!(up(&mut l, Led::Button { button: Button::OctDown, value: 0 }), Some((Port::Private, vec![0xB0, 0x07, 0x00])), "first set of an LED is sent even when off");
    }

    #[test]
    fn pad_colour_bytes() {
        let mut l = key37();
        let led = Led::Pad { index: 16, rgb: [0, 127, 127] };
        let want = vec![0xF0, 0x47, 0x7F, 0x01, 0x65, 0x00, 0x04, 0x10, 0x00, 0x7F, 0x7F, 0xF7];
        assert_eq!(up(&mut l, led), Some((Port::Public, want)));
        assert_eq!(up(&mut l, led), None);
        assert_eq!(up(&mut l, Led::Pad { index: 17, rgb: [1, 1, 1] }), None, "no such pad");
        let clamped = up(&mut l, Led::Pad { index: 0, rgb: [255, 0, 0] }).unwrap().1;
        assert_eq!(clamped[8], 0x7F);
    }

    fn live3() -> Leds {
        Leds::new(common::device::models::live3::PROFILE.surface)
    }

    #[test]
    fn a_live_iii_pad_has_four_lights() {
        let mut l = live3();
        let (port, bytes) = up(&mut l, Led::Pad { index: 1, rgb: [127, 0, 0] }).unwrap();
        assert_eq!(port, Port::Public);
        assert_eq!(bytes.chunks(12).map(|m| m[7]).collect::<Vec<_>>(), [4, 5, 6, 7]);
        assert_eq!(up(&mut l, Led::Pad { index: 16, rgb: [1; 3] }), None, "no SOUNDS colour there");
    }

    #[test]
    fn only_a_live_iii_gets_its_pads_again() {
        let mut l = live3();
        let (_, first) = up(&mut l, Led::Pad { index: 3, rgb: [0, 9, 0] }).unwrap();
        let mut again = Vec::new();
        assert_eq!(l.repaint(&mut again), Some(Port::Public));
        assert_eq!(again, first);
        let mut k = key37();
        up(&mut k, Led::Pad { index: 3, rgb: [0, 9, 0] }).unwrap();
        again.clear();
        assert_eq!(k.repaint(&mut again), None);
        k.at_rest(&mut again);
        assert!(again.is_empty(), "the Key 37 is sent nothing new");
    }

    #[test]
    fn live_iii_lamps_rest_lit_and_leave_the_strip_alone() {
        let mut l = live3();
        let mut rest = Vec::new();
        assert_eq!(l.at_rest(&mut rest), Port::Both);
        assert!(rest.chunks(3).any(|m| m == [0xB0, 55, 1]) && rest.chunks(3).all(|m| !(0x39..=0x51).contains(&m[1])));
        let mut shown = |button, value| up(&mut l, Led::Button { button, value }).map(|(_, b)| b[2]);
        assert_eq!(shown(Button::Minus, 3), Some(3));
        assert_eq!(shown(Button::Minus, 0), Some(1), "off is its resting value");
        assert_eq!(shown(Button::Mixer, 3), Some(5));
        assert_eq!(shown(Button::Undo, 3), None, "CC 67 is a lamp of the touch strip");
    }

    #[test]
    fn a_button_the_model_lacks_lights_nothing() {
        static B: [(Button, u8); 1] = [(Button::Shift, 20)];
        static S: SurfaceMap = SurfaceMap { buttons: &B, buttons_channel: 2, button_led_port: Port::Public, ..key37_g2::SURFACE };
        let mut l = Leds::new(&S);
        assert_eq!(up(&mut l, Led::Button { button: Button::Main, value: 3 }), None);
        assert_eq!(up(&mut l, Led::Button { button: Button::Shift, value: 3 }), Some((Port::Public, vec![0xB2, 20, 3])));
    }

    #[test]
    fn pad_hit_maps_pad_n_to_index_n_minus_1() {
        assert_eq!(pad_hit(1, 127), Led::Pad { index: 0, rgb: [127; 3] });
        assert_eq!(pad_hit(16, 0), Led::Pad { index: 15, rgb: [0; 3] });
    }
}
