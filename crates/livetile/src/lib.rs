// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The "Live OS" page inside the stock MPC app (a modeslot live page).
//!
//! Two buttons: **Start Live OS** (stops the MPC app and starts ours) and **Start at power-on**
//! (a flag file that the tile's start script reads once per boot). Frames are drawn from an SVG
//! at the size the page host reports; touches arrive as datagrams (`enter`, `size W H`,
//! `down/drag/up X Y`, `leave`), in page pixels.

use resvg::{tiny_skia, usvg};

/// The layout's own size; frames are scaled from it to the page's size.
pub const W: f32 = 1280.0;
pub const H: f32 = 800.0;

const FONT: &[u8] = include_bytes!("../../ui/ui/fonts/Inter-VariableFont.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Start,
    Autostart,
}

/// Button rectangles in layout pixels: x, y, w, h.
const START: (f32, f32, f32, f32) = (240.0, 200.0, 800.0, 240.0);
const AUTOSTART: (f32, f32, f32, f32) = (240.0, 500.0, 800.0, 130.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Msg {
    Enter,
    Size(u32, u32),
    Down(f32, f32),
    Drag(f32, f32),
    Up(f32, f32),
    Leave,
}

pub fn parse(line: &str) -> Option<Msg> {
    let mut it = line.split_whitespace();
    let word = it.next()?;
    let mut xy = || -> Option<(f32, f32)> { Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?)) };
    Some(match word {
        "enter" => Msg::Enter,
        "leave" => Msg::Leave,
        "size" => {
            let (w, h) = xy()?;
            if !(1.0..=4096.0).contains(&w) || !(1.0..=4096.0).contains(&h) {
                return None;
            }
            Msg::Size(w as u32, h as u32)
        }
        "down" => xy().map(|(x, y)| Msg::Down(x, y))?,
        "drag" => xy().map(|(x, y)| Msg::Drag(x, y))?,
        "up" => xy().map(|(x, y)| Msg::Up(x, y))?,
        _ => return None,
    })
}

/// The button under a touch at page pixel (x, y) on a page of `size`.
pub fn hit(x: f32, y: f32, size: (u32, u32)) -> Option<Button> {
    let (lx, ly) = (x * W / size.0 as f32, y * H / size.1 as f32);
    let inside = |(bx, by, bw, bh): (f32, f32, f32, f32)| lx >= bx && lx < bx + bw && ly >= by && ly < by + bh;
    if inside(START) {
        Some(Button::Start)
    } else if inside(AUTOSTART) {
        Some(Button::Autostart)
    } else {
        None
    }
}

/// A tap: the button under both the `down` and the `up`.
#[derive(Default)]
pub struct Taps {
    down: Option<Button>,
}

