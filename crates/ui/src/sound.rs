// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Sound page and the "sounds now" panel, worked out from the live engine's view
//! (`rig::proto::View`): plain values, so the rules are tested without drawing.

use rig::proto::{LayerView, View, LAYER_RGB};

/// The keybed's lowest and highest key (C3..C6), Seen 2026-12-06.
pub const KEYBED_LO: u8 = 48;
pub const KEYBED_HI: u8 = 84;

/// A peak (0..1) on a meter: -48 dB at the bottom, 0 dB at the top.
pub fn meter(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() + 48.0) / 48.0).clamp(0.0, 1.0)
}

/// A key's place on the keybed, 0..1 (outside it, clamped).
pub fn on_keybed(n: u8) -> f32 {
    ((n.clamp(KEYBED_LO, KEYBED_HI) - KEYBED_LO) as f32) / (KEYBED_HI - KEYBED_LO) as f32
}

/// The keys the keyboards on screen show (2026-12-08: sounds reach past the 37 keys): the
/// keybed where the octave buttons put it, every sound's zone, and the keyboards that play them
/// (`LayerView::keyboard`, 2026-12-11). A zone widens it to the Cs around it; a keyboard
/// widens it to its own end keys (E to E for a 73), moved to a white key if transposed onto a
/// black one. A sound over the whole range widens nothing by its zone.
pub fn key_view(layers: &[LayerView], octave: i8) -> (u8, u8) {
    let k = octave as i32 * 12;
    let (mut lo, mut hi) = (KEYBED_LO as i32 + k, KEYBED_HI as i32 + k);
    for l in layers.iter().filter(|l| !(l.lo == 0 && l.hi == 127)) {
        lo = lo.min(l.lo as i32);
        hi = hi.max(l.hi as i32);
    }
    let (mut lo, mut hi) = ((lo.clamp(0, 127) / 12) * 12, ((hi.clamp(0, 127) + 11) / 12 * 12).min(127));
    for (a, b) in layers.iter().filter_map(|l| l.keyboard) {
        let a = if is_black(a) { a - 1 } else { a } as i32;
        let b = if is_black(b) { b.saturating_add(1).min(127) } else { b } as i32;
        lo = lo.min(a);
        hi = hi.max(b);
    }
    (lo as u8, hi as u8)
}

/// One keyboard of the split glimpse on Perform (ours, 2026-12-13): the keys it shows, lowest and
/// highest, and each sound it plays now as its zone on those keys (0..1) with the sound's index.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub label: String,
    pub lo: u8,
    pub hi: u8,
    pub zones: Vec<(f32, f32, usize)>,
}

impl Board {
    /// Its white keys, for sizing the boards side by side at one key width.
    pub fn whites(&self) -> usize {
        (self.lo..=self.hi).filter(|&n| !is_black(n)).count()
    }
}

/// The split glimpse: a board per keyboard that plays a sound now, the main keys first, then
/// the aux keyboard, then any other input. A muted sound (or one the scene mutes) is left out;
/// a keyboard left with no sound is not drawn.
pub fn boards(v: &View) -> Vec<Board> {
    // `mute` is already the scene shown's (`View::scene`).
    let plays = |l: &LayerView| !l.mute;
    // Keys → Aux: the MPC's keys play it, so it sits on the keys' board.
    let group = |l: &LayerView| -> (u8, String) {
        if l.aux && !l.aux_keys {
            (1, "AUX".into())
        } else if l.channel == 0 || l.aux {
            (0, "KEYS".into())
        } else if l.input.is_empty() {
            (2, format!("CH {}", l.channel))
        } else {
            (2, format!("{} CH {}", l.input.to_uppercase(), l.channel))
        }
    };
    let mut keys: Vec<(u8, String)> = v.layers.iter().filter(|l| plays(l)).map(group).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .map(|k| {
            let own: Vec<(usize, &LayerView)> = v.layers.iter().enumerate().filter(|(_, l)| plays(l) && group(l) == k).collect();
            let set: Vec<LayerView> = own.iter().map(|(_, l)| (*l).clone()).collect();
            // A keyboard of known size is drawn as it is; else the keys the sounds reach.
            let span = set
                .iter()
                .filter_map(|l| l.keyboard)
                .map(|(a, b)| (if is_black(a) { a - 1 } else { a }, if is_black(b) { b.saturating_add(1).min(127) } else { b }))
                .reduce(|x, y| (x.0.min(y.0), x.1.max(y.1)))
                .unwrap_or_else(|| key_view(&set, v.keybed_octave));
            Board {
                label: k.1,
                lo: span.0,
                hi: span.1,
                zones: own.iter().map(|(i, l)| (on_keys(l.lo, span), on_keys(l.hi, span), *i)).collect(),
            }
        })
        .collect()
}

