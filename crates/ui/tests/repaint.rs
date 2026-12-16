// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the screen repaints for each view from the engine (12 a second on the unit). Hardware-free.

use setlist::Position;
use ui::demo::demo_set;
use ui::{repaints, Page, Source, Stage, LANDSCAPE_H, LANDSCAPE_W};

/// Views as seen on the unit with nothing played (2026-12-16): the noise floor and the engine's
/// load move a little from view to view, nothing else.
fn silent_views() -> Vec<rig::proto::View> {
    (0..8)
        .map(|i| {
            let mut v = ui::mixer::demo_view();
            v.layers.iter_mut().for_each(|l| l.peak = 0.0);
            v.fx_peaks.iter_mut().for_each(|p| *p = 0.0);
            v.spectrum.iter_mut().for_each(|b| *b = -90.0);
            v.limit_db = 0.0;
            v.mix_peak = 2.4e-5 + i as f32 * 1e-6;
            v.out_peak = v.mix_peak;
            v.line_peak = 8.6e-5 + i as f32 * 1e-6;
            v.load_pct = [14, 16, 15, 14][i % 4];
            v.mem_free_mb = Some(1969 - (i as u64 % 2));
            v
        })
        .collect()
}

#[test]
fn a_silent_set_repaints_next_to_nothing_on_any_page() {
    let screen = (LANDSCAPE_W * LANDSCAPE_H) as u64;
    for page in [Page::Perform, Page::Setlist, Page::Sound, Page::Mixer] {
        let mut st = Stage::new(demo_set(), Source::Cached, Position { song: 0, step: 1 });
        let views = silent_views();
        let painted = repaints(&mut st, page, &views).unwrap();
        // The first view replaces the demo stage's: skip it. After that, a few figures at most.
        for (n, px) in painted.iter().enumerate().skip(1) {
            assert!(*px * 100 < screen * 3, "{page:?}, view {n}: {px} of {screen} pixels repainted");
        }
    }
}
