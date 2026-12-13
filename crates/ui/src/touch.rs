// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Touch from the panel's evdev device, read by us and handed to Slint as pointer events.
//!
//! Seen 2026-12-07: with Slint's own libinput input, touches on the unit did nothing. Ours: read the
//! ILI210x device directly (single-touch `BTN_TOUCH`, `ABS_X`, `ABS_Y`, which the driver reports next to
//! multitouch protocol B), never grab it, and own the mapping from the panel's axes to the landscape screen.
//! Every press is logged with its raw and mapped position, so the mapping can be checked from one tap.
//!
//! The mapping is a pure function and is tested on the Mac; only the reader needs Linux.

/// How the touch axes sit on the panel. The default assumes raw X runs along the panel's 800 px width and
/// raw Y along its 1280 px height, both from the panel buffer's origin; `MPC_UI_TOUCH` overrides it with any
/// of `swap`, `flipx`, `flipy` (comma separated), applied in that order to the raw axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Orient {
    pub swap: bool,
    pub flip_x: bool,
    pub flip_y: bool,
    /// The panel itself is landscape (`crate::kms_rotation` "0"), so raw X runs along its 1280 px:
    /// the touch maps straight onto the landscape screen. Ours (2026-12-13), for other Gen 2 models.
    pub landscape: bool,
}

impl Orient {
    pub fn parse(s: &str) -> Option<Orient> {
        let mut o = Orient::default();
        for w in s.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            match w {
                "swap" => o.swap = true,
                "flipx" => o.flip_x = true,
                "flipy" => o.flip_y = true,
                "landscape" => o.landscape = true,
                "none" => {}
                _ => return None,
            }
        }
        Some(o)
    }
}

/// An axis range as the device reports it (EVIOCGABS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub min: i32,
    pub max: i32,
}

impl Range {
    fn unit(&self, v: i32) -> f32 {
        let span = (self.max - self.min).max(1) as f32;
        ((v - self.min) as f32 / span).clamp(0.0, 1.0)
    }
}

/// Raw touch to landscape logical pixels (1280x800). The panel buffer is 800x1280 and landscape (lx, ly) sits
/// at panel (ly, 1279 - lx) (HARDWARE.md), so panel (px, py) is landscape (1279 - py, px).
pub fn map(raw_x: i32, raw_y: i32, rx: Range, ry: Range, o: Orient) -> (f32, f32) {
    let (mut u, mut v) = (rx.unit(raw_x), ry.unit(raw_y));
    if o.swap {
        std::mem::swap(&mut u, &mut v);
    }
    if o.flip_x {
        u = 1.0 - u;
    }
    if o.flip_y {
        v = 1.0 - v;
    }
    if o.landscape {
        return (u * (crate::LANDSCAPE_W - 1) as f32, v * (crate::LANDSCAPE_H - 1) as f32);
    }
    let px = u * (crate::PANEL_W - 1) as f32;
    let py = v * (crate::PANEL_H - 1) as f32;
    ((crate::PANEL_H - 1) as f32 - py, px)
}

/// What a finger did, in landscape logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Touch {
    Down(f32, f32),
    Move(f32, f32),
    Up(f32, f32),
}

/// Folds evdev events into touches: position from ABS_X/ABS_Y, contact from BTN_TOUCH, emitted at SYN_REPORT.
#[derive(Debug, Default)]
pub struct Folder {
    x: i32,
    y: i32,
    down: bool,
    was_down: bool,
    moved: bool,
}

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_ABS: u16 = 3;
pub const SYN_REPORT: u16 = 0;
pub const BTN_TOUCH: u16 = 0x14a;
pub const ABS_X: u16 = 0;
pub const ABS_Y: u16 = 1;

impl Folder {
    /// One evdev event; a touch comes out at the SYN_REPORT that completes it. Returns the raw position too.
    pub fn feed(&mut self, kind: u16, code: u16, value: i32) -> Option<(Touch, i32, i32)> {
        match (kind, code) {
            (EV_ABS, ABS_X) => {
                self.x = value;
                self.moved = true;
            }
            (EV_ABS, ABS_Y) => {
                self.y = value;
                self.moved = true;
            }
            (EV_KEY, BTN_TOUCH) => self.down = value != 0,
            (EV_SYN, SYN_REPORT) => {
                let t = match (self.was_down, self.down) {
                    (false, true) => Some(Touch::Down(0.0, 0.0)),
                    (true, false) => Some(Touch::Up(0.0, 0.0)),
                    (true, true) if self.moved => Some(Touch::Move(0.0, 0.0)),
                    _ => None,
                };
                self.was_down = self.down;
                self.moved = false;
                return t.map(|t| (t, self.x, self.y));
            }
            _ => {}
        }
        None
    }
}

pub const ABS_MT_SLOT: u16 = 0x2f;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
pub const ABS_MT_TRACKING_ID: u16 = 0x39;

