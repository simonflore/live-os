// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A sound's own panel: its plugin's MPC skin (`rig::skin`) drawn with the values the engine sends.
//! `draws` turns one skin page into plain shapes (images with a clip, filled boxes, text) and
//! `zones` into the places a touch turns a parameter, so the Slint side only draws boxes.

use rig::proto::PanelParam;
use rig::skin::{self, Look, Tab, Text, Touch};

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// An image file of the skin, its clip (x, y, w, h in the image's pixels; w 0: the whole image).
    Image { file: String, clip: [u32; 4] },
    Fill { colour: u32, border: u32 },
    /// A filled circle, for a knob without images.
    Dial { colour: u32, border: u32 },
    Text { text: String, size: f32, colour: u32, align: i8, bold: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draw {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub shape: Shape,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub param: i32,
    /// 0 drag, 1 toggle, 2 choose `target`.
    pub mode: i32,
    pub value: f32,
    pub target: f32,
}

fn value_of(params: &[PanelParam], p: Option<i32>) -> Option<&PanelParam> {
    p.and_then(|p| params.iter().find(|q| q.index == p))
}

/// The shapes of a page at these values. `size(file)` gives an image's pixel size (for film strips
/// and buttons); unknown sizes draw the whole image.
pub fn draws(tab: &Tab, params: &[PanelParam], size: impl Fn(&str) -> Option<(u32, u32)>) -> Vec<Draw> {
    let v = |p: i32| value_of(params, Some(p)).map_or(0.0, |q| q.value);
    let mut out = Vec::new();
    for it in &tab.items {
        if !skin::shown(it.when, v) {
            continue;
        }
        let val = value_of(params, it.param).map_or(0.0, |q| q.value);
        let at = |shape: Shape| Draw { x: it.x, y: it.y, w: it.w, h: it.h, shape };
        match &it.look {
            Look::Fill { colour } => out.push(at(Shape::Fill { colour: *colour, border: 0 })),
            Look::Picture { file } => out.push(at(Shape::Image { file: file.clone(), clip: [0; 4] })),
            Look::Strip { file, frames, invert } => {
                let clip = match size(file) {
                    Some((w, h)) if *frames > 1 => {
                        let fh = h / frames;
                        [0, skin::frame(val, *frames, *invert) * fh, w, fh]
                    }
                    _ => [0; 4],
                };
                out.push(at(Shape::Image { file: file.clone(), clip }));
            }
            Look::Bar { bg, fg, outline, invert } => {
                let fill = if *invert { 1.0 - val } else { val }.clamp(0.0, 1.0);
                out.push(at(Shape::Fill { colour: *bg, border: *outline }));
                let h = it.h * fill;
                out.push(Draw { x: it.x + 1.0, y: it.y + it.h - h, w: (it.w - 2.0).max(0.0), h, shape: Shape::Fill { colour: *fg, border: 0 } });
            }
            Look::Dial => {
                let d = it.w.min(it.h);
                out.push(Draw { x: it.x + (it.w - d) / 2.0, y: it.y + (it.h - d) / 2.0, w: d, h: d, shape: Shape::Dial { colour: 0xff2a2b30, border: 0xff55575e } });
                let text = format!("{:.0}", val * 100.0);
                out.push(at(Shape::Text { text, size: (d / 3.5).max(10.0), colour: 0xffff6a1a, align: 0, bold: true }));
            }
            Look::Label { text, size, colour, align, bold, upper } => {
                let q = value_of(params, it.param);
                let t = match text {
                    Text::Fixed(t) => t.clone(),
                    Text::Name => q.map(|q| q.name.clone()).unwrap_or_default(),
                    Text::Value => q.map(|q| q.display.clone()).unwrap_or_default(),
                };
                let t = if *upper { t.to_uppercase() } else { t };
                out.push(at(Shape::Text { text: t, size: *size, colour: *colour, align: *align, bold: *bold }));
            }
            Look::Button { on, off, id, n } => {
                let lit = if *n >= 2 { skin::option(val, *n) == *id } else { val >= 0.5 };
                let file = if lit { on } else { off };
                if file.is_empty() {
                    continue;
                }
                // At its own size, centred in the button (the MPC does not scale it).
                let (w, h) = size(file).map_or((it.w, it.h), |(w, h)| (w as f32, h as f32));
                out.push(Draw { x: it.x + (it.w - w) / 2.0, y: it.y + (it.h - h) / 2.0, w, h, shape: Shape::Image { file: file.clone(), clip: [0; 4] } });
            }
        }
    }
    out
}

/// The places a touch turns a parameter, top-most last.
pub fn zones(tab: &Tab, params: &[PanelParam]) -> Vec<Spot> {
    let v = |p: i32| value_of(params, Some(p)).map_or(0.0, |q| q.value);
    tab.zones
        .iter()
        .filter(|z| skin::shown(z.when, v))
        .map(|z| {
            let (mode, target) = match z.touch {
                Touch::Drag => (0, 0.0),
                Touch::DragDown => (3, 0.0),
                Touch::Toggle => (1, 0.0),
                Touch::Choose { id, n } => (2, id as f32 / (n.max(2) - 1) as f32),
            };
            Spot { x: z.x, y: z.y, w: z.w, h: z.h, param: z.param, mode, value: v(z.param), target }
        })
        .collect()
}

/// A drag of `dy` pixels (up is positive) from `start`: the whole range takes 300 pixels.
pub fn dragged(start: f32, dy: f32) -> f32 {
    (start + dy / 300.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::skin::{Item, Zone};

    fn p(index: i32, value: f32, display: &str) -> PanelParam {
        PanelParam { index, name: format!("P{index}"), value, display: display.into() }
    }

    fn item(look: Look, param: Option<i32>) -> Item {
        Item { x: 10.0, y: 20.0, w: 100.0, h: 50.0, look, param, when: None }
    }

    #[test]
    fn a_page_draws_frames_bars_labels_and_buttons_at_their_values() {
        let tab = Tab {
            items: vec![
                item(Look::Strip { file: "ring.png".into(), frames: 61, invert: false }, Some(1)),
                item(Look::Bar { bg: 1, fg: 2, outline: 3, invert: false }, Some(2)),
                item(Look::Label { text: Text::Value, size: 18.0, colour: 0xffffffff, align: 0, bold: false, upper: true }, Some(1)),
                item(Look::Button { on: "on.png".into(), off: "off.png".into(), id: 1, n: 3 }, Some(3)),
                Item { when: Some((3, 2, 3)), ..item(Look::Fill { colour: 9 }, None) },
            ],
            ..Default::default()
        };
        let params = [p(1, 0.5, "half"), p(2, 0.25, ""), p(3, 0.5, "")];
        let size = |f: &str| match f {
            "ring.png" => Some((80, 80 * 61)),
            "on.png" => Some((40, 20)),
            _ => None,
        };
        let d = draws(&tab, &params, size);
        assert_eq!(d[0].shape, Shape::Image { file: "ring.png".into(), clip: [0, 30 * 80, 80, 80] }, "frame 30 of 61");
        assert_eq!(d[1].shape, Shape::Fill { colour: 1, border: 3 });
        assert_eq!((d[2].y, d[2].h), (20.0 + 50.0 - 12.5, 12.5), "a quarter filled from the bottom");
        assert!(matches!(&d[3].shape, Shape::Text { text, .. } if text == "HALF"));
        assert_eq!((d[4].x, d[4].y, d[4].w), (10.0 + 30.0, 20.0 + 15.0, 40.0), "the lit button at its own size, centred");
        assert_eq!(d.len(), 5, "the fill shows only at option 2");
    }

    #[test]
    fn touches_drag_toggle_or_pick_an_option() {
        let tab = Tab {
            zones: vec![
                Zone { x: 0.0, y: 0.0, w: 10.0, h: 10.0, param: 1, touch: Touch::Drag, when: None },
                Zone { x: 0.0, y: 0.0, w: 10.0, h: 10.0, param: 2, touch: Touch::Toggle, when: None },
                Zone { x: 0.0, y: 0.0, w: 10.0, h: 10.0, param: 3, touch: Touch::Choose { id: 2, n: 5 }, when: None },
                Zone { x: 0.0, y: 0.0, w: 10.0, h: 10.0, param: 4, touch: Touch::Drag, when: Some((3, 0, 5)) },
            ],
            ..Default::default()
        };
        let z = zones(&tab, &[p(1, 0.3, ""), p(3, 0.5, "")]);
        assert_eq!(z.iter().map(|z| (z.param, z.mode)).collect::<Vec<_>>(), [(1, 0), (2, 1), (3, 2)]);
        assert_eq!(z[0].value, 0.3);
        assert_eq!(z[2].target, 0.5);
        assert_eq!(dragged(0.5, 150.0), 1.0);
        assert_eq!(dragged(0.5, -30.0), 0.4);
    }
}
