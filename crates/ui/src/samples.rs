// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The sample screens' values (ui/samples.slint): the waveform as a path, slices as shares of the
//! window, and the open sample's numbers as text.

use rig::samples::{ChopMode, EditView, Wave};

/// The path's coordinate box (ui/samples.slint, WaveView): x across the columns, y 0..height. A
/// Slint path keeps its aspect, so each waveform gets a box of its own shape: Chop's is 1224 x 270
/// on screen, Clean's 1224 x 210.
pub const BOX_W: f32 = 616.0;
pub const CHOP_H: f32 = 136.0;
pub const CLEAN_H: f32 = 106.0;

/// The waveform as one filled shape: the highs left to right, then the lows back.
pub fn wave_path(w: &Wave, box_h: f32) -> String {
    let n = w.columns.len();
    if n == 0 {
        return format!("M0 {m} L{BOX_W} {m}", m = box_h / 2.0);
    }
    let x = |i: usize| if n == 1 { 0.0 } else { i as f32 * BOX_W / (n - 1) as f32 };
    let y = |v: f32| (box_h / 2.0) * (1.0 - v.clamp(-1.0, 1.0));
    let mut s = String::with_capacity(n * 24);
    for (i, &(_, hi)) in w.columns.iter().enumerate() {
        s.push_str(if i == 0 { "M" } else { " L" });
        s.push_str(&format!("{:.1} {:.1}", x(i), y(hi.max(0.004))));
    }
    for (i, &(lo, _)) in w.columns.iter().enumerate().rev() {
        s.push_str(&format!(" L{:.1} {:.1}", x(i), y(lo.min(-0.004))));
    }
    s.push_str(" Z");
    s
}

/// A frame as a share of the window (may fall outside 0..1).
pub fn share(frame: u64, window: (u64, u64)) -> f32 {
    let (a, b) = window;
    if b <= a {
        return 0.0;
    }
    (frame as f64 - a as f64) as f32 / (b - a) as f32
}

/// The slices to draw: (x0, x1, label, selected). No slices: the whole used range as one.
pub fn slices(e: &EditView) -> Vec<(f32, f32, String, bool)> {
    let list: Vec<(u64, u64)> = if e.slices.is_empty() { vec![e.range] } else { e.slices.clone() };
    list.iter()
        .enumerate()
        .map(|(i, &(a, b))| (share(a, e.window), share(b, e.window), (i + 1).to_string(), i == e.selected.min(list.len() - 1)))
        .collect()
}

/// The selected slice's start (or end) in seconds, "1.500 s".
pub fn slice_time(e: &EditView, end: bool) -> String {
    let (a, b) = e.slices.get(e.selected).copied().unwrap_or(e.range);
    let f = if end { b } else { a };
    format!("{:.3} s", f as f64 / 44_100.0)
}

pub fn mode_index(m: ChopMode) -> i32 {
    match m {
        ChopMode::Tap => 0,
        ChopMode::Transient => 1,
        ChopMode::Grid => 2,
        ChopMode::Even => 3,
    }
}

/// "7.1 s · stereo · 92 BPM"
pub fn info(e: &EditView) -> String {
    let mut parts = vec![format!("{:.1} s", e.seconds), if e.channels > 1 { "stereo".into() } else { "mono".into() }];
    if let Some(t) = e.tempo {
        parts.push(format!("{t:.0} BPM"));
    }
    parts.join("  ·  ")
}

pub fn gain_text(db: f32) -> String {
    if db.abs() < 0.05 {
        "0.0 dB".into()
    } else {
        format!("{db:+.1} dB")
    }
}

pub fn ms_text(ms: u32) -> String {
    if ms == 0 {
        "OFF".into()
    } else {
        format!("{ms} ms")
    }
}

/// A view with the sample screens filled: a drive's folder of breaks, and a break chopped in four
/// (screenshots).
pub fn demo_view() -> rig::proto::View {
    use rig::samples::{CleanView, EntryView, SamplesView, SourceView};
    let mut v = crate::sound::demo_view();
    let frames = 44_100 * 4;
    let hits = [0u64, 33_075, 66_150, 110_250, 132_300];
    let columns: Vec<(f32, f32)> = (0..616)
        .map(|i| {
            let f = i as u64 * frames / 616;
            let since = hits.iter().filter(|&&h| h <= f).map(|&h| f - h).min().unwrap_or(frames);
            let env = (-(since as f32) / 6000.0).exp() * 0.95 + 0.05;
            let wob = ((i * 37 % 11) as f32 / 10.0) * 0.25 + 0.75;
            (-env * wob, env * wob * 0.92)
        })
        .collect();
    let entry = |name: &str, folder: bool, ticked: bool, detail: &str| EntryView { name: name.into(), folder, ticked, id: String::new(), detail: detail.into() };
    v.samples = Some(SamplesView {
        sources: vec![
            SourceView { source: "usb".into(), label: "USB".into(), detail: "KINGSTON".into(), present: true },
            SourceView { source: "sd".into(), label: "SD".into(), detail: "no card".into(), present: false },
            SourceView { source: "web".into(), label: "WEB".into(), detail: "2 dropped".into(), present: true },
            SourceView { source: "library".into(), label: "LIBRARY".into(), detail: "14 samples".into(), present: true },
        ],
        source: "usb".into(),
        path: "KINGSTON / Breaks".into(),
        entries: vec![
            entry("Vinyl", true, false, ""),
            entry("amen-break-136.wav", false, true, "7.1 s"),
            entry("funky-drummer.wav", false, true, "4.0 s"),
            entry("think-break.mp3", false, false, "3.2 s"),
            entry("apache-loop.wav", false, false, "8.4 s"),
            entry("crowd-hey.wav", false, false, "1.1 s"),
            entry("horn-stab-Eb.wav", false, false, "0.6 s"),
            entry("vox-chop-oh.wav", false, false, "0.9 s"),
            entry("tape-stop.wav", false, false, "1.4 s"),
        ],
        selected: 1,
        edit: Some(EditView {
            id: "amen-break-136".into(),
            name: "amen-break-136".into(),
            frames,
            seconds: 4.0,
            channels: 2,
            tempo: Some(136.0),
            range: (0, frames),
            slices: vec![(0, 33_075), (33_075, 66_150), (66_150, 110_250), (110_250, 132_300), (132_300, frames)],
            selected: 2,
            mode: ChopMode::Transient,
            setting: "62 %".into(),
            window: (0, frames),
            whole: false,
            clean: CleanView { gain_db: 1.5, normalize: true, fade_in_ms: 0, fade_out_ms: 20, reverse: false, mono: false, trimmed: false },
            can_undo: true,
            can_redo: false,
        }),
        drop_url: "http://mpc.local:8790".into(),
        message: String::new(),
    });
    v.wave = Some(Wave { id: "amen-break-136".into(), window: (0, frames), columns });
    v.playhead = Some(80_000);
    v.board = Some(demo_board(false));
    v
}

