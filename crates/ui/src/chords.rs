// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The NOW song's chords-only chart, laid out in columns at the largest size that fits. A port of an earlier
//! C chord sheet (`chord_lines` and `chord_layout`).
//!
//! Lines of a chord chart (docs/EXTENSIONS.md, "Chord charts"): "[Section]", "[[step]]" (skipped), "[×N]" ... "[/×]" (a repeated group),
//! "# comment", "{column_break}" or "{colb}", "" (a gap), else chords separated by spaces with "xN" repeat
//! counts (drawn "×N").

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Gap,
    Section,
    Comment,
    Chords,
    /// The label of a repeated group, "Repeat ×N".
    Group,
    ColumnBreak,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
    /// A chord line inside a repeated group (drawn indented with a bar).
    pub in_group: bool,
}

/// Splits a chart into lines, as rigd does: skips step markers and group ends, collapses runs of gaps and drops
/// gaps at the start, after a column break and at the end.
pub fn lines(text: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut in_group = false;
    for raw in text.split('\n') {
        let a = raw.trim_matches(|c| c == ' ' || c == '\t' || c == '\r');
        let mut ln = Line { kind: Kind::Chords, text: a.to_string(), in_group };
        if a.is_empty() {
            ln.kind = Kind::Gap;
        } else if a.len() >= 4 && a.starts_with("[[") && a.ends_with("]]") {
            continue;
        } else if a == "[/×]" {
            in_group = false;
            continue;
        } else if a.starts_with("[×") && a.ends_with(']') {
            in_group = true;
            ln = Line { kind: Kind::Group, text: format!("Repeat ×{}", &a["[×".len()..a.len() - 1]), in_group: false };
        } else if a.starts_with('[') && a.ends_with(']') && a.len() >= 2 {
            ln = Line { kind: Kind::Section, text: a[1..a.len() - 1].to_string(), in_group: false };
        } else if let Some(c) = a.strip_prefix('#') {
            ln = Line { kind: Kind::Comment, text: c.trim_start().to_string(), in_group: false };
        } else if a == "{column_break}" || a == "{colb}" {
            ln = Line { kind: Kind::ColumnBreak, text: String::new(), in_group: false };
        } else {
            ln.text = a
                .split_whitespace()
                .map(|t| match t.strip_prefix(['x', 'X']) {
                    Some(n) if n.starts_with(|c: char| c.is_ascii_digit()) => format!("×{n}"),
                    _ => t.to_string(),
                })
                .collect::<Vec<_>>()
                .join("  ");
        }
        if ln.kind == Kind::Gap && out.last().is_none_or(|l| matches!(l.kind, Kind::Gap | Kind::ColumnBreak)) {
            continue;
        }
        out.push(ln);
    }
    while out.last().is_some_and(|l| l.kind == Kind::Gap) {
        out.pop();
    }
    out
}

/// One line placed on the chart area, in pixels from its top left.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub kind: Kind,
    pub text: String,
    pub in_group: bool,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    /// Font size for this line.
    pub size: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub items: Vec<Placed>,
    /// The chord size chosen.
    pub size: f32,
    pub columns: usize,
    /// Did not fit even at the smallest size: lines past the area are left out.
    pub cut: bool,
}

/// Chord sizes tried, largest first.
pub const SIZES: [f32; 7] = [44.0, 38.0, 32.0, 28.0, 24.0, 20.0, 17.0];
pub const MAX_COLUMNS: usize = 4;

fn line_h(k: Kind, size: f32) -> f32 {
    match k {
        Kind::Gap => size * 0.55,
        Kind::Section => 26.0,
        Kind::Group => 22.0,
        Kind::Comment => size * 0.75 + 10.0,
        Kind::ColumnBreak => 0.0,
        Kind::Chords => size * 1.42,
    }
}

/// A conservative width for a chord line in the bold UI font: about 0.66 em per character.
fn chords_w(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * size * 0.66
}

/// Column and y of each line at this size, or None when a chord line is wider than a column or more than
/// `cols` columns are needed. A section or group label moves with its first line; a block up to the next gap
/// moves as a whole when it fits in a column.
fn place(ln: &[Line], size: f32, col_w: f32, col_h: f32, cols: usize) -> Option<Vec<Option<(usize, f32)>>> {
    let mut at = vec![None; ln.len()];
    let (mut c, mut cy) = (0usize, 0f32);
    for i in 0..ln.len() {
        let k = ln[i].kind;
        if k == Kind::Chords && chords_w(&ln[i].text, size) + if ln[i].in_group { 14.0 } else { 0.0 } > col_w - 14.0 {
            return None;
        }
        if k == Kind::ColumnBreak {
            if cy > 0.0 {
                c += 1;
                cy = 0.0;
            }
            continue;
        }
        if cy == 0.0 && k == Kind::Gap {
            continue;
        }
        let h = line_h(k, size);
        let mut keep = h;
        if i == 0 || matches!(ln[i - 1].kind, Kind::Gap | Kind::ColumnBreak) {
            let bh: f32 = ln[i..].iter().take_while(|l| !matches!(l.kind, Kind::Gap | Kind::ColumnBreak)).map(|l| line_h(l.kind, size)).sum();
            if bh <= col_h {
                keep = bh;
            }
        }
        if matches!(k, Kind::Section | Kind::Group) && i + 1 < ln.len() {
            keep = keep.max(h + line_h(ln[i + 1].kind, size));
        }
        if cy > 0.0 && cy + keep > col_h {
            c += 1;
            cy = 0.0;
            if k == Kind::Gap {
                continue;
            }
        }
        if c >= cols {
            return None;
        }
        at[i] = Some((c, cy));
        cy += h;
    }
    Some(at)
}