fn is_black(n: u8) -> bool {
    matches!(n % 12, 1 | 3 | 6 | 8 | 10)
}

/// Per note 0..127: held down now (`View::keys_down`), for the keyboards to light.
pub fn keys_held(notes: &[u8]) -> Vec<bool> {
    let mut v = vec![false; 128];
    for &n in notes {
        if let Some(k) = v.get_mut(n as usize) {
            *k = true;
        }
    }
    v
}

/// A key's place on keys `view` shows, 0..1 (outside it, clamped).
pub fn on_keys(n: u8, (lo, hi): (u8, u8)) -> f32 {
    (n.clamp(lo, hi) - lo) as f32 / (hi - lo).max(1) as f32
}

pub fn note_name(n: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
    format!("{}{}", NAMES[n as usize % 12], n as i32 / 12 - 1)
}

pub fn zone_text(l: &LayerView) -> String {
    if l.lo == 0 && l.hi == 127 {
        "WHOLE KEYBED".into()
    } else {
        format!("{} – {}", note_name(l.lo), note_name(l.hi))
    }
}

pub fn transpose_text(t: i8) -> String {
    match t {
        0 => "0".into(),
        t if t % 12 == 0 => format!("{:+} oct", t / 12),
        t => format!("{t:+}"),
    }
}

/// The OUT label while the limiter is working hard enough to hear (1 dB or more): "LIM -3".
pub fn limit_text(on: bool, db: f32) -> String {
    if on && db <= -1.0 { format!("LIM {:.0}", db) } else { String::new() }
}

pub fn level_text(db: f32) -> String {
    if db.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{db:+.0} dB")
    }
}

/// "sd88me - VST - JN-106" → ("JN-106", "sd88me"): OpenMPC's folder names are maker - VST - name.
/// A send's name on the Touch sheet: the two FX units, then the racks.
pub fn send_name(i: usize) -> String {
    match i {
        0 => "Reverb".into(),
        1 => "Delay".into(),
        r => format!("Rack {}", r - 1),
    }
}

pub fn plugin_names(folder: &str) -> (String, String) {
    let parts: Vec<&str> = folder.split(" - ").collect();
    match parts.as_slice() {
        [maker, _, name] => (name.to_string(), maker.to_string()),
        [maker, name] => (name.to_string(), maker.to_string()),
        _ => (folder.to_string(), String::new()),
    }
}

pub fn layer_rgb(i: usize) -> [u8; 3] {
    pad_to_screen(LAYER_RGB[i % LAYER_RGB.len()])
}

/// Pad colours run 0..127; the screen's 0..255, a little lifted so dim ones still read.
pub fn pad_to_screen(c: [u8; 3]) -> [u8; 3] {
    c.map(|v| (v as u16 * 2).min(255) as u8)
}

/// The eight section chips of the current bank, in pad order (pad 9 first); `None` for an empty pad.
pub fn bank_chips(v: &View) -> Vec<Option<usize>> {
    let bank = v.section / 8;
    (0..8).map(|i| bank * 8 + i).map(|s| (s < v.sections.len()).then_some(s)).collect()
}