/// Every finger on the glass, from multitouch protocol B (the ILI210x reports it next to the
/// single-touch axes). Ours (2026-12-08): drawbars pulled with several fingers at once.
/// Slint takes one pointer, so the extra fingers go to `crate::s4::drawbar_at` instead.
#[derive(Debug, Default)]
pub struct Fingers {
    slot: usize,
    // tracking id (-1 lifted), x, y, changed since the last report
    slots: [(i32, i32, i32, bool); 10],
}

impl Fingers {
    /// One evdev event; at SYN_REPORT, each finger that landed or moved: (slot, raw x, raw y).
    pub fn feed(&mut self, kind: u16, code: u16, value: i32) -> Vec<(usize, i32, i32)> {
        if self.slots[0].0 == 0 && self.slots.iter().all(|s| s.0 == 0) {
            for s in &mut self.slots {
                s.0 = -1;
            }
        }
        match (kind, code) {
            (EV_ABS, ABS_MT_SLOT) => self.slot = (value.max(0) as usize).min(self.slots.len() - 1),
            (EV_ABS, ABS_MT_TRACKING_ID) => {
                self.slots[self.slot].0 = value;
                self.slots[self.slot].3 = value >= 0;
            }
            (EV_ABS, ABS_MT_POSITION_X) => {
                self.slots[self.slot].1 = value;
                self.slots[self.slot].3 = true;
            }
            (EV_ABS, ABS_MT_POSITION_Y) => {
                self.slots[self.slot].2 = value;
                self.slots[self.slot].3 = true;
            }
            (EV_SYN, SYN_REPORT) => {
                let out = self.slots.iter().enumerate().filter(|(_, s)| s.0 >= 0 && s.3).map(|(i, s)| (i, s.1, s.2)).collect();
                for s in &mut self.slots {
                    s.3 = false;
                }
                return out;
            }
            _ => {}
        }
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
pub use reader::spawn;

#[cfg(target_os = "linux")]
mod reader {
    use super::*;
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::path::PathBuf;

    #[repr(C)]
    #[derive(Default)]
    struct AbsInfo {
        value: i32,
        minimum: i32,
        maximum: i32,
        fuzz: i32,
        flat: i32,
        resolution: i32,
    }

    fn abs_range(f: &File, axis: u16) -> Option<Range> {
        let mut info = AbsInfo::default();
        // EVIOCGABS(axis) = _IOR('E', 0x40 + axis, struct input_absinfo)
        let req = (2u64 << 30) | ((std::mem::size_of::<AbsInfo>() as u64) << 16) | ((b'E' as u64) << 8) | (0x40 + axis as u64);
        let r = unsafe { libc::ioctl(f.as_raw_fd(), req as _, &mut info as *mut AbsInfo) };
        (r == 0 && info.maximum > info.minimum).then_some(Range { min: info.minimum, max: info.maximum })
    }

    /// The touchscreen's event node: the first input device whose name says touch screen. Event numbers
    /// change between boots (event1 on 2026-12-06, event2 on 2026-12-07).
    pub fn find() -> Option<PathBuf> {
        let mut names: Vec<_> = std::fs::read_dir("/sys/class/input").ok()?.flatten().map(|e| e.file_name()).collect();
        names.sort();
        names.into_iter().find_map(|n| {
            let n = n.to_string_lossy().to_string();
            if !n.starts_with("event") {
                return None;
            }
            let name = std::fs::read_to_string(format!("/sys/class/input/{n}/device/name")).ok()?;
            name.to_ascii_lowercase().contains("touch").then(|| PathBuf::from(format!("/dev/input/{n}")))
        })
    }

    /// Reads touches on a thread and calls `send` with each one, mapped. Logs the device and every press.
    pub fn spawn(device: Option<PathBuf>, orient: Orient, send: impl Fn(Touch) + Send + 'static, finger: impl Fn(usize, f32, f32) + Send + 'static) -> Result<PathBuf, String> {
        let path = device.or_else(find).ok_or("no touch screen under /sys/class/input")?;
        let mut f = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let rx = abs_range(&f, ABS_X).unwrap_or(Range { min: 0, max: 2047 });
        let ry = abs_range(&f, ABS_Y).unwrap_or(Range { min: 0, max: 2047 });
        let mx = abs_range(&f, ABS_MT_POSITION_X).unwrap_or(rx);
        let my = abs_range(&f, ABS_MT_POSITION_Y).unwrap_or(ry);
        eprintln!("mpc-ui: touch {} x {}..{} y {}..{} orient {orient:?}", path.display(), rx.min, rx.max, ry.min, ry.max);
        let p = path.clone();
        std::thread::spawn(move || {
            let mut folder = Folder::default();
            let mut fingers = Fingers::default();
            let mut buf = [0u8; 24 * 64];
            loop {
                let n = match f.read(&mut buf) {
                    Ok(n) if n > 0 => n,
                    Ok(_) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        eprintln!("mpc-ui: touch {}: {e}", p.display());
                        break;
                    }
                };
                // struct input_event on aarch64: timeval (16 bytes), type u16, code u16, value i32.
                for ev in buf[..n].chunks_exact(24) {
                    let kind = u16::from_ne_bytes([ev[16], ev[17]]);
                    let code = u16::from_ne_bytes([ev[18], ev[19]]);
                    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                    for (slot, x, y) in fingers.feed(kind, code, value) {
                        let (lx, ly) = map(x, y, mx, my, orient);
                        finger(slot, lx, ly);
                    }
                    if let Some((t, x, y)) = folder.feed(kind, code, value) {
                        let (lx, ly) = map(x, y, rx, ry, orient);
                        let t = match t {
                            Touch::Down(..) => {
                                eprintln!("mpc-ui: touch down raw {x},{y} -> {lx:.0},{ly:.0}");
                                Touch::Down(lx, ly)
                            }
                            Touch::Move(..) => Touch::Move(lx, ly),
                            Touch::Up(..) => Touch::Up(lx, ly),
                        };
                        send(t);
                    }
                }
            }
        });
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Range = Range { min: 0, max: 2047 };

    #[test]
    fn panel_corners_land_on_the_landscape_corners() {
        let o = Orient::default();
        // The panel buffer's origin is the landscape top-right corner.
        assert_eq!(map(0, 0, R, R, o), (1279.0, 0.0));
        assert_eq!(map(2047, 2047, R, R, o), (0.0, 799.0));
        assert_eq!(map(0, 2047, R, R, o), (0.0, 0.0));
        // Inverse of landscape_to_panel: landscape (lx, ly) is panel (ly, 1279 - lx).
        let (lx, ly) = map(1023, 1023, R, R, o);
        let (px, py) = crate::landscape_to_panel(lx.round() as u32, ly.round() as u32);
        assert!((px as f32 - 399.5).abs() < 1.5 && (py as f32 - 639.5).abs() < 1.5, "{px},{py}");
    }

    #[test]
    fn orient_options_flip_and_swap() {
        assert_eq!(Orient::parse("swap,flipy"), Some(Orient { swap: true, flip_y: true, ..Default::default() }));
        let r = Range { min: 0, max: 2047 };
        let l = Orient::parse("landscape").unwrap();
        assert_eq!(map(0, 0, r, r, l), (0.0, 0.0));
        assert_eq!(map(2047, 2047, r, r, l), (1279.0, 799.0), "a landscape panel's touch maps straight");
        assert_eq!(Orient::parse(""), Some(Orient::default()));
        assert_eq!(Orient::parse("sideways"), None);
        let o = Orient { flip_x: true, ..Default::default() };
        assert_eq!(map(0, 0, R, R, o), (1279.0, 799.0));
    }

    #[test]
    fn fingers_report_each_slot_that_landed_or_moved() {
        let mut f = Fingers::default();
        f.feed(EV_ABS, ABS_MT_SLOT, 0);
        f.feed(EV_ABS, ABS_MT_TRACKING_ID, 7);
        f.feed(EV_ABS, ABS_MT_POSITION_X, 100);
        f.feed(EV_ABS, ABS_MT_POSITION_Y, 200);
        f.feed(EV_ABS, ABS_MT_SLOT, 1);
        f.feed(EV_ABS, ABS_MT_TRACKING_ID, 8);
        f.feed(EV_ABS, ABS_MT_POSITION_X, 300);
        f.feed(EV_ABS, ABS_MT_POSITION_Y, 400);
        assert_eq!(f.feed(EV_SYN, SYN_REPORT, 0), [(0, 100, 200), (1, 300, 400)], "two fingers down");
        f.feed(EV_ABS, ABS_MT_POSITION_Y, 420); // slot 1 still selected
        assert_eq!(f.feed(EV_SYN, SYN_REPORT, 0), [(1, 300, 420)], "only the finger that moved");
        f.feed(EV_ABS, ABS_MT_TRACKING_ID, -1);
        f.feed(EV_ABS, ABS_MT_SLOT, 0);
        f.feed(EV_ABS, ABS_MT_POSITION_X, 110);
        assert_eq!(f.feed(EV_SYN, SYN_REPORT, 0), [(0, 110, 200)], "the lifted finger is gone");
    }

    #[test]
    fn folder_gives_down_move_up_at_syn() {
        let mut f = Folder::default();
        assert_eq!(f.feed(EV_ABS, ABS_X, 100), None);
        assert_eq!(f.feed(EV_ABS, ABS_Y, 200), None);
        assert_eq!(f.feed(EV_KEY, BTN_TOUCH, 1), None);
        assert!(matches!(f.feed(EV_SYN, SYN_REPORT, 0), Some((Touch::Down(..), 100, 200))));
        f.feed(EV_ABS, ABS_X, 110);
        assert!(matches!(f.feed(EV_SYN, SYN_REPORT, 0), Some((Touch::Move(..), 110, 200))));
        assert_eq!(f.feed(EV_SYN, SYN_REPORT, 0), None, "nothing new");
        f.feed(EV_KEY, BTN_TOUCH, 0);
        assert!(matches!(f.feed(EV_SYN, SYN_REPORT, 0), Some((Touch::Up(..), 110, 200))));
    }
}