impl Taps {
    pub fn on(&mut self, msg: Msg, size: (u32, u32)) -> Option<Button> {
        match msg {
            Msg::Down(x, y) => {
                self.down = hit(x, y, size);
                None
            }
            Msg::Up(x, y) => {
                let d = self.down.take();
                (d.is_some() && d == hit(x, y, size)).then_some(d).flatten()
            }
            Msg::Leave | Msg::Enter => {
                self.down = None;
                None
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub autostart: bool,
    pub starting: bool,
}

pub fn svg(v: View) -> String {
    let rect = |(x, y, w, h): (f32, f32, f32, f32), fill: &str| {
        format!(r##"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="24" fill="{fill}"/>"##)
    };
    let text = |x: f32, y: f32, size: u32, fill: &str, weight: u32, s: &str| {
        format!(
            r##"<text x="{x}" y="{y}" font-family="Inter" font-size="{size}" font-weight="{weight}" fill="{fill}" text-anchor="middle">{s}</text>"##
        )
    };
    let (sx, sy, sw, sh) = START;
    let (ax, ay, aw, ah) = AUTOSTART;
    let start_label = if v.starting { "Starting…" } else { "Start Live OS" };
    let (auto_fill, auto_label) =
        if v.autostart { ("#1f6f43", "Start at power-on: On") } else { ("#2a2a2e", "Start at power-on: Off") };
    [
        format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">"##),
        format!(r##"<rect width="{W}" height="{H}" fill="#101012"/>"##),
        text(W / 2.0, 130.0, 56, "#f2f2f2", 700, "Live OS"),
        rect(START, if v.starting { "#5a4a12" } else { "#c8501e" }),
        text(sx + sw / 2.0, sy + sh / 2.0 + 22.0, 64, "#ffffff", 700, start_label),
        rect(AUTOSTART, auto_fill),
        text(ax + aw / 2.0, ay + ah / 2.0 + 16.0, 44, "#ffffff", 600, auto_label),
        text(W / 2.0, 720.0, 30, "#9a9aa0", 400, "In Live OS, hold SHIFT + MENU for 2 s to return to the MPC"),
        "</svg>".to_string(),
    ]
    .concat()
}

/// The MENU tile's icon: 70×70, like the stock icons.
pub fn icon_svg() -> String {
    concat!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="70" height="70" viewBox="0 0 70 70">"##,
        r##"<rect x="3" y="3" width="64" height="64" rx="14" fill="#c8501e"/>"##,
        r##"<text x="35" y="42" font-family="Inter" font-size="19" font-weight="800" fill="#ffffff" text-anchor="middle">LIVE</text>"##,
        "</svg>"
    )
    .to_string()
}

/// The page as a PNG at `size`.
pub fn render_png(v: View, size: (u32, u32)) -> Result<Vec<u8>, String> {
    render(&svg(v), size, (W, H))
}

pub fn render_icon_png() -> Result<Vec<u8>, String> {
    render(&icon_svg(), (70, 70), (70.0, 70.0))
}

fn render(svg: &str, size: (u32, u32), layout: (f32, f32)) -> Result<Vec<u8>, String> {
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_font_data(FONT.to_vec());
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| e.to_string())?;
    let mut pm = tiny_skia::Pixmap::new(size.0, size.1).ok_or("bad frame size")?;
    let t = tiny_skia::Transform::from_scale(size.0 as f32 / layout.0, size.1 as f32 / layout.1);
    resvg::render(&tree, t, &mut pm.as_mut());
    pm.encode_png().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_page_host_lines() {
        assert_eq!(parse("enter"), Some(Msg::Enter));
        assert_eq!(parse("size 1280 800\n"), Some(Msg::Size(1280, 800)));
        assert_eq!(parse("down 640 300"), Some(Msg::Down(640.0, 300.0)));
        assert_eq!(parse("drag 1 2"), Some(Msg::Drag(1.0, 2.0)));
        assert_eq!(parse("up 640.5 301"), Some(Msg::Up(640.5, 301.0)));
        assert_eq!(parse("leave"), Some(Msg::Leave));
        for bad in ["", "size 0 800", "down 1", "up x y", "wiggle 1 2", "size 99999 1"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn hits_scale_with_the_page_size() {
        assert_eq!(hit(640.0, 300.0, (1280, 800)), Some(Button::Start));
        assert_eq!(hit(640.0, 560.0, (1280, 800)), Some(Button::Autostart));
        assert_eq!(hit(640.0, 470.0, (1280, 800)), None);
        assert_eq!(hit(10.0, 10.0, (1280, 800)), None);
        // A 1280×628 page (header band kept): y scales by 628/800.
        assert_eq!(hit(640.0, 560.0 * 628.0 / 800.0, (1280, 628)), Some(Button::Autostart));
    }

    #[test]
    fn a_tap_needs_down_and_up_on_the_same_button() {
        let s = (1280, 800);
        let mut t = Taps::default();
        assert_eq!(t.on(Msg::Down(640.0, 300.0), s), None);
        assert_eq!(t.on(Msg::Up(650.0, 310.0), s), Some(Button::Start));
        t.on(Msg::Down(640.0, 300.0), s);
        assert_eq!(t.on(Msg::Up(640.0, 560.0), s), None, "slid onto another button");
        assert_eq!(t.on(Msg::Up(640.0, 560.0), s), None, "an up without a down");
        t.on(Msg::Down(640.0, 560.0), s);
        t.on(Msg::Leave, s);
        assert_eq!(t.on(Msg::Up(640.0, 560.0), s), None, "left the page in between");
    }

    #[test]
    fn renders_a_png_at_the_page_size_with_the_state_in_it() {
        let off = render_png(View { autostart: false, starting: false }, (1280, 628)).unwrap();
        let on = render_png(View { autostart: true, starting: false }, (1280, 628)).unwrap();
        assert_eq!(&off[..8], b"\x89PNG\r\n\x1a\n");
        // IHDR: width and height, big-endian, at bytes 16..24.
        assert_eq!(u32::from_be_bytes(off[16..20].try_into().unwrap()), 1280);
        assert_eq!(u32::from_be_bytes(off[20..24].try_into().unwrap()), 628);
        assert_ne!(off, on);
        assert!(svg(View { autostart: true, starting: true }).contains("Starting…"));
    }
}