pub fn banks(v: &View) -> usize {
    v.sections.len().div_ceil(8).min(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(lo: u8, hi: u8) -> LayerView {
        LayerView { lo, hi, ..Default::default() }
    }

    #[test]
    fn the_split_glimpse_draws_a_board_per_keyboard() {
        // A split on a full-size main keyboard, and a pad on the aux one.
        let mut aux = sound(0, 127);
        aux.aux = true;
        aux.keyboard = Some((28, 100));
        let mut bass = sound(21, 59);
        bass.keyboard = Some((21, 108));
        let mut piano = sound(60, 108);
        piano.keyboard = Some((21, 108));
        let v = View { layers: vec![aux, bass, piano], ..Default::default() };
        let b = boards(&v);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].label.as_str(), b[0].lo, b[0].hi), ("KEYS", 21, 108));
        assert_eq!(b[0].whites(), 52);
        assert_eq!(b[0].zones.iter().map(|z| z.2).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(b[0].zones[1].1, 1.0);
        assert!((b[0].zones[1].0 - 39.0 / 87.0).abs() < 1e-6);
        assert_eq!((b[1].label.as_str(), b[1].lo, b[1].hi), ("AUX", 28, 100));
        assert_eq!(b[1].zones, vec![(0.0, 1.0, 0)]);
    }

    #[test]
    fn the_split_glimpse_leaves_out_what_plays_nothing() {
        let mut muted = sound(0, 127);
        muted.aux = true;
        muted.mute = true;
        // Keys → Aux: the MPC's keys play it, so it shows on the keys' board.
        let mut keys_aux = sound(48, 60);
        keys_aux.aux = true;
        keys_aux.aux_keys = true;
        let mut ch = sound(0, 127);
        ch.channel = 3;
        let v = View { layers: vec![muted, keys_aux, ch], ..Default::default() };
        let b = boards(&v);
        assert_eq!(b.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), vec!["KEYS", "CH 3"]);
        // Without a keyboard size: the MPC's 37 keys.
        assert_eq!((b[0].lo, b[0].hi), (KEYBED_LO, KEYBED_HI));
        assert!(boards(&View::default()).is_empty());
    }

    #[test]
    fn meters_and_names() {
        assert_eq!(meter(0.0), 0.0);
        assert!((meter(1.0) - 1.0).abs() < 1e-6);
        assert!(meter(0.1) > 0.5 && meter(0.1) < 0.7);
        assert_eq!(note_name(60), "C4");
        assert_eq!(transpose_text(-12), "-1 oct");
        assert_eq!(transpose_text(5), "+5");
        assert_eq!(plugin_names("sd88me - VST - JN-106"), ("JN-106".to_string(), "sd88me".to_string()));
        let z = |lo, hi| LayerView { lo, hi, ..Default::default() };
        assert_eq!(key_view(&[z(60, 72)], 0), (48, 84), "inside the keybed: its 37 keys");
        assert_eq!(key_view(&[z(0, 127)], 0), (48, 84), "a whole-range sound widens nothing");
        assert_eq!(key_view(&[z(85, 96), z(30, 47)], 0), (24, 96), "zones past it widen it, C to C");
        assert_eq!(key_view(&[], 1), (60, 96), "the keybed an octave up");
        assert_eq!(key_view(&[], 3), (84, 120));
        let kb = |lo, hi, k| LayerView { lo, hi, keyboard: Some(k), ..Default::default() };
        assert_eq!(key_view(&[kb(0, 127, (28, 100))], 0), (28, 100), "a whole-range sound on a 73: E1 to E7");
        assert_eq!(key_view(&[kb(0, 127, (28, 100)), z(12, 20)], 0), (12, 100), "a zone past it still widens to a C");
        assert_eq!(key_view(&[kb(0, 127, (30, 102))], 0), (29, 103), "transposed onto black keys: the white ones beside");
        assert_eq!(key_view(&[kb(60, 72, (48, 72))], 0), (48, 84), "a small keyboard inside the keybed changes nothing");
        let held = keys_held(&[0, 60, 127]);
        assert_eq!(held.len(), 128);
        assert_eq!(held.iter().filter(|&&h| h).count(), 3);
        assert!(held[60] && !held[61]);
        assert_eq!(on_keys(72, (48, 96)), 0.5);
        assert_eq!(on_keybed(48), 0.0);
        assert_eq!(on_keybed(127), 1.0);
    }

    #[test]
    fn chips_follow_the_bank() {
        let v = View { sections: (0..11).map(|i| format!("S{i}")).collect(), section: 9, ..Default::default() };
        let c = bank_chips(&v);
        assert_eq!(c[0], Some(8));
        assert_eq!(c[2], Some(10));
        assert_eq!(c[3], None);
        assert_eq!(banks(&v), 2);
    }
}

/// A morph source as printed on the screen: "wheel" -> "WHL", "q2" -> "Q2", "cc2.74" -> "CC74"
/// (a USB MIDI controller; "cc2.128" its aftertouch, "MAT").
pub fn source_tag(source: &str) -> String {
    match source {
        "wheel" => "WHL".into(),
        "aftertouch" => "AT".into(),
        "pedal" => "PED".into(),
        "q1" | "q2" | "q3" | "q4" => source.to_uppercase(),
        _ => match source.strip_prefix("cc").and_then(|r| r.split_once('.')) {
            Some((_, "128")) => "MAT".into(),
            Some((_, cc)) => format!("CC{cc}"),
            None => String::new(),
        },
    }
}