/// The pad board for screenshots: a loop playing, one waiting for its bar, a MIDI pad, a pad that
/// hands over to the next; `midi`: the MIDI pad picked.
pub fn demo_board(midi: bool) -> rig::samples::BoardView {
    use rig::samples::{BoardField, BoardPad, BoardView};
    let pad = |pad: u8, label: &str, looping: bool, follows: bool, step: bool| BoardPad { pad, label: label.into(), midi: false, looping, follows, step };
    let f = |key: &str, label: &str, value: &str| BoardField { key: key.into(), label: label.into(), value: value.into() };
    let mut pads = vec![
        pad(0, "amen-break-136 · 1", false, false, false),
        pad(1, "amen-break-136 · 2", false, false, false),
        pad(2, "amen-break-136 · 3", false, false, false),
        pad(3, "amen-break-136 · 4", false, false, false),
        pad(4, "crowd-hey", false, false, false),
        pad(5, "horn-stab-Eb", false, false, true),
        pad(8, "apache-loop", true, false, false),
        pad(9, "funky-drummer", true, true, false),
        pad(10, "funky-drummer fill", false, true, false),
    ];
    pads.push(BoardPad { pad: 12, label: "PC 12 bank 0/1".into(), midi: true, looping: false, follows: false, step: false });
    pads.push(BoardPad { pad: 13, label: "CC 64 = 127".into(), midi: true, looping: false, follows: false, step: false });
    let then = vec![f("then", "THEN", "To Next"), f("after", "WHEN", "After 8 bars")];
    if midi {
        return BoardView {
            pads,
            selected: 12,
            kind: "midi".into(),
            title: "MIDI · Stage piano".into(),
            detail: "PC 12 bank 0/1".into(),
            place: "SONG".into(),
            rows: vec![
                vec![f("device", "DEVICE", "Stage piano"), f("channel", "CHANNEL", "2"), f("kind", "SENDS", "Program")],
                vec![f("number", "PROGRAM", "12"), f("bank", "BANK", "0"), f("start", "STARTS", "Next bar")],
                vec![f("then", "THEN", "Stop")],
            ],
            playing: 1 << 8,
            waiting: 1 << 9,
        };
    }
    BoardView {
        pads,
        selected: 9,
        kind: "sample".into(),
        title: "funky-drummer".into(),
        detail: "Whole sample".into(),
        place: "SONG".into(),
        rows: vec![
            vec![f("mode", "PLAYS", "Loop"), f("start", "STARTS", "Next bar"), f("level", "LEVEL", "-3 dB")],
            vec![f("sync", "TEMPO", "Warp"), f("bars", "LENGTH", "2 bars"), f("press", "PRESS AGAIN", "Stops it")],
            then,
        ],
        playing: 1 << 8,
        waiting: 1 << 9,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_is_one_closed_shape_inside_the_box() {
        let w = Wave { id: "a".into(), window: (0, 100), columns: vec![(-1.0, 1.0), (0.0, 0.0), (-0.5, 0.25)] };
        let p = wave_path(&w, 200.0);
        assert!(p.starts_with("M0.0 0.0"));
        assert!(p.ends_with(" Z"));
        assert_eq!(p.matches('L').count(), 5);
        assert!(p.contains("L616.0 75.0"));
    }

    #[test]
    fn no_columns_is_a_flat_line() {
        assert_eq!(wave_path(&Wave::default(), 200.0), "M0 100 L616 100");
    }

    #[test]
    fn slices_are_shares_of_the_window_and_the_whole_shows_as_one() {
        let mut e = EditView { range: (0, 1000), window: (0, 1000), ..Default::default() };
        assert_eq!(slices(&e), vec![(0.0, 1.0, "1".to_string(), true)]);
        e.slices = vec![(0, 250), (250, 1000)];
        e.selected = 1;
        e.window = (250, 750);
        let s = slices(&e);
        assert_eq!(s[0].0, -0.5);
        assert_eq!(s[1], (0.0, 1.5, "2".to_string(), true));
    }

    #[test]
    fn numbers_read_like_a_display() {
        assert_eq!(gain_text(0.0), "0.0 dB");
        assert_eq!(gain_text(-3.5), "-3.5 dB");
        assert_eq!(gain_text(2.0), "+2.0 dB");
        assert_eq!(ms_text(0), "OFF");
        assert_eq!(ms_text(20), "20 ms");
    }
}
