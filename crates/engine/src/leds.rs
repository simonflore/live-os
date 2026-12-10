// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The surface lights, and what was last sent to each, so nothing is written twice.
//!
//! Seen 2026-12-07: a button LED is CC n on channel 1, n the button's note, 3 lit and 0 off
//! (MAIN takes 1-4 for colours); either port accepts it. Pad colours and SOUNDS are
//! `F0 47 7F 01 65 00 04 i r g b F7` on Public, i 0..=15 for the pads and 16 for SOUNDS.

/// One light to set.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Led {
    Button { note: u8, value: u8 },
    Pad { index: u8, rgb: [u8; 3] },
}

/// Which surface output a write goes to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Port {
    Public,
    Private,
}

/// Pad colour indices: 16 pads and SOUNDS.
const PADS: usize = 17;

/// The last state sent to every light; `None` until first set, so the first set is always sent.
pub struct Leds {
    buttons: [Option<u8>; 128],
    pads: [Option<[u8; 3]>; PADS],
}

impl Leds {
    pub fn new() -> Leds {
        Leds { buttons: [None; 128], pads: [None; PADS] }
    }

    /// Appends the bytes for `led` to `out` and says which port they go to, or returns None if
    /// the light already shows that (or doesn't exist). Values above 127 are clamped.
    pub fn update(&mut self, led: Led, out: &mut Vec<u8>) -> Option<Port> {
        match led {
            Led::Button { note, value } => {
                let (note, value) = (note.min(127), value.min(127));
                if self.buttons[note as usize] == Some(value) {
                    return None;
                }
                self.buttons[note as usize] = Some(value);
                out.extend_from_slice(&[0xB0, note, value]);
                Some(Port::Private)
            }
            Led::Pad { index, rgb } => {
                let slot = self.pads.get_mut(index as usize)?;
                let rgb = rgb.map(|c| c.min(127));
                if *slot == Some(rgb) {
                    return None;
                }
                *slot = Some(rgb);
                out.extend_from_slice(&[0xF0, 0x47, 0x7F, 0x01, 0x65, 0x00, 0x04, index, rgb[0], rgb[1], rgb[2], 0xF7]);
                Some(Port::Public)
            }
        }
    }
}

impl Default for Leds {
    fn default() -> Self {
        Self::new()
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

    fn up(l: &mut Leds, led: Led) -> Option<(Port, Vec<u8>)> {
        let mut out = Vec::new();
        l.update(led, &mut out).map(|p| (p, out))
    }

    #[test]
    fn button_led_bytes_and_dedup() {
        let mut l = Leds::new();
        assert_eq!(up(&mut l, Led::Button { note: 52, value: 3 }), Some((Port::Private, vec![0xB0, 0x34, 0x03])));
        assert_eq!(up(&mut l, Led::Button { note: 52, value: 3 }), None);
        assert_eq!(up(&mut l, Led::Button { note: 52, value: 0 }), Some((Port::Private, vec![0xB0, 0x34, 0x00])));
        assert_eq!(up(&mut l, Led::Button { note: 52, value: 200 }), Some((Port::Private, vec![0xB0, 0x34, 0x7F])));
        assert_eq!(up(&mut l, Led::Button { note: 7, value: 0 }), Some((Port::Private, vec![0xB0, 0x07, 0x00])), "first set of an LED is sent even when off");
    }

    #[test]
    fn pad_colour_bytes() {
        let mut l = Leds::new();
        let led = Led::Pad { index: 16, rgb: [0, 127, 127] };
        let want = vec![0xF0, 0x47, 0x7F, 0x01, 0x65, 0x00, 0x04, 0x10, 0x00, 0x7F, 0x7F, 0xF7];
        assert_eq!(up(&mut l, led), Some((Port::Public, want)));
        assert_eq!(up(&mut l, led), None);
        assert_eq!(up(&mut l, Led::Pad { index: 17, rgb: [1, 1, 1] }), None, "no such pad");
        let clamped = up(&mut l, Led::Pad { index: 0, rgb: [255, 0, 0] }).unwrap().1;
        assert_eq!(clamped[8], 0x7F);
    }

    #[test]
    fn pad_hit_maps_pad_n_to_index_n_minus_1() {
        assert_eq!(pad_hit(1, 127), Led::Pad { index: 0, rgb: [127; 3] });
        assert_eq!(pad_hit(16, 0), Led::Pad { index: 15, rgb: [0; 3] });
    }
}