/// A sound's morph sources as one short badge ("wheel pedal" -> "WHL·PED"); three or more as a
/// count, which fits the row.
pub fn morph_badge(sources: &str) -> String {
    let tags: Vec<String> = sources.split_whitespace().map(source_tag).filter(|t| !t.is_empty()).collect();
    match tags.len() {
        0 => String::new(),
        1 | 2 => tags.join("·"),
        n => format!("MORPH {n}"),
    }
}

/// An arp's Q-Link settings as the screen shows them: rate, gate, octaves, fill, swing.
pub fn arp_values(a: &rig::arp::Arp) -> [String; 5] {
    [
        a.rate.label().to_string(),
        format!("{:.0}%", a.gate * 100.0),
        a.octaves.to_string(),
        format!("{:.0}", a.fill * 100.0),
        if a.swing.abs() < 0.5 { "SONG".into() } else { format!("{:+.0}", a.swing) },
    ]
}

/// A lane step's note choice, short: "" the mode's, "1".."4" a held note, "CH" the chord.
pub fn pick_text(p: rig::arp::Pick) -> String {
    match p {
        rig::arp::Pick::Auto => String::new(),
        rig::arp::Pick::Held(n) => n.to_string(),
        rig::arp::Pick::Chord => "CH".into(),
    }
}

/// A view as the engine sends it, for screenshots and tests on the Mac.
pub fn demo_view() -> View {
    use rig::proto::{KnobView, LayerView};
    let layer = |plugin: &str, preset: &str, lo: u8, hi: u8, t: i8, db: f32, peak: f32| LayerView {
        name: String::new(),
        plugin: plugin.into(),
        preset: preset.into(),
        lo,
        hi,
        transpose: t,
        level_db: db,
        mute: false,
        in_ii: true,
        in_i: true,
        solo: false,
        channel: 0,
        status: "ok".into(),
        peak,
        vel_lo: 1,
        vel_hi: 127,
        curve: "normal".into(),
        sends: vec![0.25, 0.0, 0.5, 0.0],
        insert: Some("Compressor · Twin Amp 1".into()),
        fx_plugins: Vec::new(),
        expression: Some(-30.0),
        sustain: true,
        bend: true,
        modwheel: true,
        aftertouch: true,
        modwheel_morph: false,
        aftertouch_morph: false,
        fade: 3,
        played_by: "MPC keys".into(),
        keyboard: None,
        input: String::new(),
        aux: false,
        aux_keys: false,
        takes_audio: false,
        audio_in: String::new(),
        midi_out: None,
        arp: None,
        lock: String::new(),
        lock_key: String::new(),
        lock_notes: 0,
        scale: None,
        panel: true,
        morphs: String::new(),
    };
    View {
        aux_device: rig::midi::DIN.into(),
        aux_channel: rig::midi::AUX_CHANNEL,
        layers: vec![
            layer("Keys - VST - Grand Piano", "Grand Bright", 0, 127, 0, 0.0, 0.5),
            LayerView { morphs: "wheel pedal".into(), ..layer("sd88me - VST - JN-106", "Strings 2", 60, 84, 12, -6.0, 0.2) },
            layer("sd88me - VST - Acid-303", "Rubber Bass", 48, 59, -12, -3.0, 0.7),
        ],
        selected: 1,
        sections: vec!["Volume…".into(), "VCO".into(), "VCF".into(), "ENV".into(), "LFO".into(), "Chorus".into()],
        section_rgb: vec![[100, 100, 100], [0, 127, 60], [0, 90, 127], [127, 0, 70], [90, 127, 0], [80, 0, 127]],
        section: 2,
        page: 0,
        pages: 2,
        knobs: vec![
            KnobView { name: "Cutoff".into(), display: "62 %".into(), value: 0.62, keep: false, source: String::new() },
            KnobView { name: "Resonance".into(), display: "18 %".into(), value: 0.18, keep: false, source: String::new() },
            KnobView { name: "Env Amount".into(), display: "40 %".into(), value: 0.4, keep: false, source: String::new() },
            KnobView { name: "Key Track".into(), display: "Half".into(), value: 0.5, keep: false, source: String::new() },
        ],
        touched: 1,
        plugins: vec![
            "sd88me - VST - Acid-303".into(),
            "sd88me - VST - JN-106".into(),
            "sd88me - VST - JV-880".into(),
            "sd88me - VST - OB-Xd".into(),
            "MR HighMan - VST - Omni Sampler".into(),
            "Keys - VST - Grand Piano".into(),
        ],
        line_db: 0.0,
        line_peak: 0.3,
        out_peak: 0.5,
        message: "Saved".into(),
        perform: vec![
            KnobView { name: "VCF Cutoff".into(), display: "62 %".into(), value: 0.62, keep: false, source: String::new() },
            KnobView::default(),
            KnobView { name: "Organ A Volume".into(), display: "-3.0 dB".into(), value: 0.8, keep: false, source: String::new() },
            KnobView::default(),
        ],
        pinned: vec![true, false, false, false],
        quick: vec![false, true, false, false],
        reverb_on: true,
        reverb_db: -6.0,
        reverb_decay: 0.5,
        delay_db: -9.0,
        delay_note: "1/8.".into(),
        delay_ms: 360.0,
        delay_feedback: 0.35,
        racks: vec!["Compressor · Twin Amp 1 · Chorus".into(), String::new()],
        buses: vec![
            rig::proto::BusView { pedals: vec![demo_plugin(0, "gmorb - VST - Dragonfly Hall", true)], return_db: -4.0, peak: 0.3 },
            rig::proto::BusView { pedals: vec![demo_unit(0, "Comp Normal", true), demo_unit(1, "Amp Twin Type I", true), demo_unit(2, "Mod2 Phaser Type I", true)], return_db: 0.0, peak: 0.0 },
        ],
        expression_cc: 11,
        expression: 0.6,
        save_mode: rig::sounds::SaveMode::Auto,
        morphs: vec![
            rig::proto::MorphView { index: 0, source: "wheel".into(), name: "VCF Freq".into(), from: 0.35, to: 0.9, here: true },
            rig::proto::MorphView { index: 1, source: "pedal".into(), name: "Volume".into(), from: 0.2, to: 1.0, here: true },
            rig::proto::MorphView { index: 2, source: "wheel".into(), name: "FX Drive".into(), from: 0.1, to: 0.6, here: false },
        ],
        ..Default::default()
    }
}