fn build(ln: &[Line], at: &[Option<(usize, f32)>], size: f32, col_w: f32, columns: usize, cut: bool) -> Layout {
    let items = ln
        .iter()
        .zip(at)
        .filter_map(|(l, a)| {
            let (c, y) = (*a)?;
            if l.kind == Kind::Gap {
                return None;
            }
            let lsize = match l.kind {
                Kind::Chords => size,
                Kind::Comment => (size * 0.75).round(),
                Kind::Section | Kind::Group => 15.0,
                _ => size,
            };
            let indent = if l.in_group { 14.0 } else { 0.0 };
            Some(Placed {
                kind: l.kind,
                text: l.text.clone(),
                in_group: l.in_group,
                x: c as f32 * col_w + indent,
                y,
                width: col_w - 14.0 - indent,
                size: lsize,
            })
        })
        .collect();
    Layout { items, size, columns, cut }
}

/// Lays the chart out in `w` x `h`: the largest size at which it fits in up to four columns, with as few
/// columns as that size allows. A chart that fits at no size is drawn at the smallest in four columns, cut at
/// the bottom of the last one.
pub fn layout(text: &str, w: f32, h: f32) -> Layout {
    let ln = lines(text);
    if ln.is_empty() {
        return Layout { items: Vec::new(), size: SIZES[0], columns: 0, cut: false };
    }
    for &size in &SIZES {
        for cols in 1..=MAX_COLUMNS {
            let col_w = w / cols as f32;
            if let Some(at) = place(&ln, size, col_w, h, cols) {
                return build(&ln, &at, size, col_w, cols, false);
            }
        }
    }
    // Cut: place without the column limit, keep what lands in the first four columns.
    let size = SIZES[SIZES.len() - 1];
    let col_w = w / MAX_COLUMNS as f32;
    let at = place(&ln, size, col_w, h, usize::MAX).unwrap_or_else(|| {
        // A line too wide even at the smallest size: place it anyway, its text is elided when drawn.
        let mut y = 0.0;
        ln.iter()
            .map(|l| {
                let a = Some((0usize, y));
                y += line_h(l.kind, size);
                a
            })
            .collect()
    });
    let at: Vec<_> = at.into_iter().map(|a| a.filter(|(c, y)| *c < MAX_COLUMNS && *y + line_h(Kind::Chords, size) <= h)).collect();
    build(&ln, &at, size, col_w, MAX_COLUMNS, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_follow_rigds_rules() {
        let l = lines("\n[Intro]\n[[s1]]\nAm F x2\n\n\n[×2]\nC G\n[/×]\n# softly\n{colb}\n\nDm\n\n");
        let kinds: Vec<Kind> = l.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Section, Kind::Chords, Kind::Gap, Kind::Group, Kind::Chords, Kind::Comment, Kind::ColumnBreak, Kind::Chords]
        );
        assert_eq!(l[0].text, "Intro");
        assert_eq!(l[1].text, "Am  F  ×2");
        assert_eq!(l[3].text, "Repeat ×2");
        assert!(l[4].in_group);
        assert_eq!(l[5].text, "softly");
        assert!(!l[7].in_group);
    }

    #[test]
    fn a_short_chart_is_large_and_in_one_column() {
        let lay = layout("[Verse]\nBm G D A", 900.0, 400.0);
        assert_eq!(lay.size, SIZES[0]);
        assert_eq!(lay.columns, 1);
        assert!(!lay.cut);
        assert_eq!(lay.items.len(), 2);
        assert!(lay.items[1].y > lay.items[0].y);
    }

    #[test]
    fn a_long_chart_shrinks_and_spreads_over_columns_without_overlap() {
        let mut t = String::new();
        for s in ["Intro", "Verse", "Pre", "Chorus", "Verse 2", "Bridge", "Solo", "Outro"] {
            t.push_str(&format!("[{s}]\nAm F C G\nAm F C G x2\n\n"));
        }
        let lay = layout(&t, 900.0, 400.0);
        assert!(lay.size < SIZES[0]);
        assert!(lay.columns > 1);
        assert!(!lay.cut);
        for it in &lay.items {
            assert!(it.x + it.width <= 900.0 + 0.5 && it.y + line_h(it.kind, lay.size) <= 400.0 + 0.5, "{it:?}");
        }
        // A section label sits in the same column as its first chord line.
        for w in lay.items.windows(2) {
            if w[0].kind == Kind::Section {
                assert_eq!(w[0].x, w[1].x);
            }
        }
    }

    #[test]
    fn a_chart_that_never_fits_is_cut_inside_the_area() {
        let t = "Am F C G\n".repeat(400);
        let lay = layout(&t, 900.0, 400.0);
        assert!(lay.cut);
        assert_eq!(lay.columns, MAX_COLUMNS);
        assert!(lay.items.iter().all(|i| i.y + lay.size * 1.42 <= 400.0 + 0.5));
        assert!(!lay.items.is_empty());
    }

    #[test]
    fn empty_chart_has_nothing() {
        assert!(layout("  \n\n", 900.0, 400.0).items.is_empty());
    }
}
