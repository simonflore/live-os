// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Lists a kit's regions: `peek kit.lpk..`.
fn main() {
    for a in std::env::args().skip(1) {
        let m = live_kit::pack::Pack::peek(std::path::Path::new(&a)).unwrap();
        println!("{a}");
        for r in &m.regions {
            let g = &r.region;
            println!("  s{} key {}-{} c{} vel {}-{} rand {}-{} vol {:.1} vt {} trig {:?}", r.sample, g.lokey, g.hikey, g.pitch_keycenter, g.lovel, g.hivel, g.lorand, g.hirand, g.volume_db, g.amp_veltrack, g.trigger);
        }
    }
}