/// The selected sound's touch, for its button: "Touch: soft" or with a velocity range.
pub fn touch_text(l: &LayerView) -> String {
    let curve = if l.curve.is_empty() { "normal" } else { l.curve.as_str() };
    let (lo, hi) = (l.vel_lo.max(1), if l.vel_hi == 0 { 127 } else { l.vel_hi });
    if (lo, hi) == (1, 127) {
        format!("Touch: {curve}")
    } else {
        format!("Touch: {curve} · {lo}-{hi}")
    }
}

/// The engine light's extra words and whether it turns amber: dropouts so far, and the load
/// when the render loop runs close to its deadline.
pub fn health(v: &View) -> (String, bool) {
    let mut words = Vec::new();
    if v.load_pct >= 70 {
        words.push(format!("load {}%", v.load_pct));
    }
    match v.dropouts {
        0 => {}
        1 => words.push("1 dropout".to_string()),
        n => words.push(format!("{n} dropouts")),
    }
    if v.step_heavy_pct > 0 {
        words.push(format!("step too heavy ({}%)", v.step_heavy_pct));
    }
    if v.late_recent {
        words.push(if v.late_who.is_empty() { "a plugin is late".to_string() } else { format!("{} is late", v.late_who) });
    }
    (words.join("  ·  "), v.dropout_recent || v.late_recent || v.load_pct >= 90 || v.step_heavy_pct > 0)
}

/// The engine tile's value in the top bar when it warns: recent dropouts first, then a step too
/// heavy (steady: it stays until the step is edited), then a plugin that is late, else the load.
pub fn engine_short(v: &View) -> String {
    if v.dropout_recent {
        format!("{} DROP", v.dropouts)
    } else if v.step_heavy_pct > 0 {
        "HEAVY".to_string()
    } else if v.late_recent {
        // A plugin missing its blocks: a gap in that sound the load figure never shows.
        format!("{} LATE", v.late)
    } else {
        format!("{}%", v.load_pct)
    }
}

#[cfg(test)]
mod health_tests {
    use super::*;

    #[test]
    fn a_step_too_heavy_shows_steadily_after_dropouts() {
        let mut v = View { load_pct: 20, step_heavy_pct: 130, ..Default::default() };
        assert_eq!(engine_short(&v), "HEAVY");
        assert_eq!(health(&v), ("step too heavy (130%)".to_string(), true));
        v.late = 5;
        v.late_recent = true;
        assert_eq!(engine_short(&v), "HEAVY", "the steady warning before the passing one");
        v.dropouts = 2;
        v.dropout_recent = true;
        assert_eq!(engine_short(&v), "2 DROP");
    }

    #[test]
    fn the_engine_tile_says_dropouts_before_load() {
        let mut v = View { load_pct: 92, ..Default::default() };
        assert_eq!(engine_short(&v), "92%");
        v.dropouts = 3;
        v.dropout_recent = true;
        assert_eq!(engine_short(&v), "3 DROP");
    }

    #[test]
    fn a_late_plugin_shows_where_the_load_would_not() {
        let mut v = View { load_pct: 12, late: 40, late_recent: true, late_who: "Stage Piano".into(), ..Default::default() };
        assert_eq!(engine_short(&v), "40 LATE");
        assert_eq!(health(&v), ("Stage Piano is late".to_string(), true));
        v.late_recent = false;
        assert_eq!(engine_short(&v), "12%");
        assert_eq!(health(&v), (String::new(), false));
    }

    #[test]
    fn quiet_when_well_amber_after_a_dropout() {
        let mut v = View::default();
        v.load_pct = 40;
        assert_eq!(health(&v), (String::new(), false));
        v.dropouts = 3;
        v.dropout_recent = true;
        v.load_pct = 75;
        assert_eq!(health(&v), ("load 75%  ·  3 dropouts".to_string(), true));
        v.dropout_recent = false;
        assert_eq!(health(&v).1, false);
    }
}

/// A demo pedal: unit `u` of the rack plugin, type `name`.
pub fn demo_unit(u: i32, name: &str, on: bool) -> rig::proto::PedalView {
    let kind = rig::fxunits::by_name(name).unwrap_or(0);
    rig::proto::PedalView { unit: u, plugin: -1, kind: kind as u16, name: rig::fxunits::TYPES[kind].label.into(), maker: String::new(), on, selected: false, panel: false }
}

/// A demo pedal: effect plugin `i`, from folder `folder`.
pub fn demo_plugin(i: i32, folder: &str, on: bool) -> rig::proto::PedalView {
    let (name, maker) = plugin_names(folder);
    rig::proto::PedalView { unit: -1, plugin: i, kind: 0, name, maker, on, selected: false, panel: true }
}

/// The selected sound's effects board in the demo: its own chain's units, then two plugins.
pub fn demo_board(v: &mut View) {
    v.has_rack_plugin = true;
    v.fx_pedals = vec![
        demo_unit(0, "Comp Normal", true),
        demo_unit(1, "Amp Twin Type I", true),
        demo_plugin(0, "Proxi - VST - TriPhase Chorus", true),
        demo_plugin(1, "GreasyCratez - VST - Wobblez", false),
    ];
    let sel = v.selected;
    if let Some(l) = v.layers.get_mut(sel) {
        l.insert = Some("Compressor · Twin Amp 1".into());
        l.fx_plugins = vec![
            rig::proto::FxPluginView { plugin: "Proxi - VST - TriPhase Chorus".into(), on: true },
            rig::proto::FxPluginView { plugin: "GreasyCratez - VST - Wobblez".into(), on: false },
        ];
    }
}

/// `demo_view` editing a chain: a comp, a Twin amp (selected, its knobs on the Q-Links), a
/// bypassed phaser and a hall.
pub fn demo_rack_view() -> View {
    use rig::fxunits::by_name;
    use rig::proto::KnobView;
    let mut v = demo_view();
    let u = |name: &str, on: bool| rig::proto::UnitView { kind: by_name(name).unwrap_or(0) as u16, on };
    v.units = vec![u("Comp Normal", true), u("Amp Twin Type I", true), u("Mod2 Phaser Type I", false), u("Reverb Hall", true), u("Off", false), u("Off", false), u("Off", false), u("Off", false)];
    v.sections = (1..=8).map(|i| format!("Unit {i}")).collect();
    v.section_rgb = vec![[120, 110, 0], [127, 50, 10], [33, 13, 42], [40, 70, 127], [30, 30, 30], [30, 30, 30], [30, 30, 30], [30, 30, 30]];
    v.section = 1;
    v.pages = 2;
    v.knobs = vec![
        KnobView { name: "Drive".into(), display: "4.7".into(), value: 0.47, keep: false, source: String::new() },
        KnobView { name: "Bass".into(), display: "+2.0 dB".into(), value: 0.56, keep: false, source: String::new() },
        KnobView { name: "Mid".into(), display: "-1.5 dB".into(), value: 0.45, keep: false, source: String::new() },
        KnobView { name: "Treble".into(), display: "+0.0 dB".into(), value: 0.5, keep: false, source: String::new() },
    ];
    v
}
